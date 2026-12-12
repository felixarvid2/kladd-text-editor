use super::{Pos, Workbook, address, column};
use crate::{i18n::t, theme::Palette};
use egui::{
    Align2, Event, EventFilter, FontId, Key, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

#[derive(Default)]
pub(super) struct State {
    pub typing: bool,
    pub reveal: bool,
    find: String,
    focus_find: bool,
    focus_grid: bool,
    focus_bar: bool,
    no_match: bool,
}

impl Workbook {
    pub fn open_find(&mut self) {
        self.view.focus_find = true;
    }

    pub fn status(&self) -> String {
        let sheet = &self.sheets[self.active];
        let mode = if sheet.part.is_none() {
            t("Skrivskyddat blad")
        } else if !sheet.editable() {
            t("Skrivskyddad cell")
        } else {
            t("Formler räknas om i Excel")
        };
        format!("{}   ·   {}   ·   {mode}", sheet.name, address(sheet.selected))
    }

    fn select(&mut self, pos: Pos) {
        let sheet = &mut self.sheets[self.active];
        sheet.selected = pos;
        self.view.typing = false;
        self.view.reveal = true;
    }

    fn step(&mut self, dr: i32, dc: i32) {
        let (r, c) = self.sheets[self.active].selected;
        self.select((
            r.saturating_add_signed(dr).min(super::ROWS - 1),
            c.saturating_add_signed(dc).min(super::COLS - 1),
        ));
    }

    fn find_next(&mut self) {
        let sheet = &self.sheets[self.active];
        let needle = self.view.find.to_lowercase();
        if needle.is_empty() {
            return;
        }
        let mut first = None;
        let mut next = None;
        for &pos in sheet.cells.keys().chain(sheet.edits.keys()) {
            if sheet.input(pos).to_lowercase().contains(&needle)
                || sheet.display(pos, self.revision != 0).0.to_lowercase().contains(&needle)
            {
                first = Some(first.map_or(pos, |p: Pos| p.min(pos)));
                if pos > sheet.selected {
                    next = Some(next.map_or(pos, |p: Pos| p.min(pos)));
                }
            }
        }
        self.view.no_match = first.is_none();
        if let Some(pos) = next.or(first) {
            self.select(pos);
            self.view.focus_grid = true;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Palette, size: f32, focus: bool) {
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let search =
                ui.add(TextEdit::singleline(&mut self.view.find).desired_width(150.0).hint_text(t("Sök i bladet…")));
            if std::mem::take(&mut self.view.focus_find) {
                search.request_focus();
            }
            if search.changed() {
                self.view.no_match = false;
            }
            if ui.button(t("Nästa")).clicked() || search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                self.find_next();
            }
            if self.view.no_match {
                ui.colored_label(p.muted, t("Ingen träff"));
            }
            ui.separator();
            ScrollArea::horizontal().id_salt("sheets").show(ui, |ui| {
                for (i, s) in self.sheets.iter().enumerate() {
                    if ui.selectable_label(i == self.active, &s.name).clicked() {
                        self.active = i;
                        self.view.typing = false;
                        self.view.no_match = false;
                        self.view.focus_grid = true;
                    }
                }
            });
        });
        ui.separator();
        let sheet = &self.sheets[self.active];
        let pos = sheet.selected;
        let editable = sheet.editable();
        let mut text = sheet.input(pos).to_owned();
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.colored_label(p.accent, address(pos));
            ui.separator();
            ui.weak("ƒx");
            if !editable {
                ui.weak(t("Skrivskyddad"));
            }
            let bar = ui.add(
                TextEdit::singleline(&mut text)
                    .id_salt(("fx", self.active, pos))
                    .interactive(editable)
                    .desired_width(f32::INFINITY)
                    .font(FontId::proportional(size)),
            );
            if std::mem::take(&mut self.view.focus_bar) && editable {
                bar.request_focus();
            }
            if bar.changed() {
                self.edit(text);
                self.view.typing = true;
            }
            if bar.lost_focus() {
                self.view.typing = false;
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    self.step(1, 0);
                    self.view.focus_grid = true;
                }
            }
        });
        ui.add_space(4.0);
        self.grid(ui, p, size, focus);
    }

    fn grid_keys(&mut self, ui: &Ui) {
        for ev in ui.input(|i| i.events.clone()) {
            let sheet = &self.sheets[self.active];
            match ev {
                Event::Copy | Event::Cut => {
                    ui.ctx().copy_text(sheet.input(sheet.selected).to_string());
                    if matches!(ev, Event::Cut) {
                        self.edit(String::new());
                    }
                }
                Event::Paste(s) => self.edit(s),
                Event::Text(s) if sheet.editable() => {
                    self.edit(s);
                    self.view.typing = true;
                    self.view.focus_bar = true;
                    ui.ctx().request_repaint();
                }
                Event::Key { key, pressed: true, modifiers: m, .. } => match key {
                    Key::Z if m.command => self.undo(m.shift),
                    Key::Y if m.command => self.undo(true),
                    Key::F3 => self.find_next(),
                    Key::ArrowUp => self.step(-1, 0),
                    Key::ArrowDown | Key::Enter => self.step(1, 0),
                    Key::ArrowLeft => self.step(0, -1),
                    Key::ArrowRight => self.step(0, 1),
                    Key::Tab if !m.command => self.step(0, if m.shift { -1 } else { 1 }),
                    Key::Delete | Key::Backspace => self.edit(String::new()),
                    Key::F2 => {
                        self.view.focus_bar = true;
                        ui.ctx().request_repaint();
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    // Läs och rita bara det synliga utsnittet, inklusive fasta rad- och kolumnrubriker.
    fn grid(&mut self, ui: &mut Ui, p: &Palette, size: f32, focus: bool) {
        let sheet = &self.sheets[self.active];
        let rows = (sheet.extent.0.max(sheet.selected.0) + 32).max(100).min(super::ROWS);
        let cols = (sheet.extent.1.max(sheet.selected.1) + 8).max(26).min(super::COLS);
        let w = (size * 10.0).max(95.0);
        let h = (size * 1.9).round().max(23.0);
        let gutter = (size * 5.0).max(54.0);
        let font = FontId::proportional(size);
        let small = FontId::proportional((size - 1.0).max(10.0));
        ScrollArea::both().id_salt(("grid", self.active)).auto_shrink([false, false]).show_viewport(ui, |ui, vp| {
            let (rect, resp) =
                ui.allocate_exact_size(vec2(gutter + cols as f32 * w, (rows + 1) as f32 * h), Sense::click());
            let start = rect.min + vec2(gutter, h);
            let corner = rect.min + vp.min.to_vec2();
            let cell = |(r, c): Pos| Rect::from_min_size(start + vec2(c as f32 * w, r as f32 * h), vec2(w, h));
            let take_focus = std::mem::take(&mut self.view.focus_grid) || focus;
            if take_focus {
                resp.request_focus();
            }
            if resp.clicked()
                && let Some(pt) = resp.interact_pointer_pos()
            {
                resp.request_focus();
                if pt.x >= corner.x + gutter && pt.y >= corner.y + h {
                    self.select((((pt.y - start.y) / h) as u32, ((pt.x - start.x) / w) as u32));
                    if resp.double_clicked() {
                        self.view.focus_bar = true;
                        ui.ctx().request_repaint();
                    }
                }
            }
            if resp.has_focus() {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        resp.id,
                        EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false },
                    )
                });
                // Enter i formel- eller sökfältet har redan flyttat markeringen.
                if !take_focus {
                    self.grid_keys(ui);
                }
            }
            let sheet = &self.sheets[self.active];
            if std::mem::take(&mut self.view.reveal) {
                let cr = cell(sheet.selected);
                ui.scroll_to_rect(Rect::from_min_max(cr.min - vec2(gutter, h), cr.max), None);
            }
            let painter = ui.painter();
            let line = Stroke::new(1.0, p.line);
            let rr = (vp.min.y / h) as u32..rows.min((vp.max.y / h).ceil() as u32);
            let cc = (vp.min.x / w) as u32..cols.min((vp.max.x / w).ceil() as u32);
            for r in rr.clone() {
                for c in cc.clone() {
                    let cr = cell((r, c));
                    let selected = sheet.selected == (r, c);
                    if selected {
                        painter.rect_filled(cr, 0.0, p.selection);
                    }
                    painter.rect_stroke(
                        cr,
                        0.0,
                        if selected { Stroke::new(2.0, p.accent) } else { line },
                        StrokeKind::Inside,
                    );
                    let (value, right) = sheet.display((r, c), self.revision != 0);
                    if !value.is_empty() {
                        let inner = cr.shrink(5.0);
                        let (at, align) = if right {
                            (inner.right_center(), Align2::RIGHT_CENTER)
                        } else {
                            (inner.left_center(), Align2::LEFT_CENTER)
                        };
                        let text: String = value.lines().next().unwrap_or_default().chars().take(100).collect();
                        painter.with_clip_rect(cr.shrink(2.0)).text(at, align, text, font.clone(), p.text);
                    }
                }
            }
            let header = |rect: Rect, label: String, active: bool| {
                painter.rect_filled(rect, 0.0, if active { p.surface_hover } else { p.chrome });
                painter.rect_stroke(rect, 0.0, line, StrokeKind::Inside);
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    small.clone(),
                    if active { p.accent } else { p.muted },
                );
            };
            for c in cc {
                header(
                    Rect::from_min_size(pos2(cell((0, c)).left(), corner.y), vec2(w, h)),
                    column(c),
                    c == sheet.selected.1,
                );
            }
            for r in rr {
                header(
                    Rect::from_min_size(pos2(corner.x, cell((r, 0)).top()), vec2(gutter, h)),
                    (r + 1).to_string(),
                    r == sheet.selected.0,
                );
            }
            header(Rect::from_min_size(corner, vec2(gutter, h)), String::new(), false);
        });
    }
}
