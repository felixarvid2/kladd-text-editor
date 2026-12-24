//! Panelen: samtalet, frågorna och fältet att skriva i. Den ritar bara och ger tillbaka det som klickades.

use egui::text::LayoutJob;
use egui::{Align, FontId, Frame, Key, Layout, Margin, Modifiers, Panel, RichText, ScrollArea, TextFormat, Ui, vec2};

use super::{Mode, State};
use crate::app::quiet_button;
use crate::assistant::{Choice, Entry, Question, QuestionKind, Status, ToolState};
use crate::i18n::t;
use crate::icons::{self, Icon};
use crate::theme::{self, Palette};

pub(super) enum Act {
    Send(String),
    Stop,
    New,
    Permission(u64, Choice),
    Decide(u64, bool),
    Undo(u64),
    Settings,
    Close,
}

pub(super) fn input_id() -> egui::Id {
    egui::Id::unique("kladd-ai-input")
}

pub(super) fn show(ui: &mut Ui, p: &Palette, st: &mut State, mode: &mut Mode, has_doc: bool) -> Vec<Act> {
    let mut acts = Vec::new();
    let width = ui.available_width();
    Panel::right("kladd-ai")
        .resizable(true)
        .default_size(340.0)
        .size_range(260.0..=(width * 0.6).max(280.0))
        .frame(Frame::NONE.fill(p.editor).inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 }))
        .show(ui, |ui| {
            header(ui, p, &mut acts);
            Panel::bottom("kladd-ai-write").resizable(false).frame(Frame::NONE.inner_margin(Margin { top: 8, ..Margin::ZERO })).show(ui, |ui| {
                write_field(ui, p, st, mode, &mut acts);
            });
            ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| conversation(ui, p, st, has_doc, &mut acts));
        });
    acts
}

fn header(ui: &mut Ui, p: &Palette, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("AI-assistent").to_uppercase()).font(FontId::new(11.5, theme::semibold())).color(p.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::button(ui, p, Icon::Close, 24.0, false, t("Dölj AI-assistenten (Ctrl+Alt+I)"), p.editor).clicked() {
                acts.push(Act::Close);
            }
            if icons::button(ui, p, Icon::Plus, 24.0, false, t("Nytt samtal"), p.editor).clicked() {
                acts.push(Act::New);
            }
            if ui.add(quiet_button(t("Inställningar"), p).min_size(vec2(0.0, 24.0))).clicked() {
                acts.push(Act::Settings);
            }
        });
    });
    ui.add_space(6.0);
}

fn conversation(ui: &mut Ui, p: &Palette, st: &mut State, has_doc: bool, acts: &mut Vec<Act>) {
    if st.conv.entries.is_empty() {
        ui.add_space(8.0);
        ui.label(t("Skriv vad du vill ha gjort. Assistenten kan läsa, ändra och spara det du har öppet. Till exempel:"));
        ui.add_space(6.0);
        let ideas = if has_doc {
            [t("Sammanfatta det här"), t("Rätta stavning och grammatik"), t("Gör rubrikerna enhetliga")]
        } else {
            [t("Skriv ett utkast till ett brev"), t("Gör en budget i en arbetsbok"), t("Sök i mappen efter…")]
        };
        for idea in ideas {
            // Fyller i fältet: inget skickas förrän användaren trycker.
            if ui.add(quiet_button(idea, p).min_size(vec2(ui.available_width(), 28.0))).clicked() {
                st.input = idea.trim_end_matches('…').to_owned();
                st.focus = true;
            }
        }
        return;
    }
    let mut toggle = None;
    for (i, e) in st.conv.entries.iter().enumerate() {
        ui.push_id(i, |ui| match e {
            Entry::You { shown, sent, open } => {
                ui.add_space(8.0);
                Frame::NONE.fill(p.surface).corner_radius(8).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    wrapped(ui, RichText::new(shown).color(p.text));
                    let label = if *open { t("Dölj det som skickades") } else { t("Visa det som skickades") };
                    if ui.link(RichText::new(label).small()).clicked() {
                        toggle = Some(i);
                    }
                    if *open {
                        wrapped(ui, RichText::new(sent).monospace().small());
                    }
                });
                ui.add_space(4.0);
            }
            Entry::Agent(text) => answer_text(ui, text.trim()),
            Entry::Tool { title, state } => wrapped(ui, match state {
                ToolState::Running => RichText::new(format!("{title}…")).small().color(p.muted),
                ToolState::Done => RichText::new(title).small().color(p.muted),
                ToolState::Failed => RichText::new(format!("{title}: {}", t("gick inte"))).small().color(p.muted),
            }),
            Entry::Changes { id, text, undo, undone } => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(text);
                    if *undone {
                        ui.weak(t("Ångrat."));
                    } else if *undo && ui.small_button(t("Ångra")).clicked() {
                        acts.push(Act::Undo(*id));
                    }
                });
            }
            Entry::Question(q) => question(ui, p, q, acts),
            Entry::Note(text) => wrapped(ui, RichText::new(text).color(p.muted)),
            Entry::Problem(text) => wrapped(ui, RichText::new(text).color(p.error)),
        });
    }
    if let Some(i) = toggle {
        st.conv.toggle(i);
    }
    match &st.conv.status {
        Status::Connecting => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(t("Ansluter…"));
            });
        }
        Status::Working if st.conv.open_question().is_none() => {
            ui.spinner();
        }
        _ => {}
    }
}

fn wrapped(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap());
}

fn question(ui: &mut Ui, p: &Palette, q: &Question, acts: &mut Vec<Act>) {
    ui.add_space(4.0);
    let line = if q.answer.is_none() { p.accent } else { p.line };
    Frame::NONE.fill(p.surface).stroke(egui::Stroke::new(1.0, line)).corner_radius(8).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        wrapped(ui, RichText::new(&q.title).strong());
        ScrollArea::vertical().id_salt("lines").max_height(200.0).auto_shrink([false, true]).show(ui, |ui| {
            for line in q.detail.iter().filter(|l| !l.is_empty()) {
                wrapped(ui, RichText::new(line));
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(a) = &q.answer {
                ui.weak(a);
                return;
            }
            let own = matches!(q.kind, QuestionKind::Action);
            let yes = egui::Button::new(RichText::new(if own { t("Ja") } else { t("Tillåt en gång") }).color(p.on_accent)).fill(p.accent);
            if ui.add(yes).clicked() {
                acts.push(if own { Act::Decide(q.id, true) } else { Act::Permission(q.id, Choice::Once) });
            }
            if ui.button(if own { t("Nej") } else { t("Neka") }).clicked() {
                acts.push(if own { Act::Decide(q.id, false) } else { Act::Permission(q.id, Choice::Deny) });
            }
        });
    });
    ui.add_space(4.0);
}

fn write_field(ui: &mut Ui, p: &Palette, st: &mut State, mode: &mut Mode, acts: &mut Vec<Act>) {
    let id = input_id();
    let focused = ui.memory(|m| m.has_focus(id));
    // Enter skickar, Skift+Enter ger en ny rad.
    let enter = focused && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Enter));
    let field = egui::TextEdit::multiline(&mut st.input).id(id).hint_text(t("Skriv här. Enter skickar.")).desired_rows(3).desired_width(f32::INFINITY);
    let r = ScrollArea::vertical().id_salt("kladd-ai-field").max_height(180.0).show(ui, |ui| ui.add(field)).inner;
    if std::mem::take(&mut st.focus) {
        r.request_focus();
    }
    ui.add_space(6.0);
    let busy = st.conv.busy();
    let ready = !busy && !st.input.trim().is_empty();
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("kladd-ai-mode").selected_text(mode.label()).width(120.0).show_ui(ui, |ui| {
            for m in Mode::ALL {
                ui.selectable_value(mode, m, m.label()).on_hover_text(m.hint());
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if busy {
                if ui.button(t("Stopp")).clicked() {
                    acts.push(Act::Stop);
                }
                return;
            }
            let send = egui::Button::new(RichText::new(t("Skicka")).color(p.on_accent)).fill(p.accent);
            if (ui.add_enabled(ready, send).clicked() || enter) && ready {
                acts.push(Act::Send(st.input.trim().to_owned()));
            }
        });
    });
}

#[derive(Debug, Clone, PartialEq)]
enum Span {
    Plain(String),
    Bold(String),
    Code(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Block {
    Heading(usize, Vec<Span>),
    /// Indrag, märke (punkt eller nummer) och text.
    Item(usize, String, Vec<Span>),
    Code(String),
    /// Rader med celler; den första är rubrikraden.
    Table(Vec<Vec<Vec<Span>>>),
    Text(Vec<Span>),
    Rule,
    Gap,
}

/// Cellerna i en tabellrad (`| a | b |`).
fn cells(line: &str) -> Option<Vec<&str>> {
    let inner = line.trim().strip_prefix('|')?;
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    Some(inner.split('|').map(str::trim).collect())
}

/// Tecken som programmets typsnitt saknar blir ord eller tecken som finns, i
/// stället för tomma rutor. Språkmodeller skriver gärna pilar och emoji.
fn readable(text: &str, mut known: impl FnMut(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() || known(c) {
            out.push(c);
            continue;
        }
        out.push_str(match c {
            '\u{2192}' | '\u{21d2}' | '\u{27f6}' | '\u{279c}' => "->",
            '\u{2190}' | '\u{21d0}' => "<-",
            '\u{2194}' | '\u{21d4}' | '\u{27f7}' => "<->",
            '\u{2713}' | '\u{2714}' | '\u{2705}' => "OK",
            '\u{2717}' | '\u{2718}' | '\u{274c}' => "Nej",
            '\u{2010}'..='\u{2015}' | '\u{2212}' => "-",
            '\u{2248}' => "ca",
            '\u{2264}' => "<=",
            '\u{2265}' => ">=",
            '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' => " ",
            _ => "",
        });
    }
    out
}

fn spans(line: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = line;
    let flush = |plain: &mut String, out: &mut Vec<Span>| {
        if !plain.is_empty() {
            out.push(Span::Plain(std::mem::take(plain)));
        }
    };
    while let Some(c) = rest.chars().next() {
        let marked = ["**", "`"].into_iter().find_map(|m| {
            let inner = rest.strip_prefix(m)?;
            let end = inner.find(m)?;
            (end > 0).then(|| (m, &inner[..end], &inner[end + m.len()..]))
        });
        match marked {
            Some((m, text, after)) => {
                flush(&mut plain, &mut out);
                out.push(if m == "`" {
                    Span::Code(text.into())
                } else {
                    Span::Bold(text.into())
                });
                rest = after;
            }
            None => {
                plain.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    flush(&mut plain, &mut out);
    out
}

/// Den enkla markdown som svaren använder: rubriker, listor, kod och fetstil.
/// Ett kodblock som inte är slut än (svaret strömmar) visas som kod.
fn markdown(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(lines) => out.push(Block::Code(lines.join("\n"))),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = &mut code {
            lines.push(line);
            continue;
        }
        let trimmed = line.trim_start();
        let indent = (line.len() - trimmed.len()) / 2;
        let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
        let bullet = ["- ", "* ", "+ "].iter().find_map(|p| trimmed.strip_prefix(p));
        let digits = trimmed.len() - trimmed.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let number = (digits > 0)
            .then(|| trimmed[digits..].strip_prefix(". "))
            .flatten();
        if let Some(c) = cells(trimmed) {
            // Strecket under rubrikraden (|---|:--:|) är ingen rad.
            let ruler = c
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|c| "-: ".contains(c)));
            let row = || c.iter().map(|c| spans(c)).collect();
            match out.last_mut() {
                Some(Block::Table(_)) if ruler => {}
                Some(Block::Table(rows)) => rows.push(row()),
                _ => out.push(Block::Table(vec![row()])),
            }
        } else if trimmed.len() >= 3
            && ["-", "*", "_"]
                .iter()
                .any(|m| trimmed.replace(m, "").trim().is_empty())
        {
            out.push(Block::Rule);
        } else if trimmed.is_empty() {
            if !matches!(out.last(), None | Some(Block::Gap)) {
                out.push(Block::Gap);
            }
        } else if hashes > 0 && trimmed[hashes..].starts_with(' ') {
            out.push(Block::Heading(hashes, spans(trimmed[hashes..].trim())));
        } else if let Some(t) = bullet {
            out.push(Block::Item(indent, "\u{2022}".into(), spans(t)));
        } else if let Some(t) = number {
            out.push(Block::Item(indent, format!("{}.", &trimmed[..digits]), spans(t)));
        } else {
            out.push(Block::Text(spans(trimmed)));
        }
    }
    if let Some(lines) = code {
        out.push(Block::Code(lines.join("\n")));
    }
    out
}

fn line(ui: &mut Ui, spans: &[Span], size: f32, strong: bool) {
    let v = ui.visuals();
    let (normal, bold, code_bg) = (v.text_color(), v.strong_text_color(), v.code_bg_color);
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for s in spans {
        let (text, font, color, background) = match s {
            Span::Plain(t) if !strong => (t, FontId::proportional(size), normal, Default::default()),
            Span::Plain(t) | Span::Bold(t) => (t, FontId::proportional(size), bold, Default::default()),
            Span::Code(t) => (t, FontId::monospace(size - 1.0), bold, code_bg),
        };
        let text = ui.fonts_mut(|f| readable(text, |c| f.has_glyph(&font, c)));
        job.append(
            &text,
            0.0,
            TextFormat {
                font_id: font,
                color,
                background,
                ..Default::default()
            },
        );
    }
    ui.add(egui::Label::new(job).wrap());
}

fn answer_text(ui: &mut Ui, text: &str) {
    for (i, block) in markdown(text).into_iter().enumerate() {
        ui.push_id(i, |ui| match block {
            Block::Heading(level, s) => line(ui, &s, if level < 3 { 16.0 } else { 14.5 }, true),
            Block::Item(indent, mark, s) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(6.0 + 14.0 * indent as f32);
                    ui.label(mark);
                    ui.vertical(|ui| line(ui, &s, 13.5, false));
                });
            }
            Block::Code(code) => {
                egui::Frame::new()
                    .fill(ui.visuals().code_bg_color)
                    .corner_radius(4)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(code).monospace()).wrap());
                    });
            }
            Block::Table(rows) => {
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    egui::Grid::new("table")
                        .striped(true)
                        .spacing([14.0, 4.0])
                        .show(ui, |ui| {
                            for (i, row) in rows.iter().enumerate() {
                                for cell in row {
                                    ui.scope(|ui| {
                                        ui.set_max_width(190.0);
                                        line(ui, cell, 13.0, i == 0);
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
            }
            Block::Text(s) => line(ui, &s, 13.5, false),
            Block::Rule => {
                ui.separator();
            }
            Block::Gap => ui.add_space(4.0),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enkel_markdown() {
        let b = markdown("## Nät\n\n- **r1** kör `ip route`\n2. två\n```\nip a\n# inte rubrik");
        assert_eq!(
            b,
            vec![
                Block::Heading(2, vec![Span::Plain("Nät".into())]),
                Block::Gap,
                Block::Item(
                    0,
                    "\u{2022}".into(),
                    vec![
                        Span::Bold("r1".into()),
                        Span::Plain(" kör ".into()),
                        Span::Code("ip route".into())
                    ]
                ),
                Block::Item(0, "2.".into(), vec![Span::Plain("två".into())]),
                Block::Code("ip a\n# inte rubrik".into()),
            ]
        );
        // Ensamma markörer är vanlig text.
        assert_eq!(spans("a ** b `"), vec![Span::Plain("a ** b `".into())]);
    }

    #[test]
    fn tabeller_streck_och_tecken_som_saknas() {
        let plain = |t: &str| vec![Span::Plain(t.into())];
        assert_eq!(
            markdown("| Enhet | Adress |\n|---|:--:|\n| pc1 | 10.0.0.2 |\n---\nklart"),
            vec![
                Block::Table(vec![
                    vec![plain("Enhet"), plain("Adress")],
                    vec![plain("pc1"), plain("10.0.0.2")],
                ]),
                Block::Rule,
                Block::Text(plain("klart")),
            ]
        );
        let known = |c| "åäö".contains(c);
        assert_eq!(
            readable("pc1 \u{2194} pc2 når \u{2705}\u{1f680}", known),
            "pc1 <-> pc2 når OK"
        );
        assert_eq!(readable("\u{2192}", |_| true), "\u{2192}");
    }
}
