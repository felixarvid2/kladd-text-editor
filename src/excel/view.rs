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
    charts: super::charts::Cache,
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

    pub(super) fn select(&mut self, pos: Pos) {
        let sheet = &mut self.sheets[self.active];
        sheet.selected = sheet.layout.merged(pos).0;
        self.view.typing = false;
        self.view.reveal = true;
    }

    fn step(&mut self, dr: i32, dc: i32) {
        let sheet = &self.sheets[self.active];
        self.select(sheet.layout.step(sheet.selected, dr, dc));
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
            if !self.sheets[self.active].charts.is_empty() {
                let mut show = !self.view.charts.hidden;
                if ui.checkbox(&mut show, t("Diagram")).changed() {
                    self.view.charts.hidden = !show;
                }
                ui.separator();
            }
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
        let scale = size / crate::app::DEFAULT_FONT_SIZE;
        let h = (size * 1.9).round().max(23.);
        let gutter = (size * 5.).max(54.);
        let small = FontId::proportional((size - 1.).max(10.));
        let headers = vec2(gutter, h);
        let full = headers + sheet.layout.offset((rows, cols)) * scale;
        ScrollArea::both().id_salt(("grid", self.active)).auto_shrink([false, false]).show_viewport(ui, |ui, vp| {
            let (rect, resp) = ui.allocate_exact_size(full.max(vp.size()), Sense::click());
            let start = rect.min + headers;
            let corner = rect.min + vp.min.to_vec2();
            let take_focus = std::mem::take(&mut self.view.focus_grid) || focus;
            if take_focus {
                resp.request_focus();
            }
            if resp.clicked()
                && let Some(pt) = resp.interact_pointer_pos()
            {
                resp.request_focus();
                if pt.x >= corner.x + gutter && pt.y >= corner.y + h {
                    let sheet = &self.sheets[self.active];
                    let local = (pt - start) / scale;
                    if !self.view.charts.covers(sheet, local.to_pos2()) {
                        self.select((
                            sheet.layout.rows.index(local.y).min(super::ROWS - 1),
                            sheet.layout.cols.index(local.x).min(super::COLS - 1),
                        ));
                        if resp.double_clicked() {
                            self.view.focus_bar = true;
                            ui.ctx().request_repaint();
                        }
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
            let layout = &sheet.layout;
            let area = |a, b| {
                let r = layout.range(a, b);
                Rect::from_min_size(start + r.min.to_vec2() * scale, r.size() * scale)
            };
            let (a, b) = layout.merged(sheet.selected);
            let selected = area(a, b);
            if std::mem::take(&mut self.view.reveal) {
                ui.scroll_to_rect(Rect::from_min_max(selected.min - headers, selected.max), None);
            }
            let painter = ui.painter();
            let line = Stroke::new(1., p.line);
            let body = painter.with_clip_rect(Rect::from_min_max(corner + headers, ui.clip_rect().max));
            let rr = layout.rows.visible(vp.min.y / scale, (vp.max.y - h) / scale, rows);
            let cc = layout.cols.visible(vp.min.x / scale, (vp.max.x - gutter) / scale, cols);
            let merges: Vec<_> =
                layout.merges.iter().copied().filter(|&(a, b)| area(a, b).intersects(body.clip_rect())).collect();
            let paint = |pos, cr: Rect| {
                let format = self.styles.at(sheet, pos, self.revision != 0);
                if layout.grid && format.fill.is_none() {
                    body.rect_stroke(cr, 0., line, StrokeKind::Inside);
                }
                let text = format.text(sheet, pos, self.revision != 0, self.styles.epoch1904);
                let right = sheet.display(pos, self.revision != 0).1;
                format.paint(&body, cr, p, size, text, right);
            };
            for &r in &rr {
                for &c in &cc {
                    if merges.iter().any(|&((y, x), (yy, xx))| (y..=yy).contains(&r) && (x..=xx).contains(&c)) {
                        continue;
                    }
                    paint((r, c), area((r, c), (r, c)));
                }
            }
            for (a, b) in merges {
                paint(a, area(a, b));
            }
            body.rect_stroke(selected, 0., Stroke::new(2., p.accent), StrokeKind::Inside);
            self.view.charts.paint(&body, start, scale, &self.sheets, self.active, self.revision, &self.styles);
            let header = |rect: Rect, label: String, active: bool| {
                painter.rect_filled(rect, 0.0, if active { p.surface_hover } else { p.chrome });
                painter.rect_stroke(rect, 0.0, line, StrokeKind::Inside);
                painter.with_clip_rect(rect).text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    small.clone(),
                    if active { p.accent } else { p.muted },
                );
            };
            for c in cc {
                header(
                    Rect::from_min_size(
                        pos2(start.x + layout.cols.offset(c) * scale, corner.y),
                        vec2((layout.cols.offset(c + 1) - layout.cols.offset(c)) * scale, h),
                    ),
                    column(c),
                    c == sheet.selected.1,
                );
            }
            for r in rr {
                header(
                    Rect::from_min_size(
                        pos2(corner.x, start.y + layout.rows.offset(r) * scale),
                        vec2(gutter, (layout.rows.offset(r + 1) - layout.rows.offset(r)) * scale),
                    ),
                    (r + 1).to_string(),
                    r == sheet.selected.0,
                );
            }
            header(Rect::from_min_size(corner, vec2(gutter, h)), String::new(), false);
        });
    }
}
