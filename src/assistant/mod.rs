//! AI-assistenten: samtalet, kontakten med systemagenten och verktygen. Allt är av tills man slår på det i
//! inställningarna.
//!
//! Språkmodellen sköts av systemagenten i LFS-bygget (`goose serve`, https://github.com/felixarvid2/LFS): Kladd är en
//! ACP-klient (`acp`) och ger agenten sina verktyg över en egen liten MCP-server på 127.0.0.1 (`mcp`, `mcp_http`).
//! `ui/` är appens sida: panelen, vad som får göras utan att fråga (`ui/gate.rs`) och vad verktygen gör. Modulerna här
//! känner inte till appen. De kommer från Nätlabb (MIT, samma ägare). Se `docs/dev/assistenten.md`.

pub mod acp;
pub mod endpoint;
pub mod mcp;
pub mod mcp_http;
pub mod redact;
pub mod tools;

#[cfg(test)]
mod tests_engine;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use serde_json::Value;

use crate::i18n::t;
use crate::tf;
use redact::Redactor;
use tools::Tools;

/// Från motorn till den som visar samtalet.
#[derive(Debug, Clone)]
pub enum Event {
    /// Motorn är redo (efter anslutning).
    SessionStarted {
        reconnected: bool,
    },
    Disconnected(String),
    Text(String),
    ToolCall {
        id: String,
        title: String,
    },
    ToolDone {
        id: String,
        ok: bool,
    },
    /// Systemagenten vill köra ett annat verktyg än våra.
    Permission(PermissionRequest),
    /// Svaret på en fråga är färdigt.
    TurnEnded,
    PromptFailed(String),
}

#[derive(Debug, Clone)]
pub struct PermissionRequest {
    /// JSON-RPC-id:t i goose:s förfrågan, som svaret upprepar.
    pub request_id: Value,
    pub title: String,
    pub arguments: String,
    pub allow_once: Option<String>,
    pub reject_once: Option<String>,
}

/// Till motorn.
#[derive(Debug, Clone)]
pub enum Command {
    Prompt(String),
    Cancel,
    /// `option_id` None avbryter förfrågan, vilket goose tar som ett nej.
    Answer {
        request_id: Value,
        option_id: Option<String>,
    },
}

/// Kontakten med agenten, på en egen tråd. Den bryts när den släpps.
pub struct Engine {
    tx: Sender<Command>,
}

impl Engine {
    pub fn start(tools: Arc<Tools>, out: impl Fn(Event) + Send + 'static) -> std::io::Result<Engine> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("assistent".into()).spawn(move || acp::run(&out, &rx, &tools))?;
        Ok(Engine { tx })
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Inget är anslutet än.
    Off,
    Connecting,
    Disconnected(String),
    Idle,
    Working,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QuestionKind {
    /// Systemagentens fråga om ett verktyg som inte är vårt.
    Permission {
        request_id: Value,
        allow_once: Option<String>,
        reject_once: Option<String>,
    },
    /// Kladds egen fråga innan ett verktyg körs.
    Action,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub id: u64,
    pub title: String,
    pub detail: Vec<String>,
    pub kind: QuestionKind,
    /// Vad användaren svarade, när det är gjort.
    pub answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    /// `open`: visa det som skickades, inte bara frågan.
    You {
        shown: String,
        sent: String,
        open: bool,
    },
    Agent(String),
    Tool {
        title: String,
        state: ToolState,
    },
    /// En ändring som gjorts. `undo`: den går att ångra med knappen.
    Changes {
        id: u64,
        text: String,
        undo: bool,
        undone: bool,
    },
    Question(Question),
    Note(String),
    Problem(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Once,
    Deny,
}

/// Samtalet som visas. Motorn hör inte hit, så att logiken går att testa.
pub struct Conversation {
    pub status: Status,
    pub entries: Vec<Entry>,
    /// toolCallId -> platsen i `entries`.
    tools: HashMap<String, usize>,
    /// Frågat innan motorn var redo.
    waiting: Option<String>,
    next_id: u64,
}

impl Default for Conversation {
    fn default() -> Self {
        Conversation {
            status: Status::Off,
            entries: Vec::new(),
            tools: HashMap::new(),
            waiting: None,
            next_id: 0,
        }
    }
}

impl Conversation {
    pub fn busy(&self) -> bool {
        self.status == Status::Working || self.waiting.is_some()
    }

    pub fn connecting(&mut self) {
        self.status = Status::Connecting;
    }

    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Lägger till frågan och skickar den, rensad från hemligheter. Kommandon
    /// som ska till motorn returneras.
    pub fn ask(
        &mut self,
        shown: &str,
        sent: &str,
        redactor: Result<Redactor, String>,
    ) -> Option<Command> {
        if self.busy() {
            return None;
        }
        let redactor = match redactor {
            Ok(r) => r,
            Err(e) => {
                self.entries.push(Entry::Problem(tf!("Inget skickades: sekretessreglerna går inte att läsa. {e}", e = e)));
                return None;
            }
        };
        let shown = redactor.redact(shown);
        let sent = redactor.redact(sent);
        self.entries.push(Entry::You {
            shown,
            sent: sent.clone(),
            open: false,
        });
        match &self.status {
            Status::Idle => {
                self.status = Status::Working;
                Some(Command::Prompt(sent))
            }
            Status::Disconnected(reason) => {
                self.entries.push(Entry::Problem(reason.clone()));
                None
            }
            _ => {
                self.waiting = Some(sent);
                None
            }
        }
    }

    /// Visa eller dölj det som skickades.
    pub fn toggle(&mut self, entry: usize) {
        if let Some(Entry::You { open, .. }) = self.entries.get_mut(entry) {
            *open = !*open;
        }
    }

    pub fn stop(&mut self) -> Option<Command> {
        self.close_questions(t("Avbrutet"));
        for e in &mut self.entries {
            if let Entry::Tool { state, .. } = e
                && *state == ToolState::Running
            {
                *state = ToolState::Failed;
            }
        }
        if self.waiting.take().is_some() {
            self.entries.push(Entry::Note(t("Avbrutet").into()));
            return None;
        }
        (self.status == Status::Working).then_some(Command::Cancel)
    }

    pub fn push_change(&mut self, text: String, undo: bool) -> u64 {
        let id = self.id();
        self.entries.push(Entry::Changes { id, text, undo, undone: false });
        id
    }

    pub fn push_question(&mut self, title: String, detail: Vec<String>, kind: QuestionKind) -> u64 {
        let id = self.id();
        self.entries.push(Entry::Question(Question {
            id,
            title,
            detail,
            kind,
            answer: None,
        }));
        id
    }

    /// Stänger frågan om den är öppen.
    pub fn close_question(&mut self, id: u64, answer: &str) -> Option<Question> {
        self.entries.iter_mut().find_map(|e| match e {
            Entry::Question(q) if q.id == id && q.answer.is_none() => {
                q.answer = Some(answer.into());
                Some(q.clone())
            }
            _ => None,
        })
    }

    fn close_questions(&mut self, answer: &str) {
        for e in &mut self.entries {
            if let Entry::Question(q) = e
                && q.answer.is_none()
            {
                q.answer = Some(answer.into());
            }
        }
    }

    pub fn open_question(&self) -> Option<&Question> {
        self.entries.iter().rev().find_map(|e| match e {
            Entry::Question(q) if q.answer.is_none() => Some(q),
            _ => None,
        })
    }

    /// Svarar på systemagentens fråga om ett verktyg.
    pub fn answer_permission(&mut self, id: u64, choice: Choice) -> Option<Command> {
        let word = match choice {
            Choice::Once => t("Tillåtet en gång"),
            Choice::Deny => t("Nekat"),
        };
        let q = self.close_question(id, word)?;
        let QuestionKind::Permission {
            request_id,
            allow_once,
            reject_once,
        } = q.kind
        else {
            return None;
        };
        let option_id = match choice {
            Choice::Once => allow_once,
            Choice::Deny => reject_once,
        };
        Some(Command::Answer {
            request_id,
            option_id,
        })
    }

    pub fn on_event(&mut self, event: Event) -> Option<Command> {
        match event {
            Event::SessionStarted { reconnected } => {
                if reconnected && !self.entries.is_empty() {
                    self.entries.push(Entry::Note(
                        t("Ansluten igen, i ett nytt samtal: agenten minns inte det som står ovanför.").into(),
                    ));
                }
                match self.waiting.take() {
                    Some(prompt) => {
                        self.status = Status::Working;
                        return Some(Command::Prompt(prompt));
                    }
                    None => self.status = Status::Idle,
                }
            }
            Event::Disconnected(reason) => {
                let asked = self.busy() || self.open_question().is_some();
                self.waiting = None;
                self.close_questions(t("Avbrutet"));
                if asked {
                    self.entries.push(Entry::Problem(reason.clone()));
                }
                self.status = Status::Disconnected(reason);
            }
            Event::Text(chunk) => match self.entries.last_mut() {
                Some(Entry::Agent(text)) => text.push_str(&chunk),
                _ => self.entries.push(Entry::Agent(chunk)),
            },
            Event::ToolCall { id, title } => {
                self.tools.insert(id, self.entries.len());
                self.entries.push(Entry::Tool {
                    title,
                    state: ToolState::Running,
                });
            }
            Event::ToolDone { id, ok } => {
                if let Some(Entry::Tool { state, .. }) =
                    self.tools.get(&id).and_then(|&i| self.entries.get_mut(i))
                {
                    *state = if ok { ToolState::Done } else { ToolState::Failed };
                }
            }
            Event::Permission(p) => {
                // Bara en sådan fråga åt gången: en äldre nekas.
                let older = self
                    .open_question()
                    .and_then(|q| matches!(q.kind, QuestionKind::Permission { .. }).then_some(q.id));
                let refuse = older.and_then(|id| self.answer_permission(id, Choice::Deny));
                let detail = (!p.arguments.is_empty())
                    .then(|| p.arguments.clone())
                    .into_iter()
                    .collect();
                self.push_question(
                    tf!("Agenten vill köra: {title}", title = p.title),
                    detail,
                    QuestionKind::Permission {
                        request_id: p.request_id,
                        allow_once: p.allow_once,
                        reject_once: p.reject_once,
                    },
                );
                return refuse;
            }
            Event::TurnEnded => self.turn_ended(),
            Event::PromptFailed(e) => {
                self.entries.push(Entry::Problem(e));
                self.turn_ended();
            }
        }
        None
    }

    fn turn_ended(&mut self) {
        for e in &mut self.entries {
            if let Entry::Question(q) = e
                && q.answer.is_none()
            {
                q.answer = Some(t("Avbrutet").into());
            }
        }
        for e in &mut self.entries {
            if let Entry::Tool { state, .. } = e
                && *state == ToolState::Running
            {
                *state = ToolState::Done;
            }
        }
        if self.status == Status::Working {
            self.status = Status::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red() -> Result<Redactor, String> {
        Redactor::new(&[], &[])
    }

    fn permission(id: u64) -> Event {
        Event::Permission(PermissionRequest {
            request_id: id.into(),
            title: "actions: restart service".into(),
            arguments: String::new(),
            allow_once: Some("y".into()),
            reject_once: Some("n".into()),
        })
    }

    #[test]
    fn fragan_vantar_pa_motorn_och_rensas() {
        let mut c = Conversation::default();
        c.connecting();
        assert!(
            c.ask(
                "varför? password=hunter2",
                "varför? password=hunter2",
                red()
            )
            .is_none()
        );
        let cmd = c.on_event(Event::SessionStarted { reconnected: false });
        assert!(matches!(cmd, Some(Command::Prompt(p)) if p == "varför? password=[REDACTED]"));
        assert!(matches!(&c.entries[0], Entry::You { shown, .. } if !shown.contains("hunter2")));
        assert!(c.ask("en till", "en till", red()).is_none());
        c.on_event(Event::Text("Där".into()));
        c.on_event(Event::Text("för".into()));
        c.on_event(Event::ToolCall {
            id: "1".into(),
            title: "Ritar".into(),
        });
        c.on_event(Event::ToolDone {
            id: "1".into(),
            ok: false,
        });
        c.on_event(Event::TurnEnded);
        assert!(matches!(&c.entries[1], Entry::Agent(t) if t == "Därför"));
        assert!(matches!(
            &c.entries[2],
            Entry::Tool {
                state: ToolState::Failed,
                ..
            }
        ));
        assert_eq!(c.status, Status::Idle);
    }

    #[test]
    fn inget_skickas_utan_regler() {
        let mut c = Conversation::default();
        c.on_event(Event::SessionStarted { reconnected: false });
        assert!(c.ask("x", "x", Err("trasig".into())).is_none());
        assert!(matches!(&c.entries[..], [Entry::Problem(p)] if p.contains("trasig")));
    }

    #[test]
    fn obesvarade_fragor_nekas() {
        let mut c = Conversation::default();
        assert!(c.on_event(permission(1)).is_none());
        let older = c.on_event(permission(2));
        assert!(
            matches!(older, Some(Command::Answer { request_id, option_id }) if request_id == 1 && option_id.as_deref() == Some("n"))
        );
        let id = c.open_question().unwrap().id;
        let a = c.answer_permission(id, Choice::Once);
        assert!(matches!(a, Some(Command::Answer { option_id, .. }) if option_id.as_deref() == Some("y")));
        assert!(c.answer_permission(id, Choice::Once).is_none());
    }

    #[test]
    fn tappad_kontakt_skickar_inget_gammalt() {
        let mut c = Conversation::default();
        c.connecting();
        c.ask("hej", "hej", red());
        c.on_event(Event::Disconnected("nere".into()));
        assert!(c.on_event(Event::SessionStarted { reconnected: true }).is_none());
        assert!(matches!(&c.entries[1], Entry::Problem(p) if p == "nere"));
        assert_eq!(c.status, Status::Idle);
    }

    #[test]
    fn stopp_avbryter_fragor_och_verktyg() {
        let mut c = Conversation::default();
        c.on_event(Event::SessionStarted { reconnected: false });
        c.ask("x", "x", red());
        let q = c.push_question("Bygga?".into(), vec![], QuestionKind::Action);
        c.on_event(Event::ToolCall {
            id: "1".into(),
            title: "Bygger".into(),
        });
        assert!(matches!(c.stop(), Some(Command::Cancel)));
        assert!(c.close_question(q, "Bygg").is_none());
    }
}
