//! Dokumentläget: formateringsrad, sidvy med stavningskontroll och statusrad.
//!
//! Allt här är en vy över samma Markdown-`String` som textvyn redigerar (se
//! `docs/dev/dokumentlage.md`): `TextEdit` med samma id, så markör och ångra överlever växlingen.

use crate::word::anchor::{PageCtx, VAt, Wrap};
use std::collections::HashMap;
use std::sync::Arc;
use std::ops::Range;

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    Color32, CursorIcon, Id,
    Align, CentralPanel, FontFamily, FontId, Frame, KeyboardShortcut, Layout, Margin,
    Modifiers, Key, Panel, Popup, Rect, RectAlign, ScrollArea, Sense, Shape, Stroke, TextBuffer, TextEdit, Ui,
    UiBuilder, Vec2, pos2, vec2,
};

use super::grid;
use super::images;
use super::layout::{self, px};
use super::pages;
use super::secpages;
use super::sections;
use super::markup::{self, Block, Inline, SpanProp};
use super::nav;
use super::tablepaint;
use super::tables::{self, TableOp};
use crate::app::{KladdApp, byte_to_char, char_to_byte, editor_id, menu_divider, menu_item, status_button};
use crate::i18n::t;
use crate::icons::{self, GlyphStyle, Icon};
use crate::tf;
use crate::theme::Palette;

/// Storlekarna (pt) i storleksväljaren, som i Word.
const SIZES: [f32; 17] = [8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0];
/// Words standardfärger för text (första raden) och en rad grå/temafärger.
pub(crate) const TEXT_COLORS: [[u32; 10]; 2] = [
    [0xC00000, 0xFF0000, 0xFFC000, 0xFFFF00, 0x92D050, 0x00B050, 0x00B0F0, 0x0070C0, 0x002060, 0x7030A0],
    [0x000000, 0x404040, 0x7F7F7F, 0xBFBFBF, 0xFFFFFF, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0x70AD47],
];
const DEFAULT_TEXT_COLOR: [u8; 3] = [0xC0, 0x00, 0x00];
const DEFAULT_HIGHLIGHT: [u8; 3] = [0xFF, 0xFF, 0x00];
/// Markeringsfärgerna (Words `w:highlight`) med svenska namn.
pub(crate) const HIGHLIGHTS: [(&str, &str); 15] = [
    ("yellow", "Gul"),
    ("green", "Grön"),
    ("cyan", "Turkos"),
    ("magenta", "Rosa"),
    ("blue", "Blå"),
    ("red", "Röd"),
    ("darkBlue", "Mörkblå"),
    ("darkCyan", "Mörk turkos"),
    ("darkGreen", "Mörkgrön"),
    ("darkMagenta", "Violett"),
    ("darkRed", "Mörkröd"),
    ("darkYellow", "Mörkgul"),
    ("darkGray", "Mörkgrå"),
    ("lightGray", "Ljusgrå"),
    ("black", "Svart"),
];
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 3.0;
/// Luft mellan skrivbordets kant och sidan, och ovanför/under den.
const GAP: f32 = 24.0;

/// En bild som lästs in för dokumentläget.
pub(crate) struct ImgInfo {
    /// Naturlig storlek i px (utan zoom).
    size: Vec2,
}

struct SpellCache {
    doc_id: u64,
    /// Dokumentrevisionen resultatet gäller.
    rev: u64,
    generation: u64,
    ranges: Arc<Vec<Range<usize>>>,
    /// Felstavade ord per textstycke (hash av stycket -> lägen relativt styckets början), så att
    /// en ändring bara kontrollerar de stycken som ändrats.
    per_range: HashMap<u64, Vec<Range<usize>>>,
}

/// Ordet som högerklickades, med förslag (beräknade en gång när menyn öppnas).
#[derive(Clone)]
struct SpellTarget {
    range: Range<usize>,
    word: String,
    suggestions: Vec<String>,
}

/// Blå (grammatik) och bärnstensgul (stil) våglinje, för att skilja dem från röd stavning.
const GRAMMAR_COLOR: Color32 = Color32::from_rgb(70, 130, 230);
const STYLE_COLOR: Color32 = Color32::from_rgb(225, 150, 20);

enum GramAct {
    Replace(Range<usize>, String),
    Ignore(crate::grammar::Match),
    IgnoreRule(String),
}

enum SpellAct {
    Replace(Range<usize>, String),
    Ignore(String),
    Add(String),
}

#[derive(Default)]
pub struct State {
    pub(crate) images: HashMap<(u64, String), Option<ImgInfo>>,
    spell: Option<SpellCache>,
    /// Ordantalet i statusraden för (flik, textlängd, texthash): räknas om bara när texten ändrats.
    words: Option<((u64, usize, u64), usize)>,
    /// Vald bild, pågående storleksändring.
    pub(crate) img: images::State,
    /// Vald textruta, pågående flytt eller storleksändring.
    tbox: super::tboxui::State,
    target: Option<SpellTarget>,
    /// Grammatikträffen som högerklickats.
    gtarget: Option<crate::grammar::Match>,
    /// (aktuell sida, antal sidor) från senaste bildrutan.
    pages: (usize, usize),
    /// Stegvis utläggning (se `layout_lazy`): hur många bildrutor i rad som varit ofullständiga, om
    /// platshållare syns (fyll i dem först), om allt måste läggas ut nu, och hur långt utläggningen kommit (%).
    lazy_frames: u32,
    lazy_boost: bool,
    lazy_hurry: bool,
    lazy_pct: Option<u32>,
    /// Uppskattat antal sidor medan dokumentet läggs ut (`Cache::estimated_pages`).
    lazy_total: Option<usize>,
    /// Öppen dialog "Sidinställningar".
    pub(crate) page_dlg: Option<pages::PageDialog>,
    /// Öppen dialog "Sidhuvud och sidfot".
    pub(crate) hf_dlg: Option<super::headers::HfDialog>,
    /// Dokument (id) vars markör fortfarande står där den sattes när filen öppnades (bytes): markupen
    /// visas inte förrän användaren flyttat markören eller skrivit.
    pub(crate) quiet_caret: std::collections::HashMap<u64, Range<usize>>,
    /// Öppen dialog "Ändra formatmall".
    pub(crate) styles_dlg: Option<super::stylesdlg::StylesDialog>,
    /// Öppen dialog "Spalter" (avsnitt).
    pub(crate) cols_dlg: Option<super::sectionui::ColumnsDialog>,
    /// Senast valda text- och markeringsfärg (knapparna tillämpar dem direkt).
    text_color: Option<[u8; 3]>,
    highlight: Option<[u8; 3]>,
    /// Fotnotshopp som väntar på att musknappen släpps (layouten ändras när markören flyttas vid nedtryckning).
    fn_pending: Option<usize>,
    /// Som `fn_pending`, men för en fotnot som ritas längst ned på sin sida: etiketten att redigera.
    fn_open_pending: Option<String>,
    /// Fotnoten som redigeras på sin sida just nu (se `notesui`).
    pub(crate) fn_edit: Option<super::notesui::NoteEdit>,
    /// Granska: spårade ändringar och kommentarer.
    pub(crate) review: super::reviewui::ReviewState,
}

impl State {
    /// Aktiv ruta byts i delad vy: en vald bild hör till den förra rutan.
    pub(crate) fn pane_switched(&mut self) {
        self.img.deselect();
    }
}

enum BarAct {
    Inline(Inline),
    Block(Block),
    Image,
    Table,
    /// Ekvation: tom (`None`) eller en mall ur paletten.
    Equation(Option<usize>),
    Footnote,
    Endnote,
    /// Talformat för fotnoter (`false`) eller slutnoter (`true`).
    NoteFmt(bool, super::notefmt::NoteFmt),
    Toc,
    SectionBreak,
    Landscape(bool),
    ColumnBreak,
    PageBreak,
    TextBox,
    Columns,
    TableOp(TableOp),
    PageSetup,
    EditStyles,
    Undo,
    Redo,
    Zoom(f32),
    ZoomReset,
    ToMarkdown,
    Span(SpanProp),
    Align(markup::Align),
    TextColor(Option<[u8; 3]>),
    Highlight(Option<[u8; 3]>),
    Review(super::reviewui::ReviewAct),
}

fn block_label(b: Block) -> String {
    match b {
        Block::Normal => t("Brödtext").into(),
        Block::Heading(n) => tf!("Rubrik {n}", n = n),
        Block::Quote => t("Citat").into(),
        Block::Title => t("Titel").into(),
        Block::Subtitle => t("Underrubrik").into(),
        Block::Bullet => t("Punktlista").into(),
        Block::Numbered => t("Numrerad lista").into(),
        Block::Code => t("Kod").into(),
        Block::Table => t("Tabell").into(),
        Block::Footnote => t("Fotnot").into(),
    }
}

fn fmt_size(pt: f32) -> String {
    if pt.fract() == 0.0 { format!("{pt}") } else { crate::i18n::num(f64::from(pt), 1) }
}

/// Nästa storlek i listan (`dir` = 1 större, -1 mindre) som i Words Ctrl+Shift+>/<.
fn step_size(cur: f32, dir: i32) -> f32 {
    if dir > 0 {
        SIZES.iter().copied().find(|s| *s > cur + 0.01).unwrap_or(cur + 10.0)
    } else {
        SIZES.iter().rev().copied().find(|s| *s < cur - 0.01).unwrap_or(SIZES[0])
    }
}

fn rgb_color(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Färgväljare i en meny: "ingen färg"-rad och rader med 16 px stora rutor. `Some(val)` när
/// något valts (`val` = `None` för den första raden).
pub(crate) fn color_popup(
    ui: &mut Ui,
    p: &Palette,
    none_label: &str,
    rows: &[Vec<(String, [u8; 3])>],
    current: Option<[u8; 3]>,
) -> Option<Option<[u8; 3]>> {
    let mut pick = None;
    ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
    if menu_item(ui, p, none_label, "", Some(current.is_none()), true) {
        pick = Some(None);
    }
    for row in rows {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            for (name, c) in row {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                let resp = resp.on_hover_text(name);
                ui.painter().rect_filled(r, 2.0, rgb_color(*c));
                ui.painter().rect_stroke(r, 2.0, Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
                if current == Some(*c) {
                    ui.painter().rect_stroke(r.expand(2.0), 3.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Outside);
                } else if resp.hovered() {
                    ui.painter().rect_stroke(r.expand(1.0), 2.0, Stroke::new(1.0, p.muted), egui::StrokeKind::Outside);
                }
                if resp.clicked() {
                    pick = Some(Some(*c));
                    ui.close();
                }
            }
        });
    }
    ui.add_space(3.0);
    pick
}

fn divider(ui: &mut Ui, p: &Palette) {
    ui.add_space(3.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, p.line));
    ui.add_space(3.0);
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end || (a.start == a.end && b.start <= a.start && a.start < b.end)
}

impl KladdApp {
    /// Sant när den aktiva fliken är ett Word-dokument i dokumentläget.
    pub(crate) fn word_mode(&self) -> bool {
        self.docs.get(self.active).is_some_and(|d| d.word_view)
    }

    /// Markeringen i den aktiva flikens editor, som byteintervall.
    pub(crate) fn word_selection(&self, ctx: &egui::Context) -> Range<usize> {
        let Some(doc) = self.docs.get(self.active) else { return 0..0 };
        let state = TextEditState::load(ctx, editor_id(doc.id)).unwrap_or_default();
        match state.cursor.char_range() {
            Some(r) => {
                let r = r.as_sorted_char_range();
                char_to_byte(&doc.text, r.start.0)..char_to_byte(&doc.text, r.end.0)
            }
            None => doc.text.len()..doc.text.len(),
        }
    }

    /// Gemensam väg för all formatering: kör en markup-operation på markeringen och flyttar markören.
    pub(crate) fn word_edit(&mut self, ctx: &egui::Context, f: impl FnOnce(&str, Range<usize>) -> markup::Edit) {
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        let id = editor_id(doc.id);
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        let end = doc.text.chars().count();
        let before = state.cursor.char_range().unwrap_or(CCursorRange::two(CCursor::new(end), CCursor::new(end)));
        let r = before.as_sorted_char_range();
        let sel = char_to_byte(&doc.text, r.start.0)..char_to_byte(&doc.text, r.end.0);
        let edit = f(&doc.text, sel);
        if edit.text != doc.text {
            // Spara läget före ändringen som ett eget ångra-steg.
            crate::undo::add_undo(ctx, id, &before, &doc.text);
            doc.text = edit.text;
            doc.on_edited();
        }
        let s = byte_to_char(&doc.text, edit.sel.start);
        let e = byte_to_char(&doc.text, edit.sel.end);
        let _ = (s, e);
        state.cursor.set_char_range(Some(CCursorRange::two(
            tables::cursor_at(&doc.text, edit.sel.start),
            tables::cursor_at(&doc.text, edit.sel.end),
        )));
        state.store(ctx, id);
        self.focus_editor = true;
        self.find.current = None;
    }

    /// Första gången ett dokument visas har editorn ingen markör, och den hamnar då i början av texten:
    /// på grundformatsraden (`<!-- kladd: … -->`), som då visas som rå markup. Lägg i stället markören
    /// i början av första riktiga stycket.
    fn word_initial_caret(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.docs.get(self.active) else { return };
        let id = editor_id(doc.id);
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        if state.cursor.char_range().is_some() {
            return;
        }
        let at = content_start(&doc.text);
        let c = byte_to_char(&doc.text, at);
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(c))));
        state.store(ctx, id);
        let doc_id = doc.id;
        self.wv.quiet_caret.insert(doc_id, at..at);
    }

    pub(crate) fn word_undo(&mut self, ctx: &egui::Context, redo: bool) {
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        let id = editor_id(doc.id);
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        let cur_range = state.cursor.char_range().unwrap_or(CCursorRange::one(CCursor::new(0)));
        let res = crate::undo::step(ctx, id, redo, &cur_range, &doc.text);
        if let Some((range, text)) = res {
            doc.text = text;
            doc.on_edited();
            state.cursor.set_char_range(Some(range));
            self.find.current = None;
        }
        state.store(ctx, id);
        self.focus_editor = true;
    }

    pub(crate) fn word_toggle(&mut self, ctx: &egui::Context, m: Inline) {
        self.word_format(ctx, |t, s| markup::toggle_inline(t, s, m));
    }

    /// Större/mindre text ett steg i storlekslistan.
    pub(crate) fn word_font_step(&mut self, ctx: &egui::Context, dir: i32) {
        self.word_format(ctx, |t, s| {
            let a = markup::analyze(t);
            let act = markup::active(t, &a, s.clone());
            let cur = act.span.font_size.unwrap_or(a.defaults.size());
            let next = step_size(cur, dir);
            let prop = if (next - a.defaults.size()).abs() < 0.01 { None } else { Some(next) };
            markup::set_span_prop(t, s, SpanProp::FontSize(prop))
        });
    }

    /// Infogar en fotnot vid markören och flyttar markören till den nya definitionen.
    pub(crate) fn word_footnote(&mut self, ctx: &egui::Context) {
        self.word_edit(ctx, |t, s| markup::insert_footnote(t, s.end));
        let mut b = self.word_selection(ctx).start;
        if let Some(doc) = self.docs.get(self.active) {
            // Definitionen står dold sist i texten och redigeras på sidan: rulla till referensen i stället.
            if let Some(d) = markup::footnotes(&doc.text).defs.into_iter().find(|d| d.full.start <= b && b <= d.full.end) {
                let a = self.word.analysis(doc.id, &doc.text);
                if let Some(r) = markup::footnote_target(&doc.text, &a, &d.label, true) {
                    b = r;
                }
                self.wv.fn_edit = Some(super::notesui::NoteEdit::new(&d.label));
                // Textrutan på sidan tar fokus (inte brödtexten).
                self.focus_editor = false;
                ctx.request_repaint();
            }
            self.scroll_to_char = Some(byte_to_char(&doc.text, b));
        }
    }

    /// Ändrar talformatet för fotnoter eller slutnoter i dokumentets grundformatsrad.
    pub(crate) fn word_note_format(&mut self, ctx: &egui::Context, end: bool, f: super::notefmt::NoteFmt) {
        self.word_edit(ctx, |t, sel| {
            let mut d = crate::style::DocDefaults::from_comment(t.lines().next().unwrap_or("")).unwrap_or_default();
            if end { d.notes.end.fmt = f } else { d.notes.foot.fmt = f }
            let (text, old_len, new_len) = super::pages::set_defaults_line(t, &d);
            let map = |b: usize| if b >= old_len { b - old_len + new_len } else { b.min(new_len) };
            markup::Edit { text, sel: map(sel.start)..map(sel.end) }
        });
    }

    /// Infogar en slutnot vid markören och flyttar markören till den nya definitionen.
    pub(crate) fn word_endnote(&mut self, ctx: &egui::Context) {
        self.word_edit(ctx, |t, s| markup::insert_endnote(t, s.end));
        let b = self.word_selection(ctx).start;
        if let Some(doc) = self.docs.get(self.active) {
            self.scroll_to_char = Some(byte_to_char(&doc.text, b));
        }
    }

    /// Backspace direkt efter (eller Delete direkt före) en fotnotsreferens tar bort hela fotnoten,
    /// både referensen och definitionen; annars skulle en trasig `[^1` lämna en föräldralös definition.
    fn word_footnote_keys(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.docs.get(self.active) else { return };
        if !doc.text.contains("[^") {
            return;
        }
        let (back, del) = ctx.input(|i| {
            (i.key_pressed(Key::Backspace) && i.modifiers.is_none(), i.key_pressed(Key::Delete) && i.modifiers.is_none())
        });
        if !back && !del {
            return;
        }
        let sel = self.word_selection(ctx);
        if sel.start != sel.end {
            return;
        }
        let hit = markup::all_notes(&doc.text)
            .refs
            .into_iter()
            .find(|r| if back { r.full.end == sel.start } else { r.full.start == sel.start });
        let Some(r) = hit else { return };
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, if back { Key::Backspace } else { Key::Delete }));
        self.word_edit(ctx, |t, _| {
            let text = markup::delete_footnote(t, &r.label);
            markup::Edit { text, sel: r.full.start..r.full.start }
        });
    }

    /// Lazy omnumrering: efter en ändring som gör att fotnoternas etiketter inte längre är
    /// 1..n i ordning (klistrad referens, raderad referens …) numreras de om.
    fn word_renumber_footnotes(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.docs.get(self.active) else { return };
        if !doc.text.contains("[^") {
            return;
        }
        let a = self.word.analysis(doc.id, &doc.text);
        if markup::footnotes_in_order(&a) {
            return;
        }
        self.word_edit(ctx, |t, s| {
            let (text, c) = markup::renumber_footnotes_at(t, s.end);
            markup::Edit { text, sel: c..c }
        });
    }

    pub(crate) fn word_block(&mut self, ctx: &egui::Context, b: Block) {
        self.word_format(ctx, |t, s| markup::set_block(t, s, b));
    }

    pub(crate) fn word_zoom_step(&mut self, dir: f32) {
        let z = (self.settings.word_zoom * 10.0).round() / 10.0 + dir * 0.1;
        self.settings.word_zoom = ((z * 100.0).round() / 100.0).clamp(MIN_ZOOM, MAX_ZOOM);
    }

    /// Ctrl+V: har urklippet HTML (Word, LibreOffice, Google Dokument, webben) görs den om till
    /// Kladds format och sätts in; annars (och vid Ctrl+Skift+V) klistrar egui in vanlig text.
    fn word_paste_html(&mut self, ctx: &egui::Context) {
        // Ctrl+V ger en `Paste`-händelse bara om urklippet också har vanlig text; knapptrycket
        // fångar även ett urklipp med enbart HTML.
        let is_paste = |e: &egui::Event| {
            matches!(e, egui::Event::Paste(_))
                || matches!(e, egui::Event::Key { key: Key::V, pressed: true, modifiers, .. } if modifiers.command)
        };
        let (paste, shift) = ctx.input(|i| (i.events.iter().any(is_paste), i.modifiers.shift));
        if !paste || shift {
            return;
        }
        let Some(html) = crate::paste::clipboard_html() else { return };
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        let defaults = markup::analyze(&doc.text).defaults;
        let mut pasted = crate::paste::html_to_markdown(&html, Some(&defaults));
        if pasted.markdown.trim().is_empty() {
            return;
        }
        ctx.input_mut(|i| i.events.retain(|e| !is_paste(e)));
        crate::paste::make_names_unique(&mut pasted, &doc.images);
        doc.images.append(&mut pasted.images);
        let md = pasted.markdown;
        self.word_edit(ctx, |t, s| crate::paste::insert(t, s, &md));
    }

    /// Kortkommandon som bara gäller i dokumentläget (konsumeras före TextEdit).
    pub(crate) fn word_shortcuts(&mut self, ctx: &egui::Context) {
        if let Some(doc) = self.docs.get(self.active) {
            // Skriver man i t.ex. sökrutan ska Ctrl+B inte formatera dokumentet.
            if ctx.memory(|m| m.focused()).is_some_and(|f| f != editor_id(doc.id)) {
                return;
            }
        }
        self.word_table_keys(ctx);
        self.word_tbox_keys(ctx);
        self.word_footnote_keys(ctx);
        self.word_paste_html(ctx);
        self.review_keys(ctx);
        // egui:s `consume_shortcut` bryr sig inte om Shift. Utan kontrollen skulle Ctrl+L
        // (vänsterjustera) ta Ctrl+Shift+L (byt tema) och Ctrl+I ta Ctrl+Shift+I (infoga bild).
        // Samma sak för Alt: Ctrl+B ska inte ta Ctrl+Alt+B.
        let shift = ctx.input(|i| i.modifiers.shift);
        let alt = ctx.input(|i| i.modifiers.alt);
        let hit = |m: Modifiers, k: Key| {
            (m.shift || !shift)
                && (m.alt || !alt)
                && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)))
        };
        // COMMAND = ⌘ på Mac, Ctrl annars (⌘⌥1 för rubriker som i Word för Mac).
        let ctrl = Modifiers::COMMAND;
        let ctrl_alt = Modifiers::COMMAND | Modifiers::ALT;
        if hit(ctrl, Key::B) {
            self.word_toggle(ctx, Inline::Bold);
        }
        if hit(ctrl, Key::I) {
            self.word_toggle(ctx, Inline::Italic);
        }
        if hit(ctrl, Key::U) {
            self.word_toggle(ctx, Inline::Underline);
        }
        for (k, a) in [
            (Key::L, markup::Align::Left),
            (Key::E, markup::Align::Center),
            (Key::R, markup::Align::Right),
            (Key::J, markup::Align::Justify),
        ] {
            if hit(ctrl, k) {
                self.word_format(ctx, |t, s| markup::set_align(t, s, a));
            }
        }
        // Teckenstorlek ett steg: Words Ctrl+Shift+> / < (på svenskt tangentbord Ctrl+Shift+<
        // som ger `Comma`/`Period` i egui) samt Ctrl+] / Ctrl+[.
        if hit(ctrl | Modifiers::SHIFT, Key::Period) || hit(ctrl, Key::CloseBracket) {
            self.word_font_step(ctx, 1);
        }
        if hit(ctrl | Modifiers::SHIFT, Key::Comma) || hit(ctrl, Key::OpenBracket) {
            self.word_font_step(ctx, -1);
        }
        if hit(ctrl_alt, Key::F) {
            self.word_footnote(ctx);
        }
        if hit(ctrl_alt, Key::D) {
            self.word_endnote(ctx);
        }
        for (k, b) in [
            (Key::Num1, Block::Heading(1)),
            (Key::Num2, Block::Heading(2)),
            (Key::Num3, Block::Heading(3)),
            (Key::Num0, Block::Normal),
        ] {
            if hit(ctrl_alt, k) {
                self.word_block(ctx, b);
            }
        }
    }

    /// Formateringsraden under flikraden.
    pub(crate) fn word_bar(&mut self, ui: &mut Ui, p: &Palette) {
        if !self.word_mode() {
            return;
        }
        let ctx = ui.ctx().clone();
        if self.speller.is_none() {
            self.speller = Some(crate::spell::Speller::new(self.settings.spell_lang.as_deref()));
        }
        let sel = self.word_selection(&ctx);
        let sel_start = sel.start;
        let doc = &self.docs[self.active];
        let in_table = markup::table_at(&doc.text, sel.start).is_some();
        let analysis = self.word.analysis(doc.id, &doc.text);
        let act = markup::active(&doc.text, &analysis, sel);
        let zoom_pct = (self.settings.word_zoom * 100.0).round() as i32;
        let tracking = self.review_tracking();
        let review_changes = self.review_changes();
        let comments_shown = self.settings.word_comments;
        let note_fmts = analysis.defaults.notes;
        let cur_landscape = analysis.sections[sections::index_at(&analysis.sections, sel_start)].landscape();

        let mut acts: Vec<BarAct> = Vec::new();
        // Typsnitt i dokumentet (grundtypsnittet först), och de som är installerade.
        let default_font = analysis.defaults.font().to_owned();
        let default_size = analysis.defaults.size();
        let mut used_fonts = vec![default_font.clone()];
        for pc in &analysis.pieces {
            if let Some(f) = pc.span.as_ref().and_then(|s| s.font_family.as_ref()) {
                if !used_fonts.iter().any(|u| u.eq_ignore_ascii_case(f)) {
                    used_fonts.push(f.clone());
                }
            }
        }
        used_fonts[1..].sort_by_key(|f| f.to_lowercase());
        let cur_font = act.span.font_family.clone().unwrap_or_else(|| default_font.clone());
        let cur_size = act.span.font_size.unwrap_or(default_size);
        let text_color = self.wv.text_color.unwrap_or(DEFAULT_TEXT_COLOR);
        let highlight = self.wv.highlight.unwrap_or(DEFAULT_HIGHLIGHT);
        let panel = Panel::top("kladd-wordbar")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(p.chrome).inner_margin(Margin::symmetric(12, 6)))
            .show(ui, |ui| {
                let full = ui.max_rect();
                let right_w = 218.0;
                let left_w = (full.width() - right_w - 8.0).max(200.0);
                let right = Rect::from_min_size(pos2(full.right() - right_w, full.top()), vec2(right_w, 28.0));
                ui.set_min_height(28.0);

                // Vänster del: bryts till en andra rad när fönstret är smalt.
                ui.allocate_ui_with_layout(vec2(left_w, 0.0), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                    ui.spacing_mut().item_spacing = vec2(2.0, 4.0);
                    // Stil
                    let style_combo = egui::ComboBox::from_id_salt("kladd-word-style")
                        .width(98.0)
                        .selected_text(block_label(act.block))
                        .show_ui(ui, |ui| {
                            for b in [
                                Block::Normal,
                                Block::Title,
                                Block::Subtitle,
                                Block::Heading(1),
                                Block::Heading(2),
                                Block::Heading(3),
                                Block::Heading(4),
                                Block::Heading(5),
                                Block::Heading(6),
                                Block::Quote,
                            ] {
                                if ui.selectable_label(act.block == b, block_label(b)).clicked() {
                                    acts.push(BarAct::Block(b));
                                }
                            }
                        });
                    if style_combo.response.secondary_clicked() {
                        acts.push(BarAct::EditStyles);
                    }
                    if status_button(ui, p, t("Mallar…"), t("Ändra formatmall: utseendet på Brödtext, rubriker och citat (högerklicka på stilvalet)")).clicked() {
                        acts.push(BarAct::EditStyles);
                    }
                    // Typsnitt och storlek
                    egui::ComboBox::from_id_salt("kladd-word-font")
                        .width(112.0)
                        .selected_text(cur_font.clone())
                        .show_ui(ui, |ui| {
                            let pick = |f: &str| {
                                BarAct::Span(SpanProp::FontFamily(
                                    (!f.eq_ignore_ascii_case(&default_font)).then(|| f.to_owned()),
                                ))
                            };
                            for f in &used_fonts {
                                if ui.selectable_label(f.eq_ignore_ascii_case(&cur_font), f).clicked() {
                                    acts.push(pick(f));
                                }
                            }
                            ui.separator();
                            for f in self.doc_fonts.installed() {
                                if used_fonts.iter().any(|u| u.eq_ignore_ascii_case(f)) {
                                    continue;
                                }
                                if ui.selectable_label(false, f).clicked() {
                                    acts.push(pick(f));
                                }
                            }
                        });
                    egui::ComboBox::from_id_salt("kladd-word-size")
                        .width(50.0)
                        .selected_text(fmt_size(cur_size))
                        .show_ui(ui, |ui| {
                            for sz in SIZES {
                                if ui.selectable_label((sz - cur_size).abs() < 0.01, fmt_size(sz)).clicked() {
                                    let v = ((sz - default_size).abs() > 0.01).then_some(sz);
                                    acts.push(BarAct::Span(SpanProp::FontSize(v)));
                                }
                            }
                        });
                    // Tecken
                    for (glyph, style, on, tip, m) in [
                        (t("F"), GlyphStyle::Bold, act.bold, t("Fetstil (Ctrl+B)"), Inline::Bold),
                        (t("K"), GlyphStyle::Italic, act.italic, t("Kursiv (Ctrl+I)"), Inline::Italic),
                        ("U", GlyphStyle::Underline, act.underline, t("Understruken (Ctrl+U)"), Inline::Underline),
                        ("S", GlyphStyle::Strike, act.strike, t("Genomstruken"), Inline::Strike),
                    ] {
                        if icons::glyph_toggle(ui, p, glyph, style, on, tip).clicked() {
                            acts.push(BarAct::Inline(m));
                        }
                    }
                    divider(ui, p);
                    // Färger
                    let (main, arrow) = icons::color_button(
                        ui,
                        p,
                        Icon::TextColor,
                        rgb_color(text_color),
                        t("Textfärg"),
                        t("Välj textfärg"),
                    );
                    if main.clicked() {
                        acts.push(BarAct::Span(SpanProp::Color(Some(text_color))));
                    }
                    Popup::menu(&arrow).gap(4.0).width(214.0).show(|ui| {
                        let rows: Vec<Vec<(String, [u8; 3])>> = TEXT_COLORS
                            .iter()
                            .map(|r| {
                                r.iter()
                                    .map(|c| {
                                        let rgb = [(c >> 16) as u8, (c >> 8) as u8, *c as u8];
                                        (crate::style::hex(rgb), rgb)
                                    })
                                    .collect()
                            })
                            .collect();
                        if let Some(c) = color_popup(ui, p, t("Automatisk"), &rows, act.span.color) {
                            acts.push(BarAct::Span(SpanProp::Color(c)));
                            acts.push(BarAct::TextColor(c));
                        }
                    });
                    let (main, arrow) = icons::color_button(
                        ui,
                        p,
                        Icon::Highlight,
                        rgb_color(highlight),
                        t("Markera text"),
                        t("Välj markeringsfärg"),
                    );
                    if main.clicked() {
                        acts.push(BarAct::Span(SpanProp::Background(Some(highlight))));
                    }
                    Popup::menu(&arrow).gap(4.0).width(214.0).show(|ui| {
                        let all: Vec<(String, [u8; 3])> = HIGHLIGHTS
                            .iter()
                            .filter_map(|(id, name)| {
                                let rgb = crate::style::highlight_rgb(id)?;
                                Some((format!("{} ({})", t(*name), crate::style::hex(rgb)), rgb))
                            })
                            .collect();
                        let rows = vec![all[..8].to_vec(), all[8..].to_vec()];
                        if let Some(c) = color_popup(ui, p, t("Ingen färg"), &rows, act.span.background) {
                            acts.push(BarAct::Span(SpanProp::Background(c)));
                            acts.push(BarAct::Highlight(c));
                        }
                    });
                    divider(ui, p);
                    // Justering
                    for (icon, al, tip) in [
                        (Icon::AlignLeft, markup::Align::Left, t("Vänsterjustera (Ctrl+L)")),
                        (Icon::AlignCenter, markup::Align::Center, t("Centrera (Ctrl+E)")),
                        (Icon::AlignRight, markup::Align::Right, t("Högerjustera (Ctrl+R)")),
                        (Icon::AlignJustify, markup::Align::Justify, t("Marginaljustera (Ctrl+J)")),
                    ] {
                        if icons::toggle_button(ui, p, icon, act.align == al, tip).clicked() {
                            acts.push(BarAct::Align(al));
                        }
                    }
                    divider(ui, p);
                    // Listor och citat
                    for (icon, b, tip) in [
                        (Icon::BulletList, Block::Bullet, t("Punktlista")),
                        (Icon::NumberedList, Block::Numbered, t("Numrerad lista")),
                        (Icon::Quote, Block::Quote, t("Citat")),
                    ] {
                        let on = act.block == b;
                        if icons::toggle_button(ui, p, icon, on, tip).clicked() {
                            acts.push(BarAct::Block(if on { Block::Normal } else { b }));
                        }
                    }
                    divider(ui, p);
                    // Infoga: bild, tabell, fotnot och innehållsförteckning i en meny, som i Word.
                    let insert = crate::app::status_button(ui, p, &format!("{} \u{25BE}", t("Infoga")), t("Infoga bild, tabell, fotnot, innehållsförteckning, avsnittsbrytning eller spalter"));
                    Popup::menu(&insert).gap(4.0).width(250.0).show(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if crate::app::menu_item(ui, p, t("Bild…"), "Ctrl+Shift+I", None, true) {
                            acts.push(BarAct::Image);
                        }
                        if crate::app::menu_item(ui, p, t("Tabell"), "", None, true) {
                            acts.push(BarAct::Table);
                        }
                        if crate::app::menu_item(ui, p, t("Ekvation"), "", None, true) {
                            acts.push(BarAct::Equation(None));
                        }
                        for (i, (label, _)) in crate::math::insert::PALETTE.iter().enumerate() {
                            if crate::app::menu_item(ui, p, &format!("   {}", t(label)), "", None, true) {
                                acts.push(BarAct::Equation(Some(i)));
                            }
                        }
                        if crate::app::menu_item(ui, p, t("Fotnot"), "Ctrl+Alt+F", None, true) {
                            acts.push(BarAct::Footnote);
                        }
                        if crate::app::menu_item(ui, p, t("Slutnot"), "Ctrl+Alt+D", None, true) {
                            acts.push(BarAct::Endnote);
                        }
                        for (end, title) in [(false, t("Fotnoternas numrering")), (true, t("Slutnoternas numrering"))] {
                            ui.menu_button(title, |ui| {
                                let cur = if end { note_fmts.end.fmt } else { note_fmts.foot.fmt };
                                for f in super::notefmt::NoteFmt::ALL {
                                    if crate::app::menu_item(ui, p, &f.sample(), "", Some(cur == f), true) {
                                        acts.push(BarAct::NoteFmt(end, f));
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if crate::app::menu_item(ui, p, t("Innehållsförteckning…"), "", None, true) {
                            acts.push(BarAct::Toc);
                        }
                        if crate::app::menu_item(ui, p, t("Textruta"), "", None, true) {
                            acts.push(BarAct::TextBox);
                        }
                        menu_divider(ui, p);
                        if crate::app::menu_item(ui, p, t("Avsnittsbrytning (ny sida)"), "", None, true) {
                            acts.push(BarAct::SectionBreak);
                        }
                        let (label, to_landscape) =
                            if cur_landscape { (t("Stående sidor härifrån"), false) } else { (t("Liggande sidor härifrån"), true) };
                        if crate::app::menu_item(ui, p, label, "", None, true) {
                            acts.push(BarAct::Landscape(to_landscape));
                        }
                        if crate::app::menu_item(ui, p, &format!("{}\u{2026}", t("Spalter")), "", None, true) {
                            acts.push(BarAct::Columns);
                        }
                        if crate::app::menu_item(ui, p, t("Spaltbrytning"), "", None, true) {
                            acts.push(BarAct::ColumnBreak);
                        }
                        if crate::app::menu_item(ui, p, t("Sidbrytning"), "", None, true) {
                            acts.push(BarAct::PageBreak);
                        }
                    });
                    // Granska: spåra ändringar och kommentarer.
                    let track_label = if tracking { t("Spårar: på") } else { t("Spåra: av") };
                    if crate::app::status_button(ui, p, track_label, t("Spåra ändringar (Ctrl+Shift+E)")).clicked() {
                        acts.push(BarAct::Review(super::reviewui::ReviewAct::ToggleTrack));
                    }
                    let review = crate::app::status_button(ui, p, &format!("{} \u{25BE}", t("Granska")), t("Spårade ändringar och kommentarer"));
                    Popup::menu(&review).gap(4.0).width(250.0).show(|ui| {
                        if let Some(a) = super::reviewui::menu(ui, p, tracking, comments_shown, review_changes) {
                            acts.push(BarAct::Review(a));
                        }
                    });
                    if in_table {
                        divider(ui, p);
                        if let Some(op) = tables::bar_group(ui, p) {
                            acts.push(BarAct::TableOp(op));
                        }
                    }
                    divider(ui, p);
                    if icons::button(ui, p, Icon::Undo, 28.0, false, t("Ångra (Ctrl+Z)"), p.chrome).clicked() {
                        acts.push(BarAct::Undo);
                    }
                    if icons::button(ui, p, Icon::Redo, 28.0, false, t("Gör om (Ctrl+Y)"), p.chrome).clicked() {
                        acts.push(BarAct::Redo);
                    }
                });

                ui.scope_builder(UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if status_button(ui, p, "Markdown", t("Visa dokumentet som Markdown-text")).clicked() {
                        acts.push(BarAct::ToMarkdown);
                    }
                    if icons::button(ui, p, Icon::Page, 28.0, false, t("Sidinställningar"), p.chrome).clicked() {
                        acts.push(BarAct::PageSetup);
                    }
                    divider(ui, p);
                    if icons::button(ui, p, Icon::Plus, 28.0, false, t("Zooma in (Ctrl+plus)"), p.chrome).clicked() {
                        acts.push(BarAct::Zoom(1.0));
                    }
                    if status_button(ui, p, &format!("{zoom_pct} %"), t("Klicka för 100 %")).clicked() {
                        acts.push(BarAct::ZoomReset);
                    }
                    if icons::button(ui, p, Icon::Minus, 28.0, false, t("Zooma ut (Ctrl+minus)"), p.chrome).clicked() {
                        acts.push(BarAct::Zoom(-1.0));
                    }
                });
            });
        let bar = panel.response.rect;
        ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.line));

        for a in acts {
            match a {
                BarAct::Inline(m) => self.word_toggle(&ctx, m),
                BarAct::Block(b) => self.word_block(&ctx, b),
                BarAct::Image => self.request_insert_image(&ctx),
                BarAct::Toc => self.insert_toc(&ctx),
                BarAct::SectionBreak => self.section_break(&ctx),
                BarAct::Landscape(l) => self.section_landscape(&ctx, l),
                BarAct::ColumnBreak => self.column_break(&ctx),
                BarAct::PageBreak => self.page_break(&ctx),
                BarAct::TextBox => self.insert_text_box(&ctx),
                BarAct::Columns => self.open_columns_dialog(&ctx),
                BarAct::TableOp(op) => self.word_table_op(&ctx, op),
                BarAct::Table => self.word_edit(&ctx, |t, s| markup::insert_table(t, s.end)),
                BarAct::Equation(which) => self.word_edit(&ctx, |t, s| {
                    let e = match which.and_then(|i| crate::math::insert::PALETTE.get(i)) {
                        Some((_, tpl)) => crate::math::insert::insert_template(t, s, tpl),
                        None => crate::math::insert::insert_equation(t, s.end),
                    };
                    markup::Edit { text: e.text, sel: e.sel }
                }),
                BarAct::Footnote => self.word_footnote(&ctx),
                BarAct::Endnote => self.word_endnote(&ctx),
                BarAct::NoteFmt(end, f) => self.word_note_format(&ctx, end, f),
                BarAct::PageSetup => self.open_page_dialog(),
                BarAct::EditStyles => {
                    let sel = crate::style::StyleId::for_block(act.block);
                    self.open_styles_dialog(sel)
                }
                BarAct::Undo => self.word_undo(&ctx, false),
                BarAct::Redo => self.word_undo(&ctx, true),
                BarAct::Span(prop) => self.word_format(&ctx, |t, s| markup::set_span_prop(t, s, prop)),
                BarAct::Align(al) => {
                    // En vald bild justeras som sitt stycke, oavsett var markören står.
                    let img = self.wv.img.range.clone();
                    self.word_format(&ctx, |t, s| markup::set_align(t, img.unwrap_or(s), al))
                }
                BarAct::TextColor(c) => self.wv.text_color = c.or(self.wv.text_color),
                BarAct::Highlight(c) => self.wv.highlight = c.or(self.wv.highlight),
                BarAct::Review(a) => self.review_act(&ctx, a),
                BarAct::Zoom(d) => self.word_zoom_step(d),
                BarAct::ZoomReset => self.settings.word_zoom = 1.0,
                BarAct::ToMarkdown => {
                    if let Some(d) = self.docs.get_mut(self.active) {
                        d.word_view = false;
                    }
                    self.focus_editor = true;
                }
            }
        }
        self.columns_dialog(&ctx, p);
    }

    /// Läser in en bild (en gång per dokument och källa) och registrerar bytes för ritning.
    fn word_image(&mut self, ctx: &egui::Context, src: &str) {
        let doc = &self.docs[self.active];
        let key = (doc.id, src.to_owned());
        if self.wv.images.contains_key(&key) {
            return;
        }
        let base = doc.base_dir().unwrap_or_default();
        let info = crate::doc::resolve_image(src, &base, &doc.images).and_then(|img| {
            let size = match img.extent {
                Some((cx, cy)) if cx > 0 && cy > 0 => vec2(cx as f32 / 9525.0, cy as f32 / 9525.0),
                _ => {
                    let s = img.natural_px()?;
                    vec2(s.0, s.1)
                }
            };
            ctx.include_bytes(image_uri(src, doc.id), img.bytes);
            Some(ImgInfo { size })
        });
        let known = info.is_some();
        self.wv.images.insert(key, info);
        if known {
            // Layoutcachen nycklar inte på bildstorlekar.
            self.word.images_sized(self.docs[self.active].id);
        }
    }

    /// Utför en åtgärd på den valda bilden (`r` är bildbitens område i texten).
    fn word_image_act(&mut self, ctx: &egui::Context, act: images::Act, r: Range<usize>) {
        use images::Act;
        match act {
            Act::Align(al) => self.word_edit(ctx, |t, _| markup::set_align(t, r, al)),
            Act::Original => self.word_edit(ctx, |t, _| markup::set_image_size(t, r, None)),
            Act::Resize { w, h: None } => self.word_edit(ctx, |t, _| markup::set_image_size(t, r, Some(w))),
            Act::Resize { w, h: Some(h) } => self.word_edit(ctx, |t, _| images::set_free_size(t, r, w, h)),
            Act::Float(f) => self.word_edit(ctx, |t, _| markup::set_image_float(t, r, f)),
            Act::Place { x, y } => self.word_edit(ctx, |t, _| markup::set_image_pos(t, r, x, y)),
            Act::Move { target, after } => {
                // Ett ångra-steg; bilden förblir vald på sin nya plats.
                let mut at = None;
                self.word_edit(ctx, |t, _| match markup::move_image(t, r.clone(), target, after) {
                    Some(e) => {
                        at = Some(e.sel.start);
                        e
                    }
                    None => markup::Edit { text: t.to_string(), sel: r.clone() },
                });
                if let (Some(at), Some(doc)) = (at, self.docs.get(self.active)) {
                    let a = markup::analyze(&doc.text);
                    let idx = a.pieces.iter().filter(|pc| pc.image.is_some() && pc.range.start < at).count();
                    self.wv.img.selected = Some(idx);
                }
            }
            Act::Delete => {
                self.word_edit(ctx, |t, _| images::remove_image(t, r));
                self.wv.img.deselect();
            }
        }
    }

    /// Sidvyn: grått skrivbord, vita ark (en per sida) med text, sidhuvud/sidfot och stavningsmarkering.
    pub(crate) fn word_page(&mut self, ui: &mut Ui, p: &Palette) {
        // `KLADD_TIMING=1`: hela dokumentlägets bildruta (texten ändrad) skrivs ut, inte bara omläggningen.
        let t_frame = std::time::Instant::now();
        self.word_initial_caret(ui.ctx());
        let paper = if self.settings.white_paper { p.paper() } else { *p };
        let p = &paper;
        CentralPanel::default().frame(Frame::NONE.fill(p.desk)).show(ui, |ui| {
            self.editor_rect = ui.max_rect();
            if self.settings.white_paper && paper_differs(&paper, self.settings.dark) {
                // Markering och markör på en vit sida (de globala färgerna hör till det mörka temat).
                ui.visuals_mut().selection.bg_fill = p.selection;
                ui.visuals_mut().text_cursor.stroke.color = Color32::BLACK;
            }
            let ctx = ui.ctx().clone();
            if self.speller.is_none() {
                self.speller = Some(crate::spell::Speller::new(self.settings.spell_lang.as_deref()));
            }

            // Ctrl + rullhjul zoomar sidan.
            if ctx.input(|i| i.zoom_delta()) != 1.0 && ui.rect_contains_pointer(ui.max_rect()) {
                let zd = ctx.input(|i| i.zoom_delta());
                self.settings.word_zoom = (self.settings.word_zoom * zd).clamp(MIN_ZOOM, MAX_ZOOM);
            }

            let doc_id = self.docs[self.active].id;
            let id = editor_id(doc_id);
            let analysis = self.word.analysis(doc_id, &self.docs[self.active].text);
            // Granska: trådar, kommentarsfältets bredd och ögonblicksbild för spårade ändringar.
            let sel_rv = self.word_selection(&ctx);
            let rv = self.review_prep(&ctx, doc_id, &sel_rv);

            // Sidans mått kommer från dokumentets grundformat; zoomen anpassas så att sidan ryms.
            let avail_w = ui.available_width();
            let mut z = self.settings.word_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
            let geom1 = pages::Geom::for_sections(1.0, &analysis.defaults, &analysis.sections);
            if avail_w < geom1.max_page_w() * z + 2.0 * GAP + rv.side {
                z = ((avail_w - 2.0 * GAP - rv.side) / geom1.max_page_w()).max(0.4);
            }
            let geom = pages::Geom::for_sections(z, &analysis.defaults, &analysis.sections);
            let page_w = geom.max_page_w();
            // Textytans bredd för TextEdit (med avsnitt: från den vänstraste till den högraste textkanten).
            let text_w = geom.edit_w();
            let area_w = avail_w.max(page_w + 2.0 * GAP + rv.side);

            // Bilder: läs in och räkna ut visningsstorlek vid aktuell zoom.
            let refs = self.word.images(doc_id, &self.docs[self.active].text);
            let n_images = refs.len();
            let mut sizes: HashMap<String, Vec2> = HashMap::new();
            let prev_tables = self.word.table_view(doc_id, &self.docs[self.active].text).map(|(_, g)| g);
            // Bilderna i dokumentordning och var de står (för spaltbredden i avsnitt).
            let img_starts: Vec<usize> =
                analysis.pieces.iter().filter(|pc| pc.image.is_some()).map(|pc| pc.range.start).collect();
            for (k, img) in refs.iter().cloned().enumerate() {
                self.word_image(&ctx, &img.src);
                if let Some(Some(info)) = self.wv.images.get(&(doc_id, img.src.clone())) {
                    // Bilder är aldrig bredare än spalten de står i.
                    let sec = img_starts.get(k).map_or(0, |b| sections::index_at(&analysis.sections, *b));
                    // Förankrade bilder får vara bredare än spalten (upp till arket).
                    let mut max_w = if img.anchor.is_some() { geom1.max_page_w() } else { geom1.wrap_for(sec) };
                    // I en tabellcell: högst cellens bredd (från förra utläggningen).
                    if let (Some(gs), Some(b)) = (&prev_tables, img_starts.get(k)) {
                        let pad = grid::cell_pad(1.0) * 2.0;
                        let cell = gs.iter().filter(|t| t.region.contains(b)).find_map(|t| {
                            t.rows.iter().flat_map(|r| r.cells.iter()).find(|c| c.seg.contains(b)).map(|c| {
                                let (x0, x1) = t.cell_x(c);
                                (x1 - x0) / z - pad
                            })
                        });
                        if let Some(w) = cell.filter(|w| *w >= 16.0) {
                            max_w = max_w.min(w);
                        }
                    }
                    let size = images::display_size(info.size, &img, max_w, z);
                    sizes.entry(images::size_key(&img)).and_modify(|s| if size.x < s.x { *s = size }).or_insert(size);
                }
            }
            // Bilderna i sidhuvud och sidfot (mallens `{bild:…}`).
            let mut hf_imgs: super::headers::HfImages = HashMap::new();
            for src in crate::hf::all_image_srcs(&analysis.defaults, &analysis.sections) {
                self.word_image(&ctx, &src);
                if let Some(Some(info)) = self.wv.images.get(&(doc_id, src.clone())) {
                    hf_imgs.insert(src.clone(), (image_uri(&src, doc_id), info.size));
                }
            }
            // ```mermaid-block som diagram: ritas till raster och får visningsstorlek (aldrig bredare än spalten).
            let code_blocks = self.word.code_blocks(doc_id, &self.docs[self.active].text);
            for b in code_blocks.iter().filter(|b| crate::mermaid::is_lang(&b.lang)) {
                let text = &self.docs[self.active].text;
                let Some(key) = b.diagram_key(text) else { continue };
                if let Some((_, (w, h))) = crate::mermaid::include(&ctx, b.code(text), p.dark, 2.0) {
                    let sec = sections::index_at(&analysis.sections, b.open.start);
                    let max_w = geom1.wrap_for(sec);
                    let k = (max_w / w).min(1.0);
                    sizes.insert(key, vec2(w * k * z, h * k * z));
                }
            }
            let image_size = |src: &str| sizes.get(src).copied();
            // Textbredd för tabellkolumner och listindrag. Mäts före och utanför layout_job, så
            // ingen fonts-lås hålls när det anropas.
            let measure = |s: &str, f: FontId| -> f32 {
                ctx.fonts_mut(|fo| fo.layout_no_wrap(s.to_owned(), f, Color32::WHITE).size().x)
            };

            // Stavningskontroll: en gång per ändring, och bara för stycken som ändrats.
            let rev = self.word.rev(doc_id, &self.docs[self.active].text);
            let spell_on = self.settings.spell;
            let mut misspelled: Arc<Vec<Range<usize>>> = Arc::default();
            if spell_on {
                if let Some(sp) = self.speller.as_mut() {
                    if sp.ready() {
                        let gen_ = sp.generation();
                        let fresh = self
                            .wv
                            .spell
                            .as_ref()
                            .is_some_and(|c| c.doc_id == doc_id && c.rev == rev && c.generation == gen_);
                        if !fresh {
                            let text = &self.docs[self.active].text;
                            let mut spans: Vec<Range<usize>> = Vec::new();
                            for pc in &analysis.pieces {
                                if pc.markup
                                    || pc.code
                                    || pc.link
                                    || pc.image.is_some()
                                    || pc.rev.is_some_and(|r| r.kind == crate::review::RevKind::Del)
                                    || matches!(pc.block, Block::Code | Block::Table)
                                {
                                    continue;
                                }
                                match spans.last_mut() {
                                    Some(last) if last.end == pc.range.start => last.end = pc.range.end,
                                    _ => spans.push(pc.range.clone()),
                                }
                            }
                            let mut per_range = match self.wv.spell.take() {
                                Some(c) if c.doc_id == doc_id && c.generation == gen_ => c.per_range,
                                _ => HashMap::new(),
                            };
                            let found = sp.misspelled_cached(text, &spans, &mut per_range);
                            self.wv.spell =
                                Some(SpellCache { doc_id, rev, generation: gen_, ranges: Arc::new(found), per_range });
                        }
                        misspelled = self.wv.spell.as_ref().map(|c| c.ranges.clone()).unwrap_or_default();
                    } else if sp.loading() {
                        // Ordlistan läses in: rita om när den är klar (utan ordlista för språket väntar vi inte).
                        ctx.request_repaint_after(std::time::Duration::from_millis(120));
                    }
                }
            }

            // Grammatik och stil: bara i bakgrunden och bara för ändrade stycken (se grammar.rs).
            self.grammar_dialog(&ctx);
            let mut gmatches: Arc<Vec<crate::grammar::Match>> = Arc::default();
            if let Some(cfg) = self.grammar_config() {
                if !self.grammar.has_wake() {
                    let c = ctx.clone();
                    self.grammar.set_wake(Arc::new(move || c.request_repaint()));
                }
                gmatches = self.grammar.update(
                    &cfg,
                    doc_id,
                    rev,
                    &self.docs[self.active].text,
                    || {
                        analysis
                            .pieces
                            .iter()
                            .map(|pc| {
                                let skip = pc.markup
                                    || pc.code
                                    || pc.link
                                    || pc.list_marker
                                    || pc.object.is_some()
                                    || pc.footnote_ref.is_some()
                                    || pc.footnote_def.is_some()
                                    || pc.image.is_some()
                                    || matches!(pc.block, Block::Code | Block::Table);
                                (pc.range.clone(), !skip)
                            })
                            .collect()
                    },
                    &mut |d| ctx.request_repaint_after(d),
                );
            }

            // Markupen visas bara på markörens rader när editorn har fokus.
            let focused = ctx.memory(|m| m.has_focus(id));
            let sel_now = self.word_selection(&ctx);
            // Direkt efter öppning står markören där Kladd satte den; visa inte stycket som rå markup
            // förrän användaren flyttat den eller ändrat texten.
            let quiet = match self.wv.quiet_caret.get(&doc_id) {
                Some(r) if *r == sel_now && !self.docs[self.active].dirty => true,
                Some(_) => {
                    self.wv.quiet_caret.remove(&doc_id);
                    false
                }
                None => false,
            };
            let reveal = if focused && !quiet { tables::reveal_for_selection(&self.docs[self.active].text, sel_now.clone()) } else { 0..0 };
            let heads = self.word.headings(doc_id, &self.docs[self.active].text);
            let mut toc_click: Option<usize> = None;

            let matches = self.search_highlights();
            let scroll_to = self.scroll_to_char.take();
            // Stora dokument läggs ut stegvis; en tangent eller ett hopp kräver ett komplett galleri.
            let key_input = ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key { pressed: true, .. }
                            | egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Copy
                            | egui::Event::Ime(_)
                    )
                })
            });
            let lazy_budget = layout::lazy_budget(
                self.docs[self.active].text.len(),
                self.wv.lazy_frames,
                self.wv.lazy_boost,
                scroll_to.is_some() || key_input || self.wv.lazy_hurry,
            );
            let mut lazy_next: (bool, bool) = (false, false);
            // En vald bild tar fokus från texten (annars skulle Delete/Backspace gå dit).
            let focus = std::mem::take(&mut self.focus_editor) && self.wv.img.selected.is_none();
            let mut imgs = std::mem::take(&mut self.wv.img);
            let mut img_act: Option<images::Act> = None;
            let mut tbox_st = std::mem::take(&mut self.wv.tbox);
            let mut tbox_act: Option<super::tboxui::Change> = None;
            let mut painted: Vec<images::Painted> = Vec::new();
            let mut img_index = 0usize;
            let secondary_target = self.wv.target.clone();
            let secondary_gtarget = self.wv.gtarget.clone();
            let mut new_gtarget: Option<Option<crate::grammar::Match>> = None;
            let mut gram_act: Option<GramAct> = None;

            // Typsnitten som dokumentet använder registreras hos egui före layouten, som sedan
            // bara slår upp dem (en okänd familj kraschar egui).
            let mut fam_map: HashMap<(String, bool, bool), FontFamily> = HashMap::new();
            let needed = self.word.fonts(doc_id, &self.docs[self.active].text);
            for (name, bold, italic) in needed.iter().cloned() {
                let fam = self.doc_fonts.family(&ctx, Some(&name), bold, italic);
                fam_map.insert((name, bold, italic), fam);
            }
            let font_family = |name: Option<&str>, bold: bool, italic: bool| -> FontFamily {
                name.and_then(|n| fam_map.get(&(n.to_owned(), bold, italic)))
                    .cloned()
                    .unwrap_or_else(|| crate::theme::doc_font(bold, italic))
            };
            let fonts_gen = self.doc_fonts.generation();

            // Autokorrigering: tecknet som skrivs den här bilden (inte när ändringar spåras).
            let ac_typed = if rv.before.is_none() && self.autocorrect_active(true) && ui.memory(|m| m.has_focus(id)) {
                crate::autocorrect_ui::typed_char(&ctx)
            } else {
                None
            };

            let doc = &mut self.docs[self.active];
            let word = &mut self.word;
            let speller = &mut self.speller;
            let mut edited = false;
            let mut spell_act: Option<SpellAct> = None;
            let mut new_target: Option<Option<SpellTarget>> = None;
            let mut table_menu: Option<bool> = None;
            let mut table_act: Option<TableOp> = None;
            let mut table_fmt_act: Option<super::tableops::FormatOp> = None;
            let mut col_resize: Option<(usize, Vec<usize>)> = None;
            let mut page_pos = (1usize, 1usize);
            let mut lazy_total: Option<usize> = None;
            let mut open_hf_dlg: Option<(bool, usize)> = None;
            let mut fn_jump: Option<usize> = None;
            let mut fn_pending = self.wv.fn_pending.take();
            let mut fn_open: Option<String> = None;
            let mut fn_open_pending = self.wv.fn_open_pending.take();
            let mut note_edit = self.wv.fn_edit.take();
            let mut note_out = super::notesui::Out::default();
            let mut rstate = std::mem::take(&mut self.wv.review);
            let mut rv_before = rv.before.clone();
            let mut pane_act: Option<super::reviewui::PaneAct> = None;
            let mut pending_track: Option<crate::review::Tracked> = None;
            let mut code_copy: Option<String> = None;

            // Frigör vår referens till analysen: annars kan `Cache::state` inte uppdatera den på plats (inkrementell
            // analys) när TextEdit lägger ut galleriet igen efter en ändring. Den hämtas om efter TextEdit.
            drop(analysis);
            ScrollArea::both().id_salt(("kladd-wscroll", doc_id, crate::panes::salt())).auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let origin = ui.cursor().min;
                // Skrivbordsytans vänsterkant för arken (de centreras om de är olika breda).
                let page_left = origin.x + (area_w - page_w - rv.side) / 2.0;
                let page_top = origin.y + GAP;
                let shadow_slot = ui.painter().add(Shape::Noop);
                let page_slot = ui.painter().add(Shape::Noop);
                // Styckenas rutor (skuggning och ramar) ligger över arket och under texten.
                let pbox_slot = ui.painter().add(Shape::Noop);
                // Bilder bakom texten ritas före texten (platsen fylls när bilderna är placerade).
                let behind_slot = ui.painter().add(Shape::Noop);
                let mut behind_shapes: Vec<Shape> = Vec::new();
                // Cellskuggning ligger ovanpå arket men bakom texten.
                let cell_fill_slot = ui.painter().add(Shape::Noop);
                // Sökträffarna ligger över cellskuggningen och under texten (se `matchlayer`).
                let match_slot = ui.painter().add(Shape::Noop);

                let text_rect = Rect::from_min_size(
                    pos2(page_left + geom.origin_x(), page_top + geom.top),
                    vec2(text_w, f32::INFINITY),
                );
                let params = layout::Params {
                    palette: p,
                    zoom: z,
                    reveal: reveal.clone(),
                    image_size: &image_size,
                    measure: &measure,
                    font_family: &font_family,
                    fonts_gen,
                };
                let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, wrap_width: f32| {
                    word.galley_paged_lazy(ui.ctx(), doc_id, buf.as_str(), &params, wrap_width, Some(&geom), lazy_budget)
                };
                let min_h = geom.text_h();
                // Ångra och gör om med ändringshistoriken (egui:s egen sparar en hel kopia av texten per steg).
                let range_before = TextEditState::load(&ctx, id).and_then(|s| s.cursor.char_range()).unwrap_or_default();
                // En markering över flera rader har dold markup: kom ihåg den, så att halva taggar kan
                // läggas tillbaka om markeringen ersätts (se `markup::keep_hidden_tags`).
                let hidden_sel = {
                    let r = range_before.as_sorted_char_range();
                    (r.start != r.end)
                        .then(|| (char_to_byte(&doc.text, r.start.0), char_to_byte(&doc.text, r.end.0)))
                        .and_then(|(a, b)| doc.text.get(a..b).filter(|d| d.contains('\n')).map(|d| (a, doc.text.len() - b, d.to_owned())))
                };
                let mut undone: Option<egui::text::CCursorRange> = None;
                if let Some((r, t)) = crate::undo::before_show(&ctx, id, ui.memory(|m| m.has_focus(id)), &range_before, &doc.text) {
                    doc.text = t;
                    if let Some(mut s) = TextEditState::load(&ctx, id) {
                        s.cursor.set_char_range(Some(r));
                        s.store(&ctx, id);
                    }
                    undone = Some(r);
                }
                let out = ui
                    .scope_builder(UiBuilder::new().max_rect(text_rect), |ui| {
                        TextEdit::multiline(&mut doc.text)
                            .id(id)
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_width(text_w)
                            .min_size(vec2(text_w, min_h))
                            .lock_focus(true)
                            .cursor_at_end(false)
                            .layouter(&mut layouter)
                            .show(ui)
                    })
                    .inner;

                if out.response.changed()
                    && undone.is_none()
                    && let Some((start, suffix, deleted)) = &hidden_sel
                    && let Some(fixed) = markup::keep_hidden_tags(&doc.text, *start, *suffix, deleted)
                {
                    doc.text = fixed;
                }
                crate::undo::after_show(&ctx, id, &out.cursor_range.unwrap_or(range_before), &doc.text);
                // Markera genom att dra mot kanten: rulla vidare.
                crate::dragscroll::autoscroll(ui, &out.response);
                // Som egui:s eget ångra: markören som ångra eller gör om lämnade ska synas.
                if let Some(r) = undone {
                    let c = out.galley.pos_from_cursor(r.primary).translate(out.galley_pos.to_vec2()).expand(1.5);
                    ui.scroll_to_rect(c, None);
                }
                if out.response.changed() || undone.is_some() {
                    doc.on_edited();
                    edited = true;
                    // Spåra ändringar: skrivet blir infogat och raderat blir struket.
                    if let Some((old, osel)) = rv_before.take() {
                        pending_track = crate::review::track_edit(&old, &doc.text, osel, &rv.author, &rv.date);
                    }
                }
                if focus {
                    ui.memory_mut(|m| m.request_focus(id));
                }

                let galley = out.galley.clone();
                let gpos = out.galley_pos;
                let te_rect = out.response.rect;
                // Ofullständig utläggning: platshållarna börjar vid `lazy_row`. Syns de i fönstret fylls de i först;
                // syns bara platshållare (hopp långt fram) läggs allt ut direkt.
                if let Some(front) = word.lazy_front(doc_id, &galley).map(|y| gpos.y + y) {
                    let clip = ui.clip_rect();
                    lazy_next = (clip.bottom() >= front, clip.top() >= front);
                }
                // Texten jämförs med layoutcachens kopia en gång; anropen nedan slipper jämförelsen (`layout::Seen`).
                let seen = word.seen(doc_id, doc.text.as_str());
                let text = seen.text();
                // Rubrikerna hämtades före TextEdit: har texten ändrats sedan dess gäller de inte längre.
                let heads = if edited { word.headings(doc_id, &seen) } else { heads };
                let analysis = word.analysis(doc_id, &seen);
                // Arken (med avsnitt olika stora, med spalter) från omläggningen som TextEdit just gjorde.
                let origin_y = page_top + geom.top;
                let mut boxes = word.page_boxes(doc_id, &seen);
                if boxes.is_empty() {
                    boxes = Arc::new(geom.uniform_boxes(pages::page_count(&galley, &geom)));
                }
                let total = boxes.len();
                // Spalten (vänsterkant relativt galleriet, bredd) vid en punkt i galleriet.
                let col_at = |x: f32, y: f32| -> (f32, f32) {
                    if geom.multi() { secpages::column_at(&boxes, geom.origin_x(), x, y) } else { (0.0, text_w) }
                };
                // Tabeller: kolumnkanter att dra i, pekarens träffyta och markören i cellens innehåll.
                let tview = if edited { None } else { word.table_view(doc_id, &seen) };
                let mut vtabs: Vec<VisTable> = Vec::new();
                let mut drag_preview: Option<(f32, f32, f32)> = None;
                let mut on_edge = false;
                if let Some((_, geoms)) = &tview {
                    let idx = grid::GalleyIndex::new(text, &galley);
                    let clip = ui.clip_rect();
                    let pad = grid::cell_pad(z);
                    for (ti, t) in geoms.iter().enumerate() {
                        if t.rows.is_empty() {
                            continue;
                        }
                        let first = grid::row_extent(&galley, &idx, t, 0);
                        let last = grid::row_extent(&galley, &idx, t, t.rows.len() - 1);
                        if gpos.y + last.1 < clip.top() - 4.0 || gpos.y + first.0 > clip.bottom() + 4.0 {
                            continue;
                        }
                        let exts: Vec<(f32, f32)> = (0..t.rows.len()).map(|r| grid::row_extent(&galley, &idx, t, r)).collect();
                        let (top, bottom) = (gpos.y + first.0, gpos.y + last.1);
                        for j in 1..t.cols() {
                            let x = gpos.x + t.col_x[j];
                            let strip = Rect::from_min_max(pos2(x - 3.0, top), pos2(x + 3.0, bottom));
                            let r = ui.interact(strip, Id::unique(("kladd-tblcol", doc_id, ti, j)), Sense::click_and_drag());
                            if r.hovered() || r.dragged() {
                                ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
                                on_edge = true;
                            }
                            let drag_key = Id::unique("kladd-tblcol-drag");
                            if r.drag_started() {
                                let widths: Vec<f32> = (0..t.cols()).map(|k| t.col_x[k + 1] - t.col_x[k]).collect();
                                // Där knappen trycktes ned (draget kan ha hunnit flytta pekaren före första bildrutan).
                                let x0 = ui.ctx().input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()).map_or(x, |p| p.x);
                                ui.ctx().data_mut(|d| d.insert_temp(drag_key, (t.region.start, j, widths, x0)));
                            }
                            if r.dragged() || r.drag_stopped() {
                                let st = ui.ctx().data(|d| d.get_temp::<(usize, usize, Vec<f32>, f32)>(drag_key));
                                if let (Some((region, col, widths, x0)), Some(ptr)) = (st, r.interact_pointer_pos()) {
                                    let min_w = 2.0 * pad + 12.0;
                                    let dx = (ptr.x - x0).clamp(min_w - widths[col - 1], widths[col] - min_w);
                                    if r.dragged() {
                                        drag_preview = Some((x + dx, top, bottom));
                                    }
                                    if r.drag_stopped() {
                                        let mut w = widths.clone();
                                        w[col - 1] += dx;
                                        w[col] -= dx;
                                        let w: Vec<f64> = w.iter().map(|&v| f64::from(v)).collect();
                                        col_resize = Some((region, markup::dashes_from_widths(&w)));
                                    }
                                }
                                if r.drag_stopped() {
                                    ui.ctx().data_mut(|d| d.remove::<(usize, usize, Vec<f32>, f32)>(drag_key));
                                }
                            }
                        }
                        vtabs.push(VisTable { ti, exts });
                    }
                    tables::pointer_fix(ui.ctx(), id, text, &galley, gpos, geoms, &out.response, on_edge);
                }
                if geom.multi() && !on_edge {
                    secpages::pointer_fix(ui.ctx(), id, text, &galley, gpos, &boxes, geom.origin_x(), &out.response);
                }
                // Håller markören i tabellcellens innehåll (klick på dolda pipor och utfyllnad).
                tables::fix_caret(ui.ctx(), id, text);

                // Fotnoter: skiljelinje över definitionerna som står sist (de som inte ritas längst ned på sin
                // sida); numret är en länk mellan referens och definition.
                if text.contains("[^") {
                    let notes = word.notes(doc_id, &seen);
                    let collapsed = |b: usize| notes.iter().any(|n| n.line.start <= b && b < n.line.end.max(n.line.start + 1));
                    let area = markup::footnote_area_start(text, &analysis).and_then(|s| {
                        if !collapsed(s) {
                            return Some(s);
                        }
                        analysis.pieces.iter().find(|pc| pc.block == Block::Footnote && pc.range.start > s && !collapsed(pc.range.start) && !text[pc.range.clone()].trim().is_empty()).map(|pc| pc.range.start)
                    });
                    if let Some(start) = area {
                        let r = galley.pos_from_cursor(CCursor::new(byte_to_char(text, start))).translate(gpos.to_vec2());
                        let y = (r.top() - px(z, 5.0)).round() + 0.5;
                        let (cl, cw) = col_at(r.left() - gpos.x, r.top() - gpos.y);
                        painter_line(ui, p, gpos.x + cl, y, cw / 3.0, z);
                    }
                    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|q| te_rect.contains(*q));
                    if let Some(q) = hover {
                        let ci = galley.cursor_from_pos(q - gpos).index.0;
                        if let Some((label, is_def, lr)) = markup::footnote_label_at(&analysis, char_to_byte(text, ci)) {
                            let ra = galley.pos_from_cursor(CCursor::new(byte_to_char(text, lr.start))).translate(gpos.to_vec2());
                            let rb = galley.pos_from_cursor(CCursor::new(byte_to_char(text, lr.end))).translate(gpos.to_vec2());
                            let hit = Rect::from_min_max(ra.min, rb.max).expand2(vec2(3.0, 0.0));
                            if hit.contains(q) && !is_def {
                                // Fotnoten står längst ned på sidan: klick (när raden inte visar sin markup) och
                                // dubbelklick öppnar den för redigering.
                                let on_page = notes.iter().any(|n| n.label == label);
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                let tip = if on_page { t("Redigera fotnot (dubbelklicka)") } else { t("Gå till fotnot (Ctrl+klick)") };
                                egui::Tooltip::always_open(ui.ctx().clone(), out.response.layer_id, out.response.id.with("fotnot"), egui::PopupAnchor::Pointer)
                                    .show(|ui| ui.label(tip));
                                let (ctrl, pressed, dbl) = ui.input(|i| (i.modifiers.command, i.pointer.primary_pressed(), i.pointer.button_double_clicked(egui::PointerButton::Primary)));
                                if on_page && dbl {
                                    fn_open = Some(label.clone());
                                }
                                // Ctrl+klick hoppar alltid; ett vanligt klick hoppar bara om raden inte redan visar sin markup
                                // (annars går det inte att redigera runt numret). Hoppet görs när knappen släpps.
                                if pressed && (ctrl || !overlaps(&lr, &reveal)) {
                                    if on_page {
                                        fn_open_pending = Some(label.clone());
                                    } else {
                                        fn_pending = markup::footnote_target(text, &analysis, &label, false);
                                    }
                                }
                            } else if hit.contains(q) {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                egui::Tooltip::always_open(ui.ctx().clone(), out.response.layer_id, out.response.id.with("fotnot"), egui::PopupAnchor::Pointer)
                                    .show(|ui| ui.label(t("Tillbaka till texten")));
                                let (ctrl, pressed) = ui.input(|i| (i.modifiers.command, i.pointer.primary_pressed()));
                                if pressed && (ctrl || !overlaps(&lr, &reveal)) {
                                    fn_pending = markup::footnote_target(text, &analysis, &label, true);
                                }
                            }
                        }
                    }
                }
                let (released, down) = ui.input(|i| (i.pointer.primary_released(), i.pointer.primary_down()));
                if released {
                    fn_jump = fn_pending.take();
                    if fn_open.is_none() {
                        fn_open = fn_open_pending.take();
                    }
                } else if !down {
                    fn_pending = None;
                    fn_open_pending = None;
                }

                // Kommentarsfältet till höger om sidan.
                if rv.side > 0.0 && !edited {
                    let pane_x = page_left + page_w + super::reviewui::PANE_GAP;
                    pane_act = super::reviewui::paint_pane(ui, p, &rv, &mut rstate, &galley, gpos, text, pane_x);
                }

                // Spårade stycketecken och formateringsändringar: ¶, ändringsstreck, prickad understrykning.
                if !edited {
                    super::reviewui::paint_marks(ui, p, &analysis, text, &galley, gpos, &reveal, page_left + geom.origin_x() - px(z, 12.0), &out.response);
                }

                // Ett ark per sida, med luft emellan.
                let clip = ui.clip_rect();
                let (shadows, sheets) = pages::sheet_shapes(p, &boxes, page_left, origin_y, clip);
                ui.painter().set(shadow_slot, shadows);
                ui.painter().set(page_slot, sheets);
                if !edited {
                    let pb = word.para_boxes(doc_id, &seen);
                    if !pb.1.is_empty() {
                        let vis = {
                            let lo = galley.cursor_from_pos(vec2(0.0, clip.top() - gpos.y - 300.0)).index.0;
                            let hi = galley.cursor_from_pos(vec2(0.0, clip.bottom() - gpos.y + 300.0)).index.0;
                            char_to_byte(text, lo)..char_to_byte(text, hi)
                        };
                        let env = super::pboxui::Env {
                            galley: &galley,
                            gpos: gpos.to_vec2(),
                            text,
                            boxes: &boxes,
                            col_at: &col_at,
                            zoom: z,
                            palette: p,
                            clip,
                            vis,
                        };
                        let (shp, frames) = super::pboxui::shapes_rects(&env, &pb.0, &pb.1);
                        ui.painter().set(pbox_slot, Shape::Vec(shp));
                        let tviews = super::tboxui::views(text, &galley, gpos, &frames, &col_at, &|y| boxes.get(secpages::page_index(&boxes, y)).map_or((0.0, 0.0), |b| (b.margin[3], b.margin[1])));
                        let rects: Vec<(usize, Rect)> = tviews.iter().map(|b| (b.open.start, b.rect)).collect();
                        super::tboxnav::pointer_fix(ui.ctx(), id, text, &galley, gpos, &rects, &col_at, &out.response, 6.0);
                        if !tviews.is_empty() || tbox_st.selected.is_some() {
                            let max_w = (0..geom.secs.len().max(1)).map(|i| geom.wrap_for(i)).fold(0.0, f32::max);
                            tbox_act = super::tboxui::ui(ui, &mut tbox_st, doc_id, &tviews, z, max_w, id, p);
                        }
                    }
                }
                let last_bottom = boxes[total - 1].rect(page_left, origin_y).bottom();
                ui.allocate_rect(
                    Rect::from_min_max(origin, pos2(origin.x + area_w, last_bottom.max(te_rect.bottom()) + GAP)),
                    Sense::hover(),
                );
                // Sidhuvud och sidfot (skrivskyddade här; dubbelklick öppnar redigeringsdialogen).
                let hf_font = pages::header_font(
                    z,
                    &analysis.defaults,
                    font_family(Some(analysis.defaults.font()), false, false),
                );
                let hf_fields = crate::style::Fields::new(1, total, &doc.title());
                let hf_plan = crate::hf::Plan::new(&analysis.defaults, &analysis.sections);
                let hf_pages = hf_plan.pages(&boxes.iter().map(|b| b.sec).collect::<Vec<_>>());
                for (k, b) in boxes.iter().enumerate() {
                    let sheet = b.rect(page_left, origin_y);
                    if sheet.bottom() < clip.top() || sheet.top() > clip.bottom() {
                        continue;
                    }
                    // Varje ark har sin egen storlek: sidhuvudet och sidfoten följer arkets mått.
                    let page_hf = hf_plan.page(&hf_pages, k, &hf_fields);
                    if let Some(footer) = super::headers::header_footer(ui, p, &geom.for_page(b), sheet, k, &page_hf, &analysis.defaults, hf_font.clone(), &|b, i| font_family(Some(analysis.defaults.font()), b, i), doc_id, z, &hf_imgs) {
                        open_hf_dlg = Some((footer, k));
                    }
                }
                // Sidor som ännu bara är platshållare (stegvis utläggning): en diskret markering i stället för ett tomt ark.
                if let Some(front) = word.lazy_front(doc_id, &galley).map(|y| gpos.y + y) {
                    let label = t("Läggs ut…");
                    for b in boxes.iter() {
                        let sheet = b.rect(page_left, origin_y);
                        let top = sheet.top().max(front);
                        if sheet.bottom() < clip.top() || sheet.top() > clip.bottom() || sheet.bottom() - top < 48.0 {
                            continue;
                        }
                        ui.painter().text(
                            pos2(sheet.center().x, (top + sheet.bottom()) / 2.0),
                            egui::Align2::CENTER_CENTER,
                            &label,
                            FontId::proportional(15.0 * z.max(0.6)),
                            p.page_muted.gamma_multiply(0.7),
                        );
                    }
                }
                // Fotnoterna längst ned på sina sidor.
                let page_notes = word.notes(doc_id, &seen);
                if !page_notes.is_empty() {
                    let env = super::notesui::Env {
                        palette: p,
                        zoom: z,
                        doc_id,
                        text,
                        boxes: &boxes,
                        notes: &page_notes,
                        page_left,
                        origin_y,
                        clip,
                        defaults: &analysis.defaults,
                        family: font_family(Some(analysis.defaults.font()), false, false),
                    };
                    note_out = super::notesui::show(ui, &env, &mut note_edit);
                }
                let painter = ui.painter().clone();

                // Byte -> teckenindex, framåt i en svep (bitarna ligger i ordning).
                let mut conv = ByteToChar::new(text);

                // Punkter för dolda listmarkörer, citatstreck och bilder.
                let mut bar: Option<(f32, f32, f32)> = None;
                let flush_bar = |bar: &mut Option<(f32, f32, f32)>| {
                    if let Some((y0, y1, left)) = bar.take() {
                        let x = gpos.x + left - px(z, 5.0);
                        painter.rect_filled(
                            Rect::from_min_max(pos2(x - 3.0, y0), pos2(x, y1)),
                            0.0,
                            p.page_markup,
                        );
                    }
                };
                // Bara det som syns (med marginal) behöver ritas om: sökväg via galleriets rader.
                let vis = {
                    let lo = galley.cursor_from_pos(vec2(0.0, clip.top() - gpos.y - 300.0)).index.0;
                    let hi = galley.cursor_from_pos(vec2(0.0, clip.bottom() - gpos.y + 300.0)).index.0;
                    char_to_byte(text, lo)..char_to_byte(text, hi)
                };
                let i0 = analysis.pieces.partition_point(|pc| pc.range.end <= vis.start);
                let i1 = i0 + analysis.pieces[i0..].partition_point(|pc| pc.range.start < vis.end);
                if !refs.is_empty() {
                    img_index = analysis.pieces[..i0].iter().filter(|pc| pc.image.is_some()).count();
                }
                for pc in &analysis.pieces[i0..i1] {
                    let shown = overlaps(&pc.range, &reveal);
                    // Formler: källan är dold; formeln ritas där den reserverade platsen börjar.
                    if let (Some(m), false) = (&pc.math, shown) {
                        if let Some(g) = layout::piece_math_geom(pc, &params, &analysis.defaults) {
                            let ci = conv.at(pc.range.start);
                            let r = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                            if r.bottom() >= clip.top() && r.top() <= clip.bottom() {
                                // Baslinjen: grannarnas på raden, annars radens underkant minus formelns.
                                let row = galley.rows.iter().find(|row| (row.pos.y + gpos.y - r.min.y).abs() < 0.6);
                                let base = row
                                    .and_then(|row| row.glyphs.iter().find(|gl| gl.font_height > 2.0).map(|gl| row.pos.y + gl.pos.y + gpos.y))
                                    .unwrap_or(r.max.y - g.below);
                                let size = layout::piece_font_size(pc, &params, &analysis.defaults);
                                let col = p.page_text;
                                crate::math::gui::paint(ui.ctx(), &painter, &m.src, m.display, size, pos2(r.left() - g.w, base), col);
                            }
                        }
                    }
                    // Fot- och slutnoternas nummer i dokumentets talformat: etiketten är dold, numret ritas här.
                    // Fotnotsdefinitioner med referens ritas längst ned på sidan (`notesui`); raden i flödet är dold.
                    let hoisted = pc.footnote_def.as_deref().is_some_and(|l| {
                        !markup::is_endnote_label(l) && analysis.pieces.iter().any(|q| q.footnote_ref.as_deref() == Some(l))
                    });
                    if !shown && !hoisted && (pc.footnote_ref.is_some() || pc.footnote_def.is_some()) {
                        if let Some(ov) = layout::note_label_ov(pc, &analysis, &params) {
                            let ci = conv.at(pc.range.start);
                            let r = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                            if r.bottom() >= clip.top() && r.top() <= clip.bottom() {
                                let w = (params.measure)(&ov.text, ov.font.clone());
                                painter.text(pos2(r.left() - w, r.top()), egui::Align2::LEFT_TOP, ov.text, ov.font, ov.color);
                            }
                        }
                    }
                    if pc.list_marker && pc.markup && !shown && !edited {
                        // Punkten ritas 12 pt före textens början (markören efter dold markör).
                        let ci = conv.at(pc.range.end);
                        let r = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                        if r.bottom() >= clip.top() && r.top() <= clip.bottom() {
                            let level = layout::list_level(text, pc.range.start);
                            let c = pos2(r.left() - px(z, 12.0), r.center().y + 0.5);
                            let rad = (2.6 * z).max(1.8);
                            match level {
                                0 => {
                                    painter.circle_filled(c, rad, p.page_text);
                                }
                                1 => {
                                    painter.circle_stroke(c, rad - 0.4, Stroke::new(1.2, p.page_text));
                                }
                                _ => {
                                    painter.rect_filled(Rect::from_center_size(c, Vec2::splat(rad * 1.6)), 0.0, p.page_text);
                                }
                            }
                        }
                    }
                    if pc.block == Block::Quote && !shown && pc.range.end > pc.range.start {
                        let a = conv.at(pc.range.start);
                        let last = if text[..pc.range.end].ends_with('\n') && pc.range.end - 1 > pc.range.start {
                            pc.range.end - 1
                        } else {
                            pc.range.end
                        };
                        let b = conv.at(last);
                        let ra = galley.pos_from_cursor(CCursor::new(a)).translate(gpos.to_vec2());
                        let rb = galley.pos_from_cursor(CCursor::new(b)).translate(gpos.to_vec2());
                        let (y0, y1) = (ra.top(), rb.bottom());
                        let left = col_at(ra.left() - gpos.x, ra.top() - gpos.y).0;
                        bar = match bar {
                            Some((c0, c1, l)) if y0 <= c1 + 1.0 && l == left => Some((c0, c1.max(y1), l)),
                            other => {
                                flush_bar(&mut { other });
                                Some((y0, y1, left))
                            }
                        };
                    }
                    // Linje under en titel (formatmallens `border-bottom`): ritas vid radens första bit.
                    if matches!(pc.block, Block::Title | Block::Subtitle)
                        && pc.markup
                        && (pc.range.start == 0 || text[..pc.range.start].ends_with('\n'))
                    {
                        if let Some(b) = analysis.defaults.styles.for_block(pc.block).and_then(|o| o.border_bottom) {
                            let end = pc.range.start + text[pc.range.start..].find('\n').unwrap_or(text.len() - pc.range.start);
                            let rb = galley.pos_from_cursor(CCursor::new(conv.at(end))).translate(gpos.to_vec2());
                            let (cl, cw) = col_at(rb.left() - gpos.x, rb.top() - gpos.y);
                            let y = rb.bottom() + px(z, b.space * 0.5);
                            if y >= clip.top() && y <= clip.bottom() {
                                let c = Color32::from_rgb(b.color[0], b.color[1], b.color[2]);
                                painter.hline(gpos.x + cl..=gpos.x + cl + cw, y, Stroke::new((b.width * z).max(1.0), c));
                            }
                        }
                    }
                    if pc.image.is_some() {
                        img_index += 1;
                    }
                    if let (Some(img), false) = (&pc.image, shown) {
                        if let Some(sz) = sizes.get(&images::size_key(img)) {
                            let ci = conv.at(pc.range.start);
                            let r = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                            // Flytande bild: vid textkanten, på radens höjd (raden själv har ingen höjd).
                            let side = word.float_side(doc_id, &seen, pc.range.start);
                            {
                                let uri = image_uri(&img.src, doc_id);
                                let top = side.and_then(|(_, row)| galley.rows.get(row)).map_or(r.min.y, |row| row.pos.y + gpos.y);
                                let (cl, cw) = col_at(r.left() - gpos.x, top - gpos.y);
                                let mut pos_off = None;
                                let min = match (side, img.anchor) {
                                    (Some(_), Some(an)) => {
                                        // Förankrad bild: läge mot sidan, marginalen, spalten eller stycket.
                                        let gy = top - gpos.y;
                                        let ctx = match boxes.get(secpages::page_index(&boxes, gy)) {
                                            Some(b) => {
                                                let sheet = b.rect(page_left, origin_y);
                                                PageCtx { page_w: b.w, page_h: b.h, margin: b.margin, col_left: gpos.x + cl - sheet.left(), col_w: cw }
                                            }
                                            None => PageCtx::column_only(cw),
                                        };
                                        let sheet_top = boxes.get(secpages::page_index(&boxes, gy)).map_or(top, |b| b.rect(page_left, origin_y).top());
                                        let a = an.scaled(z);
                                        let x = gpos.x + cl + a.x_in_column(sz.x, &ctx);
                                        let y = match a.y_at(sz.y, &ctx) {
                                            VAt::Para(o) => top + o,
                                            VAt::Page(py) => sheet_top + py,
                                        };
                                        // Förskjutningar (CSS-px) som ger dagens läge: för flytt med musen.
                                        let (ref_x, ref_y) = (gpos.x + cl + a.h_ref_left(&ctx), a.v_ref_top(&ctx).map_or(top, |t| sheet_top + t));
                                        pos_off = Some(((x - ref_x) / z, (y - ref_y) / z));
                                        pos2(x, y)
                                    }
                                    (Some((markup::Float::Left, _)), _) => pos2(gpos.x + cl, top),
                                    (Some((markup::Float::Right, _)), _) => pos2(gpos.x + cl + cw - sz.x, top),
                                    (None, _) => r.min,
                                };
                                let rect = Rect::from_min_size(min, *sz);
                                if rect.bottom() >= clip.top() && rect.top() <= clip.bottom() {
                                    let uv = images::crop_uv(img.crop);
                                    if img.anchor.is_some_and(|a| a.wrap == Wrap::Behind) && side.is_some() {
                                        if let Some(sh) = images::image_shape(ui.ctx(), &uri, rect, uv) {
                                            behind_shapes.push(sh);
                                        }
                                    } else {
                                        egui::Image::new(uri.clone()).uv(uv).paint_at(ui, rect);
                                    }
                                    painted.push(images::Painted {
                                        rect,
                                        align: img.align,
                                        range: pc.range.clone(),
                                        index: img_index - 1,
                                        uri,
                                        pos_off: pos_off.filter(|_| img.anchor.is_some()),
                                        crop: img.crop,
                                    });
                                }
                            }
                        }
                    }
                }
                flush_bar(&mut bar);
                ui.painter().set(behind_slot, Shape::Vec(std::mem::take(&mut behind_shapes)));

                // Innehållsförteckningar: raden är dold och har reserverat höjden; posterna
                // ritas här med sidnumren från galleriet (sidbrytningen är redan gjord, så en
                // enda passage räcker: förteckningens höjd beror bara på antalet rubriker).
                if text.contains("kladd: toc") {
                    let from = text[..vis.start].rfind('\n').map_or(0, |i| i + 1);
                    let to = text[vis.end..].find('\n').map_or(text.len(), |i| vis.end + i);
                    for (k, (line, spec)) in nav::toc_specs(&text[from..to]).into_iter().enumerate() {
                        let line = line.start + from..line.end + from;
                        if overlaps(&line, &reveal) {
                            continue;
                        }
                        let items = nav::toc_items(text, &heads, &spec);
                        let entries: Vec<&nav::Heading> = items.iter().collect();
                        let (shown, toc_h) = nav::toc_size_for(z, &analysis.defaults, entries.len());
                        let top = galley
                            .pos_from_cursor(CCursor::new(text[..line.start].chars().count()))
                            .translate(gpos.to_vec2())
                            .min;
                        let (cl, cw) = col_at(top.x - gpos.x, top.y - gpos.y);
                        let rect = Rect::from_min_size(pos2(gpos.x + cl, top.y), vec2(cw, toc_h));
                        if rect.bottom() < clip.top() || rect.top() > clip.bottom() {
                            continue;
                        }
                        let mut c2 = ByteToChar::new(text);
                        let page_nums: Vec<usize> = entries
                            .iter()
                            .take(shown)
                            .map(|h| secpages::page_index(&boxes, galley.pos_from_cursor(CCursor::new(c2.at(h.start))).min.y) + 1)
                            .collect();
                        let fam = |bold: bool| font_family(Some(analysis.defaults.font()), bold, false);
                        if let Some(b) = super::navui::paint_toc(
                            ui,
                            p,
                            z,
                            &analysis.defaults,
                            &fam,
                            rect,
                            egui::Id::unique(("kladd-toc", doc_id, k)),
                            &entries,
                            &page_nums,
                            shown,
                            spec.title(),
                        ) {
                            toc_click = Some(b);
                        }
                    }
                }

                // Markering, handtag och verktygsrad för bilder; ligger ovanpå texten.
                let max_w = (0..geom.secs.len().max(1)).map(|i| geom.wrap_for(i)).fold(0.0, f32::max);
                // Var en dragen bild skulle hamna: raden under pekaren, före eller efter beroende på
                // om pekaren står över eller under radens mitt. Bara över ett ark.
                let drop_at = |pos: egui::Pos2| -> Option<images::Drop> {
                    if !boxes.iter().any(|b| b.rect(page_left, origin_y).contains(pos)) {
                        return None;
                    }
                    let b = char_to_byte(text, galley.cursor_from_pos(pos - gpos).index.0);
                    let extent = |l: &Range<usize>| {
                        let a = galley.pos_from_cursor(CCursor::new(byte_to_char(text, l.start)));
                        let e = galley.pos_from_cursor(CCursor::new(byte_to_char(text, l.end)));
                        (a.min.y + gpos.y, e.max.y + gpos.y)
                    };
                    let raw = markup::drop_line(text, b, false);
                    let (top, bottom) = extent(&raw);
                    let after = pos.y > (top + bottom) / 2.0;
                    let line = markup::drop_line(text, b, after);
                    let (top, bottom) = if line == raw { (top, bottom) } else { extent(&line) };
                    Some(images::Drop {
                        target: if after { line.end } else { line.start },
                        after,
                        y: if after { bottom } else { top },
                        x0: gpos.x + col_at(pos.x - gpos.x, pos.y - gpos.y).0,
                        x1: gpos.x + col_at(pos.x - gpos.x, pos.y - gpos.y).0 + col_at(pos.x - gpos.x, pos.y - gpos.y).1,
                    })
                };
                img_act = images::ui(ui, &mut imgs, doc_id, &painted, n_images, (z, max_w), id, p, &drop_at);

                // Tabellrutnät: skuggning bakom texten och ramar (Words ramar, annars rutnät) ovanpå,
                // och en förhandsvisning av kolumnkanten som dras.
                let mut cell_fills: Vec<Shape> = Vec::new();
                if let Some((_, geoms)) = &tview {
                    let snap = |v: f32| (v - 0.5).round() + 0.5;
                    let sel = out.state.cursor.char_range().map(|r| (char_to_byte(text, r.primary.index.0), char_to_byte(text, r.secondary.index.0)));
                    for vt in &vtabs {
                        let t = &geoms[vt.ti];
                        let editing = focused && sel.is_some_and(|(a, b)| a.min(b) <= t.region.end && a.max(b) >= t.region.start);
                        let sh = tablepaint::paint(t, &vt.exts, gpos.to_vec2(), p, z, clip, editing);
                        cell_fills.extend(sh.fills);
                        painter.extend(sh.lines);
                    }
                    if let Some((x, y0, y1)) = drag_preview {
                        painter.line_segment([pos2(snap(x), y0), pos2(snap(x), y1)], Stroke::new(2.0, p.accent));
                    }
                }

                // Kodblockens rutor (bakom texten), språknamn och kopieringsknapp.
                let code_blocks = word.code_blocks(doc_id, &seen);
                let diagram = |b: &super::codeblock::Block| -> Option<(String, Vec2)> {
                    let size = b.diagram_key(text).and_then(|k| sizes.get(&k).copied())?;
                    let overlaps = reveal.start < b.whole().end && b.whole().start < reveal.end;
                    (!overlaps).then(|| (crate::mermaid::uri(b.code(text), p.dark, 2.0), size))
                };
                let code_out = super::codeui::paint(ui, p, z, doc_id, text, &galley, gpos, &code_blocks, &vis, clip, &col_at, &diagram);
                cell_fills.extend(code_out.fills);
                code_copy = code_out.copy;
                // Färgningen väntar på syntaxuppsättningen (läses in i bakgrunden): rita om när den finns.
                if !crate::codehl::ready() && code_blocks.iter().any(|b| !b.lang.is_empty()) {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
                }
                ui.painter().set(cell_fill_slot, cell_fills);
                // Sökträffar som lager ovanpå galleriet: de ingår inte i utläggningen, så att den kan återanvändas.
                if !matches.is_empty() {
                    let layer = super::matchlayer::build(
                        &galley,
                        text,
                        &matches,
                        gpos.to_vec2(),
                        clip.top() - gpos.y - 300.0,
                        clip.bottom() - gpos.y + 300.0,
                        p,
                    );
                    ui.painter().set(match_slot, Shape::Vec(layer.behind));
                    painter.extend(layer.over);
                }
                let caret_ci = out.state.cursor.char_range().map_or(0, |r| r.primary.index.0);
                let caret_y = galley.pos_from_cursor(CCursor::new(caret_ci)).min.y;
                page_pos = ((secpages::page_index(&boxes, caret_y) + 1).min(total), total);
                // Under stegvis utläggning är platshållarnas sidantal för ryckigt: räkna upp från det utlagda i stället.
                lazy_total = word.estimated_pages(doc_id, text.len(), &galley, &boxes);

                // Röd våglinje under felstavade ord.
                if !misspelled.is_empty() {
                    let caret_b = char_to_byte(text, caret_ci);
                    let mut conv = ByteToChar::new(text);
                    let amp = 1.2 * z.max(0.8);
                    let half = 2.0 * z.max(0.8);
                    let m0 = misspelled.partition_point(|r| r.end < vis.start);
                    for r in misspelled[m0..].iter().take_while(|r| r.start <= vis.end) {
                        if focused && r.start <= caret_b && caret_b <= r.end {
                            continue;
                        }
                        let a = conv.at(r.start);
                        let b = conv.at(r.end);
                        let ra = galley.pos_from_cursor(CCursor::new(a)).translate(gpos.to_vec2());
                        if ra.bottom() < clip.top() || ra.top() > clip.bottom() {
                            continue;
                        }
                        let rb = galley.pos_from_cursor(CCursor::new(b)).translate(gpos.to_vec2());
                        if (ra.top() - rb.top()).abs() > 1.0 {
                            continue; // ordet bryts över två rader
                        }
                        let y = ra.bottom() - 1.0 + amp;
                        let mut pts = Vec::new();
                        let mut x = ra.left();
                        let mut up = false;
                        while x < rb.left() {
                            pts.push(pos2(x, if up { y - amp } else { y + amp }));
                            x += half;
                            up = !up;
                        }
                        pts.push(pos2(rb.left(), if up { y - amp } else { y + amp }));
                        if pts.len() >= 2 {
                            painter.add(Shape::line(pts, Stroke::new(1.0, p.error)));
                        }
                    }
                }

                // Blå/bärnstensgul våglinje under grammatik- och stilträffar (inte där ordet är felstavat).
                if !gmatches.is_empty() {
                    let mut conv = ByteToChar::new(text);
                    let amp = 1.2 * z.max(0.8);
                    let half = 2.0 * z.max(0.8);
                    let g0 = gmatches.partition_point(|r| r.range.end < vis.start);
                    for m in gmatches[g0..].iter().take_while(|m| m.range.start <= vis.end) {
                        if misspelled.iter().any(|r| r.start < m.range.end && m.range.start < r.end) {
                            continue;
                        }
                        let (a, b) = (conv.at(m.range.start), conv.at(m.range.end));
                        let ra = galley.pos_from_cursor(CCursor::new(a)).translate(gpos.to_vec2());
                        if ra.bottom() < clip.top() || ra.top() > clip.bottom() {
                            continue;
                        }
                        let rb = galley.pos_from_cursor(CCursor::new(b)).translate(gpos.to_vec2());
                        if (ra.top() - rb.top()).abs() > 1.0 {
                            continue; // träffen bryts över två rader
                        }
                        let y = ra.bottom() - 1.0 + amp;
                        let mut pts = Vec::new();
                        let mut x = ra.left();
                        let mut up = false;
                        while x < rb.left() {
                            pts.push(pos2(x, if up { y - amp } else { y + amp }));
                            x += half;
                            up = !up;
                        }
                        pts.push(pos2(rb.left(), if up { y - amp } else { y + amp }));
                        if pts.len() >= 2 {
                            let col = if m.style { STYLE_COLOR } else { GRAMMAR_COLOR };
                            painter.add(Shape::line(pts, Stroke::new(1.0, col)));
                        }
                    }
                }
                // Håll muspekaren över en träff: meddelandet som verktygstips.
                if !gmatches.is_empty() && !out.response.secondary_clicked() {
                    if let Some(pos) = out.response.hover_pos() {
                        let b = char_to_byte(text, galley.cursor_from_pos(pos - gpos).index.0);
                        let hit = gmatches.iter().find(|m| m.range.start <= b && b < m.range.end);
                        if let Some(m) = hit.filter(|_| !misspelled.iter().any(|r| r.start <= b && b < r.end)) {
                            egui::Response::clone(&out.response).on_hover_ui_at_pointer(|ui| {
                                ui.set_max_width(320.0);
                                ui.label(&m.message);
                                if !m.replacements.is_empty() {
                                    ui.label(egui::RichText::new(m.replacements.join(" · ")).color(p.muted));
                                }
                            });
                        }
                    }
                }

                // Högerklick på ett felstavat ord.
                if out.response.secondary_clicked() {
                    let mut gfound = None;
                    if let Some(pos) = ui.ctx().pointer_interact_pos() {
                        let b = char_to_byte(text, galley.cursor_from_pos(pos - gpos).index.0);
                        if !misspelled.iter().any(|r| r.start <= b && b < r.end) {
                            gfound = gmatches.iter().find(|m| m.range.start <= b && b < m.range.end).cloned();
                        }
                    }
                    new_gtarget = Some(gfound);
                    let mut found = None;
                    if let Some(pos) = ui.ctx().pointer_interact_pos() {
                        let ci = galley.cursor_from_pos(pos - gpos).index.0;
                        let b = char_to_byte(text, ci);
                        if let Some(r) = misspelled.iter().find(|r| r.start <= b && b < r.end) {
                            let word = text[r.clone()].to_owned();
                            let suggestions = speller.as_ref().map(|s| s.suggest(&word)).unwrap_or_default();
                            found = Some(SpellTarget { range: r.clone(), word, suggestions });
                        }
                    }
                    new_target = Some(found);
                    let geoms = tview.as_ref().map(|v| v.1.clone()).unwrap_or_default();
                    table_menu = Some(tables::on_secondary_click(ui.ctx(), id, text, ui.ctx().pointer_interact_pos().map(|pos| tables::byte_at(text, &galley, &geoms, pos - gpos))));
                }
                let target = match &new_target {
                    Some(t) => t.clone(),
                    None => secondary_target.clone(),
                };
                let gtarget = match &new_gtarget {
                    Some(t) => t.clone(),
                    None => secondary_gtarget.clone(),
                };
                let in_table_menu = table_menu.unwrap_or_else(|| tables::menu_open(ui.ctx()));
                if target.is_some() || in_table_menu || gtarget.is_some() {
                    out.response.context_menu(|ui| {
                        ui.set_min_width(210.0);
                        ui.set_max_width(260.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if let Some(tg) = &target {
                            if tg.suggestions.is_empty() {
                                ui.add_enabled(false, egui::Label::new(t("Inga förslag")));
                            }
                            for s in tg.suggestions.iter().take(6) {
                                if menu_item(ui, p, s, "", None, true) {
                                    spell_act = Some(SpellAct::Replace(tg.range.clone(), s.clone()));
                                }
                            }
                            menu_divider(ui, p);
                            if menu_item(ui, p, t("Ignorera alla"), "", None, true) {
                                spell_act = Some(SpellAct::Ignore(tg.word.clone()));
                            }
                            if menu_item(ui, p, t("Lägg till i ordlistan"), "", None, true) {
                                spell_act = Some(SpellAct::Add(tg.word.clone()));
                            }
                            if in_table_menu {
                                menu_divider(ui, p);
                            }
                        }
                        if let (Some(m), None) = (&gtarget, &target) {
                            ui.add(egui::Label::new(egui::RichText::new(&m.message).color(p.text)).wrap());
                            ui.add_space(4.0);
                            for s in m.replacements.iter().take(5) {
                                if menu_item(ui, p, s, "", None, true) {
                                    gram_act = Some(GramAct::Replace(m.range.clone(), s.clone()));
                                }
                            }
                            menu_divider(ui, p);
                            if menu_item(ui, p, t("Ignorera"), "", None, true) {
                                gram_act = Some(GramAct::Ignore(m.clone()));
                            }
                            if menu_item(ui, p, t("Ignorera regeln"), "", None, true) {
                                gram_act = Some(GramAct::IgnoreRule(m.rule_id.clone()));
                            }
                            if in_table_menu {
                                menu_divider(ui, p);
                            }
                        }
                        if in_table_menu {
                            table_act = tables::menu_items(ui, p);
                            table_fmt_act = tables::format_menu_items(ui, p);
                        }
                    });
                }

                if let Some(ci) = scroll_to {
                    let r = galley.pos_from_cursor(CCursor::new(ci)).translate(gpos.to_vec2());
                    ui.scroll_to_rect(r.expand2(vec2(80.0, 60.0)), Some(Align::Center));
                }
            });

            if let Some(code) = code_copy {
                ctx.copy_text(code);
                self.notify(&ctx, t("Koden kopierades"), false);
            }
            self.wv.pages = page_pos;
            if edited && crate::timing::enabled() {
                crate::timing::mark(&format!("dokumentläge, bildruta med ändring: {:.1} ms", t_frame.elapsed().as_secs_f64() * 1000.0));
            }
            if self.word.partial(doc_id) {
                self.wv.lazy_frames = self.wv.lazy_frames.saturating_add(1);
                (self.wv.lazy_boost, self.wv.lazy_hurry) = lazy_next;
                self.wv.lazy_pct = Some((self.word.progress(doc_id) * 100.0) as u32);
                self.wv.lazy_total = lazy_total;
                ctx.request_repaint();
            } else {
                self.wv.lazy_frames = 0;
                (self.wv.lazy_boost, self.wv.lazy_hurry) = (false, false);
                self.wv.lazy_pct = None;
            }
            self.wv.fn_pending = fn_pending;
            self.wv.fn_open_pending = fn_open_pending;
            self.wv.fn_edit = note_edit;
            self.word_notes_after(&ctx, fn_open, note_out);
            self.wv.review = rstate;
            if let Some(t) = pending_track {
                self.review_apply_tracked(&ctx, t);
            }
            if let Some(a) = pane_act {
                self.review_pane_act(&ctx, a);
            }
            self.review_name_window(&ctx);
            if let Some(b) = toc_click {
                self.goto_byte(&ctx, b);
            }
            let img_range = imgs.range.clone();
            self.wv.img = imgs;
            self.wv.tbox = tbox_st;
            if let Some(c) = tbox_act {
                self.word_edit(&ctx, |t, sel| match super::tboxui::apply(t, &c) {
                    Some(text) => {
                        // Markören i eller före rutan hamnar före rutan (text före den ändras inte) eller i rutans första stycke.
                        let close = t[c.open.end..].find(crate::docx_tbox::CLOSE).map_or(t.len(), |i| i + c.open.end);
                        let at = if sel.start < c.open.start {
                            sel.start
                        } else if sel.start >= close {
                            (sel.start + text.len()).saturating_sub(t.len())
                        } else {
                            let e = text[c.open.start..].find("-->").map_or(c.open.start, |i| c.open.start + i + 3);
                            e + text[e..].chars().take_while(|c| *c == '\n').count()
                        };
                        markup::Edit { text, sel: at..at }
                    }
                    None => markup::Edit { text: t.to_string(), sel },
                });
            }
            if let (Some(act), Some(r)) = (img_act, img_range) {
                self.word_image_act(&ctx, act, r);
            }
            if let Some((footer, page)) = open_hf_dlg {
                self.open_header_dialog(footer, page);
            }
            if let Some(t) = new_target {
                self.wv.target = t;
            }
            if let Some(t) = new_gtarget {
                self.wv.gtarget = t;
            }
            match gram_act {
                Some(GramAct::Replace(r, s)) => {
                    self.word_edit(&ctx, |t, _| {
                        let mut text = String::with_capacity(t.len() + s.len());
                        text.push_str(&t[..r.start]);
                        text.push_str(&s);
                        text.push_str(&t[r.end..]);
                        let end = r.start + s.len();
                        markup::Edit { text, sel: end..end }
                    });
                }
                Some(GramAct::Ignore(m)) => self.grammar.ignore_match(&m),
                Some(GramAct::IgnoreRule(id)) => self.grammar.ignore_rule(&id),
                None => {}
            }
            if edited {
                self.find.current = None;
                self.word_renumber_footnotes(&ctx);
            }
            if let Some(b) = fn_jump {
                self.goto_byte(&ctx, b);
            }
            if let Some(op) = table_act {
                self.word_table_op(&ctx, op);
            }
            if let Some(op) = table_fmt_act {
                self.word_table_format(&ctx, op);
            }
            if let Some((at, dashes)) = col_resize {
                self.word_edit(&ctx, |t, s| markup::table_set_widths(t, at, s, &dashes));
            }
            if let (true, Some(c)) = (edited, ac_typed) {
                self.autocorrect_after_edit(&ctx, c);
            }
            match spell_act {
                Some(SpellAct::Replace(r, s)) => {
                    self.word_edit(&ctx, |t, _| {
                        let mut text = String::with_capacity(t.len() + s.len());
                        text.push_str(&t[..r.start]);
                        text.push_str(&s);
                        text.push_str(&t[r.end..]);
                        let end = r.start + s.len();
                        markup::Edit { text, sel: end..end }
                    });
                }
                Some(SpellAct::Ignore(w)) => {
                    if let Some(sp) = self.speller.as_mut() {
                        sp.ignore_all(&w);
                    }
                }
                Some(SpellAct::Add(w)) => {
                    if let Some(sp) = self.speller.as_mut() {
                        sp.add_to_dictionary(&w);
                    }
                }
                None => {}
            }
        });
    }

    /// Statusradens högra del i dokumentläget (läggs ut från höger till vänster).
    pub(crate) fn word_status(&mut self, ui: &mut Ui, p: &Palette, font: &FontId) {
        let Some(doc) = self.docs.get(self.active) else { return };
        // Ordräkningen går igenom hela texten: görs bara när texten ändrats, inte i varje bildruta.
        let key = (doc.id, doc.text.len(), layout::fast_hash(&doc.text));
        let words = match self.wv.words {
            Some((k, w)) if k == key => w,
            _ => {
                let analysis = self.word.analysis(doc.id, &doc.text);
                let w = markup::count(&doc.text, &analysis).0;
                self.wv.words = Some((key, w));
                w
            }
        };
        let (cur, total) = self.wv.pages;
        let zoom_pct = (self.settings.word_zoom * 100.0).round() as i32;
        let label = |ui: &mut Ui, s: String| {
            ui.label(egui::RichText::new(s).font(font.clone()).color(p.muted));
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            label(ui, format!("{zoom_pct} %"));
            let mut gram_toggle = false;
            if let Some(sp) = self.speller.as_mut() {
                let finished = sp.poll_download();
                let busy = sp.downloading().map(str::to_owned);
                if busy.is_some() {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                }
                let langs: Vec<(String, String)> =
                    sp.languages().iter().map(|l| (l.code.clone(), l.name.clone())).collect();
                let name = match (&busy, sp.lang()) {
                    (Some(n), _) => tf!("Hämtar {n}…", n = n),
                    (None, Some(l)) => l.name.clone(),
                    (None, None) => t("Ingen ordlista").to_owned(),
                };
                let hint = if langs.is_empty() {
                    t("Ingen ordlista för stavningskontroll är installerad – klicka för att hämta en")
                } else {
                    t("Språk för stavningskontroll")
                };
                let btn = status_button(ui, p, &name, hint);
                let current = sp.lang().map(|l| l.code.clone());
                let mut pick: Option<String> = None;
                let mut fetch: Option<String> = None;
                let mut spell = self.settings.spell;
                let gram_on = self.settings.grammar;
                Popup::menu(&btn).align(RectAlign::TOP_END).gap(6.0).width(260.0).show(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if !langs.is_empty() {
                        if menu_item(ui, p, t("Stavningskontroll"), "", Some(spell), true) {
                            spell = !spell;
                        }
                        menu_divider(ui, p);
                        for (code, name) in &langs {
                            if menu_item(ui, p, name, "", Some(current.as_deref() == Some(code.as_str())), true) {
                                pick = Some(code.clone());
                            }
                        }
                        menu_divider(ui, p);
                    }
                    let missing: Vec<&crate::spell::Download> =
                        crate::spell::DOWNLOADS.iter().filter(|d| !langs.iter().any(|(c, _)| c == d.code)).collect();
                    if let Some(n) = &busy {
                        ui.label(egui::RichText::new(tf!("Hämtar {n}…", n = n)).font(font.clone()).color(p.muted));
                    } else if !missing.is_empty() {
                        if !langs.is_empty() {
                            ui.label(egui::RichText::new(t("Hämta fler språk…")).font(font.clone()).color(p.muted));
                        }
                        for d in missing {
                            let label =
                                if d.code == "sv_SE" { t("Hämta svensk ordlista").to_owned() } else { tf!("Hämta {name}", name = t(d.name)) };
                            if menu_item(ui, p, &label, "", None, true) {
                                fetch = Some(d.code.to_owned());
                            }
                        }
                    }
                    menu_divider(ui, p);
                    if menu_item(ui, p, t("Grammatik"), "", Some(gram_on), true) {
                        gram_toggle = true;
                    }
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(t(crate::spell::LICENSE_NOTE)).font(font.clone()).color(p.muted))
                            .wrap(),
                    );
                });
                self.settings.spell = spell;
                if let Some(code) = pick {
                    sp.set_lang(&code);
                    self.settings.spell_lang = Some(code);
                }
                if let Some(code) = fetch {
                    sp.start_download(&code);
                }
                if let Some(res) = finished {
                    let ctx = ui.ctx().clone();
                    match res {
                        Ok(n) => {
                            if let Some(c) = self.speller.as_ref().and_then(|s| s.lang()).map(|l| l.code.clone()) {
                                self.settings.spell_lang = Some(c);
                            }
                            self.settings.spell = true;
                            self.notify(&ctx, tf!("Ordlistan {n} är hämtad", n = n), false);
                        }
                        Err(e) => self.notify(&ctx, tf!("Kunde inte hämta ordlistan: {e}", e = e), true),
                    }
                }
            }
            if gram_toggle {
                self.grammar_toggle();
            }
            label(ui, if words == 1 { t("1 ord").to_owned() } else { tf!("{words} ord", words = words) });
            {
                let st = self.grammar.status().clone();
                let (text, hint) = if !self.settings.grammar {
                    (t("Grammatik: av").to_owned(), t("Slå på grammatik- och stilkontroll (LanguageTool)").to_owned())
                } else if let Some(e) = &st.error {
                    (t("Grammatik: fel").to_owned(), tf!("Grammatikkontrollen misslyckades: {e}", e = e))
                } else if st.pending && st.count == 0 {
                    (t("Grammatik: kontrollerar…").to_owned(), t("Grammatik och stil").to_owned())
                } else {
                    (tf!("Grammatik: {n}", n = st.count), t("Grammatik och stil: inställningar").to_owned())
                };
                if status_button(ui, p, &text, &hint).clicked() {
                    self.open_grammar_dialog(false);
                }
            }
            match self.wv.lazy_pct {
                Some(pct) => match self.wv.lazy_total {
                    Some(total) => label(ui, tf!("Sida {cur} av ca {total} (lägger ut dokumentet: {pct} %)", cur = cur.min(total), total = total, pct = pct)),
                    None => label(ui, tf!("Sida {cur} (lägger ut dokumentet: {pct} %)", cur = cur, pct = pct)),
                },
                None => label(ui, tf!("Sida {cur} av {total}", cur = cur, total = total)),
            }
        });
    }
}

/// Byteoffset till teckenindex, effektivt för stigande offset.
/// En tabell som syns: index i `table_view` och överkant/nederkant för varje rad.
struct VisTable {
    ti: usize,
    exts: Vec<(f32, f32)>,
}

struct ByteToChar<'a> {
    text: &'a str,
    b: usize,
    c: usize,
}

impl<'a> ByteToChar<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, b: 0, c: 0 }
    }

    fn at(&mut self, b: usize) -> usize {
        // Ett läge från före en ändring i samma bildruta (stavnings- och grammatikträffar, eller rubriker när TextEdit
        // ångrar själv) kan hamna mitt i ett tecken: aldrig mitt i ett tecken.
        let mut b = b.min(self.text.len());
        while !self.text.is_char_boundary(b) {
            b -= 1;
        }
        if b < self.b {
            self.b = 0;
            self.c = 0;
        }
        self.c += self.text[self.b..b].chars().count();
        self.b = b;
        self.c
    }
}

/// Fotnotsskiljelinjen: en tunn linje, en tredjedels textbredd lång.
fn painter_line(ui: &Ui, p: &Palette, x: f32, y: f32, len: f32, z: f32) {
    ui.painter().hline(x..=x + len, y, Stroke::new(z.max(1.0), p.page_text.gamma_multiply(0.7)));
}

fn image_uri(src: &str, doc_id: u64) -> String {
    format!("bytes://kladd-doc/{doc_id}/{}", src.replace(' ', "%20"))
}

#[cfg(test)]
mod tests {
    use super::step_size;

    #[test]
    fn size_steps_follow_the_list() {
        assert_eq!(step_size(11.0, 1), 12.0);
        assert_eq!(step_size(10.0, 1), 10.5);
        assert_eq!(step_size(11.0, -1), 10.5);
        assert_eq!(step_size(8.0, -1), 8.0);
        assert_eq!(step_size(72.0, 1), 82.0);
        assert_eq!(step_size(13.0, 1), 14.0);
    }
}

/// Är sidan vit trots mörkt tema?
fn paper_differs(p: &Palette, dark_theme: bool) -> bool {
    dark_theme && !p.dark
}

/// Byteposition för första riktiga stycket: efter inledande `<!-- kladd: … -->`-rader och tomma rader.
pub(crate) fn content_start(text: &str) -> usize {
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if t.is_empty() || (t.starts_with("<!-- kladd:") && t.ends_with("-->")) {
            pos += line.len();
        } else {
            break;
        }
    }
    pos.min(text.len())
}

#[cfg(test)]
mod initial_caret_tests {
    #[test]
    fn caret_skips_defaults_line() {
        let t = "<!-- kladd: font-family: \"Calibri\" -->\n\n# Titel\n";
        assert_eq!(&t[super::content_start(t)..], "# Titel\n");
        assert_eq!(super::content_start("Text"), 0);
        assert_eq!(super::content_start(""), 0);
    }
}
