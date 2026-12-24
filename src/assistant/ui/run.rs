//! Det verktygen gör med flikar, text, filer, inställningar och git. Anropen är redan prövade i `gate`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use serde_json::{Map, Value, json};

use super::gate::{SETTABLE, command_class};
use super::{Done, Job, KladdApp, b, n, s, strings};
use crate::app::{Settings, byte_to_char, char_to_byte, editor_id, truncate};
use crate::assistant::endpoint;
use crate::assistant::redact::Redactor;
use crate::assistant::tools::Answer;
use crate::doc::{Document, ext_of};
use crate::document_text::{Input, Location, Part};
use crate::search::{Spec, TextSearcher};

/// Så mycket text ryms i ett svar.
const CHUNK: usize = 40_000;
const MAX_HITS: usize = 100;
const HITS_PER_PLACE: usize = 20;
const MAX_FILES: usize = 1000;
const SEARCH_TIME: Duration = Duration::from_secs(60);

fn say(text: impl Into<String>) -> Answer {
    Ok(Value::String(text.into()))
}

fn later(f: impl FnOnce(&AtomicBool) -> Answer + Send + 'static) -> Done {
    Done::Later(Box::new(f) as Job)
}

/// Rensad från hemligheter (hela texten på en gång, så att en nyckel inte delas) och sedan kapad.
fn clip(text: &str) -> Answer {
    let text = endpoint::redactor()?.redact(text);
    let cut = text.floor_char_boundary(CHUNK);
    say(if cut < text.len() { format!("{}\n… (kapat, {} tecken till)", &text[..cut], text[cut..].chars().count()) } else { text })
}

/// Rader ur en text, med en rubrik om vilka de är.
fn lines_of(label: &str, text: &str, from: usize, count: usize) -> Answer {
    let total = text.lines().count();
    let first = from.max(1);
    if first > total.max(1) {
        return Err(format!("{label} har bara {total} rader."));
    }
    let (mut body, mut last) = (String::new(), first - 1);
    for line in text.lines().skip(first - 1).take(count) {
        if body.len() + line.len() > CHUNK {
            if body.is_empty() {
                body = format!("{}… (raden är kapad)\n", &line[..line.floor_char_boundary(CHUNK)]);
                last += 1;
            }
            break;
        }
        body.push_str(line);
        body.push('\n');
        last += 1;
    }
    let more = if last < total { format!(" Fortsätt med from_line={}.", last + 1) } else { String::new() };
    say(format!("[{label}, rad {first}–{last} av {total}.{more}]\n{body}"))
}

/// Ett utdrag som bara visar det som också syns när hela texten har rensats.
fn safe_part(text: &str, r: Range<usize>, redactor: &Redactor) -> String {
    let clean = redactor.redact(text);
    let known: HashSet<&str> = clean.lines().collect();
    let mut at = text[..r.start].rfind('\n').map_or(0, |i| i + 1);
    let mut out = String::new();
    for line in text[at..].split_inclusive('\n') {
        if at >= r.end && at > r.start {
            break;
        }
        let part = r.start.max(at)..r.end.min(at + line.len());
        if known.contains(line.trim_end_matches(['\n', '\r'])) {
            out.push_str(&text[part]);
        } else {
            out.push_str("[REDACTED]\n");
        }
        at += line.len();
    }
    out
}

fn kind(d: &Document) -> String {
    if d.pdfv.is_some() {
        "PDF".into()
    } else if d.epub.is_some() {
        "bok".into()
    } else if d.pptx.is_some() {
        "presentation".into()
    } else if d.excel.is_some() {
        "arbetsbok".into()
    } else if d.pmd {
        "Portable Markdown".into()
    } else if d.docx || d.word_view {
        "dokument (Markdown)".into()
    } else {
        d.language()
    }
}

/// Den del av texten som går att ändra. I ett PMD-dokument är det bara brödtexten.
fn editable(d: &Document) -> Result<Range<usize>, String> {
    if d.excel.is_some() {
        return Err("Fliken är en arbetsbok. Använd kladd_read_cells och kladd_set_cells.".into());
    }
    if d.pptx.is_some() {
        return Err("Fliken är en presentation. Använd kladd_read_slide och kladd_edit_slides.".into());
    }
    if d.pdfv.is_some() {
        return Err("Fliken är en PDF, och texten i den går inte att ändra. Använd kladd_pdf, eller kommandot pdf.edit för att öppna texten som ett dokument.".into());
    }
    if d.epub.is_some() {
        return Err("Fliken är en bok och går bara att läsa.".into());
    }
    if d.pmd {
        let (at, body) = crate::pmd::body(&d.text).ok_or("PMD-dokumentet saknar brödtext.")?;
        return Ok(at..at + body.len());
    }
    Ok(0..d.text.len())
}

impl KladdApp {
    pub(super) fn ai_do(&mut self, ctx: &egui::Context, tool: &str, args: &Value) -> Done {
        // Fliken är redan utpekad i `gate`. Verktyg utan flik får 0, som de inte använder.
        let idx = n(args, "tab").and_then(|id| self.index_of(id as u64)).unwrap_or(0);
        Done::Now(match tool {
            "kladd_state" => self.ai_state(ctx),
            "kladd_read" => return self.ai_read(ctx, idx, args),
            "kladd_search" => return self.ai_search(args),
            "kladd_edit" => self.ai_edit(ctx, idx, args),
            "kladd_write" => self.ai_write(ctx, idx, args),
            "kladd_select" => self.ai_select(ctx, idx, args),
            "kladd_commands" => self.ai_commands(args),
            "kladd_run" => self.ai_command_run(ctx, args),
            "kladd_new" => self.ai_new(ctx, args),
            "kladd_open" => self.ai_open(ctx, args),
            "kladd_save" => self.ai_save(ctx, idx, args),
            "kladd_tab" => self.ai_tab(ctx, idx, args),
            "kladd_files" => return self.ai_files(ctx, args),
            "kladd_notes" => return self.ai_notes(args),
            "kladd_settings" => self.ai_settings(ctx, args),
            "kladd_git" => return self.ai_git(args),
            "kladd_history" => self.ai_history(ctx, idx, args),
            _ => self.ai_media(ctx, tool, idx, args),
        })
    }

    /// Kör något i appen och ger det den sa. Ett rött besked blir ett fel.
    pub(super) fn ai_said(&mut self, f: impl FnOnce(&mut Self)) -> Result<String, String> {
        let old = self.toast.take();
        let waiting = self.ai_dialogs();
        f(self);
        let said = match &self.toast {
            Some(toast) if toast.error => return Err(toast.text.clone()),
            Some(toast) => toast.text.clone(),
            None => {
                self.toast = old;
                String::new()
            }
        };
        let new: Vec<_> = self.ai_dialogs().into_iter().filter(|d| !waiting.contains(d)).collect();
        Ok(match (said.is_empty(), new.is_empty()) {
            (true, true) => "Klart.".into(),
            (false, true) => said,
            (_, false) => format!("{said} Inte klart: användaren måste svara i {}.", new.join(" och ")).trim_start().to_owned(),
        })
    }

    /// Dialoger som väntar på användaren.
    fn ai_dialogs(&self) -> Vec<&'static str> {
        let pdf = self.docs.get(self.active).and_then(|d| d.pdfv.as_ref()).is_some_and(|t| t.dialog_open());
        [
            (self.dialog.is_some(), "systemets filväljare"),
            (self.pending_close.is_some(), "frågan om osparade ändringar"),
            (self.pending_docx.is_some(), "frågan om att spara Word-dokumentet"),
            (self.conflict.is_some(), "frågan om att filen har ändrats på disk"),
            (self.history.is_some(), "versionshistoriken"),
            (self.templates.is_some(), "mallarna"),
            (self.new_pres.is_some(), "dialogen Ny presentation"),
            (self.pending_password.is_some(), "frågan om lösenord"),
            (self.print.is_open(), "utskriftsdialogen"),
            (self.wv.page_dlg.is_some(), "dialogen Sidinställningar"),
            (self.wv.hf_dlg.is_some(), "dialogen Sidhuvud och sidfot"),
            (self.wv.styles_dlg.is_some(), "dialogen Ändra formatmall"),
            (self.wv.cols_dlg.is_some(), "dialogen Spalter"),
            (self.grammar_dlg.is_some(), "dialogen för grammatikkontroll"),
            (self.autocorrect_dlg.is_some(), "dialogen Autokorrigering"),
            (self.cmd.settings.is_some(), "inställningarna"),
            (self.compare.is_some(), "jämförelsen"),
            (pdf, "PDF-dialogen"),
        ]
        .into_iter()
        .filter_map(|(open, name)| open.then_some(name))
        .collect()
    }

    // ------------------------------------------------------------ läsa

    /// Raden som följer med varje fråga: vad användaren tittar på. Inget innehåll skickas med.
    pub(super) fn ai_context(&mut self, ctx: &egui::Context) -> String {
        self.sync_panes();
        let mode = self.settings.ai_mode;
        let Some(d) = self.docs.get(self.active) else { return format!("[Kladd: ingen flik öppen; läge: {mode:?}]") };
        let mut out = format!("[Kladd: aktiv flik {} \"{}\", {}", d.id, truncate(&d.title(), 120), kind(d));
        if d.dirty {
            out.push_str(", osparad");
        }
        let sel = self.ai_selection(ctx, self.active);
        let marked = self.docs[self.active].text.get(sel).map_or(0, |x| x.chars().count());
        if marked > 0 {
            let _ = write!(out, "; {marked} tecken markerade");
        }
        let _ = write!(out, "; {} flikar öppna; läge: {mode:?}]", self.docs.len());
        out
    }

    fn ai_state(&mut self, ctx: &egui::Context) -> Answer {
        let private = self.ai.private.clone();
        let hidden = |d: &Document| d.path.as_deref().is_some_and(|p| private.as_ref().is_none_or(|r| r.hides(p)));
        let tabs: Vec<Value> = self
            .docs
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut v = json!({"id": d.id, "namn": d.title(), "typ": kind(d), "sökväg": d.path, "osparad": d.dirty, "aktiv": i == self.active});
                if hidden(d) {
                    v["undantagen"] = json!("Filen får inte läsas av AI:n.");
                }
                v
            })
            .collect();
        let mut out = json!({
            "flikar": tabs,
            "arbetsmapp": self.settings.workspace,
            "anteckningar": self.notes.dir(),
            "läge": format!("{:?}", self.settings.ai_mode),
            "öppna dialoger": self.ai_dialogs(),
        });
        if self.docs.get(self.active).is_some_and(|d| !hidden(d) && editable(d).is_ok()) {
            let sel = self.ai_selection(ctx, self.active);
            let d = &self.docs[self.active];
            let base = editable(d)?.start;
            let line = |at: usize| d.text.get(base..at).map_or(1, |x| x.matches('\n').count() + 1);
            out["markör"] = json!({"rad": line(sel.end)});
            if !sel.is_empty() && d.text.len() < super::SNAPSHOT_BYTES {
                let text = safe_part(&d.text, sel.clone(), &endpoint::redactor()?);
                out["markör"] = json!({"från rad": line(sel.start), "till rad": line(sel.end), "markerat": truncate(&text, 500)});
            }
            if self.review_tracking() {
                out["spåra ändringar"] = json!(true);
            }
        }
        if let Some(r) = self.git.repo() {
            out["gren"] = json!(r.status.branch);
        }
        Ok(out)
    }

    /// Markeringen i byte. Fanns aldrig någon markör står den först i texten.
    fn ai_selection(&mut self, ctx: &egui::Context, idx: usize) -> Range<usize> {
        let d = &self.docs[idx];
        if let Some(v) = self.big.view(d.id) {
            let (a, z) = v.selection();
            return a..z;
        }
        let range = TextEditState::load(ctx, editor_id(d.id)).and_then(|s| s.cursor.char_range());
        match range {
            Some(r) => {
                let r = r.as_sorted_char_range();
                char_to_byte(&d.text, r.start.0)..char_to_byte(&d.text, r.end.0)
            }
            None => {
                let at = crate::word::view::content_start(&d.text);
                at..at
            }
        }
    }

    fn ai_read(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Done {
        let d = &self.docs[idx];
        let title = d.title();
        if b(args, "selection") {
            if let Some(tab) = &d.pdfv {
                return Done::Now(tab.view.selected_text().ok_or("Inget är markerat.".into()).and_then(|x| clip(&x)));
            }
            if let Err(e) = editable(d) {
                return Done::Now(Err(e));
            }
            let sel = self.ai_selection(ctx, idx);
            if sel.is_empty() {
                return Done::Now(Err("Inget är markerat.".into()));
            }
            let text = &self.docs[idx].text;
            return Done::Now(endpoint::redactor().and_then(|r| clip(&safe_part(text, sel, &r))));
        }
        let input = Input::from_tab(d);
        let (part, from, count) = (s(args, "part").trim().to_lowercase(), n(args, "from_line").unwrap_or(1), n(args, "lines").unwrap_or(usize::MAX));
        later(move |cancel| {
            let redactor = endpoint::redactor()?;
            let parts = input.read(cancel).ok_or("Innehållet kunde inte läsas (avbrutet, eller en skyddad fil).")?;
            match &parts[..] {
                [] => say(format!("[{title} är tom.]")),
                [one] if part.is_empty() => lines_of(&title, &redactor.redact(&one.text), from, count),
                _ if part.is_empty() => {
                    let size: usize = parts.iter().map(|p| p.text.len()).sum();
                    if size > CHUNK {
                        let list: Vec<String> = parts.iter().map(|p| format!("{} ({} tecken)", p.label, p.text.chars().count())).collect();
                        return say(format!("[{title} har {} delar. Läs en i taget med part.]\n{}", parts.len(), list.join("\n")));
                    }
                    if size == 0 {
                        return say(format!("[{title} har {} delar men ingen text. Är det en inskannad PDF kan kommandot pdf.ocr läsa den.]", parts.len()));
                    }
                    let all: Vec<String> = parts.iter().map(|p| format!("== {} ==\n{}", p.label, p.text)).collect();
                    clip(&all.join("\n\n"))
                }
                _ => {
                    let found = parts.iter().find(|p| p.label.to_lowercase() == part);
                    let one = found.ok_or_else(|| {
                        let names: Vec<&str> = parts.iter().take(40).map(|p| p.label.as_str()).collect();
                        format!("Ingen del heter så. Delarna är: {}", names.join(", "))
                    })?;
                    lines_of(&format!("{title}, {}", one.label), &redactor.redact(&one.text), from, count)
                }
            }
        })
    }

    fn ai_search(&mut self, args: &Value) -> Done {
        let spec = Spec {
            query: s(args, "query").into(),
            case_sensitive: b(args, "case_sensitive"),
            whole_word: b(args, "whole_word"),
            regex: b(args, "regex"),
            fmt: Default::default(),
        };
        let folder = match s(args, "where") {
            "folder" => self.settings.workspace.clone(),
            "" | "tabs" => None,
            _ => return Done::Now(Err("where ska vara tabs eller folder.".into())),
        };
        let Some(private) = self.ai.private.clone() else { return Done::Now(Err("Sekretessreglerna är inte lästa.".into())) };
        let mut open: Vec<(Option<PathBuf>, String, Input)> = self
            .docs
            .iter()
            .filter(|d| !d.path.as_deref().is_some_and(|p| private.hides(p)))
            .map(|d| (d.path.clone(), format!("flik {}: {}", d.id, d.title()), Input::from_tab(d)))
            .collect();
        later(move |cancel| {
            let mut hunt = Hunt { find: TextSearcher::new(&spec)?, redactor: endpoint::redactor()?, out: String::new(), hits: 0, until: Instant::now() + SEARCH_TIME };
            if spec.query.is_empty() {
                return Err("query är tom.".into());
            }
            match folder {
                None => {
                    for (_, label, input) in open {
                        hunt.look(&label, input, cancel);
                    }
                }
                Some(root) => {
                    // Det som syns i en öppen flik gäller före filen på disk.
                    let mut tabs: HashMap<PathBuf, (String, Input)> = open.drain(..).filter_map(|(p, l, i)| Some((p?, (l, i)))).collect();
                    crate::workspace::walk_files(&root, cancel, |path| {
                        if !private.hides(&path) {
                            let rel = path.strip_prefix(&root).unwrap_or(&path).display().to_string();
                            match tabs.remove(&path) {
                                Some((label, input)) => hunt.look(&format!("{rel} ({label})"), input, cancel),
                                None => hunt.look(&rel, Input::Disk(path), cancel),
                            }
                        }
                        hunt.more()
                    });
                }
            }
            if cancel.load(Ordering::Relaxed) {
                return Err("Avbrutet.".into());
            }
            say(match hunt.hits {
                0 if hunt.more() => "Inga träffar.".into(),
                0 => "Inga träffar på en minut. Sökningen hann inte klart.".into(),
                hits => format!("{hits} träffar{}\n{}", if hunt.more() { "" } else { " (sökningen avbröts, det kan finnas fler)" }, hunt.out),
            })
        })
    }

    // ------------------------------------------------------------ ändra text

    /// Byter ut delar av texten i ett ångra-steg och ställer markören efter den sista. `edits` står i ordning.
    fn ai_splice(&mut self, ctx: &egui::Context, idx: usize, edits: &[(Range<usize>, &str)]) -> Result<(), String> {
        let (Some(first), Some(last)) = (edits.first(), edits.last()) else { return Ok(()) };
        self.active = idx;
        self.sync_panes();
        let d = &self.docs[idx];
        let room = editable(d)?;
        if first.0.start < room.start || last.0.end > room.end {
            return Err("Ändringen ligger utanför det som går att redigera.".into());
        }
        let whole = first.0.start..last.0.end;
        let mut mid = String::new();
        let mut at = whole.start;
        for (r, new) in edits {
            mid.push_str(&d.text[at..r.start]);
            mid.push_str(new);
            at = r.end;
        }
        let (doc_id, text_id) = (d.id, editor_id(d.id));
        self.find.current = None;
        if let Some(v) = self.big.view(doc_id) {
            let d = &mut self.docs[idx];
            v.edit(&mut d.text, whole.start, whole.end, &mid);
            d.on_edited();
            return Ok(());
        }
        let mut text = format!("{}{mid}{}", &d.text[..whole.start], &d.text[whole.end..]);
        let mut caret = whole.start + mid.len();
        if d.pmd {
            // Raderna %PMD: delar upp filen och får inte hamna i brödtexten.
            let len = room.len() - whole.len() + mid.len();
            if crate::pmd::body(&text).is_none_or(|(at, body)| at != room.start || body.len() != len) {
                return Err("Texten skulle skada PMD-dokumentets uppdelning. Brödtexten ska sluta med en ny rad och får inte ha rader som börjar med %PMD:.".into());
            }
        }
        if self.review_tracking() {
            let (author, date) = (self.review_author(), crate::docx::now_w3cdtf());
            text = d.text.clone();
            caret = usize::MAX;
            for (r, new) in edits.iter().rev() {
                let next = format!("{}{new}{}", &text[..r.start], &text[r.end..]);
                let (t, c) = match crate::review::track_edit(&text, &next, r.clone(), &author, &date) {
                    Some(tracked) => (tracked.text, tracked.caret),
                    None => (next, r.start + new.len()),
                };
                // Sista ändringen görs först; de tidigare skjuter markören framåt.
                caret = if caret == usize::MAX { c } else { (caret + t.len()).saturating_sub(text.len()) };
                text = t;
            }
        }
        let d = &mut self.docs[idx];
        if text == d.text {
            return Ok(());
        }
        let mut state = TextEditState::load(ctx, text_id).unwrap_or_default();
        let before = state.cursor.char_range().unwrap_or_default();
        crate::undo::add_undo(ctx, text_id, &before, &d.text);
        d.text = text;
        d.on_edited();
        let caret = byte_to_char(&d.text, d.text.floor_char_boundary(caret));
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
        state.store(ctx, text_id);
        self.scroll_to_char = Some(caret);
        ctx.request_repaint();
        Ok(())
    }

    /// Lägger tillbaka en tidigare text (kortets Ångra), utan att spåra det som en ändring.
    pub(super) fn ai_replace_all(&mut self, ctx: &egui::Context, idx: usize, text: String) {
        self.active = idx;
        self.sync_panes();
        let d = &mut self.docs[idx];
        let id = editor_id(d.id);
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        let before = state.cursor.char_range().unwrap_or_default();
        crate::undo::add_undo(ctx, id, &before, &d.text);
        d.text = text;
        d.on_edited();
        let end = d.text.chars().count();
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(end.min(before.primary.index.0)))));
        state.store(ctx, id);
        self.big.invalidate(d.id);
        self.find.current = None;
        ctx.request_repaint();
    }

    fn ai_edit(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        let (old, new) = (s(args, "old"), s(args, "new"));
        if old.is_empty() {
            return Err("old är tom. Skriv ny text med kladd_write.".into());
        }
        let d = &self.docs[idx];
        let room = editable(d)?;
        let found: Vec<Range<usize>> = d.text[room.clone()].match_indices(old).map(|(i, m)| room.start + i..room.start + i + m.len()).collect();
        let count = found.len();
        match count {
            0 => return Err("Texten i old finns inte i fliken. Läs den med kladd_read och kopiera utdraget exakt.".into()),
            1 => {}
            _ if b(args, "all") => {}
            _ => return Err(format!("Texten i old finns {count} gånger. Ta med mer av texten runt om, eller sätt all.")),
        }
        self.ai_splice(ctx, idx, &found.into_iter().map(|r| (r, new)).collect::<Vec<_>>())?;
        say(if count == 1 { "Ändrat.".into() } else { format!("Ändrade {count} ställen.") })
    }

    fn ai_write(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        self.active = idx;
        self.sync_panes();
        let sel = self.ai_selection(ctx, idx);
        let d = &self.docs[idx];
        let room = editable(d)?;
        let new = s(args, "text");
        // Ett dokuments första rader bär sidformatet och ska stå kvar först.
        let head = if d.pmd { room.start } else { crate::word::view::content_start(&d.text) };
        let (at, new) = match s(args, "where") {
            "" | "selection" => (sel, new.to_owned()),
            "start" => (head..head, new.to_owned()),
            "end" => {
                let body = &d.text[room.clone()];
                let gap = if body.trim().is_empty() || body.ends_with("\n\n") {
                    ""
                } else if d.is_markdown() || d.word_view || d.pmd {
                    if body.ends_with('\n') { "\n" } else { "\n\n" }
                } else if body.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                (room.end..room.end, format!("{gap}{new}"))
            }
            "all" if new.starts_with("<!-- kladd:") => (room.clone(), new.to_owned()),
            "all" => (head..room.end, new.to_owned()),
            _ => return Err("where ska vara selection, start, end eller all.".into()),
        };
        let new = if d.pmd && at.end == room.end && !new.ends_with('\n') { new + "\n" } else { new };
        self.ai_splice(ctx, idx, &[(at, &new)])?;
        say("Skrivet.")
    }

    fn ai_select(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        self.active = idx;
        self.sync_panes();
        let d = &self.docs[idx];
        let room = editable(d)?;
        let text = &d.text[room.clone()];
        let r = if b(args, "all") {
            0..text.len()
        } else if let Some(want) = Some(s(args, "text")).filter(|x| !x.is_empty()) {
            let nth = n(args, "nth").unwrap_or(1).max(1);
            let at = text.match_indices(want).nth(nth - 1).ok_or("Texten finns inte (eller inte så många gånger).")?.0;
            at..at + want.len()
        } else if let Some(from) = n(args, "line") {
            let to = n(args, "to_line").unwrap_or(from);
            let (mut at, mut start, mut end) = (0, None, 0);
            for (i, line) in text.split_inclusive('\n').enumerate() {
                if i + 1 == from {
                    start = Some(at);
                }
                if i < to {
                    end = at + line.trim_end_matches('\n').len();
                }
                at += line.len();
            }
            let start = start.ok_or("Så många rader har inte texten.")?;
            start..end.max(start)
        } else {
            return Err("Ange text, line eller all.".into());
        };
        let (a, z) = (room.start + r.start, room.start + r.end);
        let shown = truncate(&safe_part(&d.text, a..z, &endpoint::redactor()?), 200);
        let id = d.id;
        if let Some(v) = self.big.view(id) {
            v.select(a, z);
        } else {
            let mut state = TextEditState::load(ctx, editor_id(id)).unwrap_or_default();
            let (ca, cz) = (byte_to_char(&d.text, a), byte_to_char(&d.text, z));
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(ca), CCursor::new(cz))));
            state.store(ctx, editor_id(id));
            self.scroll_to_char = Some(ca);
        }
        ctx.request_repaint();
        say(format!("Markerat: {shown}"))
    }

    // ------------------------------------------------------------ kommandon och flikar

    fn ai_commands(&mut self, args: &Value) -> Answer {
        use super::commands::{ALL, Env};
        let want = s(args, "search").trim().to_lowercase();
        let env = Env::of(self);
        let mut out = String::new();
        for c in ALL.iter().filter(|c| command_class(c.id).is_some()) {
            let names = [c.id, c.label_in(crate::i18n::Lang::Sv), c.label_in(crate::i18n::Lang::En)];
            if !names.iter().any(|x| x.to_lowercase().contains(&want)) {
                continue;
            }
            let on = match c.is_checked(&env) {
                Some(true) => " [på]",
                Some(false) => " [av]",
                None => "",
            };
            let _ = writeln!(out, "{}  {}{on}{}", c.id, c.label(), if c.available(&env) { "" } else { "  (går inte att köra nu)" });
        }
        if out.is_empty() { Err("Inget kommando passar.".into()) } else { say(out) }
    }

    fn ai_command_run(&mut self, ctx: &egui::Context, args: &Value) -> Answer {
        use super::commands::{Env, find};
        let cmd = find(s(args, "command")).ok_or("Okänt kommando.")?;
        if let Some(i) = n(args, "tab").and_then(|id| self.index_of(id as u64)) {
            self.active = i;
            self.sync_panes();
        }
        if !cmd.available(&Env::of(self)) {
            return Err(format!("{} går inte att köra nu: det passar inte den aktiva fliken eller läget.", cmd.label()));
        }
        // Inte `run_command`: listan över senaste kommandon är användarens egen.
        let said = self.ai_said(|a| (cmd.run)(a, ctx))?;
        let state = cmd.is_checked(&Env::of(self)).map_or("", |on| if on { " Nu är det på." } else { " Nu är det av." });
        say(format!("{said}{state}"))
    }

    fn ai_new(&mut self, ctx: &egui::Context, args: &Value) -> Answer {
        let text = s(args, "text").replace("\r\n", "\n");
        let count = self.docs.len();
        let kind = s(args, "kind");
        self.ai_said(|a| match kind {
            "workbook" => a.new_workbook(ctx),
            "presentation" => a.pptx_install_new(ctx, crate::pptx::new_deck::build(crate::pptx::new_deck::Variant::Kladd)),
            "pmd" => a.new_pmd(ctx),
            "note" => a.notes_new_with(ctx, if text.is_empty() { "# " } else { &text }),
            _ => a.new_from_template(text, kind == "document"),
        })?;
        if kind != "note" && self.docs.len() == count {
            return Err("Fliken kunde inte skapas.".into());
        }
        let d = self.docs.get(self.active).ok_or("Fliken kunde inte skapas.")?;
        Ok(json!({"tab": d.id, "namn": d.title(), "sökväg": d.path}))
    }

    fn ai_open(&mut self, ctx: &egui::Context, args: &Value) -> Answer {
        let path = PathBuf::from(s(args, "path"));
        let said = self.ai_said(|a| a.open_path(ctx, &path))?;
        match self.docs.iter().find(|d| d.path.as_deref() == Some(&path)) {
            Some(d) => Ok(json!({"tab": d.id, "namn": d.title(), "typ": kind(d)})),
            None if self.pending_password.is_some() => say(said),
            None => say("Filen läses in i bakgrunden. Se efter med kladd_state om en stund."),
        }
    }

    fn ai_save(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        let d = &self.docs[idx];
        let id = d.id;
        if d.epub.is_some() {
            return Err("Boken går inte att spara.".into());
        }
        if d.excel.as_ref().is_some_and(|b| !b.writable()) {
            return Err("Arbetsboken är skrivskyddad.".into());
        }
        if s(args, "path").is_empty() {
            let said = self.ai_said(|a| a.save_doc(ctx, idx, false, false))?;
            return match self.index_of(id).map(|i| self.docs[i].dirty) {
                Some(true) if said == "Klart." => Err("Fliken blev inte sparad.".into()),
                _ => say(said),
            };
        }
        let path = PathBuf::from(s(args, "path"));
        if self.docs.iter().any(|d| d.path.as_deref() == Some(&path)) {
            return Err("Filen är öppen i en flik. Välj ett annat namn, eller spara den fliken utan path.".into());
        }
        if self.docs[idx].pdfv.is_some() {
            return self.ai_said(|a| a.write_pdf_copy(ctx, id, &path)).and_then(say);
        }
        if !b(args, "copy") {
            return self.ai_said(|a| a.write_doc(ctx, idx, &path, false, false)).and_then(say);
        }
        let ext = ext_of(&path);
        let d = &mut self.docs[idx];
        let from = d.extension();
        let write = |bytes: &[u8]| crate::doc::write_atomic(&path, bytes).map_err(|e| crate::doc::describe_io_error(&e, &path));
        let mut missing = Vec::new();
        if let Some(book) = d.excel.as_deref() {
            if ext != "xlsx" {
                return Err("En arbetsbok sparas som .xlsx.".into());
            }
            write(&book.bytes()?)?;
        } else if let Some(tab) = d.pptx.as_deref_mut() {
            write(&if ext == "pdf" { tab.pdf_bytes()? } else { tab.save_bytes(&ext, &from)? })?;
        } else {
            missing = d.copy_for_export().save_to(&path)?;
        }
        say(if missing.is_empty() { "Kopian är sparad.".into() } else { format!("Kopian är sparad. Att veta: {}", missing.join("; ")) })
    }

    fn ai_tab(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        if s(args, "action") == "show" {
            self.active = idx;
            ctx.request_repaint();
            return say(format!("Visar {}.", self.docs[idx].title()));
        }
        if b(args, "discard") && self.docs[idx].dirty {
            self.close_tab_now(idx);
            return say("Fliken är stängd.");
        }
        self.ai_said(|a| a.request_close_tab(idx)).and_then(|said| say(if said == "Klart." { "Fliken är stängd.".into() } else { said }))
    }

    // ------------------------------------------------------------ filer, anteckningar och inställningar

    fn ai_files(&mut self, ctx: &egui::Context, args: &Value) -> Done {
        let path = PathBuf::from(s(args, "path"));
        let named = || -> Result<(&Path, &str), String> {
            let name = path.file_name().and_then(|x| x.to_str()).ok_or("Sökvägen saknar ett namn.")?;
            Ok((path.parent().ok_or("Sökvägen saknar en mapp.")?, name))
        };
        Done::Now(match s(args, "action") {
            "create" => named().and_then(|(dir, name)| self.ws_create(dir, name, false)).and_then(|p| {
                self.ai_said(|a| a.open_path(ctx, &p))?;
                say(format!("Skapade och öppnade {}.", p.display()))
            }),
            "create_folder" => named().and_then(|(dir, name)| self.ws_create(dir, name, true)).and_then(|p| say(format!("Skapade {}.", p.display()))),
            "rename" => self.ws_rename(&path, s(args, "new_name")).and_then(|p| say(format!("Heter nu {}.", p.display()))),
            "trash" => {
                // Mappen man arbetar i, eller en som den ligger i, slängs aldrig härifrån.
                let mine = [self.settings.workspace.as_deref(), Some(self.notes.dir())];
                if mine.into_iter().flatten().any(|d| d.starts_with(&path)) {
                    Err("Det är mappen som är öppen. Den kan bara användaren ta bort.".into())
                } else {
                    self.ws_trash(&path).and_then(|open| say(if open { "Flyttad till papperskorgen. En öppen flik pekar på den." } else { "Flyttad till papperskorgen." }))
                }
            }
            "open_folder" => self.ai_said(|a| a.set_workspace(ctx, &path)).and_then(say),
            _ => {
                let root = if path.as_os_str().is_empty() { self.settings.workspace.clone().unwrap_or_default() } else { path };
                let Some(private) = self.ai.private.clone() else { return Done::Now(Err("Sekretessreglerna är inte lästa.".into())) };
                return later(move |cancel| {
                    if !root.is_dir() {
                        return Err("Mappen finns inte.".into());
                    }
                    let (mut out, mut count) = (format!("{}:\n", root.display()), 0);
                    crate::workspace::walk_files(&root, cancel, |p| {
                        if !private.hides(&p) {
                            count += 1;
                            if count <= MAX_FILES {
                                let _ = writeln!(out, "{}", p.strip_prefix(&root).unwrap_or(&p).display());
                            }
                        }
                        count <= MAX_FILES
                    });
                    match count {
                        0 => out.push_str("(inga filer)"),
                        c if c > MAX_FILES => out.push_str("… (fler finns; lista en undermapp)"),
                        _ => {}
                    }
                    say(out)
                });
            }
        })
    }

    fn ai_notes(&mut self, args: &Value) -> Done {
        let root = self.notes.dir().to_path_buf();
        let words = crate::notes::text::words(s(args, "search"));
        let Some(private) = self.ai.private.clone() else { return Done::Now(Err("Sekretessreglerna är inte lästa.".into())) };
        later(move |cancel| {
            let found = crate::notes::files::scan(&root, &[], cancel).notes;
            let hits: Vec<_> = found.iter().filter(|x| crate::notes::text::matches(&x.folded, &words) && !private.hides(&x.path)).collect();
            let now = std::time::SystemTime::now();
            let mut out = format!("{} anteckningar i {}\n", hits.len(), root.display());
            for x in hits.iter().take(MAX_HITS) {
                let _ = writeln!(out, "{} ({}): {}", x.title, crate::notes::text::friendly_date(x.modified, now), x.path.display());
            }
            say(out)
        })
    }

    fn ai_settings(&mut self, ctx: &egui::Context, args: &Value) -> Answer {
        let all = serde_json::to_value(&self.settings).map_err(|e| e.to_string())?;
        let Some(set) = args.get("set").and_then(Value::as_object).filter(|m| !m.is_empty()) else {
            return Ok(Value::Object(SETTABLE.iter().filter_map(|k| Some(((*k).to_owned(), all.get(k)?.clone()))).collect::<Map<_, _>>()));
        };
        let mut merged = all.clone();
        for (k, v) in set {
            // Bara nycklar som `gate` har släppt igenom.
            if !SETTABLE.contains(&k.as_str()) {
                return Err(format!("{k} går inte att ändra härifrån."));
            }
            merged[k] = v.clone();
        }
        let mut new: Settings = serde_json::from_value(merged).map_err(|e| format!("Värdet passar inte: {e}"))?;
        new.font_size = new.font_size.clamp(9.0, 32.0);
        new.word_zoom = new.word_zoom.clamp(0.5, 3.0);
        new.split_ratio = new.split_ratio.clamp(0.1, 0.9);
        let old = std::mem::replace(&mut self.settings, new);
        if old.dark != self.settings.dark {
            crate::theme::set_dark(ctx, self.settings.dark);
        }
        crate::i18n::set_lang(self.settings.lang.resolve());
        if old.spell_lang != self.settings.spell_lang {
            // Skapas på nytt med den valda ordlistan nästa gång den behövs.
            self.speller = None;
        }
        ctx.request_repaint();
        say("Inställningarna är ändrade.")
    }

    // ------------------------------------------------------------ git och historik

    fn ai_git(&mut self, args: &Value) -> Done {
        use crate::git;
        let (Some(repo), Some(private)) = (self.git.repo(), self.ai.private.clone()) else {
            return Done::Now(Err("Mappen är inget git-arkiv.".into()));
        };
        let (root, inside) = (repo.root.clone(), repo.prefix.clone());
        let push = git::push_step(repo.status.branch.as_deref(), repo.status.upstream.is_some());
        let paths = strings(&args["paths"]);
        let action = s(args, "action").to_owned();
        let step = match action.as_str() {
            "stage" | "unstage" if paths.is_empty() => return Done::Now(Err("Ange filerna i paths.".into())),
            "stage" => git::stage_step(&paths),
            "unstage" => git::unstage_step(&paths),
            "commit" => git::commit_step(s(args, "message")),
            "fetch" => git::step(&["fetch"]),
            "pull" => git::step(&["pull", "--no-edit"]),
            "push" => push,
            "switch" => git::switch_step(s(args, "branch")),
            "new_branch" => git::create_branch_step(s(args, "branch")),
            _ => {
                return later(move |_| match action.as_str() {
                    "status" => clip(&git::run_text(&root, &["status", "--short", "--branch"])?),
                    "log" => clip(&git::run_text(&root, &["log", "-30", "--date=short", "--format=%h %ad %an: %s"])?),
                    _ => {
                        // Bara filer i den öppna mappen, och aldrig dem som är undantagna.
                        let changed = git::run_text(&root, &["diff", "--name-only", "--no-renames", "-z", "HEAD"])?;
                        let show: Vec<&str> = changed
                            .split('\0')
                            .filter(|p| !p.is_empty() && p.starts_with(&inside) && !private.hides(&root.join(p)))
                            .filter(|p| paths.is_empty() || paths.iter().any(|x| Path::new(p).starts_with(x)))
                            .take(300)
                            .collect();
                        if show.is_empty() {
                            return say("Inga ändringar sedan senaste incheckningen (nya filer som inte är köade syns i status).");
                        }
                        let mut cmd = vec!["--literal-pathspecs", "diff", "--no-ext-diff", "--no-textconv", "--no-renames", "HEAD", "--"];
                        cmd.extend(show);
                        clip(&git::run_text(&root, &cmd)?)
                    }
                });
            }
        };
        later(move |_| {
            let out = git::run_steps(&root, &[step])?;
            clip(if out.is_empty() { "Klart." } else { &out })
        })
    }

    fn ai_history(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        let path = self.docs[idx].path.clone().ok_or("Fliken är inte sparad.")?;
        self.history_writer.flush();
        let root = crate::history::root();
        let versions = crate::history::list(&root, &path);
        if s(args, "action") == "list" {
            let mut out = format!("{} versioner, nyast först (id: tid, storlek)\n", versions.len());
            for v in versions.iter().take(200) {
                let _ = writeln!(out, "{}: {}, {} byte", v.ts_ms, crate::history_ui::format_time(v.ts_ms), v.size);
            }
            return say(out);
        }
        let ts = n(args, "version").map(|v| v as u64).filter(|v| versions.iter().any(|x| x.ts_ms == *v)).ok_or("Ange en version ur list.")?;
        if s(args, "action") == "restore" {
            // Presentationer, arbetsböcker och PDF:er läggs inte tillbaka i fliken; det går från dialogen.
            editable(&self.docs[idx])?;
            let id = self.docs[idx].id;
            let mut done = Ok(());
            let said = self.ai_said(|a| done = a.restore_version(ctx, id, &path, ts));
            return done.and(said).and_then(say);
        }
        let bytes = crate::history::read(&root, &path, ts).map_err(|e| e.to_string())?;
        let old = Document::from_version(0, &path, &bytes)?;
        let parts = Input::from_tab(&old).read(&AtomicBool::new(false)).ok_or("Versionen kunde inte läsas.")?;
        clip(&parts.into_iter().map(|p| p.text).collect::<Vec<_>>().join("\n\n"))
    }
}

/// En sökning genom flera ställen. Träffarna visas ur den rensade texten, med samma radnummer som kladd_read ger.
struct Hunt {
    find: TextSearcher,
    redactor: Redactor,
    out: String,
    hits: usize,
    until: Instant,
}

impl Hunt {
    fn more(&self) -> bool {
        self.hits < MAX_HITS && Instant::now() < self.until
    }

    fn look(&mut self, place: &str, input: Input, cancel: &AtomicBool) {
        if !self.more() {
            return;
        }
        for Part { label, text, location } in input.read(cancel).unwrap_or_default() {
            let markup = matches!(location, Location::Markup);
            if self.find.file_ranges(&text, markup, 1).is_empty() {
                continue;
            }
            let clean = self.redactor.redact(&text);
            let found = self.find.file_ranges(&clean, markup, HITS_PER_PLACE + 1);
            if found.is_empty() {
                continue;
            }
            let _ = writeln!(self.out, "{place}{}{label}", if label.is_empty() { "" } else { ", " });
            for r in found.iter().take(HITS_PER_PLACE) {
                self.hits += 1;
                let line = clean[..r.start].matches('\n').count() + 1;
                let hit = crate::find_files::make_hit(&clean, line, r.start, r.end);
                let _ = writeln!(self.out, "  rad {line}: {}", hit.preview);
            }
            if found.len() > HITS_PER_PLACE {
                self.out.push_str("  … fler här\n");
            }
        }
    }
}
