//! WordArt: förvrängd text (`a:bodyPr/a:prstTxWarp`) och 3D-text (`a:bodyPr/a:scene3d` + `a:sp3d`).
//!
//! **Förvrängning.** De 41 förinställda förvrängningarna läses ur ECMA-376:s
//! `presetTextWarpDefinitions.xml` (`geom/`, oförändrad; Ecmas upphovsrättsnotis i `geom/NOTICE.md`) och
//! utvärderas med samma formelmotor som formerna (`geom::evaluate`) i textrutans storlek, med bodyPr:ns
//! egna justeringar (`a:prstTxWarp/a:avLst`). Glyfernas konturer (i textrutans koordinater) delas upp i korta
//! linjestycken och flyttas punkt för punkt:
//! - **Två banor eller fler** (`textWave1`, `textInflate`, `textArchUpPour` …): första banan är textens
//!   övre kant och sista den nedre. Textens omslutande rektangel fyller hela höljet: en punkt med andelarna
//!   (u, v) i rektangeln hamnar på u av den övre banans längd, och v av vägen ned till samma andel av den
//!   nedre banan (som PowerPoint, där WordArt-text sträcks ut till förvrängningens form).
//! - **En bana** (`textArchUp`, `textCircle` …): textens baslinje följer banan (u av banans längd), och
//!   höjden över baslinjen läggs ut längs banans normal.
//!
//! Glyferna blir fyllda banor (med textens färg och kontur); den ursprungliga glyfkörningen står kvar men
//! osynlig, så att sökningen och PDF:ens textlager har texten. `textNoShape` och `textPlain` utan
//! justering ändrar ingenting.
//!
//! **3D-text:** `a:scene3d`/`a:sp3d` på textens `bodyPr` ger samma fasning, kontur och kamera som former
//! (`bevel.rs`) på glyferna: texten ritas i ett eget lager med effekterna.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::geom;
use super::render::{Builder, Frame};
use super::scene::{Affine, Cmd, Item, Paint, Path, Stroke};
use super::xml::{self, Node};

const WARPS_XML: &[u8] = include_bytes!("geom/presetTextWarpDefinitions.xml");

fn warps() -> &'static HashMap<String, Node> {
    static W: OnceLock<HashMap<String, Node>> = OnceLock::new();
    W.get_or_init(|| {
        let mut m = HashMap::new();
        if let Some(root) = xml::parse(WARPS_XML) {
            for c in root.children {
                m.insert(c.local().to_owned(), c);
            }
        }
        m
    })
}

/// En bana som polylinje med kumulativ längd (för att hitta en punkt på en viss andel av längden).
#[derive(Clone, Debug)]
pub struct Poly {
    pts: Vec<(f32, f32)>,
    acc: Vec<f32>,
}

impl Poly {
    fn new(pts: Vec<(f32, f32)>) -> Option<Poly> {
        if pts.len() < 2 {
            return None;
        }
        let mut acc = Vec::with_capacity(pts.len());
        let mut s = 0.0;
        acc.push(0.0);
        for w in pts.windows(2) {
            s += ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
            acc.push(s);
        }
        (s > 1e-3).then_some(Poly { pts, acc })
    }

    fn len(&self) -> f32 {
        *self.acc.last().unwrap_or(&0.0)
    }

    /// Punkten och enhetstangenten vid andelen `u` (0..1, utanför förlängs linjärt) av längden.
    pub fn at(&self, u: f32) -> ((f32, f32), (f32, f32)) {
        let d = u * self.len();
        let n = self.pts.len();
        let i = match self.acc.binary_search_by(|a| a.partial_cmp(&d).unwrap_or(std::cmp::Ordering::Less)) {
            Ok(i) => i.min(n - 2),
            Err(i) => i.saturating_sub(1).min(n - 2),
        };
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = (self.acc[i + 1] - self.acc[i]).max(1e-6);
        let t = (d - self.acc[i]) / seg;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = (dx * dx + dy * dy).sqrt().max(1e-6);
        ((a.0 + dx * t, a.1 + dy * t), (dx / l, dy / l))
    }
}

/// Plattar ut en bana till polylinjer (en per delbana), kurvor i `n` steg.
fn flatten(p: &Path, n: usize) -> Vec<Vec<(f32, f32)>> {
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut cur: Vec<(f32, f32)> = Vec::new();
    let mut last = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    for c in &p.cmds {
        match *c {
            Cmd::Move(x, y) => {
                if cur.len() > 1 {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
                cur.push((x, y));
                last = (x, y);
                start = (x, y);
            }
            Cmd::Line(x, y) => {
                cur.push((x, y));
                last = (x, y);
            }
            Cmd::Quad(x1, y1, x, y) => {
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    let m = 1.0 - t;
                    cur.push((m * m * last.0 + 2.0 * m * t * x1 + t * t * x, m * m * last.1 + 2.0 * m * t * y1 + t * t * y));
                }
                last = (x, y);
            }
            Cmd::Cubic(x1, y1, x2, y2, x, y) => {
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    let m = 1.0 - t;
                    let (a, b, c2, d) = (m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t);
                    cur.push((a * last.0 + b * x1 + c2 * x2 + d * x, a * last.1 + b * y1 + c2 * y2 + d * y));
                }
                last = (x, y);
            }
            Cmd::Close => {
                if cur.len() > 1 {
                    cur.push(start);
                    out.push(std::mem::take(&mut cur));
                }
                last = start;
            }
        }
    }
    if cur.len() > 1 {
        out.push(cur);
    }
    out
}

/// Förvrängningen som en avbildning av punkter i textrutan.
pub struct Warp {
    paths: Vec<Poly>,
    /// En bana med rutans mitt "nedanför" bokstäverna: texten hänger från banan.
    hang: bool,
    /// Textens omslutande rektangel (x0, y0, x1, y1).
    bounds: (f32, f32, f32, f32),
}

impl Warp {
    /// Förvrängningen `name` i en ruta `w`×`h` med justeringarna `adjust` (`a:avLst`), för text med
    /// den omslutande rektangeln `bounds`. `None` för okända namn och förvrängningar utan banor.
    pub fn new(name: &str, adjust: Option<&Node>, w: f32, h: f32, bounds: (f32, f32, f32, f32)) -> Option<Warp> {
        if name == "textNoShape" {
            return None;
        }
        let def = warps().get(name)?;
        let g = geom::evaluate(def, adjust, w as f64, h as f64);
        let paths: Vec<Poly> = g.paths.iter().filter_map(|sp| flatten(&sp.path, 24).into_iter().next()).filter_map(Poly::new).collect();
        if paths.is_empty() || bounds.2 - bounds.0 < 1e-3 || bounds.3 - bounds.1 < 1e-3 {
            return None;
        }
        // Ligger rutans mitt på bokstävernas undersida av banans mittpunkt?
        let hang = paths.len() == 1 && {
            let (p, (tx, ty)) = paths[0].at(0.5);
            let (cx, cy) = (w / 2.0 - p.0, h / 2.0 - p.1);
            cx * ty - cy * tx < 0.0
        };
        Some(Warp { paths, hang, bounds })
    }

    /// Punkten (x, y) i textrutan efter förvrängningen.
    pub fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let (x0, y0, x1, y1) = self.bounds;
        let u = (x - x0) / (x1 - x0);
        if self.paths.len() >= 2 {
            // Fler än två banor (`textButton`, `textDeflateInflate` …): höljet går stegvis från bana till
            // bana uppifrån och ned.
            let n = self.paths.len() - 1;
            let v = ((y - y0) / (y1 - y0)) * n as f32;
            let k = (v.floor().max(0.0) as usize).min(n - 1);
            let v = v - k as f32;
            let (t, _) = self.paths[k].at(u);
            let (b, _) = self.paths[k + 1].at(u);
            (t.0 + (b.0 - t.0) * v, t.1 + (b.1 - t.1) * v)
        } else {
            // Längs banan, med texten på den sida där rutans mitt är: banan i överkant (`textArchUp`) är
            // textens överkant och bokstäverna hänger inåt, banan i nederkant (`textArchDown`) är baslinjen.
            let (p, (tx, ty)) = self.paths[0].at(u);
            let up = (ty, -tx);
            if self.hang {
                let d = y - y0;
                (p.0 - up.0 * d, p.1 - up.1 * d)
            } else {
                let d = y1 - y;
                (p.0 + up.0 * d, p.1 + up.1 * d)
            }
        }
    }

    /// En bana efter förvrängningen (långa linjer delas upp så att de böjs med).
    pub fn map_path(&self, p: &Path) -> Path {
        let step = ((self.bounds.2 - self.bounds.0).max(self.bounds.3 - self.bounds.1) / 120.0).max(0.2);
        let mut out = Path::default();
        for poly in flatten(p, 8) {
            let mut first = true;
            for w in poly.windows(2) {
                let (a, b) = (w[0], w[1]);
                if first {
                    let (x, y) = self.map(a.0, a.1);
                    out.move_to(x, y);
                    first = false;
                }
                let l = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
                let n = ((l / step).ceil() as usize).clamp(1, 64);
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    let (x, y) = self.map(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                    out.line_to(x, y);
                }
            }
            if !first {
                out.close();
            }
        }
        out
    }
}

/// Glyfkörningens konturer i bildens koordinater.
fn run_outline(g: &super::scene::GlyphRun) -> Path {
    super::raster::glyph_path(g).transformed(&g.t)
}

fn bounds_of(paths: &[Path]) -> Option<(f32, f32, f32, f32)> {
    paths.iter().filter_map(|p| p.bounds()).fold(None, |acc, b| {
        Some(match acc {
            None => b,
            Some(a) => (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)),
        })
    })
}

/// Förvränger och ger 3D åt texten som `place_text` lade till från `start` (kroken i `render.rs`).
/// `bodies` är `a:bodyPr` i arvskedjan, `f` formens ram och `rect` textrutan (l, t, r, b) i formens
/// koordinater; `box_t` avbildar textrutans koordinater (0..b−t) på bilden.
pub fn apply(b: &mut Builder<'_>, bodies: &[&Node], f: &Frame, rect: (f32, f32, f32, f32), box_t: &Affine, start: usize) {
    if start >= b.scene.items.len() {
        return;
    }
    // Förvrängningen.
    let warp_node = bodies.iter().find_map(|n| n.child("a:prstTxWarp"));
    if let Some(wn) = warp_node {
        let name = wn.attr("prst").unwrap_or("textNoShape");
        if let Some(inv) = box_t.invert() {
            let (w, h) = ((rect.2 - rect.0).max(1.0), (rect.3 - rect.1).max(1.0));
            let local: Vec<Option<Path>> = b.scene.items[start..].iter().map(|it| if let Item::Glyphs(g) = it { Some(run_outline(g).transformed(&inv)) } else { None }).collect();
            let all: Vec<Path> = local.iter().flatten().cloned().collect();
            if let Some(bounds) = bounds_of(&all) {
                if let Some(warp) = Warp::new(name, wn.child("a:avLst"), w, h, bounds) {
                    let mut out: Vec<Item> = Vec::with_capacity(b.scene.items.len() - start);
                    let old: Vec<Item> = b.scene.items.drain(start..).collect();
                    for (it, lp) in old.into_iter().zip(local) {
                        match (it, lp) {
                            (Item::Glyphs(mut g), Some(lp)) => {
                                let path = warp.map_path(&lp).transformed(box_t);
                                out.push(Item::Fill { path: path.clone(), paint: g.paint.clone(), even_odd: false });
                                if g.fake_bold {
                                    out.push(Item::Stroke { path: path.clone(), stroke: Stroke { paint: g.paint.clone(), width: g.size * 0.04, dash: Vec::new(), cap: super::scene::Cap::Round, join: super::scene::Join::Round } });
                                }
                                if let Some(st) = g.outline.take() {
                                    out.push(Item::Stroke { path, stroke: st });
                                }
                                // Texten finns kvar osynlig (sökning, PDF:ens textlager).
                                g.paint = Paint::Solid(super::color::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
                                out.push(Item::Glyphs(g));
                            }
                            (Item::Fill { path, paint, even_odd }, _) => {
                                // Understrykning, markering: förvrängs med texten.
                                let lp = path.transformed(&inv);
                                out.push(Item::Fill { path: warp.map_path(&lp).transformed(box_t), paint, even_odd });
                            }
                            (other, _) => out.push(other),
                        }
                    }
                    b.scene.items.extend(out);
                }
            }
        }
    }
    // 3D-text.
    let scene3d = bodies.iter().find_map(|n| n.child("a:scene3d"));
    let sp3d = bodies.iter().find_map(|n| n.child("a:sp3d"));
    if sp3d.is_some() {
        let base = b.scene.items[start..].iter().find_map(|it| match it {
            Item::Glyphs(g) => Some(g.paint.average()).filter(|c| c.a > 0.0),
            Item::Fill { paint, .. } => Some(paint.average()),
            _ => None,
        });
        let effects = super::bevel::effects_for(&b.sheets, scene3d, sp3d, f, true, base, None);
        b.wrap_effects(start, effects);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alla_forvrangningar_har_banor() {
        let names: Vec<&String> = warps().keys().collect();
        // 40 i filen; `textNoShape` (ingen förvrängning) finns inte där.
        assert_eq!(names.len(), 40, "{names:?}");
        assert!(Warp::new("textNoShape", None, 200.0, 100.0, (0.0, 0.0, 200.0, 100.0)).is_none());
        for name in warps().keys() {
            let w = Warp::new(name, None, 200.0, 100.0, (0.0, 0.0, 200.0, 100.0)).unwrap_or_else(|| panic!("{name}"));
            // Mittpunkten hamnar inom (eller nära) rutan.
            let (x, y) = w.map(100.0, 50.0);
            assert!((-60.0..260.0).contains(&x) && (-60.0..160.0).contains(&y), "{name}: {x} {y}");
        }
    }

    #[test]
    fn holjen_och_baslinjer() {
        // textPlain utan justering: identiteten (övre kanten överst, nedre nederst).
        let w = Warp::new("textPlain", None, 200.0, 100.0, (0.0, 0.0, 200.0, 100.0)).unwrap();
        for (x, y) in [(0.0, 0.0), (100.0, 50.0), (200.0, 100.0), (50.0, 80.0)] {
            let (a, b) = w.map(x, y);
            assert!((a - x).abs() < 1.0 && (b - y).abs() < 1.0, "({x},{y}) → ({a},{b})");
        }
        // textInflate: mitten pöser ut uppåt och nedåt jämfört med kanterna.
        let w = Warp::new("textInflate", None, 200.0, 100.0, (0.0, 0.0, 200.0, 100.0)).unwrap();
        let (_, top_mid) = w.map(100.0, 0.0);
        let (_, top_edge) = w.map(0.0, 0.0);
        assert!(top_mid < top_edge - 5.0, "{top_mid} {top_edge}");
        // textArchUp: en bana i överkant; textens överkant följer bågen (mitten högst, kanterna lägre) och
        // bokstäverna hänger inåt rutan.
        let w = Warp::new("textArchUp", None, 200.0, 100.0, (0.0, 0.0, 200.0, 20.0)).unwrap();
        let (_, mid) = w.map(100.0, 0.0);
        let (_, left) = w.map(0.0, 0.0);
        assert!(mid < left - 20.0, "{mid} {left}");
        assert!(mid.abs() < 1.0, "bågens topp vid rutans överkant: {mid}");
        let (_, base) = w.map(100.0, 20.0);
        assert!((base - mid - 20.0).abs() < 1.0, "{mid} {base}");
        // textArchDown: bågen i nederkant är baslinjen, bokstäverna står uppåt.
        let w = Warp::new("textArchDown", None, 200.0, 100.0, (0.0, 0.0, 200.0, 20.0)).unwrap();
        let (_, base) = w.map(100.0, 20.0);
        let (_, top) = w.map(100.0, 0.0);
        assert!((base - 100.0).abs() < 1.0 && (base - top - 20.0).abs() < 1.0, "{top} {base}");
    }

    #[test]
    fn banor_platta_ut_och_mappas() {
        let mut p = Path::default();
        p.move_to(0.0, 0.0);
        p.cubic_to(10.0, 0.0, 20.0, 10.0, 20.0, 20.0);
        p.close();
        let f = flatten(&p, 8);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].len(), 10);
        let w = Warp::new("textWave1", None, 100.0, 50.0, (0.0, 0.0, 20.0, 20.0)).unwrap();
        let m = w.map_path(&p);
        assert!(m.cmds.len() > 10 && matches!(m.cmds.last(), Some(Cmd::Close)));
    }
}

/// Prov genom hela ritvägen (egen presentation): förvrängd text och 3D-text ritas, i rastret och i PDF:en.
#[cfg(test)]
mod pipeline_tests {
    use crate::pptx::scene::Item;
    use crate::pptx::{render, Deck};

    /// En textruta med WordArt: förvrängningen `warp` (eller ingen), extra `bodyPr`-innehåll och läge.
    pub fn wordart(id: u32, x: i64, y: i64, w: i64, h: i64, text: &str, warp: Option<&str>, body_extra: &str, color: &str) -> String {
        let warp = warp.map(|w| format!(r#"<a:prstTxWarp prst="{w}"><a:avLst/></a:prstTxWarp>"#)).unwrap_or_default();
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="WordArt {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" anchor="ctr">{warp}<a:spAutoFit/>{body_extra}</a:bodyPr><a:lstStyle/><a:p><a:pPr algn="ctr"/><a:r><a:rPr lang="sv-SE" sz="4000" b="1"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:latin typeface="Arial"/></a:rPr><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    }

    pub fn fixture() -> Vec<u8> {
        let e = 12700i64;
        let mut s = String::new();
        let warps = ["textArchUp", "textWave1", "textInflate", "textChevron", "textCircle", "textSlantUp", "textDeflate", "textCanDown"];
        for (i, w) in warps.iter().enumerate() {
            let (col, row) = ((i % 4) as i64, (i / 4) as i64);
            s.push_str(&wordart(10 + i as u32, (20 + col * 175) * e, (20 + row * 150) * e, 160 * e, 120 * e, "Kladd", Some(w), "", "C0504D"));
        }
        // 3D-text: fasning framifrån och en perspektivkamera med extrudering.
        s.push_str(&wordart(30, 20 * e, 330 * e, 330 * e, 90 * e, "Fasad", None, r#"<a:scene3d><a:camera prst="orthographicFront"/><a:lightRig rig="threePt" dir="t"/></a:scene3d><a:sp3d><a:bevelT w="38100" h="25400"/></a:sp3d>"#, "4472C4"));
        s.push_str(&wordart(31, 370 * e, 330 * e, 330 * e, 90 * e, "Djup", None, r#"<a:scene3d><a:camera prst="isometricOffAxis1Right"/><a:lightRig rig="threePt" dir="t"/></a:scene3d><a:sp3d extrusionH="190500"><a:bevelT w="25400" h="12700"/><a:extrusionClr><a:srgbClr val="1F3864"/></a:extrusionClr></a:sp3d>"#, "4472C4"));
        super::super::chart_tests::deck(&s, &[])
    }

    #[test]
    fn wordart_och_3d_text_ritas() {
        let d = Deck::open(&fixture()).unwrap();
        let scene = render::slide_scene(&d, 0);
        // Varje förvrängd text: fyllda banor i textens färg och en osynlig glyfkörning (sökbar).
        let red = |i: &Item| matches!(i, Item::Fill { paint: crate::pptx::scene::Paint::Solid(c), .. } if (c.r - 0xC0 as f32 / 255.0).abs() < 0.01 && c.g < 0.4);
        assert_eq!(scene.items.iter().filter(|i| red(i)).count(), 8, "en förvrängd bana per text");
        let hidden = scene.items.iter().filter(|i| matches!(i, Item::Glyphs(g) if g.paint.average().a == 0.0 && g.text.contains("Kladd"))).count();
        assert_eq!(hidden, 8);
        assert!(crate::pptx::find::slide_text(&scene).text.matches("Kladd").count() >= 8);
        // Förvrängningen flyttar konturerna: textArchUp:s bokstäver ligger på en båge (mitten högre).
        // 3D-texten i lager med fasning och kamera.
        let effects: Vec<&Vec<crate::pptx::scene::Effect>> = scene.items.iter().filter_map(|i| if let Item::BeginEffect(e) = i { Some(e) } else { None }).collect();
        assert!(effects.iter().any(|e| e.iter().any(|x| matches!(x, crate::pptx::scene::Effect::Bevel { .. }))));
        assert!(effects.iter().any(|e| e.iter().any(|x| matches!(x, crate::pptx::scene::Effect::Camera { .. }))));
        // Rastret och PDF:en.
        let pm = crate::pptx::raster::render(&scene, 720, 540).unwrap();
        if let Some(dir) = std::env::var_os("KLADD_WARP_PNG") {
            let (w, h, rgba) = crate::pptx::raster::to_rgba(pm.clone());
            image::RgbaImage::from_raw(w, h, rgba).unwrap().save(std::path::Path::new(&dir).join("wordart.png")).unwrap();
            let _ = std::fs::write(std::path::Path::new(&dir).join("wordart.pptx"), fixture());
        }
        assert!(crate::pptx::pdf::write(&d, &[0]).is_ok());
    }

    #[test]
    fn baglinjens_bokstaver_foljer_bagen() {
        // En ruta med textArchUp: den mellersta bokstavens kontur ligger högre än de yttre.
        let e = 12700i64;
        let s = wordart(10, 100 * e, 100 * e, 300 * e, 200 * e, "ABCDE", Some("textArchUp"), "", "000000");
        let d = Deck::open(&super::super::chart_tests::deck(&s, &[])).unwrap();
        let scene = render::slide_scene(&d, 0);
        let tops: Vec<f32> = scene.items.iter().filter_map(|i| if let Item::Fill { path, .. } = i { path.bounds().map(|b| b.1) } else { None }).collect();
        // Glyferna ritas som en bana per körning; dela upp efter delbanornas läge i stället.
        let fill = scene.items.iter().find_map(|i| match i {
            Item::Fill { path, paint: crate::pptx::scene::Paint::Solid(c), .. } if c.r == 0.0 && c.a > 0.0 => Some(path.clone()),
            _ => None,
        }).expect("förvrängd text");
        let subs = super::flatten(&fill, 4);
        let ys: Vec<(f32, f32)> = subs.iter().map(|p| {
            let x = p.iter().map(|q| q.0).sum::<f32>() / p.len() as f32;
            let y = p.iter().map(|q| q.1).fold(f32::INFINITY, f32::min);
            (x, y)
        }).collect();
        let left = ys.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let right = ys.iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let mid = ys.iter().min_by(|a, b| (a.0 - (left.0 + right.0) / 2.0).abs().total_cmp(&(b.0 - (left.0 + right.0) / 2.0).abs())).unwrap();
        assert!(mid.1 < left.1 - 10.0 && mid.1 < right.1 - 10.0, "{left:?} {mid:?} {right:?} ({} banor, {tops:?})", subs.len());
    }
}
