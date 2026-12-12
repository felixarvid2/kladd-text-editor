//! DrawingML-diagram förankrade i kalkylbladet. Uppdatera diagrammets lokala
//! datacache från cellreferenser i en kopia, aldrig i originalpaketet.
use super::{
    Sheet,
    layout::Layout,
    package::{Archive, OFFICE, paths, read},
    styles::Styles,
};
use crate::pptx::{self, edit_chart::Range, xml::Node};
use egui::{ColorImage, Rect, TextureHandle, Vec2, vec2};
use roxmltree::{Document, Node as Xml};
use std::collections::BTreeMap;

pub(super) struct Chart {
    pub rect: Rect,
    pub root: Node,
}

fn point(n: Xml<'_, '_>, layout: &Layout) -> Option<Vec2> {
    let field = |name: &str| n.children().find(|c| c.has_tag_name(name))?.text()?.trim().parse::<u32>().ok();
    let (r, c) = (field("row")?, field("col")?);
    if r >= super::ROWS || c >= super::COLS {
        return None;
    }
    Some(layout.offset((r, c)) + vec2(field("colOff").unwrap_or(0) as f32, field("rowOff").unwrap_or(0) as f32) / 9525.)
}

fn anchor(n: Xml<'_, '_>, layout: &Layout) -> Option<Rect> {
    let child = |name: &str| n.children().find(|c| c.has_tag_name(name));
    let pair = |tag: &str, x: &str, y: &str| {
        let v = child(tag)?;
        Some(vec2(v.attribute(x)?.parse::<u32>().ok()? as f32, v.attribute(y)?.parse::<u32>().ok()? as f32) / 9525.)
    };
    let start = match child("from") {
        Some(from) => point(from, layout)?,
        None => pair("pos", "x", "y")?,
    };
    let end = match child("to") {
        Some(to) => point(to, layout)?,
        None => start + pair("ext", "cx", "cy")?,
    };
    let rect = Rect::from_min_max(start.to_pos2(), end.to_pos2());
    (rect.is_positive() && rect.width() <= 16384. && rect.height() <= 16384.).then_some(rect)
}

pub(super) fn load(zip: &mut Archive<'_>, sheet: &mut Sheet, part: &str, id: &str) {
    let Ok(drawings) = paths(zip, part, "/drawing") else { return };
    let Some(drawing) = drawings.get(id) else { return };
    let Ok(xml) = read(zip, drawing) else { return };
    let Ok(doc) = Document::parse(&xml) else { return };
    let Ok(parts) = paths(zip, drawing, "/chart") else { return };
    for frame in doc.root_element().children().filter(Xml::is_element) {
        let Some(id) = frame.descendants().find(|n| n.has_tag_name("chart")).and_then(|n| n.attribute((OFFICE, "id")))
        else {
            continue;
        };
        let Some(path) = parts.get(id) else { continue };
        let Some(rect) = anchor(frame, &sheet.layout) else { continue };
        let Some(root) = read(zip, path).ok().and_then(|s| pptx::xml::parse(s.as_bytes())) else { continue };
        sheet.include((
            sheet.layout.rows.index(rect.bottom()).min(super::ROWS - 1),
            sheet.layout.cols.index(rect.right()).min(super::COLS - 1),
        ));
        sheet.charts.push(Chart { rect, root });
    }
}

// Vissa program (t.ex. openpyxl) skriver bara c:f. Andra sparar även
// c:pt-värden. Behåll cachen för externa områden och formler utan resultat.
fn refresh(n: &mut Node, sheets: &[Sheet], styles: &Styles, budget: &mut usize) {
    let cache_name = match n.name.as_str() {
        "c:numRef" => "c:numCache",
        "c:strRef" => "c:strCache",
        _ => {
            for child in &mut n.children {
                refresh(child, sheets, styles, budget);
            }
            return;
        }
    };
    let Some(range) = n.child("c:f").and_then(|f| Range::parse(&f.text)) else { return };
    let name = range.sheet_name();
    let Some(sheet) = sheets.iter().find(|s| s.name.eq_ignore_ascii_case(&name)) else { return };
    if range.r1 > super::ROWS || range.c1 > super::COLS || (range.r0 != range.r1 && range.c0 != range.c1) {
        return;
    }
    let count = (range.r1 - range.r0 + range.c1 - range.c0 + 1) as usize;
    if count > *budget {
        return;
    }
    *budget -= count;
    let mut cache = Node { name: cache_name.into(), ..Default::default() };
    if let Some(fmt) = n.path(&[cache_name, "c:formatCode"]) {
        cache.children.push(fmt.clone());
    } else if cache_name == "c:numCache"
        && let Some(code) = styles.code(sheet, (range.r0 - 1, range.c0 - 1))
    {
        // Utan sparad cache behöver även axelns t.ex. datumformat hämtas från bladet.
        cache.children.push(Node { name: "c:formatCode".into(), text: code.into(), ..Default::default() });
    }
    cache.children.push(Node {
        name: "c:ptCount".into(),
        attrs: vec![("val".into(), count.to_string())],
        ..Default::default()
    });
    for i in 0..count {
        let (c, r) = range.at(i, range.vertical());
        let pos = (r - 1, c - 1);
        let (text, _) = sheet.display(pos, false);
        if text.starts_with('=') && n.child(cache_name).is_some() {
            return;
        }
        if text.is_empty() {
            continue;
        }
        let value = if cache_name == "c:numCache" {
            sheet
                .numeric(pos, false)
                .map(|v| {
                    if styles.epoch1904 && sheet.cells.get(&pos).is_some_and(|c| c.serial.is_some()) {
                        (v + 1462.).to_string()
                    } else {
                        v.to_string()
                    }
                })
                .unwrap_or_else(|| text.to_string())
        } else {
            text.to_string()
        };
        let v = Node { name: "c:v".into(), text: value, ..Default::default() };
        cache.children.push(Node {
            name: "c:pt".into(),
            attrs: vec![("idx".into(), i.to_string())],
            children: vec![v],
            ..Default::default()
        });
    }
    n.children.retain(|c| c.name != cache_name);
    n.children.push(cache);
}

impl Chart {
    pub fn scene(&self, sheets: &[Sheet], styles: &Styles) -> Option<pptx::scene::Scene> {
        let mut root = self.root.clone();
        refresh(&mut root, sheets, styles, &mut 100_000);
        pptx::render::chart_scene(&root, &styles.theme, self.rect.width() * 0.75, self.rect.height() * 0.75)
    }
}

#[derive(Default)]
pub(super) struct Cache {
    // Bara synliga diagram behåller sina texturer. En ny revision kan även ha
    // ändrat källdata på ett annat blad.
    images: BTreeMap<usize, Option<TextureHandle>>,
    key: Option<(usize, u64, f32)>,
    pub hidden: bool,
}

impl Cache {
    pub fn covers(&self, sheet: &Sheet, pos: egui::Pos2) -> bool {
        !self.hidden
            && self
                .images
                .iter()
                .any(|(&i, image)| image.is_some() && sheet.charts.get(i).is_some_and(|chart| chart.rect.contains(pos)))
    }

    pub fn paint(
        &mut self,
        painter: &egui::Painter,
        origin: egui::Pos2,
        scale: f32,
        sheets: &[Sheet],
        active: usize,
        rev: u64,
        styles: &Styles,
    ) {
        if self.hidden {
            self.images.clear();
            return;
        }
        let pixel_scale = scale * painter.ctx().pixels_per_point();
        let key = (active, rev, pixel_scale);
        if self.key != Some(key) {
            self.images.clear();
            self.key = Some(key);
        }
        let rect =
            |chart: &Chart| Rect::from_min_size(origin + chart.rect.min.to_vec2() * scale, chart.rect.size() * scale);
        let charts = &sheets[active].charts;
        self.images.retain(|&i, _| painter.clip_rect().intersects(rect(&charts[i])));
        for (i, chart) in charts.iter().enumerate() {
            let area = rect(chart);
            if !painter.clip_rect().intersects(area) {
                continue;
            }
            let texture = self.images.entry(i).or_insert_with(|| {
                let scene = chart.scene(sheets, styles)?;
                let zoom = pixel_scale.min(2048. / chart.rect.size().max_elem());
                let size = chart.rect.size() * zoom;
                let image = pptx::raster::render(&scene, size.x.round() as u32, size.y.round() as u32)?;
                let (w, h, rgba) = pptx::raster::to_rgba(image);
                Some(painter.ctx().load_texture(
                    "excel-chart",
                    ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba),
                    egui::TextureOptions::LINEAR,
                ))
            });
            if let Some(tex) = texture {
                painter.image(
                    tex.id(),
                    area,
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    egui::Color32::WHITE,
                );
                painter.rect_stroke(
                    area,
                    0.,
                    egui::Stroke::new(1., egui::Color32::LIGHT_GRAY),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
}
