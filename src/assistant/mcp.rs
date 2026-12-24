//! MCP-protokollet (Model Context Protocol) för verktygen. Transporten är `mcp_http`.

use serde_json::{Value, json};

use super::tools::{self, Tools};

/// Versioner av protokollet som servern kan, den nyaste först.
const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Svaret på ett meddelande; `None` för en notis (t.ex. notifications/initialized).
pub fn handle(msg: &Value, tools: &Tools) -> Option<Value> {
    let id = msg.get("id").filter(|i| !i.is_null())?;
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let result = match method {
        "initialize" => {
            let want = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("");
            json!({
                "protocolVersion": if SUPPORTED.contains(&want) { want } else { SUPPORTED[0] },
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "kladd", "version": env!("CARGO_PKG_VERSION")},
                "instructions": tools::INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools::definitions()}),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if !tools::exists(name) {
                return Some(error(id, -32602, &format!("Unknown tool: {name}")));
            }
            let args = msg.pointer("/params/arguments").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}));
            let (text, failed) = tools.call(name, args);
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        _ => return Some(error(id, -32601, &format!("Method not found: {method}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn protokollet() {
        let tools = Tools::new(Arc::new(|name, _| if name == "kladd_state" { Ok(json!("ja")) } else { Err("nej".into()) }));
        let call = |m: Value| handle(&m, &tools);
        let init = call(json!({"id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}})).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        let new = call(json!({"id": 1, "method": "initialize", "params": {"protocolVersion": "2099-01-01"}})).unwrap();
        assert_eq!(new["result"]["protocolVersion"], SUPPORTED[0]);
        assert!(call(json!({"method": "notifications/initialized"})).is_none());
        assert!(call(json!({"id": 2, "method": "tools/list"})).unwrap()["result"]["tools"].as_array().unwrap().len() > 10);
        let ok = call(json!({"id": 3, "method": "tools/call", "params": {"name": "kladd_state"}})).unwrap();
        assert_eq!(ok["result"], json!({"content": [{"type": "text", "text": "ja"}], "isError": false}));
        let no = call(json!({"id": 4, "method": "tools/call", "params": {"name": "kladd_notes", "arguments": {}}})).unwrap();
        assert_eq!(no["result"]["isError"], true);
        assert_eq!(call(json!({"id": 5, "method": "tools/call", "params": {"name": "rm"}})).unwrap()["error"]["code"], -32602);
        assert_eq!(call(json!({"id": 6, "method": "resources/list"})).unwrap()["error"]["code"], -32601);
    }
}
