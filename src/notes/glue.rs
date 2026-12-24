//! Anteckningsläget i appen: flikar, autosparning och det panelen ber om. Undermodul till `app` för att nå
//! flikarna direkt.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{TryRecvError, channel};

use super::*;
use crate::autosave::{self, Disk};
use crate::notes::{self, Start, files, panel, text};

impl KladdApp {
    /// Körs varje bild, även när panelen är stängd: håller reda på nya anteckningar och utför `--notes`/`--new-note`.
    pub(super) fn notes_tick(&mut self, ctx: &egui::Context) {
        self.notes_leave_fresh(ctx);
        // Flikarna från förra gången först, så att den nya anteckningen blir den aktiva fliken.
        if self.notes.start.is_some() && !self.restoring_tabs() {
            match self.notes.start.take() {
                Some(Start::Show) => self.notes_show(),
                Some(Start::New) => self.notes_new(ctx),
                None => {}
            }
        }
        self.notes_folder_poll(ctx);
        if !self.settings.notes_panel && self.notes.opened.is_empty() {
            return;
        }
        self.notes.sync_dir(&self.settings.notes_dir);
        if self.settings.notes_panel && self.notes.poll(ctx, Self::now(ctx)) {
            self.notes_reload_changed(ctx);
        }
    }

    pub(super) fn notes_toggle(&mut self) {
        if self.settings.notes_panel {
            self.settings.notes_panel = false;
            self.focus_editor = true;
        } else {
            self.notes_show();
        }
    }

    pub(super) fn notes_show(&mut self) {
        self.settings.notes_panel = true;
        self.notes.focus_search = true;
    }

    /// Är fliken en anteckning som sparas automatiskt? Bara Markdown-filer i anteckningsmappen, och bara
    /// medan panelen visas eller om fliken öppnades därifrån: annars gäller den vanliga inställningen.
    pub(crate) fn is_note(&self, doc: &Document) -> bool {
        (self.settings.notes_panel || self.notes.opened.contains(&doc.id))
            && !self.notes.dir().as_os_str().is_empty()
            && doc.path.as_deref().is_some_and(|p| p.starts_with(self.notes.dir()) && files::is_note_file(p))
    }

    // ------------------------------------------------------------ öppna och skapa

    /// Öppnar en anteckning i redigeringsläget. Fliken från förra anteckningen återanvänds om den är sparad och
    /// inte är fäst eller öppnad i en egen flik (`keep`).
    pub(super) fn notes_open(&mut self, ctx: &egui::Context, path: &Path, keep: bool) {
        // Slå upp den öppna fliken före sparningen: den kan ge en ny anteckning ett nytt filnamn.
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let open = self.docs.iter().position(|d| d.path.as_deref() == Some(&path));
        self.notes_flush(ctx);
        if let Some(i) = open {
            let id = self.docs[i].id;
            self.active = i;
            self.focus_editor = true;
            self.notes.opened.insert(id);
            if keep && self.notes.browse == Some(id) {
                self.notes.browse = None;
            }
            return;
        }
        // Att bläddra bland anteckningar ska inte tränga ut allt annat ur "Senast öppnade".
        let recent = self.settings.recent.clone();
        self.open_path(ctx, &path);
        self.settings.recent = recent;
        // Läses den i bakgrunden (mycket stor) eller gick den inte att öppna är inget mer att göra.
        let Some(id) = self.docs.get(self.active).filter(|d| d.path.as_deref() == Some(&path)).map(|d| d.id) else { return };
        self.md_reading.remove(&id);
        self.notes.opened.insert(id);
        if keep {
            return;
        }
        if let Some(old) = self.notes.browse.replace(id).and_then(|old| self.index_of(old)) {
            let d = &self.docs[old];
            if !d.dirty && !self.tabs_state.pinned.contains(&d.id) {
                self.drop_tab(old);
                // Den nya fliken tar den gamlas plats i raden.
                if let Some(at) = self.index_of(id) {
                    let doc = self.docs.remove(at);
                    self.docs.insert(old.min(self.docs.len()), doc);
                    self.active = old.min(self.docs.len() - 1);
                }
            }
        }
    }

    /// Ny anteckning i den valda mappen. Filen skapas direkt (och mappen, om den saknas), så att allt i Kladd
    /// fungerar som vanligt; namnet följer sedan rubriken tills man lämnar anteckningen.
    pub(super) fn notes_new(&mut self, ctx: &egui::Context) {
        self.notes_new_with(ctx, "# ");
    }

    /// Som `notes_new`, med text från början.
    pub(super) fn notes_new_with(&mut self, ctx: &egui::Context, start: &str) {
        self.settings.notes_panel = true;
        self.notes_flush(ctx);
        // En tom ny anteckning finns redan: fortsätt på den.
        if let Some(i) = self.fresh_note().filter(|&i| text::is_blank(start) && text::is_blank(&self.docs[i].text)) {
            self.active = i;
            self.focus_editor = true;
            return;
        }
        self.notes.sync_dir(&self.settings.notes_dir);
        let root = self.notes.dir().to_path_buf();
        let dir = self.notes.folder.as_ref().map_or_else(|| root.clone(), |f| root.join(f));
        let path = match files::create(&dir, start) {
            Ok(p) => p,
            Err(e) => {
                self.notify(ctx, tf!("Kunde inte skapa anteckningen: {e}", e = e), true);
                return;
            }
        };
        // Standardmappen beror på språket: spara valet så att ett språkbyte inte flyttar anteckningarna.
        if self.settings.notes_dir.is_none() {
            self.settings.notes_dir = Some(root.canonicalize().unwrap_or(root));
        }
        self.notes.reset_dir();
        self.notes.sync_dir(&self.settings.notes_dir);
        self.notes.query.clear();
        self.notes_open(ctx, &path, false);
        self.notes.refresh();
        if let Some(d) = self.docs.get(self.active).filter(|d| d.text == start) {
            self.notes.fresh = d.path.clone().map(|p| (d.id, p));
            let mut state = TextEditState::default();
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(start.chars().count()))));
            state.store(ctx, editor_id(d.id));
        }
    }

    // ------------------------------------------------------------ spara

    /// Sparar en flik automatiskt till sin egen fil. Anroparen har kontrollerat att filen är oförändrad på disk.
    pub(super) fn autosave_doc(&mut self, ctx: &egui::Context, idx: usize) {
        // Anteckningar sparas ofta och utan besked; en vanlig flik säger till.
        let quiet = self.is_note(&self.docs[idx]);
        self.notes_name_fresh(idx);
        let Some(path) = self.docs[idx].path.clone() else { return };
        match self.docs[idx].save_to(&path) {
            Ok(warnings) => {
                self.after_save(idx, &path);
                if !warnings.is_empty() {
                    let msg = missing_images(t("Sparat automatiskt"), &warnings);
                    self.notify(ctx, msg, true);
                } else if !quiet {
                    self.notify(ctx, t("Sparat automatiskt"), false);
                }
            }
            Err(e) => {
                self.autosave.mark_failed(&self.docs[idx]);
                self.notify(ctx, tf!("Automatisk sparning misslyckades: {e}", e = e), true);
            }
        }
    }

    /// Sparar alla ändrade anteckningar nu (byte av anteckning, stängning, avslut). Har filen ändrats på disk
    /// rörs den inte: fliken förblir ändrad och den vanliga frågan ställs.
    pub(super) fn notes_flush(&mut self, ctx: &egui::Context) {
        for i in 0..self.docs.len() {
            let d = &self.docs[i];
            let safe = self.is_note(d)
                && autosave::eligible(&autosave::Facts::of(d))
                && d.path.as_deref().is_some_and(|p| self.autosave.disk_state(d.id, p) == Disk::Unchanged);
            if safe {
                self.autosave_doc(ctx, i);
            }
        }
    }

    /// Ger filen till en ny anteckning namn efter rubriken, före sparningen. Skriver aldrig över en annan fil.
    pub(super) fn notes_name_fresh(&mut self, idx: usize) {
        if self.fresh_note() != Some(idx) {
            return;
        }
        let d = &self.docs[idx];
        let Some(old) = d.path.clone() else { return };
        let Some(want) = text::outline(&d.text).title.as_deref().and_then(text::stem_for) else { return };
        let same = old.file_stem().is_some_and(|s| text::is_named(&s.to_string_lossy(), &want));
        if same || self.autosave.disk_state(d.id, &old) != Disk::Unchanged {
            return;
        }
        match files::rename_free(&old, &want) {
            Ok(new) => {
                self.note_file_renamed(&old, &new);
                self.notes.fresh = Some((self.docs[idx].id, new));
            }
            // Går det inte (rättigheter, udda filsystem) behåller filen sitt namn; texten sparas ändå.
            Err(_) => self.notes.fresh = None,
        }
    }

    /// Fliken med den nya anteckning vars filnamn följer rubriken.
    fn fresh_note(&self) -> Option<usize> {
        let (id, path) = self.notes.fresh.as_ref()?;
        self.index_of(*id).filter(|&i| self.docs[i].path.as_ref() == Some(path))
    }

    /// Filnamnet slutar följa rubriken när man lämnar en ny anteckning som fått innehåll.
    fn notes_leave_fresh(&mut self, ctx: &egui::Context) {
        if self.notes.fresh.is_none() {
            return;
        }
        match self.fresh_note() {
            None => self.notes.fresh = None,
            Some(i) if i != self.active && !text::is_blank(&self.docs[i].text) => {
                self.notes_flush(ctx);
                self.notes.fresh = None;
            }
            Some(_) => {}
        }
    }

    /// Öppna anteckningar utan egna ändringar läses om när filen har ändrats av något annat (synkning, en annan
    /// editor). Den tidigare texten går att ångra fram. Har fliken ändringar rörs den inte; då sköter
    /// autosparningen beskedet.
    fn notes_reload_changed(&mut self, ctx: &egui::Context) {
        for i in 0..self.docs.len() {
            let d = &self.docs[i];
            let Some(path) = d.path.clone().filter(|_| !d.dirty && self.is_note(d) && d.text.len() < crate::bigtext::BIG_BYTES) else { continue };
            let now = autosave::stamp_of(&path);
            if now.is_none() || now == self.autosave.stamp(d.id) {
                continue;
            }
            if self.autosave.disk_state(d.id, &path) == Disk::Unchanged {
                continue;
            }
            let Ok(mut new) = Document::load(d.id, &path) else { continue };
            let id = d.id;
            for pane in 0..2 {
                let eid = session::text_id(id, pane);
                let Some(mut state) = TextEditState::load(ctx, eid) else { continue };
                let end = new.text.chars().count();
                let range = state.cursor.char_range().unwrap_or_default();
                crate::undo::add_undo(ctx, eid, &range, &d.text);
                state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(end.min(range.primary.index.0)))));
                state.store(ctx, eid);
            }
            new.rev = d.rev.wrapping_add(1);
            self.docs[i] = new;
            self.hl.forget(id);
            self.autosave.record_stamp(id, &path);
        }
    }

    /// Sparar anteckningen och låter filen behålla sitt namn från och med nu: `path` ska gälla tills dialogen är klar.
    fn notes_settle(&mut self, ctx: &egui::Context, path: &Path) {
        if self.notes.fresh.as_ref().is_some_and(|(_, p)| p == path) {
            self.notes.fresh = None;
        }
        self.notes_flush(ctx);
    }

    // ------------------------------------------------------------ flikar som stängs, byter namn och tas bort

    /// En flik är på väg att försvinna. En ny anteckning som aldrig fick något innehåll tar sin tomma fil med sig.
    pub(super) fn notes_tab_closing(&mut self, idx: usize) {
        let blank_new = self.fresh_note() == Some(idx) && text::is_blank(&self.docs[idx].text);
        let d = &self.docs[idx];
        let id = d.id;
        self.notes.opened.remove(&id);
        if self.notes.browse == Some(id) {
            self.notes.browse = None;
        }
        if blank_new && d.path.as_deref().is_some_and(files::discard_blank) {
            self.notes.refresh();
        }
        if self.notes.fresh.as_ref().is_some_and(|(f, _)| *f == id) {
            self.notes.fresh = None;
        }
    }

    /// Före avslut: spara det som går och städa bort en tom ny anteckning.
    pub(super) fn notes_before_exit(&mut self, ctx: &egui::Context) {
        self.notes_flush(ctx);
        if let Some(i) = self.fresh_note().filter(|&i| !self.docs[i].dirty && text::is_blank(&self.docs[i].text)) {
            self.drop_tab(i);
        }
    }

    /// En anteckning har bytt filnamn: flikar, fästa anteckningar och versionshistoriken följer med.
    pub(crate) fn note_file_renamed(&mut self, old: &Path, new: &Path) {
        self.history_writer.flush();
        crate::history::renamed(&crate::history::root(), old, new);
        self.workspace_renamed(old, new);
    }

    /// En fil eller mapp har bytt namn (här eller i filträdet): fästa anteckningar följer med.
    pub(crate) fn notes_renamed(&mut self, old: &Path, new: &Path) {
        let root = self.notes.dir().to_path_buf();
        for pin in &mut self.settings.notes_pinned {
            if let Some(moved) = crate::workspace::moved(&root.join(&*pin), old, new).and_then(|p| notes::rel_of(&root, &p)) {
                *pin = moved;
            }
        }
        self.notes.refresh();
    }

    /// Filen ligger i papperskorgen: stäng dess flik (om inget osparat finns kvar) och glöm att den var fäst.
    pub(crate) fn notes_deleted(&mut self, path: &Path) {
        let gone = |p: &Path| p.starts_with(path);
        while let Some(i) = self.docs.iter().position(|d| !d.dirty && self.is_note(d) && d.path.as_deref().is_some_and(gone)) {
            self.drop_tab(i);
        }
        let root = self.notes.dir().to_path_buf();
        self.settings.notes_pinned.retain(|r| !gone(&root.join(r)));
        self.notes.refresh();
    }

    // ------------------------------------------------------------ mappen

    /// Öppnar mappväljaren i en tråd; svaret tas emot i `notes_folder_poll`.
    pub(crate) fn notes_pick_folder(&mut self, ctx: &egui::Context) {
        if self.notes.folder_dialog.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.notes.folder_dialog = Some(rx);
        let ctx = ctx.clone();
        let dir = self.settings.notes_dir.clone().unwrap_or_else(notes::default_dir);
        let start = dir.ancestors().find(|d| d.is_dir()).map(Path::to_path_buf);
        std::thread::spawn(move || {
            let mut dlg = rfd::FileDialog::new().set_title(t("Mapp för anteckningar"));
            if let Some(d) = start {
                dlg = dlg.set_directory(d);
            }
            let _ = tx.send(dlg.pick_folder());
            ctx.request_repaint();
        });
    }

    fn notes_folder_poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.notes.folder_dialog else { return };
        match rx.try_recv() {
            Ok(picked) => {
                self.notes.folder_dialog = None;
                if let Some(dir) = picked {
                    self.notes_set_dir(ctx, Some(dir));
                }
            }
            Err(TryRecvError::Disconnected) => {
                self.notes.folder_dialog = None;
                self.notify(ctx, t("Fildialogen kunde inte öppnas. Installera paketet zenity och försök igen."), true);
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Byter mapp (`None` = standardmappen). Filerna i den gamla mappen lämnas där de är.
    pub(crate) fn notes_set_dir(&mut self, ctx: &egui::Context, dir: Option<PathBuf>) {
        // Spara medan flikarna fortfarande räknas som anteckningar.
        self.notes_flush(ctx);
        self.settings.notes_dir = dir.map(|d| d.canonicalize().unwrap_or(d));
        self.notes.fresh = None;
        self.notes.sync_dir(&self.settings.notes_dir);
    }

    // ------------------------------------------------------------ panelen

    pub(super) fn notes_panel(&mut self, ui: &mut Ui, p: &Palette) {
        // Filträdet och anteckningarna delar plats: den som öppnades sist visas.
        if self.settings.notes_panel && self.settings.workspace_panel && self.settings.workspace.is_some() {
            if self.notes.visible {
                self.settings.notes_panel = false;
            } else {
                self.settings.workspace_panel = false;
            }
        }
        self.notes.visible = self.settings.notes_panel;
        if !self.settings.notes_panel {
            return;
        }
        let ctx = ui.ctx().clone();
        let active = self.docs.get(self.active).and_then(|d| d.path.clone());
        let actions = panel::show(ui, p, &mut self.notes, &self.settings.notes_pinned, active.as_deref());
        for a in actions {
            self.notes_action(&ctx, a);
        }
    }

    fn notes_action(&mut self, ctx: &egui::Context, a: panel::Action) {
        use panel::Action;
        match a {
            Action::New => self.notes_new(ctx),
            Action::Open { path, keep } => self.notes_open(ctx, &path, keep),
            Action::Pin(rel) => {
                let pins = &mut self.settings.notes_pinned;
                match pins.iter().position(|r| *r == rel) {
                    Some(i) => {
                        pins.remove(i);
                    }
                    None => pins.push(rel),
                }
            }
            Action::Rename(path) => {
                self.notes_settle(ctx, &path);
                self.ask_rename_note(&path);
            }
            Action::Delete(path) => {
                // Så att papperskorgen får den senaste texten.
                self.notes_settle(ctx, &path);
                self.ask_delete(&path);
            }
            Action::Reveal(dir) => {
                if let Err(e) = crate::platform::open(&dir) {
                    self.notify(ctx, tf!("Kunde inte öppna filhanteraren: {e}", e = e), true);
                }
            }
            Action::PickFolder => self.notes_pick_folder(ctx),
            Action::Close => self.notes_toggle(),
            Action::FocusEditor => {
                ctx.memory_mut(|m| m.stop_text_input());
                self.focus_editor = true;
            }
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
