//! Excel-format hör till visningen. Formelfält och sparning använder alltid råvärdet.
use super::{Pos, Sheet, number};
use crate::{
    pptx::{chart_fmt, color, model::Theme},
    theme::{self, Palette},
};
use egui::{Align, Align2, Color32, FontId, Painter, Rect, Stroke};
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::sync::Arc;

// Ordningen i kalkylbladens färgindex skiljer sig från den i temats XML.
const THEME: [&str; 12] =
    ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];

#[derive(Default)]
pub(super) struct Styles {
    pub theme: Theme,
    pub epoch1904: bool,
    formats: Vec<Format>,
    conditional: Vec<Format>,
}

#[derive(Default, Clone)]
pub(super) struct Format {
    pub fill: Option<Color32>,
    pub bar: Option<(f32, f32, Color32, bool)>,
    pub ink: Option<Color32>,
    pub bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: Option<f32>,
    pub borders: [Option<Stroke>; 4],
    pub horizontal: Option<Align>,
    vertical: Option<Align>,
    pub wrap: bool,
    code: Option<Arc<str>>,
}

fn child<'a, 'b>(n: Node<'a, 'b>, key: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|c| c.has_tag_name(key))
}
fn flag(n: Node<'_, '_>, key: &str) -> bool {
    child(n, key).is_some_and(|tag| !matches!(tag.attribute("val"), Some("false" | "0" | "none")))
}
fn rgb(hex: &str) -> Option<Color32> {
    if !matches!(hex.len(), 6 | 8) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}
pub(super) fn resolve(n: Node<'_, '_>, theme: &Theme) -> Option<Color32> {
    let c = if let Some(hex) = n.attribute("rgb") {
        rgb(hex)?
    } else if let Some(i) = n.attribute("theme") {
        let i: usize = i.parse().ok()?;
        let key = THEME.get(i)?;
        let [r, g, b, _] = theme.colors.get(*key)?.to_u8();
        Color32::from_rgb(r, g, b)
    } else {
        let i: usize = n.attribute("indexed")?.parse().ok()?;
        let palette = [
            "000000", "FFFFFF", "FF0000", "00FF00", "0000FF", "FFFF00", "FF00FF", "00FFFF", "800000", "008000",
            "000080", "808000", "800080", "008080", "C0C0C0", "808080", "9999FF", "993366", "FFFFCC", "CCFFFF",
            "660066", "FF8080", "0066CC", "CCCCFF", "000080", "FF00FF", "FFFF00", "00FFFF", "800080", "800000",
            "008080", "0000FF", "00CCFF", "CCFFFF", "CCFFCC", "FFFF99", "99CCFF", "FF99CC", "CC99FF", "FFCC99",
            "3366FF", "33CCCC", "99CC00", "FFCC00", "FF9900", "FF6600", "666699", "969696", "003366", "339966",
            "003300", "333300", "993300", "993366", "333399", "333333",
        ];
        rgb(palette.get(if i < 8 { i } else { i - 8 })?)?
    };
    let Some(t) = n.attribute("tint").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()) else {
        return Some(c);
    };
    let (h, s, l) = color::rgb_to_hsl(c.r() as f64 / 255., c.g() as f64 / 255., c.b() as f64 / 255.);
    let t = t.clamp(-1., 1.);
    let (r, g, b) = color::hsl_to_rgb(h, s, if t < 0. { l * (1. + t) } else { l + (1. - l) * t });
    let byte = |x: f64| (x * 255.).round() as u8;
    Some(Color32::from_rgb(byte(r), byte(g), byte(b)))
}

fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 | 6 => "$#,##0;($#,##0)",
        7 | 8 => "$#,##0.00;($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        14 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "hh:mm",
        21 => "hh:mm:ss",
        22 => "yyyy-mm-dd hh:mm",
        37 | 38 => "#,##0;(#,##0)",
        39 | 40 => "#,##0.00;(#,##0.00)",
        45 => "mm:ss",
        48 => "##0.0E+0",
        _ => return None,
    })
}

impl Styles {
    pub fn complete_theme(&mut self) {
        // Arbetsböcker utan temadel kan ändå hänvisa till Office-färger.
        let office = [
            "FFFFFF", "000000", "E7E6E6", "44546A", "4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47",
            "0563C1", "954F72",
        ];
        for (name, hex) in THEME.into_iter().zip(office) {
            self.theme.colors.entry(name.to_string()).or_insert_with(|| color::Rgba::from_hex(hex).unwrap());
        }
    }

    pub fn read(&mut self, xml: &str) {
        let Ok(doc) = Document::parse(xml) else { return };
        let root = doc.root_element();
        let list = |name: &str| {
            child(root, name).into_iter().flat_map(|n| n.children().filter(Node::is_element)).collect::<Vec<_>>()
        };
        let fonts = list("fonts");
        let fills = list("fills");
        let borders = list("borders");
        let custom: HashMap<u32, Arc<str>> = list("numFmts")
            .into_iter()
            .filter_map(|n| {
                let code = n.attribute("formatCode")?;
                (code.len() <= 1024).then_some((n.attribute("numFmtId")?.parse().ok()?, Arc::from(code)))
            })
            .collect();
        let color = |n: Node<'_, '_>| resolve(n, &self.theme);
        let parse = |xf: Node<'_, '_>| {
            let mut f = Format::default();
            let id = |name: &str| xf.attribute(name).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let dxf = xf.has_tag_name("dxf");
            let font = if dxf { child(xf, "font") } else { fonts.get(id("fontId")).copied() };
            if let Some(font) = font {
                f.bold = flag(font, "b");
                f.italic = flag(font, "i");
                f.underline = flag(font, "u");
                f.strike = flag(font, "strike");
                f.ink = child(font, "color").and_then(color);
                f.size =
                    child(font, "sz").and_then(|n| n.attribute("val")?.parse::<f32>().ok()).filter(|s| s.is_finite());
            }
            let fill = if dxf { child(xf, "fill") } else { fills.get(id("fillId")).copied() };
            if let Some(pat) = fill.and_then(|n| child(n, "patternFill"))
                && !matches!(pat.attribute("patternType"), Some("none" | "gray125"))
            {
                f.fill = child(pat, "fgColor").or_else(|| child(pat, "bgColor")).and_then(color);
            }
            let border = if dxf { child(xf, "border") } else { borders.get(id("borderId")).copied() };
            if let Some(b) = border {
                f.borders = ["left", "top", "right", "bottom"].map(|edge| {
                    let side = child(b, edge)?;
                    let width = match side.attribute("style")? {
                        "none" => return None,
                        "thick" | "double" => 3.,
                        "medium" | "mediumDashed" | "mediumDashDot" => 2.,
                        _ => 1.,
                    };
                    Some(Stroke::new(width, child(side, "color").and_then(color).unwrap_or(Color32::BLACK)))
                });
            }
            if let Some(a) = child(xf, "alignment") {
                f.horizontal = match a.attribute("horizontal") {
                    Some("center" | "centerContinuous") => Some(Align::Center),
                    Some("right") => Some(Align::Max),
                    Some("left") => Some(Align::Min),
                    _ => None,
                };
                f.vertical = match a.attribute("vertical") {
                    Some("top") => Some(Align::Min),
                    Some("center") => Some(Align::Center),
                    Some("bottom") => Some(Align::Max),
                    _ => None,
                };
                f.wrap = matches!(a.attribute("wrapText"), Some("1" | "true"));
            }
            let fmt = id("numFmtId") as u32;
            f.code = custom.get(&fmt).cloned().or_else(|| builtin(fmt).map(Arc::from));
            f
        };
        self.formats = list("cellXfs").into_iter().map(parse).collect();
        self.conditional = list("dxfs").into_iter().map(parse).collect();
    }

    pub fn code(&self, sheet: &Sheet, pos: Pos) -> Option<&str> {
        self.formats.get(sheet.layout.style(pos))?.code.as_deref()
    }

    pub fn at(&self, sheet: &Sheet, pos: Pos, changed: bool) -> Format {
        let mut f = self.formats.get(sheet.layout.style(pos)).cloned().unwrap_or_default();
        if !sheet.rules.is_empty()
            && let Some(n) = sheet.numeric(pos, changed)
        {
            for rule in &sheet.rules {
                if rule.apply(sheet, pos, n, &self.conditional, &mut f) {
                    break;
                }
            }
        }
        f
    }
}

impl Sheet {
    pub fn numeric(&self, pos: Pos, changed: bool) -> Option<f64> {
        if let Some(s) = self.edits.get(&pos) {
            return number(s);
        }
        let cell = self.cells.get(&pos)?;
        if !cell.number || changed && cell.formula.is_some() {
            return None;
        }
        cell.serial.or_else(|| cell.value.parse().ok())
    }
}

impl Format {
    pub fn overlay(&mut self, d: &Self) {
        self.ink = d.ink.or(self.ink);
        self.fill = d.fill.or(self.fill);
        self.bold |= d.bold;
        self.italic |= d.italic;
        self.underline |= d.underline;
        self.strike |= d.strike;
        for (edge, over) in self.borders.iter_mut().zip(d.borders) {
            *edge = over.or(*edge);
        }
    }

    pub fn text(&self, sheet: &Sheet, pos: Pos, changed: bool, epoch1904: bool) -> String {
        let (raw, right) = sheet.display(pos, changed);
        let swedish = crate::i18n::lang() == crate::i18n::Lang::Sv;
        if right
            && let Some(code) = self.code.as_deref()
            && !matches!(code, "General" | "@")
            && let Some(n) = sheet.numeric(pos, changed)
            && n.abs() < 1e12
        {
            return chart_fmt::format_cell(n, code, swedish, epoch1904);
        }
        if right && swedish && raw.contains('.') {
            return raw.replace('.', ",");
        }
        raw.chars().take(4096).collect()
    }

    pub fn paint(&self, painter: &Painter, rect: Rect, p: &Palette, size: f32, text: String, right: bool) {
        if let Some(fill) = self.fill {
            painter.rect_filled(rect, 0., fill);
        }
        let [tl, tr, br, bl] = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
        for (edge, stroke) in [[tl, bl], [tl, tr], [tr, br], [bl, br]].into_iter().zip(self.borders) {
            if let Some(mut s) = stroke {
                if p.dark && self.fill.is_none() && s.color == Color32::BLACK {
                    s.color = p.text;
                }
                painter.line_segment(edge, s);
            }
        }
        if let Some((start, end, color, hide_value)) = self.bar {
            let inner = rect.shrink(2.);
            if inner.is_positive() {
                let x = |v| inner.left() + v * inner.width();
                let bar = Rect::from_two_pos(egui::pos2(x(start), inner.top()), egui::pos2(x(end), inner.bottom()));
                painter.rect_filled(bar, 0., color.gamma_multiply(0.55));
            }
            if hide_value {
                return;
            }
        }
        if text.is_empty() {
            return;
        }
        let fg = match (self.ink, self.fill) {
            (Some(Color32::BLACK), None) if p.dark => p.text,
            (Some(c), _) => c,
            (None, Some(_)) => Color32::BLACK,
            _ => p.text,
        };
        let font = FontId::new(
            size * (self.size.unwrap_or(11.) / 11.).clamp(0.45, 7.),
            theme::doc_font(self.bold, self.italic),
        );
        let inner = rect.shrink2(egui::vec2(3., 1.));
        if !inner.is_positive() {
            return;
        }
        let painter = painter.with_clip_rect(rect.shrink(1.));
        let galley = if self.wrap {
            painter.layout(text, font, fg, inner.width())
        } else {
            painter.layout_no_wrap(text, font, fg)
        };
        let align = Align2([
            self.horizontal.unwrap_or(if right { Align::Max } else { Align::Min }),
            self.vertical.unwrap_or(Align::Center),
        ]);
        let bounds = align.align_size_within_rect(galley.size(), inner);
        painter.galley(bounds.min, galley, fg);
        if self.underline {
            painter.hline(bounds.x_range(), bounds.bottom() - 1., Stroke::new(1., fg));
        }
        if self.strike {
            painter.hline(bounds.x_range(), bounds.center().y, Stroke::new(1., fg));
        }
    }
}
