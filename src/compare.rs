//! Två valfria dokument sida vid sida. Endast synliga rader ritas.
use super::*;
use crate::document_text::Input;
use similar::{DiffTag, TextDiff};
use std::time::Duration;

#[derive(Clone, PartialEq)]
enum Choice {
    Tab(u64),
    File(PathBuf),
}

impl Choice {
    fn label(&self, app: &KladdApp) -> String {
        match self {
            Self::Tab(id) => app.index_of(*id).map(|i| app.docs[i].title()).unwrap_or_default(),
            Self::File(path) => path.display().to_string(),
        }
    }
    fn input(&self, app: &KladdApp) -> Option<Input> {
        Some(match self {
            Self::Tab(id) => Input::from_tab(&app.docs[app.index_of(*id)?]),
            Self::File(path) => Input::Disk(path.clone()),
        })
    }
}

struct Row {
    lines: [Option<usize>; 2],
    changed: bool,
}
struct Comparison {
    text: [String; 2],
    offsets: [Vec<usize>; 2],
    rows: Vec<Row>,
    changes: Vec<usize>,
}
impl Comparison {
    fn new(left: String, right: String) -> Result<Self, String> {
        let text = [left, right];
        if text.iter().any(|s| s.lines().take(150001).count() > 150000) {
            return Err(t("Texten är för stor för jämförelse.").into());
        }
        let offsets =
            text.each_ref().map(|s| std::iter::once(0).chain(s.match_indices('\n').map(|(i, _)| i + 1)).collect());
        let mut rows = vec![];
        let mut changes = vec![];
        let diff = TextDiff::configure().timeout(Duration::from_secs(2)).diff_lines(&text[0], &text[1]);
        for op in diff.ops() {
            let changed = op.tag() != DiffTag::Equal;
            let (mut l, mut r) = (op.old_range(), op.new_range());
            for _ in 0..l.len().max(r.len()) {
                if changed {
                    changes.push(rows.len());
                }
                rows.push(Row { lines: [l.next(), r.next()], changed });
            }
        }
        Ok(Self { text, offsets, rows, changes })
    }
    fn line(&self, side: usize, n: usize) -> &str {
        let offsets = &self.offsets[side];
        let end = offsets.get(n + 1).copied().unwrap_or(self.text[side].len());
        self.text[side][offsets[n]..end].trim_end_matches(['\n', '\r'])
    }
    fn show(&self, ui: &mut Ui, p: &Palette, filter: bool) {
        if self.changes.is_empty() {
            ui.label(t("Inga skillnader i texten"));
        } else {
            ui.label(format!("{}  {}", t("Skillnader"), self.changes.len()));
        }
        let count = if filter { self.changes.len() } else { self.rows.len() };
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
        ui.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 22., count, |ui, range| {
            for i in range {
                let row = &self.rows[if filter { self.changes[i] } else { i }];
                ui.horizontal(|ui| {
                    for side in 0..2 {
                        let (rect, resp) = ui.allocate_exact_size(vec2(width, 22.), Sense::hover());
                        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                        let bg = if row.changed && row.lines[side].is_some() {
                            if side == 0 {
                                Color32::from_rgba_unmultiplied(237, 84, 86, 45)
                            } else {
                                Color32::from_rgba_unmultiplied(45, 180, 111, 45)
                            }
                        } else {
                            p.editor
                        };
                        painter.rect_filled(rect, 0., bg);
                        if let Some(n) = row.lines[side] {
                            let s = self.line(side, n);
                            let mark = match (row.changed, side) {
                                (true, 0) => "−",
                                (true, _) => "+",
                                _ => " ",
                            };
                            painter.text(
                                rect.left_center() + vec2(4., 0.),
                                Align2::LEFT_CENTER,
                                format!("{mark}{:>6}", n + 1),
                                FontId::monospace(12.),
                                p.muted,
                            );
                            let pos = rect.left_center() + vec2(66., 0.);
                            let shown = &s[..s.floor_char_boundary(s.len().min(4096))];
                            let bounds = painter.text(pos, Align2::LEFT_CENTER, shown, FontId::monospace(13.), p.text);
                            if bounds.right() > rect.right() {
                                resp.on_hover_text(shown);
                            }
                        }
                    }
                });
            }
        });
    }
}
pub(super) struct Compare {
    choices: [Option<Choice>; 2],
    filter: bool,
    picker: Option<(usize, Receiver<Option<PathBuf>>)>,
    running: Option<Receiver<Result<Comparison, String>>>,
    result: Option<Result<Comparison, String>>,
}
impl KladdApp {
    pub(super) fn open_compare(&mut self) {
        let mut ids = self.docs.iter().enumerate().filter(|(i, _)| *i != self.active);
        self.compare = Some(Compare {
            choices: [
                self.docs.get(self.active).map(|d| Choice::Tab(d.id)),
                ids.next().map(|(_, d)| Choice::Tab(d.id)),
            ],
            filter: false,
            picker: None,
            running: None,
            result: None,
        });
    }
    pub(super) fn compare_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(mut view) = self.compare.take() else { return };
        if let Some((side, rx)) = &view.picker
            && let Ok(path) = rx.try_recv()
        {
            if let Some(path) = path {
                view.choices[*side] = Some(Choice::File(path));
                view.result = None;
            }
            view.picker = None;
        }
        if let Some(rx) = &view.running
            && let Ok(result) = rx.try_recv()
        {
            view.result = Some(result);
            view.running = None;
        }
        let mut close = false;
        let modal = egui::Modal::new(Id::unique("kladd-compare")).show(ctx, |ui| {
            let size = ctx.content_rect().size() * 0.9;
            ui.set_width(size.x.min(1400.));
            ui.set_max_height(size.y);
            ui.horizontal(|ui| {
                ui.heading(t("Jämför dokument"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| close = ui.button(t("Stäng")).clicked());
            });
            ui.add_enabled_ui(view.running.is_none() && view.picker.is_none(), |ui| {
                ui.columns(2, |cols| {
                    for (i, col) in cols.iter_mut().enumerate() {
                        let choice = &mut view.choices[i];
                        let label = choice.as_ref().map_or_else(|| t("Välj dokument…").to_owned(), |c| c.label(self));
                        egui::ComboBox::from_id_salt(("compare", i))
                            .selected_text(label)
                            .width(col.available_width())
                            .truncate()
                            .show_ui(col, |ui| {
                                if ui.button(t("Välj dokument…")).clicked() {
                                    let (tx, rx) = channel();
                                    view.picker = Some((i, rx));
                                    let ctx = ctx.clone();
                                    std::thread::spawn(move || {
                                        let file = rfd::FileDialog::new().pick_file();
                                        let _ = tx.send(file);
                                        ctx.request_repaint();
                                    });
                                    ui.close();
                                }
                                ui.separator();
                                for doc in &self.docs {
                                    if ui
                                        .selectable_value(choice, Some(Choice::Tab(doc.id)), doc.title())
                                        .on_hover_text(
                                            doc.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                                        )
                                        .changed()
                                    {
                                        view.result = None;
                                    }
                                }
                            });
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button(t("Byt plats")).clicked() {
                        view.choices.swap(0, 1);
                        view.result = None;
                    }
                    if ui
                        .add_enabled(view.choices.iter().all(Option::is_some), egui::Button::new(t("Jämför")))
                        .clicked()
                    {
                        let inputs = view.choices.each_ref().map(|c| c.as_ref()?.input(self));
                        if let [Some(a), Some(b)] = inputs {
                            let (tx, rx) = channel();
                            view.running = Some(rx);
                            view.result = None;
                            let ctx = ctx.clone();
                            std::thread::spawn(move || {
                                let result = (|| Comparison::new(a.comparison()?, b.comparison()?))();
                                let _ = tx.send(result);
                                ctx.request_repaint();
                            });
                        } else {
                            view.result = Some(Err(t("Välj två dokument").to_owned()));
                        }
                    }
                    ui.checkbox(&mut view.filter, t("Endast skillnader"));
                });
            });
            ui.separator();
            match &view.result {
                Some(Ok(diff)) => diff.show(ui, p, view.filter),
                Some(Err(e)) => {
                    ui.colored_label(p.error, e);
                }
                None if view.running.is_some() => {
                    ui.spinner();
                    ui.label(t("Läser dokument…"));
                }
                None => {
                    ui.label(t("Jämför texten utan att ändra filerna."));
                }
            }
        });
        if !close && !modal.should_close() {
            self.compare = Some(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_aligned_changes() {
        let diff = Comparison::new("Å\nB\nC\n".into(), "Å\nb\nny\nC\n".into()).unwrap();
        assert_eq!(diff.changes, [1, 2]);
        assert_eq!(diff.rows[2].lines, [None, Some(2)]);
        assert_eq!(diff.line(1, 2), "ny");
        assert_eq!(diff.rows[3].lines, [Some(2), Some(3)]);
    }

    #[test]
    fn compare_docx_and_odt_on_disk() {
        let dir = crate::app::ui_tests::TempDir::new();
        let none = |_: &str| None;
        let a = dir.path().join("a.docx");
        let b = dir.path().join("b.odt");
        std::fs::write(&a, crate::docx::write("Hej **världen**", "A", &none, None).unwrap().bytes).unwrap();
        std::fs::write(&b, crate::odt::write("Hej världen", "B", &none).unwrap().bytes).unwrap();
        let (left, right) = (Input::Disk(a).comparison().unwrap(), Input::Disk(b).comparison().unwrap());
        assert!(left.contains("Hej världen"), "{left:?}");
        assert!(Comparison::new(left, right).unwrap().changes.is_empty());
    }
}
