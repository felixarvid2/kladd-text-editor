//! Mått i bildpunkter vid 96 dpi. Både rutnät, mus och diagram använder samma axlar.
//! Spara en brytpunkt per storleksbyte, även för områden med dolda rader.
use super::{COLS, Pos, ROWS, package::bounds, position};
use egui::{Rect, Vec2, pos2, vec2};
use roxmltree::Node;
use std::collections::BTreeMap;

struct Run {
    first: u32,
    start: f32,
    size: f32,
}
pub(super) struct Axis(Vec<Run>);

impl Axis {
    fn new(default: f32, mut changes: BTreeMap<u32, f32>) -> Self {
        changes.entry(0).or_insert(default);
        let mut runs: Vec<Run> = vec![];
        for (first, size) in changes {
            let start = if let Some(last) = runs.last() {
                if last.size == size {
                    continue;
                }
                last.start + (first - last.first) as f32 * last.size
            } else {
                0.0
            };
            runs.push(Run { first, start, size });
        }
        Self(runs)
    }
    pub fn offset(&self, i: u32) -> f32 {
        let run = &self.0[self.0.partition_point(|s| s.first <= i) - 1];
        run.start + (i - run.first) as f32 * run.size
    }
    pub fn index(&self, px: f32) -> u32 {
        let px = px.max(0.0);
        let run = &self.0[self.0.partition_point(|s| s.start <= px) - 1];
        run.first.saturating_add(((px - run.start) / run.size) as u32)
    }
    pub fn visible(&self, min: f32, max: f32, end: u32) -> Vec<u32> {
        let mut out = vec![];
        let mut i = self.index(min);
        while i < end && self.offset(i) < max {
            let next = self.offset(i + 1);
            if next > self.offset(i) {
                out.push(i);
            }
            i = (i + 1).max(self.index(next));
        }
        out
    }
    pub fn skip_hidden(&self, i: u32, back: bool, limit: u32) -> u32 {
        if self.offset(i) != self.offset(i + 1) {
            return i;
        }
        if back && self.offset(i) > 0.0 {
            self.index(self.offset(i) - 1.0)
        } else {
            self.index(self.offset(i)).min(limit - 1)
        }
    }
}

pub(super) struct Layout {
    pub rows: Axis,
    pub cols: Axis,
    pub merges: Vec<(Pos, Pos)>,
    pub grid: bool,
    pub styles: BTreeMap<Pos, usize>,
    row_styles: BTreeMap<u32, usize>,
    col_styles: BTreeMap<u32, usize>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            rows: Axis::new(29., BTreeMap::new()),
            cols: Axis::new(150., BTreeMap::new()),
            grid: true,
            styles: Default::default(),
            merges: vec![],
            row_styles: Default::default(),
            col_styles: Default::default(),
        }
    }
}

fn length(n: Node<'_, '_>, key: &str) -> Option<f32> {
    n.attribute(key)?.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.)
}

fn width(chars: f32) -> f32 {
    (chars * 7.).round().clamp(8., 1800.)
}
fn height(points: f32) -> f32 {
    (points * 4. / 3.).round().clamp(8., 550.)
}
fn yes(node: Node<'_, '_>, key: &str) -> bool {
    matches!(node.attribute(key), Some("1" | "true"))
}

impl Layout {
    pub fn read(root: Node<'_, '_>) -> Self {
        let mut layout = Self::default();
        let fmt = root.children().find(|n| n.has_tag_name("sheetFormatPr"));
        let w = fmt.and_then(|n| length(n, "defaultColWidth")).map_or(64., width);
        let h = fmt.and_then(|n| length(n, "defaultRowHeight")).map_or(20., height);
        let mut rows = BTreeMap::new();
        let mut cols = BTreeMap::new();
        let mut next_row = 0;
        for node in root.descendants().filter(Node::is_element) {
            let num = |key: &str| node.attribute(key)?.parse::<u32>().ok();
            match node.tag_name().name() {
                "sheetView" => layout.grid = !matches!(node.attribute("showGridLines"), Some("false" | "0")),
                "mergeCell" => {
                    if let Some((a, b)) = node.attribute("ref").and_then(bounds)
                        && a.0 <= b.0
                        && a.1 <= b.1
                    {
                        layout.merges.push((a, b));
                    }
                }
                "col" => {
                    let (Some(first), Some(last)) = (num("min"), num("max")) else { continue };
                    if first == 0 || first > last || last > COLS {
                        continue;
                    }
                    let size = if yes(node, "hidden") { 0. } else { length(node, "width").map_or(w, width) };
                    cols.insert(first - 1, size);
                    cols.entry(last).or_insert(w);
                    if let Some(style) = num("style") {
                        layout.col_styles.insert(first - 1, style as usize);
                        layout.col_styles.entry(last).or_insert(0);
                    }
                }
                "row" => {
                    let r = num("r").and_then(|v| v.checked_sub(1)).unwrap_or(next_row);
                    if r >= ROWS {
                        continue;
                    }
                    next_row = r + 1;
                    let size = if yes(node, "hidden") { 0. } else { length(node, "ht").map_or(h, height) };
                    if size != h {
                        rows.insert(r, size);
                        rows.insert(r + 1, h);
                    }
                    if let Some(id) = num("s") {
                        layout.row_styles.insert(r, id as usize);
                    }
                    let mut next = 0;
                    for c in node.children().filter(|c| c.has_tag_name("c")) {
                        let pos = c.attribute("r").and_then(position).unwrap_or((r, next));
                        next = pos.1 + 1;
                        if let Some(id) = c.attribute("s").and_then(|v| v.parse().ok()) {
                            layout.styles.insert(pos, id);
                        }
                    }
                }
                _ => (),
            }
        }
        layout.cols = Axis::new(w, cols);
        layout.rows = Axis::new(h, rows);
        layout
    }

    pub fn style(&self, pos: Pos) -> usize {
        self.styles
            .get(&pos)
            .or_else(|| self.row_styles.get(&pos.0))
            .or_else(|| self.col_styles.range(..=pos.1).next_back().map(|(_, v)| v))
            .copied()
            .unwrap_or(0)
    }
    pub fn offset(&self, (r, c): Pos) -> Vec2 {
        vec2(self.cols.offset(c), self.rows.offset(r))
    }
    pub fn range(&self, start: Pos, end: Pos) -> Rect {
        Rect::from_min_max(self.offset(start).to_pos2(), pos2(self.cols.offset(end.1 + 1), self.rows.offset(end.0 + 1)))
    }
    pub fn merged(&self, (r, c): Pos) -> (Pos, Pos) {
        self.merges
            .iter()
            .copied()
            .find(|&((y, x), (yy, xx))| (y..=yy).contains(&r) && (x..=xx).contains(&c))
            .unwrap_or(((r, c), (r, c)))
    }
    pub fn step(&self, pos: Pos, dr: i32, dc: i32) -> Pos {
        let (a, b) = self.merged(pos);
        let r = if dr > 0 { b.0 } else { a.0 };
        let c = if dc > 0 { b.1 } else { a.1 };
        let r = self.rows.skip_hidden(r.saturating_add_signed(dr).min(ROWS - 1), dr < 0, ROWS);
        let c = self.cols.skip_hidden(c.saturating_add_signed(dc).min(COLS - 1), dc < 0, COLS);
        self.merged((r, c)).0
    }
}
