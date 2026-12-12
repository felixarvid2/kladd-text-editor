//! Gemensamt skydd i den sista vägen till filen, även för Vim, PDF och Spara som.
use super::*;
use crate::autosave::{self, Disk};

pub(super) struct Conflict {
    doc_id: u64,
    path: PathBuf,
    then_close: bool,
    exit: bool,
    state: Disk,
    seen: Option<autosave::Stamp>,
    fingerprint: Option<u64>,
}
impl KladdApp {
    pub(super) fn guard_save(&mut self, idx: usize, path: &Path, then_close: bool, exit: bool) -> bool {
        let d = &self.docs[idx];
        let target = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        if d.path.as_deref() != Some(&target) {
            return false;
        }
        let state = self.autosave.disk_state(d.id, &target);
        if state == Disk::Unchanged {
            return false;
        }
        let seen = autosave::stamp_of(&target);
        let fingerprint = autosave::fingerprint_file(&target, autosave::FINGERPRINT_MAX);
        self.conflict = Some(Conflict { doc_id: d.id, path: target, then_close, exit, state, seen, fingerprint });
        true
    }
    pub(super) fn conflict_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = self.conflict.take() else { return };
        let Some(i) = self.index_of(c.doc_id) else { return };
        let mut action = None;
        let modal = egui::Modal::new(Id::unique("disk-conflict")).show(ctx, |ui| {
            ui.set_max_width(440.);
            ui.heading(if c.state == Disk::Missing {
                t("Filen har flyttats eller tagits bort")
            } else {
                t("Filen har ändrats utanför Kladd")
            });
            ui.label(c.path.display().to_string());
            ui.label(t("Spara en kopia för att behålla båda versionerna."));
            ui.horizontal_wrapped(|ui| {
                if ui.button(t("Avbryt")).clicked() {
                    action = Some(0)
                }
                if ui.button(t("Spara kopia…")).clicked() {
                    action = Some(1)
                }
                if ui.button(if c.state == Disk::Missing { t("Skapa filen igen") } else { t("Skriv över") }).clicked()
                {
                    action = Some(2)
                }
            });
        });
        if modal.should_close() && action.is_none() {
            action = Some(0);
        }
        match action {
            None => self.conflict = Some(c),
            Some(1) => {
                self.update.cancel_launch();
                if self.docs[i].pdfv.is_some() {
                    self.request_save_copy(ctx, i)
                } else {
                    self.request_save_as(ctx, i, false, false)
                }
            }
            Some(2) => {
                // Ett nytt byte på disk under dialogen kräver ett nytt beslut.
                if autosave::check_disk_content(&c.path, c.seen, c.fingerprint, autosave::FINGERPRINT_MAX)
                    != Disk::Unchanged
                {
                    self.guard_save(i, &c.path, c.then_close, c.exit);
                    return;
                }
                if self.docs[i].pdfv.is_some() {
                    self.pdf_save_confirmed(ctx, i, c.then_close, c.exit)
                } else {
                    self.write_confirmed(ctx, i, &c.path, c.then_close, c.exit)
                }
            }
            _ => self.update.cancel_launch(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disk_conflict_manual_save() {
        let mut ui = ui_tests::Ui::new();
        let file = ui.dir.write("text.txt", "start");
        ui.open(&file);
        ui.type_text("x");
        std::fs::write(&file, "annans text").unwrap();
        ui.key(Modifiers::COMMAND, Key::S);
        assert!(ui.app().conflict.is_some());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "annans text");
        ui.click("Avbryt");
        assert!(ui.app().docs[0].dirty);
        ui.key(Modifiers::COMMAND, Key::S);
        std::fs::write(&file, "ändrad på nytt").unwrap();
        ui.click("Skriv över");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ändrad på nytt");
        ui.click("Skriv över");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ui.app().docs[0].text);
    }
}
