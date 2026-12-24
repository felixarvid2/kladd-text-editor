//! Appens sida av AI-assistenten: samtalet, frågorna och panelen. Verktygens anrop kommer från en annan tråd och
//! utförs här, högst ett per bild, så att varje ändring blir sitt eget ångra-steg. `gate` avgör vad som får göras,
//! `run` och `media` gör det och `panel` ritar.
//!
//! En undermodul till `app` (se `#[path]` i `app.rs`) för att nå appens privata funktioner.

mod gate;
mod media;
mod panel;
mod run;
// Agenten finns bara i Linux, och proven jämför sökvägar som de ser ut där.
#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{KladdApp, commands};
use crate::assistant::tools::{Answer, Host, Tools};
use crate::assistant::{Command, Conversation, Engine, Entry, Event, QuestionKind, Status, endpoint};
use crate::i18n::t;
use crate::tf;
pub use gate::Mode;
use gate::{Class, Plan, Verdict, verdict};

const CANCELLED: &str = "Avbrutet av användaren.";
/// Större texter får ingen Ångra-knapp på kortet (Ctrl+Z fungerar ändå), så att samtalet inte samlar kopior.
const SNAPSHOT_BYTES: usize = 2_000_000;

/// Det ett verktyg gör: klart på en gång, eller ett arbete för en egen tråd (som avbryts av Stopp).
enum Done {
    Now(Answer),
    Later(Job),
}
type Job = Box<dyn FnOnce(&AtomicBool) -> Answer + Send>;

struct Request {
    tool: String,
    args: Value,
    /// Släpps den utan svar får agenten veta att användaren avbröt.
    reply: Sender<Answer>,
}

/// Talet säger vilken anslutning meddelandet hör till; gamla kastas.
enum Msg {
    Engine(u64, Event),
    Request(u64, Request),
    Tested(u64, Result<(), String>),
    /// Ett git-kommando är klart: läs om läget.
    Git,
}

struct Snapshot {
    doc: u64,
    before: String,
    after: u64,
}

pub(crate) enum Test {
    Running,
    Done(Result<(), String>),
}

pub(crate) struct State {
    conv: Conversation,
    input: String,
    focus: bool,
    engine: Option<Engine>,
    generation: u64,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waiting: HashMap<u64, (Request, Plan)>,
    snapshots: HashMap<u64, Snapshot>,
    cancel: Arc<AtomicBool>,
    /// Användaren tryckte på Stopp: anrop som redan var på väg görs inte.
    stopped: bool,
    private: Option<Arc<endpoint::Private>>,
    pub(crate) test: Option<Test>,
    test_nr: u64,
}

impl Default for State {
    fn default() -> Self {
        let (tx, rx) = channel();
        State {
            conv: Conversation::default(),
            input: String::new(),
            focus: false,
            engine: None,
            generation: 0,
            tx,
            rx,
            waiting: HashMap::new(),
            snapshots: HashMap::new(),
            cancel: Arc::default(),
            stopped: false,
            private: None,
            test: None,
            test_nr: 0,
        }
    }
}

fn s<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn b(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or_default()
}

fn n(args: &Value, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok())
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect()
}

/// Ett värde som det ska läsas av en människa: text utan citattecken.
fn shown(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// Verktygen för en anslutning: varje anrop går till gränssnittet och väntar på svaret.
fn host(tx: Sender<Msg>, generation: u64, ctx: egui::Context) -> Host {
    // `Sender` delas mellan trådarna genom ett lås: ett anrop i taget lämnas över.
    let tx = std::sync::Mutex::new(tx);
    Arc::new(move |tool, args| {
        let (reply, answer) = channel();
        let request = Request { tool: tool.to_owned(), args, reply };
        let sent = tx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Request(generation, request));
        ctx.request_repaint();
        sent.ok().and_then(|()| answer.recv().ok()).unwrap_or_else(|| Err(CANCELLED.into()))
    })
}

/// Provar anslutningen: öppnar ett samtal med agenten utan att fråga något. Används också av `kladd --ai-check`.
pub(crate) fn try_agent() -> Result<(), String> {
    let (tx, rx) = channel();
    let tools = Tools::new(Arc::new(|_: &str, _| Err("Bara ett anslutningsprov.".into())));
    let _engine = Engine::start(Arc::new(tools), move |e| {
        let _ = tx.send(e);
    })
    .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Event::SessionStarted { .. }) => return Ok(()),
            Ok(Event::Disconnected(reason)) => return Err(reason),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Err(t("Agenten svarar inte.").into()),
            Err(RecvTimeoutError::Disconnected) => return Err(t("Anslutningen bröts.").into()),
        }
    }
}

impl KladdApp {
    /// Slår på eller av assistenten. Av: anslutningen och samtalet försvinner genast.
    pub(crate) fn ai_set(&mut self, on: bool) {
        self.settings.ai = on;
        if on {
            self.settings.ai_panel = true;
        } else {
            self.ai.cancel.store(true, Ordering::Relaxed);
            self.ai = State { generation: self.ai.generation + 1, ..State::default() };
        }
    }

    pub(crate) fn ai_toggle_panel(&mut self) {
        if self.settings.ai {
            self.settings.ai_panel = !self.settings.ai_panel;
            self.ai.focus = self.settings.ai_panel;
        }
    }

    pub(crate) fn ai_test(&mut self, ctx: &egui::Context) {
        self.ai.test_nr += 1;
        self.ai.test = Some(Test::Running);
        let (nr, tx, ctx) = (self.ai.test_nr, self.ai.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Tested(nr, try_agent()));
            ctx.request_repaint();
        });
    }

    fn ai_send(&mut self, ctx: &egui::Context, text: &str) {
        if self.ai.conv.busy() || text.is_empty() {
            return;
        }
        if self.ai.engine.is_none() {
            self.ai.generation += 1;
            let generation = self.ai.generation;
            let tools = Arc::new(Tools::new(host(self.ai.tx.clone(), generation, ctx.clone())));
            let (tx, repaint) = (self.ai.tx.clone(), ctx.clone());
            let engine = Engine::start(tools, move |e| {
                let _ = tx.send(Msg::Engine(generation, e));
                repaint.request_repaint();
            });
            match engine {
                Ok(e) => self.ai.engine = Some(e),
                Err(e) => return self.ai.conv.entries.push(Entry::Problem(e.to_string())),
            }
            self.ai.conv.connecting();
        }
        self.ai.stopped = false;
        let sent = format!("{}\n{text}", self.ai_context(ctx));
        let command = self.ai.conv.ask(text, &sent, endpoint::redactor());
        self.ai_command(command);
        if self.ai.input.trim() == text {
            self.ai.input.clear();
        }
    }

    fn ai_command(&self, command: Option<Command>) {
        if let (Some(c), Some(e)) = (command, &self.ai.engine) {
            e.send(c);
        }
    }

    fn ai_stop(&mut self) {
        // Pågående arbete i trådar avbryts; nästa får en ny flagga.
        std::mem::take(&mut self.ai.cancel).store(true, Ordering::Relaxed);
        self.ai.stopped = true;
        let command = self.ai.conv.stop();
        self.ai_command(command);
        self.ai_reconcile();
    }

    /// Nytt samtal: agenten glömmer det gamla.
    fn ai_reset(&mut self) {
        let input = std::mem::take(&mut self.ai.input);
        self.ai.cancel.store(true, Ordering::Relaxed);
        self.ai = State { generation: self.ai.generation + 1, input, focus: true, ..State::default() };
    }

    /// Den som väntar på en fråga som har stängts (stopp, tappad kontakt, svaret slut) får veta att den avbröts.
    fn ai_reconcile(&mut self) {
        let open: Vec<u64> = self
            .ai
            .conv
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Question(q) if q.answer.is_none() => Some(q.id),
                _ => None,
            })
            .collect();
        self.ai.waiting.retain(|id, _| open.contains(id));
    }

    /// Körs varje bild, även när fönstret är minimerat. Högst ett verktyg per bild.
    pub(super) fn ai_tick(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.ai.rx.try_recv() {
            match msg {
                Msg::Engine(g, event) if g == self.ai.generation => {
                    if matches!(event, Event::Disconnected(_)) {
                        std::mem::take(&mut self.ai.cancel).store(true, Ordering::Relaxed);
                    }
                    let command = self.ai.conv.on_event(event);
                    self.ai_command(command);
                    self.settings.ai_panel |= self.ai.conv.open_question().is_some();
                    self.ai_reconcile();
                }
                Msg::Request(g, request) if g == self.ai.generation => {
                    self.ai_request(ctx, request);
                    ctx.request_repaint();
                    break;
                }
                Msg::Tested(nr, r) if nr == self.ai.test_nr => self.ai.test = Some(Test::Done(r)),
                Msg::Git => self.git.bump(),
                Msg::Engine(..) | Msg::Request(..) | Msg::Tested(..) => {}
            }
        }
    }

    fn ai_request(&mut self, ctx: &egui::Context, mut r: Request) {
        if self.ai.stopped || self.ai.conv.status != Status::Working {
            return;
        }
        self.sync_panes();
        let plan = match self.ai_load_private().and_then(|()| self.ai_plan(&r.tool, &mut r.args)) {
            Ok(p) => p,
            Err(e) => return drop(r.reply.send(Err(e))),
        };
        match verdict(self.settings.ai_mode, plan.class, plan.ask) {
            Verdict::Go => self.ai_run(ctx, r, plan.class),
            Verdict::Refuse => {
                let _ = r.reply.send(Err("Användaren har ställt in Bara läsa, så ingenting får ändras. Beskriv i stället vad du hade gjort.".into()));
            }
            Verdict::Ask => {
                let id = self.ai.conv.push_question(plan.title.clone(), plan.detail.clone(), QuestionKind::Action);
                self.ai.waiting.insert(id, (r, plan));
                self.settings.ai_panel = true;
            }
        }
    }

    fn ai_decide(&mut self, ctx: &egui::Context, id: u64, yes: bool) {
        if self.ai.conv.close_question(id, if yes { t("Ja") } else { t("Nej") }).is_none() {
            return;
        }
        let Some((mut r, asked)) = self.ai.waiting.remove(&id) else { return };
        if !yes {
            let _ = r.reply.send(Err("Användaren sa nej.".into()));
            return;
        }
        // Prövas igen: det som godkändes ska fortfarande vara det som händer.
        self.sync_panes();
        match self.ai_load_private().and_then(|()| self.ai_plan(&r.tool, &mut r.args)) {
            Ok(now) if (now.class, &now.title, &now.detail) == (asked.class, &asked.title, &asked.detail) => {
                self.ai_run(ctx, r, now.class);
            }
            Ok(_) => drop(r.reply.send(Err("Något har ändrats sedan frågan ställdes, så ingenting gjordes. Försök igen.".into()))),
            Err(e) => drop(r.reply.send(Err(e))),
        }
    }

    fn ai_run(&mut self, ctx: &egui::Context, r: Request, class: Class) {
        let tab = n(&r.args, "tab").map(|id| id as u64);
        let before = tab.filter(|_| class == Class::Change).and_then(|id| self.index_of(id)).map(|i| {
            let d = &self.docs[i];
            (d.id, d.rev, (d.text.len() <= SNAPSHOT_BYTES).then(|| d.text.clone()))
        });
        // Verktygen byter flik som en användare, men markören ska stå kvar i panelen om den är där.
        let typing = ctx.memory(|m| m.has_focus(panel::input_id()));
        let focus = self.focus_editor;
        let done = self.ai_do(ctx, &r.tool, &r.args);
        if typing {
            self.focus_editor = focus;
        }
        self.sync_panes();
        if let Some((id, rev, text)) = before
            && let Some(i) = self.index_of(id)
        {
            self.ai_changed(&r.tool, i, rev, text, matches!(done, Done::Now(Ok(_))));
        }
        match done {
            Done::Now(answer) => drop(r.reply.send(answer)),
            Done::Later(job) => {
                let (cancel, tx, ctx) = (self.ai.cancel.clone(), self.ai.tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&cancel)));
                    if r.tool == "kladd_git" {
                        let _ = tx.send(Msg::Git);
                        ctx.request_repaint();
                    }
                    let _ = r.reply.send(answer.unwrap_or_else(|_| Err("Verktyget misslyckades.".into())));
                });
            }
        }
    }

    /// Ett kort i samtalet om det som ändrades, med Ångra när det går att lägga tillbaka texten.
    fn ai_changed(&mut self, tool: &str, i: usize, rev: u64, before: Option<String>, ok: bool) {
        let d = &self.docs[i];
        let title = d.title();
        let text = tf!("Ändrade {title}", title = title);
        if before.as_ref().is_some_and(|b| *b != d.text) || (before.is_none() && rev != d.rev) {
            let snapshot = before.map(|before| Snapshot { doc: d.id, before, after: crate::doc::hash_text(&d.text) });
            let id = self.ai.conv.push_change(text, snapshot.is_some());
            if let Some(s) = snapshot {
                self.ai.snapshots.insert(id, s);
            }
        } else if ok && (matches!(tool, "kladd_set_cells" | "kladd_edit_slides" | "kladd_pdf") || tool == "kladd_insert_image" && d.pptx.is_some()) {
            self.ai.conv.push_change(text, false);
        }
    }

    /// Lägger tillbaka texten som den var före kortets ändring, om inget har skrivits sedan dess.
    fn ai_undo(&mut self, ctx: &egui::Context, id: u64) {
        let Some(snap) = self.ai.snapshots.get(&id) else { return };
        let idx = self.index_of(snap.doc).filter(|&i| crate::doc::hash_text(&self.docs[i].text) == snap.after);
        let Some(idx) = idx else {
            self.notify(ctx, t("Texten har ändrats sedan dess. Ångra steg för steg med Ctrl+Z."), false);
            return;
        };
        let before = self.ai.snapshots.remove(&id).map(|s| s.before).unwrap_or_default();
        self.ai_replace_all(ctx, idx, before);
        for e in &mut self.ai.conv.entries {
            if let Entry::Changes { id: i, undone, .. } = e
                && *i == id
            {
                *undone = true;
            }
        }
    }

    pub(super) fn ai_panel(&mut self, ui: &mut egui::Ui, p: &crate::theme::Palette) {
        if !self.settings.ai || !self.settings.ai_panel {
            return;
        }
        let ctx = ui.ctx().clone();
        let has_doc = !self.docs.is_empty();
        for act in panel::show(ui, p, &mut self.ai, &mut self.settings.ai_mode, has_doc) {
            match act {
                panel::Act::Send(text) => self.ai_send(&ctx, &text),
                panel::Act::Stop => self.ai_stop(),
                panel::Act::New => self.ai_reset(),
                panel::Act::Permission(id, choice) => {
                    let command = self.ai.conv.answer_permission(id, choice);
                    self.ai_command(command);
                }
                panel::Act::Decide(id, yes) => self.ai_decide(&ctx, id, yes),
                panel::Act::Undo(id) => self.ai_undo(&ctx, id),
                panel::Act::Settings => self.open_settings(Some(crate::settings_ui::Section::Ai)),
                panel::Act::Close => self.settings.ai_panel = false,
            }
        }
    }
}
