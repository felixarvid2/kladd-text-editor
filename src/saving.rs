//! Spara, autospara och öppna versionshistorik för en flik.
use super::*;

impl KladdApp {
    /// Sparar dokumentet. Öppnar "Spara som" om det saknar sökväg.
    pub(super) fn save_doc(&mut self, ctx: &egui::Context, idx: usize, then_close: bool, exit: bool) {
        let Some(doc) = self.docs.get(idx) else { return };
        if doc.pdfv.is_some() {
            self.pdf_save(ctx, idx, then_close, exit);
            return;
        }
        if doc.excel.as_ref().is_some_and(|book| !book.writable()) {
            self.notify(ctx, t("Arbetsboken är skrivskyddad."), false);
            return;
        }
        if doc.epub.is_some() {
            self.notify(ctx, t("Boken sparas inte. Använd Redigera en kopia för att ändra texten."), false);
            return;
        }
        let Some(path) = doc.path.clone().filter(|_| !doc.needs_save_as()) else {
            self.request_save_as(ctx, idx, then_close, exit);
            return;
        };
        // Att spara över ett Word-dokument med bilder m.m. kräver ett aktivt val.
        if (doc.docx || doc.pdf) && !doc.docx_dropped.is_empty() {
            self.pending_docx = Some(PendingDocx { doc_id: doc.id, then_close, exit });
            return;
        }
        self.write_doc(ctx, idx, &path, then_close, exit);
    }

    /// Efter varje lyckad sparning av flikens egen fil: minns filens stämpel och lagrar en version.
    pub(crate) fn after_save(&mut self, idx: usize, path: &Path) {
        let Some(doc) = self.docs.get(idx) else { return };
        // Små filer delas med kontrollsumman, stora strömmas från ett öppet filhandtag.
        let bytes = std::fs::metadata(path)
            .ok()
            .filter(|m| m.len() <= crate::autosave::FINGERPRINT_MAX)
            .and_then(|_| std::fs::read(path).ok());
        self.autosave.record_stamp_with(doc.id, path, bytes.as_deref());
        self.git.bump();
        self.history_writer.enqueue(crate::history::root(), path, bytes);
    }

    /// Automatisk sparning (när inställningen är på): sparar ändrade flikar som reglerna tillåter.
    pub(super) fn autosave_tick(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let steps = self.autosave.poll(&self.docs, self.active, Self::now(ctx), focused, self.settings.autosave);
        for step in steps {
            match step {
                crate::autosave::Step::Notice(text) => self.notify(ctx, text, true),
                crate::autosave::Step::Save(id) => {
                    let Some(idx) = self.index_of(id) else { continue };
                    let Some(path) = self.docs[idx].path.clone() else { continue };
                    match self.docs[idx].save_to(&path) {
                        Ok(warnings) => {
                            self.after_save(idx, &path);
                            if warnings.is_empty() {
                                self.notify(ctx, t("Sparat automatiskt"), false);
                            } else {
                                let msg = missing_images(t("Sparat automatiskt"), &warnings);
                                self.notify(ctx, msg, true);
                            }
                        }
                        Err(e) => {
                            self.autosave.mark_failed(&self.docs[idx]);
                            self.notify(ctx, tf!("Automatisk sparning misslyckades: {e}", e = e), true);
                        }
                    }
                }
            }
        }
        if self.autosave.pending() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    pub(super) fn open_history(&mut self, ctx: &egui::Context) {
        self.history_writer.flush();
        let Some(doc) = self.docs.get(self.active) else { return };
        match doc.path.clone() {
            Some(path) => self.history = Some(crate::history_ui::Dialog::new(doc, &path)),
            None => self.notify(ctx, t("Spara filen först, så börjar historiken."), false),
        }
    }

    pub(super) fn history_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        use crate::history_ui::Action;
        let Some(mut dlg) = self.history.take() else { return };
        let action = dlg.show(ctx, p, crate::history::now_ms());
        let (ts, restore) = match action {
            Action::None => {
                self.history = Some(dlg);
                return;
            }
            Action::Close => return,
            Action::Copy(ts) => {
                let (tx, rx) = channel();
                self.dialog = Some(rx);
                let ctx = ctx.clone();
                let source = dlg.path;
                std::thread::spawn(move || {
                    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
                    let ext = crate::doc::ext_of(&source);
                    let dest = rfd::FileDialog::new()
                        .set_title(t("Spara version som…"))
                        .set_file_name(format!("{stem}-{ts}.{ext}"))
                        .save_file();
                    let _ = tx.send(DialogResult::HistoryCopy { source, ts, dest });
                    ctx.request_repaint();
                });
                return;
            }
            Action::Restore(ts) => (ts, true),
            Action::OpenNew(ts) => (ts, false),
        };
        let loaded = crate::history::read(&crate::history::root(), &dlg.path, ts)
            .map_err(|e| tf!("Versionen kunde inte läsas: {e}", e = e))
            .and_then(|bytes| Document::from_version(self.next_id, &dlg.path, &bytes));
        let version = match loaded {
            Ok(v) => v,
            Err(e) => {
                self.notify(ctx, e, true);
                self.history = Some(dlg);
                return;
            }
        };
        if restore {
            let Some(idx) = self.index_of(dlg.doc_id) else { return };
            self.active = idx;
            crate::history_ui::restore_into(ctx, &mut self.docs[idx], version);
            let id = self.docs[idx].id;
            self.hl.forget(id);
            self.big.forget(id);
            self.word.forget(id);
            self.find.current = None;
            self.focus_editor = true;
            self.notify(ctx, t("Återställde versionen (ångra med Ctrl+Z)"), false);
        } else {
            self.next_id += 1;
            self.docs.push(version);
            self.active = self.docs.len() - 1;
            self.focus_editor = true;
        }
    }

    pub(super) fn write_doc(&mut self, ctx: &egui::Context, idx: usize, path: &Path, then_close: bool, exit: bool) {
        if self.guard_save(idx, path, then_close, exit) {
            return;
        }
        self.write_confirmed(ctx, idx, path, then_close, exit);
    }

    pub(super) fn write_confirmed(
        &mut self,
        ctx: &egui::Context,
        idx: usize,
        path: &Path,
        then_close: bool,
        exit: bool,
    ) {
        let doc = &mut self.docs[idx];
        let was_md = doc.is_markdown();
        let export = doc.is_export_target(path);
        match doc.save_to(path) {
            Ok(warnings) if export => {
                // Export: fliken är kvar som den var (och ändrad), så den stängs inte här.
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if warnings.is_empty() {
                    self.notify(ctx, tf!("Exporterade {name}", name = name), false);
                } else if crate::doc::ext_of(path) == "pmd" {
                    self.notify(ctx, format!("{} · {}", tf!("Exporterade {name}", name = name), warnings.join(" · ")), true);
                } else {
                    let msg = missing_images(&tf!("Exporterade {name}", name = name), &warnings);
                    self.notify(ctx, msg, true);
                }
            }
            Ok(warnings) => {
                let title = doc.title();
                if was_md != doc.is_markdown() || doc.extension().is_empty() {
                    self.hl.forget(doc.id);
                }
                self.remember(path);
                self.after_save(idx, path);
                if warnings.is_empty() {
                    self.notify(ctx, tf!("Sparade {title}", title = title), false);
                } else {
                    let msg = missing_images(&tf!("Sparade {title}", title = title), &warnings);
                    self.notify(ctx, msg, true);
                }
                if then_close {
                    self.close_tab_now(idx);
                }
                if exit {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            Err(e) => self.notify(ctx, e, true),
        }
    }
}
