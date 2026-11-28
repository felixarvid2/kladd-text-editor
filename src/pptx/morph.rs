//! Morph (`p159:morph`): formerna på den gamla och den nya bilden paras ihop och interpoleras.
//!
//! * `infos` läser toppnivåformerna ur bildens formträd (namn, slag, text, geometri/bildrelation, `xfrm`).
//! * `pair` paras ihop som PowerPoint: namn som börjar med `!!` bara mot samma namn, annars samma
//!   namn och samma slags objekt, därefter samma bild eller geometri och samma text. (`byWord` och
//!   `byChar` paras som `byObject`.)
//! * `Plan` ger för varje förlopp 0..1 en lista av ritsteg (`Op`): vilken sida (gamla/nya bilden),
//!   vilken form, hur den flyttas (`Affine` i punkter på bilden) och genomskinligheten. Paren flyttas,
//!   skalas och vrids från sitt gamla till sitt nya läge med mjuk början och slut (`transition::ease`)
//!   och de två renderingarna läggs över varandra; former utan par tonas ut respektive in.
//! * `Side::build` renderar en bild med ett lager per toppnivåform (och per animerat stycke, så att
//!   bildspelets animeringstillstånd gäller även här) med `anim_layers`.
//!
//! Ritstegen används både av bildspelet (`presenter.rs`, GPU-nät) och av `compose` (tiny-skia, för prov).
//! Vid förloppet 0 ger stegen exakt den gamla bilden, vid 1 exakt den nya.

use std::collections::HashMap;

#[cfg(test)]
use resvg::tiny_skia as sk;

use super::anim::{Target, UnitKind, UnitScope};
use super::anim_layers::{self, LayerKind, Rendered};
use super::inherit::{Owner, Sheets};
use super::render::{emu, slide_scene};
use super::scene::{Affine, Item, Scene, NO_CHAR};
use super::transition::{ease, MorphBy};
use super::xml::Node;
use super::Deck;

/// Slag av objekt; bara samma slag paras ihop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Shape,
    Text,
    Picture,
    Group,
    Table,
    Diagram,
    /// Diagram (`c:chart`) och annat i en grafikram.
    Other,
}

/// Läget för en form i punkter på bilden: mitt, storlek (före vridning) och vridning (grader medurs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geo {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub rot: f32,
}

/// En toppnivåform ur bildens formträd.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub id: u32,
    pub name: String,
    pub kind: ShapeKind,
    pub text: String,
    /// Bildens relationsmål (bilder) eller förinställd geometri (former); tom annars.
    pub key: String,
    /// Formens egen `a:xfrm` (saknas för platshållare som ärver läget).
    pub xfrm: Option<Geo>,
}

fn text_of(n: &Node, out: &mut String) {
    if n.name == "a:t" {
        out.push_str(&n.text);
    }
    for c in &n.children {
        text_of(c, out);
    }
}

fn geo_of(x: &Node) -> Option<Geo> {
    let (o, e) = (x.child("a:off")?, x.child("a:ext")?);
    let (w, h) = (emu(e.attr_i64("cx")?), emu(e.attr_i64("cy")?));
    let (x0, y0) = (emu(o.attr_i64("x")?), emu(o.attr_i64("y")?));
    let rot = x.attr_i64("rot").unwrap_or(0) as f32 / 60000.0;
    Some(Geo { cx: x0 + w / 2.0, cy: y0 + h / 2.0, w, h, rot })
}

/// Toppnivåformerna på bild `idx` i ritordning: samma urval som får `BeginShape` i `render::Builder::tree`
/// (med id, inte dolda).
pub fn infos(deck: &Deck, idx: usize) -> Vec<Info> {
    let sheets = Sheets::for_slide(deck, idx);
    let Some(tree) = sheets.tree(Owner::Slide) else { return Vec::new() };
    let rels = sheets.rels(Owner::Slide);
    let mut out = Vec::new();
    for c in &tree.children {
        if !matches!(c.name.as_str(), "p:sp" | "p:cxnSp" | "p:pic" | "p:grpSp" | "p:graphicFrame") {
            continue;
        }
        let Some(nv) = c.children.first().and_then(|nv| nv.child("p:cNvPr")) else { continue };
        if nv.attr_bool("hidden") == Some(true) {
            continue;
        }
        let Some(id) = nv.attr_i64("id").and_then(|i| u32::try_from(i).ok()) else { continue };
        let name = nv.attr("name").unwrap_or("").to_owned();
        let sp_pr = c.child("p:spPr");
        let (kind, xf, key) = match c.name.as_str() {
            "p:sp" => {
                let text_box = c.children.first().and_then(|nv| nv.child("p:cNvSpPr")).is_some_and(|n| n.attr_bool("txBox") == Some(true));
                let prst = sp_pr.and_then(|s| s.child("a:prstGeom")).and_then(|g| g.attr("prst")).unwrap_or("cust").to_owned();
                (if text_box { ShapeKind::Text } else { ShapeKind::Shape }, sp_pr.and_then(|s| s.child("a:xfrm")), prst)
            }
            "p:cxnSp" => (ShapeKind::Shape, sp_pr.and_then(|s| s.child("a:xfrm")), "line".to_owned()),
            "p:pic" => {
                let rid = c.path(&["p:blipFill", "a:blip"]).and_then(|b| b.attr("r:embed")).unwrap_or("");
                let target = rels.iter().find(|r| r.id == rid).map_or_else(String::new, |r| r.target.clone());
                (ShapeKind::Picture, sp_pr.and_then(|s| s.child("a:xfrm")), target)
            }
            "p:grpSp" => (ShapeKind::Group, c.child("p:grpSpPr").and_then(|s| s.child("a:xfrm")), String::new()),
            _ => {
                let uri = c.path(&["a:graphic", "a:graphicData"]).and_then(|d| d.attr("uri")).unwrap_or("");
                let kind = if uri.ends_with("/table") {
                    ShapeKind::Table
                } else if uri.ends_with("/diagram") {
                    ShapeKind::Diagram
                } else {
                    ShapeKind::Other
                };
                (kind, c.child("p:xfrm"), String::new())
            }
        };
        let mut text = String::new();
        if let Some(b) = c.child("p:txBody") {
            text_of(b, &mut text);
        }
        out.push(Info { id, name, kind, text: text.trim().to_owned(), key, xfrm: xf.and_then(geo_of) });
    }
    out
}

/// Namn som börjar med `!!` paras bara mot samma namn.
fn forced(name: &str) -> bool {
    name.starts_with("!!")
}

/// Paren: för varje form i `b` (i ordning) indexet av den form i `a` den paras med.
///
/// 1. `!!`-namn mot samma namn (och slag). 2. Samma namn och slag (flera: samma bild/geometri och text
/// först, sedan ordningen). 3. Resten av samma slag: samma bild (bilder), eller samma geometri och
/// samma text (andra former), eller bara samma text (textrutor).
pub fn pair(a: &[Info], b: &[Info]) -> Vec<Option<usize>> {
    let mut out: Vec<Option<usize>> = vec![None; b.len()];
    let mut used = vec![false; a.len()];
    let take = |out: &mut Vec<Option<usize>>, used: &mut Vec<bool>, bi: usize, cands: Vec<usize>, score: &dyn Fn(&Info, &Info) -> i32| {
        // Högst poäng, vid lika den första i ordningen.
        let best = cands.into_iter().max_by_key(|&ai| (score(&a[ai], &b[bi]), std::cmp::Reverse(ai)));
        if let Some(ai) = best {
            out[bi] = Some(ai);
            used[ai] = true;
        }
    };
    let similar = |x: &Info, y: &Info| i32::from(!x.key.is_empty() && x.key == y.key) * 2 + i32::from(x.text == y.text);
    for pass in 0..3 {
        for bi in 0..b.len() {
            if out[bi].is_some() {
                continue;
            }
            let bf = forced(&b[bi].name);
            let free = |ai: &usize| !used[*ai] && a[*ai].kind == b[bi].kind;
            let cands: Vec<usize> = match pass {
                0 | 1 => {
                    // Passet 0: `!!`-namn, pass 1: vanliga namn.
                    if (pass == 0) != bf {
                        continue;
                    }
                    (0..a.len()).filter(free).filter(|&ai| a[ai].name == b[bi].name).collect()
                }
                _ => {
                    if bf {
                        continue;
                    }
                    let (y, k) = (&b[bi], b[bi].kind);
                    (0..a.len())
                        .filter(free)
                        .filter(|&ai| {
                            let x = &a[ai];
                            !forced(&x.name)
                                && match k {
                                    ShapeKind::Picture => !y.key.is_empty() && x.key == y.key,
                                    ShapeKind::Text => !y.text.is_empty() && x.text == y.text,
                                    _ => !y.text.is_empty() && x.text == y.text && x.key == y.key,
                                }
                        })
                        .collect()
                }
            };
            take(&mut out, &mut used, bi, cands, &similar);
        }
    }
    out
}

/// En sida (den gamla eller den nya bilden) av morphen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Old,
    New,
}

/// Vilka av en forms lager ett ritsteg gäller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Whole,
    /// Formen utan texten som delats i delar (fyllning, linje, punkter).
    Rest,
    /// Del (ord eller tecken) nummer `n` av formens text.
    Unit(u32),
}

/// Ett ritsteg: lagren för `shape` (`None` = det fasta: bakgrund, mall och layout) på sidan `which`,
/// flyttade med `map` (punkter på bilden → punkter på bilden) och med genomskinligheten `alpha`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Op {
    pub which: Which,
    pub shape: Option<u32>,
    /// Vilken del av formens lager: hela formen, eller (ord för ord/tecken för tecken) formen utan text
    /// respektive en del av texten.
    pub part: Part,
    pub map: Affine,
    pub alpha: f32,
}

/// En form i planen: dess id och läge, och läget den ska flyttas till om den har ett par.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Post {
    id: u32,
    part: Part,
    from: Geo,
    to: Option<Geo>,
    /// Tonas ut/in (och följer formens flyttning) i stället för att paras med en motsvarande del.
    fade: bool,
    /// Formen på andra bilden som den paras med (sätter ihop ritordningen).
    partner: Option<u32>,
}

/// Hur formerna rör sig mellan två bilder. Den gamla bildens former ligger i sin egen ritordning och den
/// nya bildens i sin, den nya ovanpå: vid förloppet 0 ger det exakt den gamla bilden, vid 1 den nya.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Plan {
    old: Vec<Post>,
    new: Vec<Post>,
}

/// Genomskinligheterna för ett par vid den mjukade förloppet `e`: den ena sidan är alltid täckande så att
/// en oförändrad form inte blir genomskinlig på vägen; ändpunkterna är exakta.
fn pair_alpha(e: f32) -> (f32, f32) {
    ((2.0 * (1.0 - e)).min(1.0), (2.0 * e).min(1.0))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Vinkeln `b` räknad som närmaste väg från `a` (grader).
fn near(a: f32, b: f32) -> f32 {
    a + (b - a + 180.0).rem_euclid(360.0) - 180.0
}

/// Avbildningen som flyttar en rendering av en form med läget `from` till läget vid förloppet `e` mellan
/// `from` och `to`.
fn morph_map(from: &Geo, to: &Geo, e: f32) -> Affine {
    let (cx, cy) = (lerp(from.cx, to.cx, e), lerp(from.cy, to.cy, e));
    let (w, h) = (lerp(from.w, to.w, e), lerp(from.h, to.h, e));
    let rot = lerp(from.rot, near(from.rot, to.rot), e);
    let ratio = |now: f32, was: f32| if was.abs() < 1e-3 { 1.0 } else { (now / was).clamp(0.001, 1000.0) };
    let m = Affine::translate(-from.cx, -from.cy)
        .then(&Affine::rotate(-from.rot))
        .then(&Affine::scale(ratio(w, from.w), ratio(h, from.h)))
        .then(&Affine::rotate(rot))
        .then(&Affine::translate(cx, cy));
    // Ingen rörelse: exakt identitet, så att ändpunkterna inte omsamplas.
    let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
    if close(m.a, 1.0) && close(m.d, 1.0) && close(m.b, 0.0) && close(m.c, 0.0) && close(m.e, 0.0) && close(m.f, 0.0) { Affine::IDENTITY } else { m }
}

impl Plan {
    /// Planen för morph från bilden med formerna `old` till den med `new`. `*_box` ger formens
    /// omslutande rektangel (x0, y0, x1, y1) i punkter ur renderingen (används där `xfrm` saknas);
    /// former utan rektangel ritar inget och är med varken som par eller ensamma.
    pub fn new(old: &[Info], old_box: &HashMap<u32, (f32, f32, f32, f32)>, new: &[Info], new_box: &HashMap<u32, (f32, f32, f32, f32)>) -> Plan {
        let bbox_geo = |r: &(f32, f32, f32, f32)| Geo { cx: (r.0 + r.2) / 2.0, cy: (r.1 + r.3) / 2.0, w: r.2 - r.0, h: r.3 - r.1, rot: 0.0 };
        let paired = pair(old, new);
        let mut partner: Vec<Option<usize>> = vec![None; old.len()];
        for (bi, ai) in paired.iter().enumerate() {
            if let Some(ai) = ai {
                partner[*ai] = Some(bi);
            }
        }
        // Båda har eget läge: använd det (ger vridningen och formens storlek utan text och skuggor).
        let geos = |ai: usize, bi: usize| -> Option<(Geo, Geo)> {
            let (x, y) = (&old[ai], &new[bi]);
            let (ra, rb) = (old_box.get(&x.id)?, new_box.get(&y.id)?);
            Some(match (x.xfrm, y.xfrm) {
                (Some(ga), Some(gb)) => (ga, gb),
                _ => (bbox_geo(ra), bbox_geo(rb)),
            })
        };
        // Former med dubblerade id får bara en post (lagren för id:t ritas ändå alla).
        let mut seen = std::collections::HashSet::new();
        let mut plan = Plan::default();
        for (ai, x) in old.iter().enumerate() {
            let Some(ra) = old_box.get(&x.id) else { continue };
            if !seen.insert(x.id) {
                continue;
            }
            let pg = partner[ai].and_then(|bi| geos(ai, bi));
            let partner_id = partner[ai].filter(|_| pg.is_some()).map(|bi| new[bi].id);
            plan.old.push(Post { id: x.id, part: Part::Whole, from: pg.map_or_else(|| bbox_geo(ra), |g| g.0), to: pg.map(|g| g.1), fade: false, partner: partner_id });
        }
        seen.clear();
        for (bi, y) in new.iter().enumerate() {
            let Some(rb) = new_box.get(&y.id) else { continue };
            if !seen.insert(y.id) {
                continue;
            }
            let pg = paired[bi].and_then(|ai| geos(ai, bi));
            let partner_id = paired[bi].filter(|_| pg.is_some()).map(|ai| old[ai].id);
            plan.new.push(Post { id: y.id, part: Part::Whole, from: pg.map_or_else(|| bbox_geo(rb), |g| g.1), to: pg.map(|g| g.0), fade: false, partner: partner_id });
        }
        plan
    }

    /// Formernas poster som grupper (på varandra följande poster med samma id): id, partner och postintervall.
    fn groups(posts: &[Post]) -> Vec<(u32, Option<u32>, std::ops::Range<usize>)> {
        let mut out: Vec<(u32, Option<u32>, std::ops::Range<usize>)> = Vec::new();
        for (i, p) in posts.iter().enumerate() {
            match out.last_mut() {
                Some(g) if g.0 == p.id => g.2.end = i + 1,
                _ => out.push((p.id, p.partner, i..i + 1)),
            }
        }
        out
    }

    /// Ritordningen om paren ligger i samma inbördes ordning på båda bilderna: den gamla bildens former i sin
    /// ordning, med den nya bildens före- och efterföljande former insprängda, så att varje par ligger
    /// intill varandra. Då är den gamla bilden exakt den gamla vid 0 och den nya exakt den nya vid 1.
    /// (Poster i `old`/`new` per intervall.) `None` om ordningen skiljer sig.
    fn merged_order(&self) -> Option<Vec<(Which, std::ops::Range<usize>)>> {
        let (ga, gb) = (Plan::groups(&self.old), Plan::groups(&self.new));
        let pa: Vec<u32> = ga.iter().filter_map(|g| g.1).collect();
        let pb: Vec<u32> = gb.iter().filter(|g| g.1.is_some()).map(|g| g.0).collect();
        if pa != pb {
            return None;
        }
        let mut out = Vec::new();
        let mut bi = 0;
        for (_, partner, r) in &ga {
            if let Some(b) = partner {
                // Den nya bildens former före paret (de som inte paras) först.
                while bi < gb.len() && gb[bi].0 != *b {
                    out.push((Which::New, gb[bi].2.clone()));
                    bi += 1;
                }
                out.push((Which::Old, r.clone()));
                if bi < gb.len() {
                    out.push((Which::New, gb[bi].2.clone()));
                    bi += 1;
                }
            } else {
                out.push((Which::Old, r.clone()));
            }
        }
        out.extend(gb[bi..].iter().map(|g| (Which::New, g.2.clone())));
        Some(out)
    }

    /// Ritstegen vid förloppet `p` (0..1), underst först.
    pub fn ops(&self, p: f32) -> Vec<Op> {
        let p = p.clamp(0.0, 1.0);
        let e = ease(p);
        let id = Affine::IDENTITY;
        let mut ops = vec![
            Op { which: Which::Old, shape: None, part: Part::Whole, map: id, alpha: 1.0 },
            Op { which: Which::New, shape: None, part: Part::Whole, map: id, alpha: e },
        ];
        let (pa, pb) = pair_alpha(e);
        let step = |w: Which, it: &Post| -> Op {
            let (map, alpha) = match (&it.to, w) {
                (Some(to), Which::Old) => (morph_map(&it.from, to, e), if it.fade { 1.0 - e } else { pa }),
                // Från det nya läget mot det gamla, så att den hamnar på samma ställe som den gamla.
                (Some(to), Which::New) => (morph_map(&it.from, to, 1.0 - e), if it.fade { e } else { pb }),
                (None, Which::Old) => (id, 1.0 - e),
                (None, Which::New) => (id, e),
            };
            Op { which: w, shape: Some(it.id), part: it.part, map, alpha }
        };
        match self.merged_order() {
            // Samma ordning på paren i båda bilderna: formerna ritas som en och samma lista (den gamla formen
            // under den nya), så att en bakgrund som paras inte lägger sig över paren som ligger ovanför.
            Some(order) => {
                for (w, r) in order {
                    let posts = if w == Which::Old { &self.old[r] } else { &self.new[r] };
                    ops.extend(posts.iter().map(|it| step(w, it)));
                }
            }
            // Annars ligger hela den gamla bilden under hela den nya.
            None => {
                ops.extend(self.old.iter().map(|it| step(Which::Old, it)));
                ops.extend(self.new.iter().map(|it| step(Which::New, it)));
            }
        }
        ops
    }
}

/// En bild renderad för morph: lager per toppnivåform och formerna.
pub struct Side {
    pub infos: Vec<Info>,
    pub layers: Vec<Rendered>,
    /// Punkter på bilden.
    pub size: (f32, f32),
    /// Texten per del (nummer, text) för formerna som delats i delar (`build_units`).
    pub units: HashMap<u32, Vec<(u32, String)>>,
    /// Delarnas lägen (form, del).
    pub unit_geo: HashMap<(u32, u32), Geo>,
    /// Formerna som har ett lager för resten (formen utan texten).
    pub has_rest: std::collections::HashSet<u32>,
}

impl Side {
    /// Renderar bild `idx` i `width`×`height` med ett lager per toppnivåform och per mål i `targets`
    /// (bildspelets animeringsmål, så att deras tillstånd kan läggas på lagren).
    #[cfg(test)]
    pub fn build(deck: &Deck, idx: usize, targets: &[Target], width: u32, height: u32) -> Side {
        Side::build_units(deck, idx, targets, &[], width, height)
    }

    /// Som `build`, och dessutom lager per ord eller tecken för texterna i `scopes` (hela formens text).
    pub fn build_units(deck: &Deck, idx: usize, targets: &[Target], scopes: &[UnitScope], width: u32, height: u32) -> Side {
        let scene = slide_scene(deck, idx);
        let mut all: Vec<Target> = targets.to_vec();
        all.extend(scene.shape_ranges().iter().map(|(id, _)| Target { shape: *id, para: None }));
        all.sort();
        all.dedup();
        let mut split = anim_layers::split_units(&scene, &all, scopes);
        // Lagrens yta räknar textens bredd med en uppskattning som ibland blir för snäv; i en morph syns
        // lagret hela tiden, så texten får luft åt sidorna (bara ytan, inte innehållsrutan).
        for l in &mut split {
            let size = l.items.iter().filter_map(|it| if let Item::Glyphs(g) = it { Some(g.size) } else { None }).fold(0.0f32, f32::max);
            if size > 0.0 && l.kind != LayerKind::Static {
                let a = &mut l.area;
                *a = ((a.0 - size).max(0.0), (a.1 - size * 0.25).max(0.0), (a.2 + size * 2.0).min(scene.width), (a.3 + size * 0.5).min(scene.height));
            }
        }
        let (mut unit_geo, mut has_rest) = (HashMap::new(), std::collections::HashSet::new());
        for l in &split {
            let g = l.geom(scene.width, scene.height);
            let geo = Geo { cx: g.cx * scene.width, cy: g.cy * scene.height, w: g.w * scene.width, h: g.h * scene.height, rot: 0.0 };
            match l.kind {
                LayerKind::Piece { scope, unit } => {
                    unit_geo.insert((scope.shape, unit), geo);
                }
                LayerKind::Rest(scope) => {
                    has_rest.insert(scope.shape);
                }
                _ => {}
            }
        }
        let mut units = HashMap::new();
        for sc in scopes {
            if has_rest.contains(&sc.shape) {
                units.insert(sc.shape, unit_texts(&scene, sc.shape, sc.kind));
            }
        }
        let layers = anim_layers::render(&scene, &split, width, height);
        Side { infos: infos(deck, idx), layers, size: (scene.width, scene.height), units, unit_geo, has_rest }
    }

    /// Formernas omslutande rektanglar (punkter) ur lagrens innehåll.
    pub fn boxes(&self) -> HashMap<u32, (f32, f32, f32, f32)> {
        let mut m: HashMap<u32, (f32, f32, f32, f32)> = HashMap::new();
        for l in &self.layers {
            let LayerKind::Target(t) = l.kind else { continue };
            let (sw, sh) = self.size;
            let g = l.geom;
            let r = ((g.cx - g.w / 2.0) * sw, (g.cy - g.h / 2.0) * sh, (g.cx + g.w / 2.0) * sw, (g.cy + g.h / 2.0) * sh);
            let e = m.entry(t.shape).or_insert(r);
            *e = (e.0.min(r.0), e.1.min(r.1), e.2.max(r.2), e.3.max(r.3));
        }
        m
    }
}

/// Delarnas nummer och text i formens text, numrerade som `anim_layers::piece_layers` gör det för hela
/// formens text (delens nummer inom stycket, stycke efter stycke).
fn unit_texts(scene: &Scene, shape: u32, kind: UnitKind) -> Vec<(u32, String)> {
    let Some((_, range)) = scene.shape_ranges().into_iter().find(|(id, _)| *id == shape) else { return Vec::new() };
    let mut paras: Vec<Vec<(u32, char)>> = Vec::new();
    let mut open = false;
    for it in &scene.items[range] {
        match it {
            Item::Para(_) => open = false,
            Item::Glyphs(g) => {
                let base = g.glyphs.iter().filter(|gl| gl.ch != NO_CHAR).map(|gl| gl.ch).min();
                let chars: Vec<char> = g.text.chars().collect();
                for gl in &g.glyphs {
                    let key = if kind == UnitKind::Letters { gl.ch } else { gl.word };
                    if gl.ch == NO_CHAR || key == NO_CHAR {
                        continue;
                    }
                    if !open {
                        paras.push(Vec::new());
                        open = true;
                    }
                    let c = base.and_then(|b| chars.get((gl.ch - b) as usize)).copied().unwrap_or('\u{FFFD}');
                    if let Some(last) = paras.last_mut() {
                        last.push((key, c));
                    }
                }
            }
            _ => {}
        }
    }
    let mut out: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    let mut offset = 0u32;
    for list in &paras {
        for &(key, c) in list {
            out.entry(offset + key).or_default().push(c);
        }
        offset += list.iter().map(|e| e.0).max().map_or(0, |m| m + 1);
    }
    out.into_iter().collect()
}

/// Delarnas jämförelsetext: ord utan blanksteg efter, tecken som de är.
fn unit_key(text: &str, by: MorphBy) -> String {
    if by == MorphBy::Word { text.trim().to_owned() } else { text.to_owned() }
}

/// Längsta gemensamma delföljd av `a` och `b`: de index-par som hör ihop.
fn lcs(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let mut t = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i][j] = if a[i] == b[j] { t[i + 1][j + 1] + 1 } else { t[i + 1][j].max(t[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if t[i + 1][j] >= t[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Formerna som ska delas i ord eller tecken: par vars texter skiljer sig (gamla sidans, nya sidans).
pub fn unit_scopes(old: &[Info], new: &[Info], by: MorphBy) -> (Vec<UnitScope>, Vec<UnitScope>) {
    let kind = match by {
        MorphBy::Object => return (Vec::new(), Vec::new()),
        MorphBy::Word => UnitKind::Words,
        MorphBy::Char => UnitKind::Letters,
    };
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for (bi, ai) in pair(old, new).into_iter().enumerate() {
        let Some(ai) = ai else { continue };
        let (x, y) = (&old[ai], &new[bi]);
        if matches!(x.kind, ShapeKind::Shape | ShapeKind::Text) && !x.text.is_empty() && !y.text.is_empty() && x.text != y.text {
            a.push(UnitScope { shape: x.id, para: None, kind });
            b.push(UnitScope { shape: y.id, para: None, kind });
        }
    }
    (a, b)
}

/// Planen mellan två renderade sidor (hela objekt).
#[cfg(test)]
pub fn plan(old: &Side, new: &Side) -> Plan {
    plan_by(old, new, MorphBy::Object)
}

/// Planen mellan två sidor; med `by` ord eller tecken flyttas de delar av paren texter som finns på båda
/// bilderna till sina nya platser, medan nya tonas in och borttagna ut. (Sidorna ska vara byggda med
/// `unit_scopes`.) Former som saknar delningen, eller som vrids, flyttas som hela objekt.
pub fn plan_by(old: &Side, new: &Side, by: MorphBy) -> Plan {
    let mut plan = Plan::new(&old.infos, &old.boxes(), &new.infos, &new.boxes());
    if by == MorphBy::Object {
        return plan;
    }
    let mut old_rep: HashMap<usize, Vec<Post>> = HashMap::new();
    let mut new_rep: HashMap<usize, Vec<Post>> = HashMap::new();
    for (bi, ai) in pair(&old.infos, &new.infos).into_iter().enumerate() {
        let Some(ai) = ai else { continue };
        let (a, b) = (old.infos[ai].id, new.infos[bi].id);
        let (Some(ua), Some(ub)) = (old.units.get(&a), new.units.get(&b)) else { continue };
        if !old.has_rest.contains(&a) || !new.has_rest.contains(&b) {
            continue;
        }
        let (Some(pa), Some(pb)) = (plan.old.iter().position(|p| p.id == a && p.part == Part::Whole), plan.new.iter().position(|p| p.id == b && p.part == Part::Whole)) else { continue };
        let (Some(ga), Some(gb)) = (plan.old[pa].to.map(|_| plan.old[pa].from), plan.new[pb].to.map(|_| plan.new[pb].from)) else { continue };
        if ga.rot.abs() > 0.01 || gb.rot.abs() > 0.01 {
            continue;
        }
        let keys = |u: &[(u32, String)]| u.iter().map(|(_, t)| unit_key(t, by)).collect::<Vec<_>>();
        let pairs = lcs(&keys(ua), &keys(ub));
        let mut to_b: HashMap<u32, u32> = HashMap::new();
        let mut to_a: HashMap<u32, u32> = HashMap::new();
        for (i, j) in pairs {
            to_b.insert(ua[i].0, ub[j].0);
            to_a.insert(ub[j].0, ua[i].0);
        }
        let mut po = vec![Post { id: a, part: Part::Rest, from: ga, to: Some(gb), fade: false, partner: Some(b) }];
        for (u, _) in ua {
            let Some(from) = old.unit_geo.get(&(a, *u)) else { continue };
            match to_b.get(u).and_then(|v| new.unit_geo.get(&(b, *v))) {
                Some(to) => po.push(Post { id: a, part: Part::Unit(*u), from: *from, to: Some(*to), fade: false, partner: Some(b) }),
                None => po.push(Post { id: a, part: Part::Unit(*u), from: ga, to: Some(gb), fade: true, partner: Some(b) }),
            }
        }
        let mut pn = vec![Post { id: b, part: Part::Rest, from: gb, to: Some(ga), fade: false, partner: Some(a) }];
        for (u, _) in ub {
            let Some(from) = new.unit_geo.get(&(b, *u)) else { continue };
            match to_a.get(u).and_then(|v| old.unit_geo.get(&(a, *v))) {
                Some(to) => pn.push(Post { id: b, part: Part::Unit(*u), from: *from, to: Some(*to), fade: false, partner: Some(a) }),
                None => pn.push(Post { id: b, part: Part::Unit(*u), from: gb, to: Some(ga), fade: true, partner: Some(a) }),
            }
        }
        old_rep.insert(pa, po);
        new_rep.insert(pb, pn);
    }
    let splice = |posts: Vec<Post>, rep: &mut HashMap<usize, Vec<Post>>| -> Vec<Post> {
        posts.into_iter().enumerate().flat_map(|(i, p)| rep.remove(&i).unwrap_or_else(|| vec![p])).collect()
    };
    plan.old = splice(std::mem::take(&mut plan.old), &mut old_rep);
    plan.new = splice(std::mem::take(&mut plan.new), &mut new_rep);
    plan
}

/// Renderar de två bilderna och planerar morphen mellan dem (`by` = vad som paras: objekt, ord eller
/// tecken). Returnerar planen och lagren för den gamla och den nya bilden.
pub fn build_pair(deck: &Deck, old: (usize, &[Target]), new: (usize, &[Target]), by: MorphBy, width: u32, height: u32) -> (Plan, Vec<Rendered>, Vec<Rendered>) {
    let (sa, sb) = unit_scopes(&infos(deck, old.0), &infos(deck, new.0), by);
    let a = Side::build_units(deck, old.0, old.1, &sa, width, height);
    let b = Side::build_units(deck, new.0, new.1, &sb, width, height);
    (plan_by(&a, &b, by), a.layers, b.layers)
}

/// Hör lagret till ritsteget `shape` (`None` = det fasta)?
pub fn belongs(kind: LayerKind, shape: Option<u32>, part: Part) -> bool {
    match (kind, shape, part) {
        (LayerKind::Static, None, _) => true,
        (LayerKind::Target(t), Some(s), Part::Whole) => t.shape == s,
        (LayerKind::Rest(t), Some(s), Part::Rest) => t.shape == s,
        (LayerKind::Piece { scope, unit }, Some(s), Part::Unit(u)) => scope.shape == s && unit == u,
        _ => false,
    }
}

/// Lägger ritstegen över varandra med tiny-skia (`w`×`h` bildpunkter): samma bild som bildspelet ritar
/// (utan animeringstillstånd). Används av proven.
#[cfg(test)]
pub fn compose(plan: &Plan, old: &Side, new: &Side, p: f32, w: u32, h: u32) -> Option<sk::Pixmap> {
    let mut acc = sk::Pixmap::new(w, h)?;
    let (sw, sh) = old.size;
    let (kx, ky) = (w as f32 / sw.max(1.0), h as f32 / sh.max(1.0));
    for op in plan.ops(p) {
        if op.alpha <= 0.0 {
            continue;
        }
        let side = if op.which == Which::Old { old } else { new };
        // Bildpunkter → punkter → flyttning → bildpunkter.
        let m = Affine::scale(1.0 / kx, 1.0 / ky).then(&op.map).then(&Affine::scale(kx, ky));
        for l in side.layers.iter().filter(|l| belongs(l.kind, op.shape, op.part)) {
            let Some(size) = sk::IntSize::from_wh(l.px.2, l.px.3) else { continue };
            let Some(pm) = sk::Pixmap::from_vec(l.rgba.clone(), size) else { continue };
            let t = sk::Transform::from_row(m.a, m.b, m.c, m.d, m.e, m.f).pre_translate(l.px.0 as f32, l.px.1 as f32);
            let paint = sk::PixmapPaint { opacity: op.alpha.clamp(0.0, 1.0), quality: sk::FilterQuality::Bilinear, ..Default::default() };
            acc.draw_pixmap(0, 0, pm.as_ref(), &paint, t, None);
        }
    }
    Some(acc)
}

#[cfg(test)]
#[path = "morph_tests.rs"]
mod tests;
