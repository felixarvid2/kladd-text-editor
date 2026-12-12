//! Villkorsstyrda cellformat. Områden kan omfatta hela kolumner. Beräkna
//! gränserna först när en cell visas och gå bara igenom lagrade värden.
use super::{
    Pos, Sheet,
    package::bounds,
    styles::{Format, resolve},
};
use crate::pptx::model::Theme;
use egui::Color32;
use roxmltree::Node;
use std::sync::{Arc, OnceLock};

pub(super) struct Rule {
    areas: Arc<[(Pos, Pos)]>,
    effect: Effect,
    priority: u32,
}

enum Effect {
    Compare { id: usize, op: String, first: f64, second: Option<f64> },
    Scale { limits: Vec<Limit>, colors: Vec<Color32>, hide_value: bool, points: OnceLock<Vec<f64>> },
}

enum Limit {
    Min,
    Max,
    Value(f64),
    Percent(f64),
    Percentile(f64),
}

impl Limit {
    fn read(n: Node<'_, '_>) -> Option<Self> {
        let v = || n.attribute("val")?.parse::<f64>().ok().filter(|v| v.is_finite());
        Some(match n.attribute("type")? {
            "min" | "autoMin" => Self::Min,
            "max" | "autoMax" => Self::Max,
            "num" => Self::Value(v()?),
            "percent" => Self::Percent(v()?.clamp(0., 100.) / 100.),
            "percentile" => Self::Percentile(v()?.clamp(0., 100.) / 100.),
            _ => return None,
        })
    }

    fn eval(&self, values: &[f64]) -> f64 {
        let last = values.len() - 1;
        match *self {
            Self::Min => values[0],
            Self::Max => values[last],
            Self::Value(v) => v,
            Self::Percent(t) => values[0] + (values[last] - values[0]) * t,
            Self::Percentile(t) => {
                let idx = last as f64 * t;
                let a = values[idx.floor() as usize];
                a + (values[idx.ceil() as usize] - a) * idx.fract()
            }
        }
    }
}

impl Effect {
    fn read(rule: Node<'_, '_>, theme: &Theme) -> Option<Self> {
        let kind = rule.attribute("type")?;
        if kind == "cellIs" {
            let mut nums =
                rule.children().filter(|n| n.has_tag_name("formula")).map(|n| n.text()?.trim().parse::<f64>().ok());
            return Some(Self::Compare {
                id: rule.attribute("dxfId")?.parse().ok()?,
                op: rule.attribute("operator")?.into(),
                first: nums.next()??,
                second: nums.next().flatten(),
            });
        }
        if !matches!(kind, "colorScale" | "dataBar") {
            return None;
        }
        let node = rule.children().find(|n| n.has_tag_name(kind))?;
        let limits = node.children().filter(|n| n.has_tag_name("cfvo")).map(Limit::read).collect::<Option<Vec<_>>>()?;
        let colors = node
            .children()
            .filter(|n| n.has_tag_name("color"))
            .map(|n| resolve(n, theme))
            .collect::<Option<Vec<_>>>()?;
        match (kind, limits.len(), colors.len()) {
            ("colorScale", 2, 2) | ("colorScale", 3, 3) | ("dataBar", 2, 1) => Some(Self::Scale {
                limits,
                colors,
                hide_value: matches!(node.attribute("showValue"), Some("0" | "false")),
                points: OnceLock::new(),
            }),
            _ => None,
        }
    }
}

fn fraction(n: f64, start: f64, end: f64) -> f32 {
    if end <= start {
        return 0.;
    }
    ((n - start) / (end - start)).clamp(0., 1.) as f32
}

impl Rule {
    pub fn read(root: Node<'_, '_>, theme: &Theme) -> Vec<Self> {
        let mut rules = vec![];
        for block in root.children().filter(|n| n.has_tag_name("conditionalFormatting")) {
            let Some(refs) = block.attribute("sqref") else { continue };
            let areas: Arc<[_]> = refs.split_whitespace().filter_map(bounds).collect();
            for rule in block.children().filter(|n| n.has_tag_name("cfRule")) {
                if let Some(effect) = Effect::read(rule, theme) {
                    rules.push(Self {
                        areas: areas.clone(),
                        effect,
                        priority: rule.attribute("priority").and_then(|v| v.parse().ok()).unwrap_or(u32::MAX),
                    });
                }
            }
        }
        rules.sort_by_key(|r| r.priority);
        rules
    }

    fn contains(&self, (r, c): Pos) -> bool {
        self.areas.iter().any(|&((y, x), (yy, xx))| (y..=yy).contains(&r) && (x..=xx).contains(&c))
    }

    pub fn invalidate(&mut self, pos: Pos) {
        if self.contains(pos)
            && let Effect::Scale { points, .. } = &mut self.effect
        {
            points.take();
        }
    }

    fn points(&self, sheet: &Sheet, limits: &[Limit]) -> Vec<f64> {
        let Some(first) = self.areas.iter().map(|area| area.0).min() else { return vec![] };
        let Some(last) = self.areas.iter().map(|area| area.1).max() else { return vec![] };
        if first > last {
            return vec![];
        }
        let keys = sheet
            .cells
            .range(first..=last)
            .map(|(&p, _)| p)
            .filter(|p| !sheet.edits.contains_key(p))
            .chain(sheet.edits.range(first..=last).map(|(&p, _)| p));
        let numbers =
            keys.filter(|&p| self.contains(p)).filter_map(|p| sheet.numeric(p, false)).filter(|n| n.is_finite());
        Self::thresholds(numbers, limits)
    }

    fn thresholds(mut numbers: impl Iterator<Item = f64>, limits: &[Limit]) -> Vec<f64> {
        // Bara percentiler kräver sortering. Min/max och procent behöver två tal.
        let Some(first) = numbers.next() else { return vec![] };
        let values = if limits.iter().any(|l| matches!(l, Limit::Percentile(_))) {
            let mut values: Vec<_> = std::iter::once(first).chain(numbers).collect();
            values.sort_unstable_by(f64::total_cmp);
            values
        } else {
            let (lo, hi) = numbers.fold((first, first), |(lo, hi), n| (lo.min(n), hi.max(n)));
            vec![lo, hi]
        };
        limits.iter().map(|limit| limit.eval(&values)).collect()
    }

    pub fn apply(&self, sheet: &Sheet, pos: Pos, n: f64, formats: &[Format], f: &mut Format) -> bool {
        if !self.contains(pos) {
            return false;
        }
        match &self.effect {
            Effect::Compare { id, op, first, second } => {
                let matched = match op.as_str() {
                    "lessThan" => n < *first,
                    "lessThanOrEqual" => n <= *first,
                    "greaterThan" => n > *first,
                    "greaterThanOrEqual" => n >= *first,
                    "equal" => n == *first,
                    "notEqual" => n != *first,
                    "between" | "notBetween" => second.is_some_and(|b| (*first..=b).contains(&n) == (op == "between")),
                    _ => false,
                };
                if !matched {
                    return false;
                }
                let Some(d) = formats.get(*id) else { return false };
                f.overlay(d);
            }
            Effect::Scale { limits, colors, points, hide_value } => {
                let p = points.get_or_init(|| self.points(sheet, limits));
                if p.is_empty() {
                    return false;
                }
                if colors.len() == 1 {
                    let (lo, hi) = (p[0].min(0.), p[1].max(0.));
                    f.bar = Some((fraction(0., lo, hi), fraction(n, lo, hi), colors[0], *hide_value));
                } else {
                    let i = usize::from(p.len() == 3 && n > p[1]);
                    let t = fraction(n, p[i], p[i + 1]);
                    let (a, b) = (colors[i].to_array(), colors[i + 1].to_array());
                    let mix = |j: usize| (a[j] as f32 * (1. - t) + b[j] as f32 * t).round() as u8;
                    f.fill = Some(Color32::from_rgb(mix(0), mix(1), mix(2)));
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_limits_keep_percent_and_percentile_distinct() {
        let values = [5., 100., -10., 3., 1.];
        assert_eq!(
            Rule::thresholds(values.into_iter(), &[Limit::Min, Limit::Percent(0.5), Limit::Max]),
            [-10., 45., 100.]
        );
        assert_eq!(Rule::thresholds(values.into_iter(), &[Limit::Percentile(0.5), Limit::Percentile(0.75)]), [3., 5.]);
        assert!(Rule::thresholds(std::iter::empty(), &[Limit::Min]).is_empty());
    }
}
