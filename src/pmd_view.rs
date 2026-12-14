//! PMD har egna sidverktyg. Redigeraren arbetar alltid med originalkällan.
use super::*;
use crate::{pdfview::view::ZoomMode, pmd};
use std::sync::mpsc::TryRecvError;

struct Ready {
    pdf: PdfView,
    fields: Vec<pmd::Field>,
    warning: Option<String>,
    signed: bool,
}

impl Ready {
    fn open(ctx: &egui::Context, rendered: pmd::Pages, memory: Option<ViewMemory>) -> Result<Self, String> {
        let bytes = Arc::new(rendered.pdf);
        let engine = crate::pdfview::engine::PdfEngine::open(bytes.clone(), None, ctx.clone())
            .map_err(|_| t("PMD-sidorna kunde inte visas.").to_owned())?;
        let meta = crate::pdfview::meta::read_meta(&bytes, None);
        let pdf = PdfView::new(engine, meta, bytes, memory);
        Ok(Self { pdf, fields: rendered.fields, warning: rendered.warning, signed: rendered.signed })
    }

    fn tools(&mut self, ui: &mut Ui) {
        let count = self.pdf.page_count();
        let mut page = self.pdf.current_page() + 1;
        if count > 0 && ui.add(egui::DragValue::new(&mut page).range(1..=count)).changed() {
            self.pdf.go_to_page(page - 1);
        }
        ui.label(format!("/ {count}"));
        ui.separator();
        if ui.button("−").clicked() {
            self.pdf.zoom_out()
        }
        ui.label(format!("{:.0} %", self.pdf.zoom() * 100.));
        if ui.button("+").clicked() {
            self.pdf.zoom_in()
        }
        if ui.button(t("Sidbredd")).clicked() {
            self.pdf.set_zoom_mode(ZoomMode::PageWidth)
        }
        if self.signed {
            ui.weak(t("Signatur ej verifierad"));
        }
        if let Some(message) = &self.warning {
            ui.label("⚠").on_hover_text(message);
        }
    }

    fn form(&mut self, ui: &mut Ui, id: Id) -> bool {
        let mut submit = false;
        Panel::right(id).default_size(245.).min_size(155.).resizable(true).show(ui, |ui| {
            ui.heading(t("PMD-formulär"));
            ui.separator();
            ScrollArea::vertical().show(ui, |ui| {
                for field in &mut self.fields {
                    ui.push_id(&field.name, |ui| {
                        if field.check {
                            let mut checked = field.value == "yes";
                            if ui.checkbox(&mut checked, &field.name).changed() {
                                field.value = if checked { "yes" } else { "no" }.into();
                            }
                        } else {
                            ui.label(&field.name);
                            if field.options.is_empty() {
                                ui.add(TextEdit::singleline(&mut field.value).desired_width(ui.available_width()));
                            } else {
                                egui::ComboBox::from_id_salt("choice").selected_text(&field.value).show_ui(ui, |ui| {
                                    ui.selectable_value(&mut field.value, String::new(), "—");
                                    for option in &field.options {
                                        ui.selectable_value(&mut field.value, option.clone(), option);
                                    }
                                });
                            }
                        }
                    });
                    ui.add_space(7.);
                }
                submit = ui.button(t("Tillämpa svar")).clicked();
            });
        });
        submit
    }
}

#[derive(Default)]
pub(super) struct View {
    key: Option<(u64, bool)>,
    pending: Option<Receiver<Result<pmd::Pages, String>>>,
    result: Option<Result<Ready, String>>,
    memory: Option<ViewMemory>,
    show_form: bool,
}

impl View {
    fn update(&mut self, ctx: &egui::Context, doc: &Document) {
        let key = (doc.rev, doc.dirty);
        if self.key != Some(key) {
            // Vid delad vy kan källan ändras medan en layout beräknas.
            // Ha högst ett jobb per flik och hoppa över mellanliggande versioner.
            if let Some(rx) = &self.pending
                && matches!(rx.try_recv(), Err(TryRecvError::Empty))
            {
                return;
            }
            if let Some(Ok(prev)) = self.result.take() {
                self.memory = Some(prev.pdf.memory());
            }
            let (tx, rx) = channel();
            self.pending = Some(rx);
            self.key = Some(key);
            let source = doc.text.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = std::panic::catch_unwind(|| pmd::pages(&source, key.1))
                    .unwrap_or_else(|_| Err(t("PMD-sidorna kunde inte visas.").to_owned()));
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(t("PMD-sidorna kunde inte visas.").to_owned()),
            };
            self.pending = None;
            self.result = Some(result.and_then(|r| Ready::open(ctx, r, self.memory.take())));
        }
    }
}

impl KladdApp {
    pub(super) fn new_pmd(&mut self, ctx: &egui::Context) {
        match pmd::new_source(t("Namnlös")) {
            Ok(src) => {
                self.new_tab();
                let doc = &mut self.docs[self.active];
                doc.text = src;
                doc.pmd = true;
                doc.on_edited();
                let mut state = TextEditState::default();
                if let Some((pos, _)) = pmd::body(&doc.text) {
                    let i = byte_to_char(&doc.text, pos) + 2;
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(i),
                        CCursor::new(i + t("Namnlös").chars().count()),
                    )));
                }
                state.store(ctx, editor_id(doc.id));
            }
            Err(e) => self.notify(ctx, e, true),
        }
    }

    pub(super) fn change_pmd(&mut self, ctx: &egui::Context, result: Result<String, String>) {
        let text = match result {
            Ok(text) => text,
            Err(e) => return self.notify(ctx, e, true),
        };
        let d = &mut self.docs[self.active];
        if text == d.text {
            self.notify(ctx, t("Inga ändringar i PMD-dokumentet."), false);
            return;
        }
        let id = editor_id(d.id);
        let cursor = TextEditState::load(ctx, id)
            .and_then(|s| s.cursor.char_range())
            .unwrap_or(CCursorRange::one(CCursor::new(0)));
        crate::undo::add_undo(ctx, id, &cursor, &d.text);
        d.text = text;
        d.on_edited();
        self.big.forget(d.id);
        self.hl.forget(d.id);
        self.find.current = None;
        ctx.request_repaint();
    }

    /// Returnerar false när den vanliga källtextredigeraren ska ritas under verktygen.
    pub(super) fn pmd_editor(&mut self, ui: &mut Ui, p: &Palette) -> bool {
        let ctx = ui.ctx().clone();
        let doc = &self.docs[self.active];
        let id = doc.id;
        let salt = panes::salt();
        let companion = salt == 1 && self.panes.is_split() && self.panes.same_doc();
        let reading = self.md_reading.contains(&id) && !companion;
        let view = self.pmd_views.entry(id).or_default();
        if reading {
            view.update(&ctx, doc);
        }
        let mut toggle = false;
        let mut export = None;
        let mut edit = None;
        let mut jump = None;
        Panel::top(Id::unique(("pmd-bar", id, salt)))
            .resizable(false)
            .frame(Frame::NONE.fill(p.surface).inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong("PMD");
                    if !companion {
                        toggle = ui.selectable_label(reading, t("Sidor")).clicked() && !reading;
                        toggle |= ui.selectable_label(!reading, t("Källtext")).clicked() && reading;
                    }
                    ui.separator();
                    if reading {
                        if let Some(Ok(ready)) = &mut view.result {
                            ready.tools(ui);
                            if !ready.fields.is_empty() && !ready.signed {
                                ui.toggle_value(&mut view.show_form, t("PMD-formulär"));
                            }
                        }
                    } else if ui.button(t("Gå till brödtext")).clicked() {
                        jump = pmd::body(&doc.text).map(|(i, _)| i);
                    }
                    if ui.button(t("Räkna om tabeller")).clicked() {
                        edit = Some(pmd::recalculate(&doc.text));
                    }
                    if ui.button(t("Exportera PDF…")).clicked() {
                        export = Some("pdf")
                    }
                    if ui.button(t("Exportera brödtext…")).clicked() {
                        export = Some("md")
                    }
                });
            });
        if reading {
            if let Some(Ok(ready)) = &mut view.result
                && view.show_form
                && !ready.signed
                && !ready.fields.is_empty()
                && ready.form(ui, Id::unique(("pmd-form", id, salt)))
            {
                edit = Some(pmd::fill(&doc.text, &ready.fields));
            }
            CentralPanel::default().frame(Frame::NONE.fill(p.desk)).show(ui, |ui| {
                self.editor_rect = ui.max_rect();
                match &mut view.result {
                    Some(Ok(ready)) => {
                        ui.push_id(("pmd-pages", id, salt), |ui| ready.pdf.show(ui, p, p.dark));
                    }
                    Some(Err(message)) => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(40.);
                            ui.heading(t("PMD-sidorna kunde inte visas."));
                            ui.label(message.as_str());
                            if ui.button(t("Redigera källtext")).clicked() {
                                toggle = true;
                            }
                        });
                    }
                    None => {
                        ui.centered_and_justified(|ui| {
                            ui.spinner();
                        });
                    }
                }
            });
        }
        if let Some(pos) = jump {
            let i = byte_to_char(&doc.text, pos);
            let mut state = TextEditState::default();
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(i))));
            state.store(&ctx, editor_id(id));
            self.scroll_to_char = Some(i);
            self.focus_editor = true;
        }
        if toggle {
            self.toggle_md_reading();
            ctx.request_repaint();
        }
        if let Some(ext) = export {
            self.request_export(&ctx, ext);
        }
        if let Some(result) = edit {
            self.change_pmd(&ctx, result);
        }
        reading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ui_tests::Ui;

    #[test]
    fn pmd_reader_edit_save_and_reopen() {
        let mut ui = Ui::new();
        let file = ui.dir.write("read.pmd", "%PMD-0.1\n%PMD:meta\ntitle: Prov\n%PMD:body\n# Prov\n\nText.\n%PMD:end\n");
        ui.open(&file);
        ui.wait_for("Sidbredd");
        ui.click("Källtext");
        ui.click("Gå till brödtext");
        ui.type_text("Hej!\n\n");
        assert!(ui.text().contains("%PMD:body\nHej!\n\n# Prov"));
        ui.key(Modifiers::COMMAND, Key::S);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ui.text());
        ui.key(Modifiers::COMMAND | Modifiers::SHIFT, Key::M);
        ui.wait_for("Sidbredd");
        ui.key(Modifiers::COMMAND, Key::W);
        ui.open(&file);
        ui.wait_for("Sidbredd");
        assert!(ui.app().docs[ui.app().active].pmd);
    }

    #[test]
    fn pmd_form_ui_commits_answers() {
        let mut ui = Ui::new();
        let src = "%PMD-0.1\n%PMD:meta\ntitle: Prov\n%PMD:body\n:check{name=godkann}\n%PMD:end\n";
        let file = ui.dir.write("form.pmd", src);
        ui.open(&file);
        ui.wait_for("PMD-formulär");
        ui.click("PMD-formulär");
        ui.click("godkann");
        ui.click("Tillämpa svar");
        assert!(ui.text().contains("%PMD:form\ngodkann: yes\n"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), src);
        ui.key(Modifiers::COMMAND, Key::S);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ui.text());
        ui.key(Modifiers::COMMAND, Key::W);
        ui.open(&file);
        ui.wait_for("PMD-formulär");
        assert!(ui.text().contains("godkann: yes"));
    }

    #[test]
    fn pmd_create_and_read() {
        let mut ui = Ui::new();
        ui.click("Arkiv");
        ui.click("Nytt PMD-dokument");
        assert!(ui.text().starts_with("%PMD-0.1\n"));
        assert!(ui.has("Gå till brödtext"));
        ui.click("Sidor");
        ui.wait_for("Sidbredd");
        assert!(ui.has("Exportera PDF…"));
    }
}
