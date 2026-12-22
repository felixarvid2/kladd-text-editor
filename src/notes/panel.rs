//! Panelen med anteckningarna: sökfält, mappväljare och listan. Ritar bara; det användaren ber om ges tillbaka
//! som `Action` och utförs i `glue.rs`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align, Align2, Color32, FontFamily, FontId, Frame, Id, Key, Layout, Margin, Modifiers, Panel, Popup, Rect, RectAlign, RichText, ScrollArea, Sense,
    Stroke, TextEdit, Ui, pos2, vec2,
};

use super::{State, text};
use super::files::Note;
use crate::app::{menu_item, quiet_button, status_button};
use crate::i18n::t;
use crate::icons::{self, Icon};
use crate::theme::{self, Palette};

const ROW_H: f32 = 50.0;

pub enum Action {
    New,
    /// Öppna; `keep` = i en egen flik som inte återanvänds.
    Open { path: PathBuf, keep: bool },
    /// Fäst eller lossa (relativ sökväg).
    Pin(String),
    Rename(PathBuf),
    Delete(PathBuf),
    Reveal(PathBuf),
    PickFolder,
    Close,
    /// Esc i sökfältet: tillbaka till texten.
    FocusEditor,
}

fn search_id() -> Id {
    Id::unique("kladd-notes-search")
}

/// En rad text som kapas med … vid `width`.
fn one_line(ui: &Ui, parts: &[(&str, Color32)], font: &FontId, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob { wrap: TextWrapping { max_width: width.max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') }, ..Default::default() };
    for (s, color) in parts {
        job.append(s, 0.0, TextFormat::simple(font.clone(), *color));
    }
    ui.painter().layout_job(job)
}

pub fn show(ui: &mut Ui, p: &Palette, st: &mut State, pinned: &[String], active: Option<&Path>) -> Vec<Action> {
    let mut actions = Vec::new();
    let width = ui.available_width();
    keys(ui, st, &mut actions);
    Panel::left("kladd-notes")
        .resizable(true)
        .default_size(270.0)
        .size_range(200.0..=(width * 0.5).max(220.0))
        .frame(Frame::NONE.fill(p.editor).inner_margin(Margin { left: 8, right: 6, top: 10, bottom: 0 }))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
            header(ui, p, st, &mut actions);
            ui.add_space(8.0);
            search_field(ui, st);
            ui.add_space(6.0);
            if !st.folders.is_empty() {
                folder_picker(ui, p, st);
                ui.add_space(4.0);
            }
            // Efter sökfältet: det som skrevs den här bilden ska filtrera den här bilden.
            st.update_shown(pinned);
            list(ui, p, st, pinned, active, &mut actions);
        });
    actions
}

/// Pilar, Enter och Esc medan sökfältet har fokus. Tas före fältet, som annars släpper fokus vid Esc och Enter.
fn keys(ui: &Ui, st: &mut State, actions: &mut Vec<Action>) {
    // egui släpper själv fokus vid Esc innan panelen ritas: därför räknas fokus från förra bilden.
    if !ui.memory(|m| m.has_focus(search_id())) && !st.search_focused {
        return;
    }
    let (down, up, enter, esc) = ui.input_mut(|i| {
        let mut key = |k| i.consume_key(Modifiers::NONE, k);
        (key(Key::ArrowDown), key(Key::ArrowUp), key(Key::Enter), key(Key::Escape))
    });
    let n = st.shown.len();
    if down && n > 0 {
        st.selected = Some(st.selected.map_or(0, |s| (s + 1) % n));
    }
    if up && n > 0 {
        st.selected = Some(st.selected.map_or(n - 1, |s| (s + n - 1) % n));
    }
    if enter {
        // Utan markerad rad öppnar Enter den första träffen.
        if let Some(&i) = st.shown.get(st.selected.unwrap_or(0)) {
            actions.push(Action::Open { path: st.notes[i].path.clone(), keep: false });
        }
    }
    if esc {
        if st.query.is_empty() {
            actions.push(Action::FocusEditor);
        } else {
            st.query.clear();
            st.focus_search = true;
        }
    }
}

fn header(ui: &mut Ui, p: &Palette, st: &State, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(t("Anteckningar").to_uppercase()).font(FontId::new(11.5, theme::semibold())).color(p.muted))
            .on_hover_text(st.dir().display().to_string());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::button(ui, p, Icon::Close, 24.0, false, t("Dölj anteckningarna (Ctrl+Shift+A)"), p.editor).clicked() {
                actions.push(Action::Close);
            }
            if icons::button(ui, p, Icon::Plus, 24.0, false, t("Ny anteckning (Ctrl+N)"), p.editor).clicked() {
                actions.push(Action::New);
            }
            if ui.add(quiet_button(t("Byt…"), p).min_size(vec2(0.0, 24.0))).on_hover_text(t("Välj en annan mapp för anteckningarna")).clicked() {
                actions.push(Action::PickFolder);
            }
        });
    });
}

fn search_field(ui: &mut Ui, st: &mut State) {
    let field = ui.add(
        TextEdit::singleline(&mut st.query)
            .id(search_id())
            .hint_text(t("Sök i anteckningar"))
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(10, 6)),
    );
    if std::mem::take(&mut st.focus_search) {
        field.request_focus();
    }
    st.search_focused = field.has_focus();
}

fn folder_picker(ui: &mut Ui, p: &Palette, st: &mut State) {
    let label = st.folder.clone().unwrap_or_else(|| t("Alla mappar").to_owned());
    let btn = status_button(ui, p, &format!("{label} ▾"), t("Visa anteckningar ur en mapp"));
    let mut pick = None;
    Popup::menu(&btn).align(RectAlign::BOTTOM_START).gap(4.0).width(220.0).show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            if menu_item(ui, p, t("Alla mappar"), "", Some(st.folder.is_none()), true) {
                pick = Some(None);
            }
            for f in &st.folders {
                if menu_item(ui, p, f, "", Some(st.folder.as_ref() == Some(f)), true) {
                    pick = Some(Some(f.clone()));
                }
            }
        });
    });
    if let Some(f) = pick {
        st.folder = f;
    }
}

fn list(ui: &mut Ui, p: &Palette, st: &State, pinned: &[String], active: Option<&Path>, actions: &mut Vec<Action>) {
    // Bakgrunden läggs först så att raderna hamnar ovanpå och tar sina egna klick.
    let rest = ui.interact(ui.available_rect_before_wrap(), Id::unique("kladd-notes-bg"), Sense::click());
    rest.context_menu(|ui| {
        if ui.button(t("Ny anteckning")).clicked() {
            actions.push(Action::New);
            ui.close();
        }
        if ui.add_enabled(st.dir().is_dir(), egui::Button::new(t("Visa i filhanteraren"))).clicked() {
            actions.push(Action::Reveal(st.dir().to_path_buf()));
            ui.close();
        }
    });
    if st.shown.is_empty() {
        empty(ui, p, st, actions);
        return;
    }
    let now = SystemTime::now();
    let mut area = ScrollArea::vertical().id_salt("kladd-notes-scroll").auto_shrink([false, false]);
    // Pilarna: håll den markerade raden i bild.
    let id = Id::unique("kladd-notes-last-selected");
    let last: Option<usize> = ui.data(|d| d.get_temp(id)).flatten();
    if last != st.selected {
        ui.data_mut(|d| d.insert_temp(id, st.selected));
        if let Some(s) = st.selected {
            area = area.vertical_scroll_offset((s as f32 * ROW_H - ui.available_height() / 2.0).max(0.0));
        }
    }
    area.show_rows(ui, ROW_H, st.shown.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for row in range {
            let n = &st.notes[st.shown[row]];
            let look = Look {
                active: active == Some(n.path.as_path()),
                selected: st.selected == Some(row),
                pinned: pinned.contains(&n.rel),
                folder: st.folder.is_none() && !n.folder.is_empty(),
            };
            note_row(ui, p, n, look, now, actions);
        }
    });
}

fn empty(ui: &mut Ui, p: &Palette, st: &State, actions: &mut Vec<Action>) {
    let msg = if !st.loaded {
        t("Läser mappen…")
    } else if !st.query.trim().is_empty() {
        t("Inga träffar")
    } else {
        t("Inga anteckningar än")
    };
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(msg).size(12.5).color(p.muted));
            if st.loaded && st.query.trim().is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(crate::tf!("Sparas som Markdown-filer i {folder}", folder = st.dir().display())).size(12.0).color(p.muted));
                ui.add_space(10.0);
                if ui.add(quiet_button(t("Skriv den första"), p).min_size(vec2(0.0, 30.0))).clicked() {
                    actions.push(Action::New);
                }
            }
        });
    });
}

struct Look {
    active: bool,
    selected: bool,
    pinned: bool,
    /// Visa undermappen framför förhandsraden.
    folder: bool,
}

fn note_row(ui: &mut Ui, p: &Palette, n: &Note, look: Look, now: SystemTime, actions: &mut Vec<Action>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let resp = resp.on_hover_text(&n.rel);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, look.active, &n.title));
    let card = rect.shrink2(vec2(0.0, 1.0));
    if look.active {
        ui.painter().rect_filled(card, 6.0, p.selection);
    } else if resp.hovered() || look.selected {
        ui.painter().rect_filled(card, 6.0, p.surface_hover);
    }
    if look.selected {
        ui.painter().rect_stroke(card, 6.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    }
    let inner = Rect::from_min_max(card.min + vec2(9.0, 0.0), card.max - vec2(9.0, 0.0));
    let (y1, y2) = (card.top() + 15.5, card.top() + 34.0);
    let date = ui.painter().text(
        pos2(inner.right(), y1),
        Align2::RIGHT_CENTER,
        text::friendly_date(n.modified, now),
        FontId::new(11.5, FontFamily::Proportional),
        p.muted,
    );
    let title_font = FontId::new(13.5, theme::medium());
    let star = if look.pinned { "★ " } else { "" };
    let title = one_line(ui, &[(star, p.accent), (&n.title, p.text)], &title_font, date.left() - 8.0 - inner.left());
    ui.painter().galley(pos2(inner.left(), y1 - title.size().y / 2.0), title, p.text);
    let folder = if look.folder { format!("{} · ", n.folder) } else { String::new() };
    let small = FontId::new(12.0, FontFamily::Proportional);
    let preview = one_line(ui, &[(&folder, p.text.gamma_multiply(0.75)), (&n.preview, p.muted)], &small, inner.width());
    ui.painter().galley(pos2(inner.left(), y2 - preview.size().y / 2.0), preview, p.muted);

    if resp.double_clicked() {
        actions.push(Action::Open { path: n.path.clone(), keep: true });
    } else if resp.clicked() {
        actions.push(Action::Open { path: n.path.clone(), keep: false });
    }
    resp.context_menu(|ui| {
        let mut item = |ui: &mut Ui, label: &str, a: Action| {
            if ui.button(label).clicked() {
                actions.push(a);
                ui.close();
            }
        };
        item(ui, if look.pinned { t("Lossa anteckning") } else { t("Fäst anteckning") }, Action::Pin(n.rel.clone()));
        item(ui, t("Öppna i egen flik"), Action::Open { path: n.path.clone(), keep: true });
        item(ui, t("Byt namn…"), Action::Rename(n.path.clone()));
        item(ui, t("Visa i filhanteraren"), Action::Reveal(n.path.parent().unwrap_or(&n.path).to_path_buf()));
        item(ui, t("Ta bort…"), Action::Delete(n.path.clone()));
    });
}
