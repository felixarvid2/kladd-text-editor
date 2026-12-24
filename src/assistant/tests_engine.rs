//! Ett helt samtal mot en påhittad goose (WebSocket), utan nät utanför datorn.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::handshake::server::{Request as WsRequest, Response as WsResponse};

use super::endpoint::tests::ENV;
use super::tools::Tools;
use super::{Command, Engine, Event};

fn answer_text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// En MCP-förfrågan från den falska goose till vår server.
fn mcp_call(url: &str, authorization: &str, name: &str, args: Value) -> String {
    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}})
    .to_string();
    let mut s = TcpStream::connect(host).unwrap();
    write!(
        s,
        "POST /{path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: {authorization}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

#[derive(Default)]
struct GooseLog {
    sessions: usize,
    answers: Vec<Value>,
    mcp: Vec<String>,
}

type Ws = tungstenite::WebSocket<TcpStream>;

fn send(ws: &mut Ws, v: Value) {
    let _ = ws.send(Message::Text(v.to_string().into()));
}

fn read(ws: &mut Ws) -> Option<Value> {
    loop {
        match ws.read().ok()? {
            Message::Text(t) => return serde_json::from_str(&t).ok(),
            Message::Close(_) => return None,
            _ => {}
        }
    }
}

#[allow(clippy::result_large_err)]
fn fake_goose(secret: &'static str) -> (u16, Arc<Mutex<GooseLog>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(GooseLog::default()));
    let l = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let check = |req: &WsRequest, resp: WsResponse| {
                if req.headers().get("X-Secret-Key").is_some_and(|v| v == secret) {
                    Ok(resp)
                } else {
                    let mut r = tungstenite::http::Response::new(None);
                    *r.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
                    Err(r)
                }
            };
            let Ok(mut ws) = tungstenite::accept_hdr(stream, check) else {
                continue;
            };
            let mut mcp: Option<(String, String)> = None;
            while let Some(msg) = read(&mut ws) {
                let id = msg["id"].clone();
                let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
                match msg["method"].as_str() {
                    Some("initialize") => send(
                        &mut ws,
                        reply(json!({"protocolVersion": 1,
                            "agentCapabilities": {"mcpCapabilities": {"http": true}}})),
                    ),
                    Some("session/new") => {
                        let s = &msg["params"]["mcpServers"][0];
                        assert_eq!(s["type"], "http");
                        assert_eq!(s["name"], "kladd");
                        mcp = Some((
                            s["url"].as_str().unwrap().into(),
                            s["headers"][0]["value"].as_str().unwrap().into(),
                        ));
                        let n = {
                            let mut log = l.lock().unwrap();
                            log.sessions += 1;
                            log.sessions
                        };
                        send(&mut ws, reply(json!({"sessionId": format!("s{n}")})));
                    }
                    Some("session/prompt") => {
                        let sid = msg["params"]["sessionId"].clone();
                        let update = |u: Value| {
                            json!({"jsonrpc": "2.0", "method": "session/update",
                                "params": {"sessionId": sid, "update": u}})
                        };
                        send(
                            &mut ws,
                            update(json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
                            "title": "kladd: kladd edit",
                            "_meta": {"goose": {"toolCall": {"toolName": "kladd__kladd_edit", "extensionName": "kladd"}}}})),
                        );
                        let options = json!([{"optionId": "allow_once", "kind": "allow_once"},
                            {"optionId": "reject_once", "kind": "reject_once"}]);
                        for (i, title) in ["kladd: kladd edit", "developer: shell · rm"]
                            .iter()
                            .enumerate()
                        {
                            send(
                                &mut ws,
                                json!({"jsonrpc": "2.0", "id": 100 + i,
                                "method": "session/request_permission",
                                "params": {"sessionId": sid,
                                    "toolCall": {"toolCallId": format!("p{i}"), "title": title},
                                    "options": options}}),
                            );
                            if let Some(a) = read(&mut ws) {
                                l.lock().unwrap().answers.push(a);
                            }
                        }
                        let (url, auth) = mcp.clone().unwrap();
                        let out = mcp_call(
                            &url,
                            &auth,
                            "kladd_edit",
                            json!({"old": "r8", "new": "r9"}),
                        );
                        let wrong = mcp_call(&url, "Bearer nej", "kladd_state", json!({}));
                        l.lock().unwrap().mcp = vec![out, wrong];
                        send(
                            &mut ws,
                            update(json!({"sessionUpdate": "tool_call_update",
                            "toolCallId": "t1", "status": "completed"})),
                        );
                        send(
                            &mut ws,
                            update(json!({"sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": "Bytt."}})),
                        );
                        send(&mut ws, reply(json!({"stopReason": "end_turn"})));
                        // Sedan startar goose om: klienten ska ansluta igen.
                        let _ = ws.close(None);
                        let _ = ws.flush();
                        break;
                    }
                    _ => {}
                }
            }
        }
    });
    (port, log)
}

#[test]
fn agenten_far_verktygen_och_ansluter_igen() {
    let (port, log) = fake_goose("hemligheten");
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("agent.toml");
    std::fs::write(&config, format!("[goose]\nport = {port}\n")).unwrap();
    ENV.lock().unwrap().extend([
        ("AI_AGENT_CONFIG", config.to_string_lossy().into_owned()),
        ("AI_ACP_SECRET", "hemligheten".into()),
    ]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let calls = seen.clone();
    let tools = Tools::new(Arc::new(move |name, args| {
        calls.lock().unwrap().push(name.to_owned());
        Ok(json!({"text": args["new"]}))
    }));
    let (tx, rx) = channel();
    let engine = Engine::start(Arc::new(tools), move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(matches!(next(), Event::SessionStarted { reconnected: false }));
    engine.send(Command::Prompt("byt r8 mot r9".into()));
    let mut asked = Vec::new();
    let mut events = Vec::new();
    loop {
        let e = next();
        if let Event::Permission(p) = &e {
            asked.push(p.title.clone());
            engine.send(Command::Answer {
                request_id: p.request_id.clone(),
                option_id: p.reject_once.clone(),
            });
        }
        let end = matches!(e, Event::TurnEnded | Event::PromptFailed(_));
        events.push(e);
        if end {
            break;
        }
    }
    // Bara den främmande frågan visades; vår egen godkändes direkt.
    assert_eq!(asked, ["developer: shell · rm"]);
    assert_eq!(answer_text(&events), "Bytt.");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ToolCall { title, .. } if title == "Ändrar"))
    );
    assert_eq!(*seen.lock().unwrap(), ["kladd_edit"]);
    // Anslutningen bröts: ett nytt samtal öppnas av sig självt.
    while !matches!(next(), Event::SessionStarted { reconnected: true }) {}
    drop(engine);
    {
        let log = log.lock().unwrap();
        assert_eq!(log.sessions, 2);
        assert_eq!(log.answers[0]["result"]["outcome"]["optionId"], "allow_once");
        assert_eq!(log.answers[1]["result"]["outcome"]["optionId"], "reject_once");
        assert!(
            log.mcp[0].contains("200 OK") && log.mcp[0].contains("r9"),
            "{}",
            log.mcp[0]
        );
        assert!(log.mcp[1].starts_with("HTTP/1.1 401"), "{}", log.mcp[1]);
    }
    ENV.lock().unwrap().clear();
}
