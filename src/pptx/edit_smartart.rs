//! Redigera text i SmartArt: dubbelklick på en form i ett diagram redigerar texten i den nod formen
//! visar, och Enter/Tab/Delete lägger till, flyttar och tar bort noder.
//!
//! - **Text:** formen hittas i ritdelen (PowerPoints sparade `dsp:`-ritdel, annars Kladds egen ur
//!   layoutmotorn) och noden via `presOf`-kopplingen (eller `kladdPt` i motorns ritdel). Texten skrivs
//!   till båda: datamodellens `dgm:pt/dgm:t` (bara texten; nodens egen formatering behålls) och
//!   ritdelens `dsp:sp/dsp:txBody` (hela modellen, som ritas). Utan sparad ritdel skrivs bara
//!   datamodellen och motorn lägger ut diagrammet igen när presentationen byggs om.
//! - **Flera noder i en form** (t.ex. underpunkterna i `vList5`): formens stycken tillhör noderna i
//!   tur och ordning (`presOf`-kopplingarna efter `destOrd`, i motorns ritdel attributet `kladdPts`), och
//!   varje nod har så många stycken som dess `dgm:t`. Under redigeringen följer noden med sitt stycke
//!   (`remap`: oförändrade stycken före och efter ändringen behåller sina noder, nya stycken får nodens
//!   där de skrevs). Enter sist i en nods sista stycke ger ett syskon, Tab/Skift+Tab flyttar noden och
//!   Backsteg/Delete i en tom nod tar bort den, som för en nod i egen form.
//! - **Noder:** Enter i slutet av en nod ger ett syskon efter den, Tab flyttar noden en nivå ned (blir
//!   barn till syskonet före), Skift+Tab en nivå upp, och Backsteg/Delete i en tom nod utan barn tar bort
//!   den. Ändringarna görs i datamodellen (`dgm:ptLst`, `parOf`-kopplingar med `srcOrd`, nya `modelId`)
//!   och den sparade ritdelen tas bort (delen, bladets relation och `dsp:dataModelExt`): Kladds motor
//!   lägger ut diagrammet, och PowerPoint lägger ut det igen ur datamodellen när filen öppnas.

use super::edit::Txn;
use super::edit_text::{Carets, Item, Pos, TPara, TextModel};
use super::edit_view::{Sel, TextState};
use super::edit_xml::{self, XDoc, XElem, XNode};
use super::model::Deck;
use super::render::frame_of;
use super::scene::Affine;
use super::view::PptxTab;
use super::xml::Node;
use super::{edit_ops, smartart};

const NS_DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
const NS_DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";

/// En nod i ett SmartArt-diagram under redigering.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub slide: usize,
    /// Diagrammets ram (toppnivåform).
    pub sel: Sel,
    /// Datamodellens del (`ppt/diagrams/dataN.xml`).
    pub data_part: String,
    /// PowerPoints sparade ritdel när diagrammet ritas ur den; `None` = Kladds layoutmotor.
    pub drawing_part: Option<String>,
    /// Formens `modelId` i ritdelen (presentationspunkten; tom i motorns ritdel).
    pub shape_id: String,
    /// Datapunkten (noden) vars text formen visar; i en form med flera noder den första.
    pub pt: String,
    /// Formens noder när den visar flera (t.ex. underpunkterna i `vList5`), i ritordning; annars tom.
    pub nodes: Vec<String>,
    /// Med flera noder: noden och texten för varje stycke i texten under redigering.
    pub paras: Vec<(String, String)>,
}

impl Target {
    /// Samma nod i samma form (oavsett styckena under redigering)?
    pub fn same(&self, o: &Target) -> bool {
        (self.slide, &self.data_part, &self.drawing_part, &self.shape_id, &self.pt, &self.nodes) == (o.slide, &o.data_part, &o.drawing_part, &o.shape_id, &o.pt, &o.nodes)
    }
}

/// Vad Enter, Tab och Delete gör med noden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// Nytt syskon efter noden.
    After,
    /// En nivå ned (barn till syskonet före).
    Demote,
    /// En nivå upp (syskon efter föräldern).
    Promote,
    /// Ta bort (tom nod utan barn).
    Remove,
}

/// Ett diagram på bilden: ramen, datadelen, ritdelen och avbildningen av ritdelens koordinater.
struct Diagram<'d> {
    sel: Sel,
    data_part: String,
    drawing_part: Option<String>,
    drawing: &'d Node,
    data: Node,
    t: Affine,
}

fn diagrams(deck: &Deck, slide: usize) -> Vec<Diagram<'_>> {
    let Some(s) = deck.slides.get(slide) else { return Vec::new() };
    let mut out = Vec::new();
    for info in edit_ops::shapes(deck, slide).into_iter().filter(|i| i.kind == edit_ops::Kind::Frame) {
        let Some(gf) = edit_ops::node(deck, slide, info.index) else { continue };
        let Some(gd) = gf.path(&["a:graphic", "a:graphicData"]).filter(|g| g.attr("uri").is_some_and(|u| u.ends_with("/diagram"))) else { continue };
        let Some(dm) = smartart::data_part(&s.rels, gd) else { continue };
        let Some(data) = deck.pkg.xml(&dm) else { continue };
        let saved = smartart::drawing_part_of(&s.rels, Some(&data)).filter(|p| deck.drawing(p).is_some_and(smartart::usable));
        let (drawing_part, drawing) = match &saved {
            Some(p) => (Some(p.clone()), deck.drawing(p)),
            None => (None, deck.drawing(&smartart::laid_out_key(&dm))),
        };
        let Some(drawing) = drawing else { continue };
        let Some(f) = gf.child("p:xfrm").and_then(|x| frame_of(x, &Affine::IDENTITY)) else { continue };
        out.push(Diagram { sel: Sel { slide, index: info.index, id: info.id }, data_part: dm, drawing_part, drawing: &drawing.root, data, t: smartart::drawing_transform(&f) });
    }
    out
}

/// Formerna i ritdelen (också i grupper), i ritordning.
fn shapes_of(root: &Node) -> Vec<&Node> {
    let mut out = Vec::new();
    root.walk(&mut |n| {
        if n.name == "p:sp" {
            out.push(n);
        }
    });
    out
}

/// Vad en form visar: en nod, eller flera (formens stycken tillhör dem i tur och ordning).
#[derive(Debug, PartialEq)]
enum Shown {
    One(String),
    Many(Vec<String>),
}

/// Noderna formen visar: `kladdPt`/`kladdPts` i motorns ritdel, annars punkterna som en
/// `presOf`-koppling till formens presentationspunkt kommer från (efter `destOrd`). En enda punkt
/// måste vara en nod (`node`/`asst`).
fn shown(data: &Node, sp: &Node) -> Option<Shown> {
    if let Some(p) = sp.attr("kladdPt") {
        return Some(Shown::One(p.to_owned()));
    }
    if let Some(ps) = sp.attr("kladdPts") {
        return Some(Shown::Many(ps.split_whitespace().map(str::to_owned).collect()));
    }
    let id = sp.attr("modelId").filter(|m| !m.is_empty())?;
    let kinds: std::collections::HashMap<&str, &str> = data.child("dgm:ptLst")?.children_named("dgm:pt").filter_map(|p| Some((p.attr("modelId")?, p.attr("type").unwrap_or("node")))).collect();
    // Bara noder (och dokumentet); övergångarnas punkter visas av kopplingar och pilar.
    let mut srcs: Vec<(i64, &str)> = data
        .child("dgm:cxnLst")?
        .children_named("dgm:cxn")
        .filter(|c| c.attr("type") == Some("presOf") && c.attr("destId") == Some(id))
        .filter_map(|c| Some((c.attr_i64("destOrd").unwrap_or(0), c.attr("srcId")?)))
        .filter(|s| matches!(kinds.get(s.1), Some(&"node") | Some(&"asst") | Some(&"doc")))
        .collect();
    srcs.sort_by_key(|s| s.0);
    // Presentationspunktens egen nod (`presAssocID`): en form som visar en annan nod (t.ex. det enda
    // barnet i `vList5`) har formens nivå och punkt i sina stycken, som en form med flera noder.
    let assoc = data.child("dgm:ptLst")?.children_named("dgm:pt").find(|p| p.attr("modelId") == Some(id)).and_then(|p| p.child("dgm:prSet")).and_then(|s| s.attr("presAssocID"));
    match srcs.as_slice() {
        [(_, one)] if matches!(kinds.get(one), Some(&"node") | Some(&"asst")) && assoc.is_none_or(|a| a == *one) => Some(Shown::One((*one).to_owned())),
        [] => None,
        _ => Some(Shown::Many(srcs.iter().map(|s| s.1.to_owned()).collect())),
    }
}

/// Formens textruta som en form för markörlägena: `dsp:txXfrm` (med formens vridning) och rektangel.
fn caret_node(sp: &Node) -> Node {
    let mut n = sp.clone();
    let Some(tx) = sp.child("p:txXfrm") else { return n };
    let rot = sp.path(&["p:spPr", "a:xfrm"]).and_then(|x| x.attr_i64("rot")).unwrap_or(0) + tx.attr_i64("rot").unwrap_or(0);
    let mut xfrm = tx.clone();
    xfrm.name = "a:xfrm".into();
    xfrm.attrs.retain(|a| a.0 != "rot");
    if rot != 0 {
        xfrm.attrs.push(("rot".into(), rot.to_string()));
    }
    if let Some(sppr) = n.children.iter_mut().find(|c| c.name == "p:spPr") {
        sppr.children.retain(|c| !matches!(c.name.as_str(), "a:xfrm" | "a:prstGeom" | "a:custGeom"));
        sppr.children.insert(0, xfrm);
        sppr.children.insert(1, super::dgm::emit::el("a:prstGeom", &[("prst", "rect".into())], vec![super::dgm::emit::el("a:avLst", &[], Vec::new())]));
    }
    n
}

/// Är punkten (bildens punkter) i formens textruta?
fn hit(sp: &Node, t: &Affine, x: f32, y: f32) -> bool {
    let n = caret_node(sp);
    let Some(f) = n.path(&["p:spPr", "a:xfrm"]).and_then(|x| frame_of(x, t)) else { return false };
    let Some(inv) = f.t.invert() else { return false };
    let (lx, ly) = inv.apply(x, y);
    lx >= 0.0 && ly >= 0.0 && lx <= f.w && ly <= f.h
}

/// Noden under punkten (överst ritad form först) i ett diagram på bilden.
pub fn target_at(deck: &Deck, slide: usize, x: f32, y: f32) -> Option<Target> {
    for d in diagrams(deck, slide).into_iter().rev() {
        for sp in shapes_of(d.drawing).into_iter().rev() {
            if !hit(sp, &d.t, x, y) {
                continue;
            }
            let Some(s) = shown(&d.data, sp) else { continue };
            return Some(target_for(&d, sp, s));
        }
    }
    None
}

/// Alla former med noder på bilden (för svepet i proven).
#[cfg(test)]
pub fn targets(deck: &Deck, slide: usize) -> Vec<Target> {
    diagrams(deck, slide).iter().flat_map(|d| shapes_of(d.drawing).into_iter().filter_map(|sp| Some(target_for(d, sp, shown(&d.data, sp)?)))).collect()
}

fn target_for(d: &Diagram<'_>, sp: &Node, s: Shown) -> Target {
    let (pt, nodes) = match s {
        Shown::One(p) => (p, Vec::new()),
        Shown::Many(v) => (v[0].clone(), v),
    };
    Target { slide: d.sel.slide, sel: d.sel, data_part: d.data_part.clone(), drawing_part: d.drawing_part.clone(), shape_id: sp.attr("modelId").unwrap_or("").to_owned(), pt, nodes, paras: Vec::new() }
}

/// Formen som visar noden `pt` i motorns ritdel (efter en ändring av noderna).
pub fn target_of(deck: &Deck, slide: usize, data_part: &str, pt: &str) -> Option<Target> {
    let ds = diagrams(deck, slide);
    let d = ds.iter().find(|d| d.data_part == data_part)?;
    shapes_of(d.drawing).into_iter().find_map(|sp| match shown(&d.data, sp)? {
        Shown::One(p) if p == pt => Some(target_for(d, sp, Shown::One(p))),
        Shown::Many(v) if v.iter().any(|p| p == pt) => Some(target_for(d, sp, Shown::Many(v))),
        _ => None,
    })
}

/// Formen för noden i diagrammets nuvarande ritdel (motorns ritdel byggs om efter varje ändring).
fn shape_for<'d>(d: &'d Diagram<'_>, t: &Target) -> Option<&'d Node> {
    shapes_of(d.drawing).into_iter().find(|sp| match (&d.drawing_part, t.nodes.is_empty()) {
        (Some(_), _) => sp.attr("modelId") == Some(t.shape_id.as_str()),
        (None, true) => sp.attr("kladdPt") == Some(t.pt.as_str()),
        (None, false) => sp.attr("kladdPts").is_some_and(|ps| ps.split_whitespace().any(|p| p == t.pt)),
    })
}

/// Nodens text som modell: ur ritdelens `dsp:txBody` (det som ritas), annars ur datamodellens `dgm:t`.
pub fn model(deck: &Deck, t: &Target) -> Option<TextModel> {
    let part = t.drawing_part.as_deref().unwrap_or(&t.data_part);
    let doc = edit_xml::parse(deck.pkg.read(part)?)?;
    let a = doc.prefix_for(super::edit::NS_A).unwrap_or_else(|| "a".into());
    let body = match &t.drawing_part {
        Some(_) => find(&doc.root, "p:sp", &t.shape_id)?.child("p:txBody"),
        None => find(&doc.root, "dgm:pt", &t.pt)?.child("dgm:t"),
    };
    Some(TextModel::from_body(body, &doc.root_scope(), &a))
}

fn find<'e>(root: &'e XElem, name: &str, id: &str) -> Option<&'e XElem> {
    if root.name == name && root.attr("modelId").as_deref() == Some(id) {
        return Some(root);
    }
    root.elems().find_map(|c| find(c, name, id))
}

fn find_mut<'e>(root: &'e mut XElem, name: &str, id: &str) -> Option<&'e mut XElem> {
    if root.name == name && root.attr("modelId").as_deref() == Some(id) {
        return Some(root);
    }
    for c in root.elems_mut() {
        if let Some(f) = find_mut(c, name, id) {
            return Some(f);
        }
    }
    None
}

/// Har textkroppen text (en körning eller ett fält med text)? Som motorns `Model::text`: noder utan
/// text visas inte i formen.
fn has_text(t: &XElem) -> bool {
    t.elems().filter(|p| p.name == "a:p").any(|p| p.elems().any(|r| matches!(r.name.as_str(), "a:r" | "a:fld") && r.child("a:t").is_some_and(|t| !t.text().is_empty())))
}

/// Motorns form som XML (namnen är redan normaliserade: `p:`, `a:` …).
fn node_xml(n: &Node, out: &mut String) {
    out.push('<');
    out.push_str(&n.name);
    for (k, v) in &n.attrs {
        out.push_str(&format!(" {k}=\"{}\"", edit_xml::escape(v)));
    }
    if n.children.is_empty() && n.text.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    out.push_str(&edit_xml::escape(&n.text));
    for c in &n.children {
        node_xml(c, out);
    }
    out.push_str(&format!("</{}>", n.name));
}

/// Formens text som modell, ur ritdelen som ritas (PowerPoints sparade eller motorns).
fn shape_model(deck: &Deck, t: &Target) -> Option<TextModel> {
    if let Some(part) = &t.drawing_part {
        let doc = edit_xml::parse(deck.pkg.read(part)?)?;
        let a = doc.prefix_for(super::edit::NS_A).unwrap_or_else(|| "a".into());
        let body = find(&doc.root, "p:sp", &t.shape_id)?.child("p:txBody");
        return Some(TextModel::from_body(body, &doc.root_scope(), &a));
    }
    let ds = diagrams(deck, t.slide);
    let d = ds.iter().find(|d| d.data_part == t.data_part)?;
    // Utan text (bara noder utan text) har formen ingen textkropp.
    let Some(body) = shape_for(d, t)?.child("p:txBody") else { return Some(TextModel::from_body(None, &[], "a")) };
    // Namnrymderna för de normaliserade prefixen (det första prefixet för varje).
    let mut xml = String::from("<p:txBody");
    let mut seen = std::collections::HashSet::new();
    for (uri, prefix) in super::xml::NAMESPACES {
        if seen.insert(*prefix) {
            xml.push_str(&format!(" xmlns:{prefix}=\"{uri}\""));
        }
    }
    xml.push('>');
    for c in &body.children {
        node_xml(c, &mut xml);
    }
    xml.push_str("</p:txBody>");
    let doc = edit_xml::parse(xml.as_bytes())?;
    Some(TextModel::from_body(Some(&doc.root), &doc.root_scope(), "a"))
}

/// Modellen för redigeringen och målet med styckenas noder. Med flera noder måste formens stycken
/// stämma med nodernas text i datamodellen (annars `None`: formen redigeras inte). `fresh` är en ny,
/// tom nod som får ett tomt stycke (noder utan text visas annars inte).
pub fn prepare(deck: &Deck, mut t: Target, fresh: Option<&str>) -> Option<(TextModel, Target)> {
    if t.nodes.is_empty() {
        return model(deck, &t).map(|m| (m, t));
    }
    let mut m = shape_model(deck, &t)?;
    let doc = edit_xml::parse(deck.pkg.read(&t.data_part)?)?;
    let scope = doc.root_scope();
    let a = doc.prefix_for(super::edit::NS_A).unwrap_or_else(|| "a".into());
    // Nodernas stycken: texten för noder med text, `None` för en nod utan text.
    let mut want: Vec<(&String, Option<String>)> = Vec::new();
    for node in &t.nodes {
        let body = find(&doc.root, "dgm:pt", node).and_then(|p| p.child("dgm:t"));
        if body.is_some_and(has_text) {
            want.extend(TextModel::from_body(body, &scope, &a).paras.iter().map(|p| (node, Some(p.text()))));
        } else {
            want.push((node, None));
        }
    }
    // En form utan text har ett tomt stycke i modellen: det blir mallen för den nya nodens stycke.
    let blank = m.paras.len() == 1 && m.paras[0].len() == 0 && want.iter().all(|w| w.1.is_none());
    let template = if blank { m.paras.pop() } else { None };
    // Noder utan text visas inte (motorn, oftast PowerPoint) eller som ett tomt stycke (ibland
    // PowerPoint); den nya noden `fresh` får ett tomt stycke.
    let fit = |show_empty: bool, fresh: Option<&str>| -> Option<(Vec<TPara>, Vec<(String, String)>)> {
        let mut src = m.paras.iter();
        let (mut out, mut map): (Vec<TPara>, Vec<(String, String)>) = (Vec::new(), Vec::new());
        for (node, text) in &want {
            match text {
                Some(tx) => {
                    let p = src.next().filter(|p| &p.text() == tx)?;
                    out.push(p.clone());
                    map.push(((*node).clone(), tx.clone()));
                }
                None if show_empty => {
                    out.push(src.next().filter(|p| p.len() == 0)?.clone());
                    map.push(((*node).clone(), String::new()));
                }
                None if fresh == Some(node.as_str()) => {
                    let mut np = out.last().or(m.paras.first()).or(template.as_ref())?.clone();
                    np.items.clear();
                    np.touch();
                    out.push(np);
                    map.push(((*node).clone(), String::new()));
                }
                None => {}
            }
        }
        (src.next().is_none() && !out.is_empty()).then_some((out, map))
    };
    // En form vars noder alla saknar text: det som skrivs går till den första.
    let first = (blank && fresh.is_none()).then(|| t.nodes[0].as_str());
    let (ps, paras) = fit(false, fresh).or_else(|| fit(true, fresh)).or_else(|| first.and_then(|f| fit(false, Some(f))))?;
    m.paras = ps;
    t.paras = paras;
    Some((m, t))
}

/// Styckenas noder efter en ändring av texten: stycken före och efter det ändrade behåller sina
/// noder, ändrade stycken får nodernas på samma plats, och nya stycken nodens där de skrevs.
pub fn remap(mut t: Target, model: &TextModel) -> Target {
    if t.nodes.is_empty() {
        return t;
    }
    let new: Vec<String> = model.paras.iter().map(TPara::text).collect();
    let old = &t.paras;
    let (lo, ln) = (old.len(), new.len());
    let mut pre = 0;
    while pre < lo && pre < ln && old[pre].1 == new[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < lo - pre && suf < ln - pre && old[lo - 1 - suf].1 == new[ln - 1 - suf] {
        suf += 1;
    }
    let mid = &old[pre..lo - suf];
    let near = mid.last().or(pre.checked_sub(1).and_then(|i| old.get(i))).or(old.get(lo - suf)).map(|p| p.0.clone()).unwrap_or_else(|| t.pt.clone());
    let paras = new
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let node = if i < pre {
                old[i].0.clone()
            } else if i >= ln - suf {
                old[lo - (ln - i)].0.clone()
            } else {
                mid.get(i - pre).map_or_else(|| near.clone(), |p| p.0.clone())
            };
            (node, text)
        })
        .collect();
    t.paras = paras;
    t
}

/// Markörlägena för modellen i nodens form. Utan sparad ritdel saknar datamodellens text oftast
/// storlek; den får då storleken motorn ritar med.
pub fn carets(deck: &Deck, t: &Target, model: &TextModel) -> Option<Carets> {
    let ds = diagrams(deck, t.slide);
    let d = ds.iter().find(|d| d.data_part == t.data_part)?;
    let sp = shape_for(d, t)?;
    let mut m = model.clone();
    if d.drawing_part.is_none() && t.nodes.is_empty() {
        let mut sz = None;
        sp.walk(&mut |n| {
            if sz.is_none() && n.name == "a:rPr" {
                sz = n.attr("sz").map(str::to_owned);
            }
        });
        if let Some(sz) = sz {
            with_size(&mut m, &sz);
        }
    }
    m.in_parent(d.t).carets(deck, t.slide, &caret_node(sp))
}

/// Sätter `sz` på körningar utan storlek (bara för markörlägena).
fn with_size(m: &mut TextModel, sz: &str) {
    let a = m.prefix().to_owned();
    let tag = if a.is_empty() { "rPr".to_owned() } else { format!("{a}:rPr") };
    let blank = m.frag(&format!("<{tag}/>"));
    for p in &mut m.paras {
        for it in &mut p.items {
            if let Item::Run { rpr, .. } = it {
                if rpr.is_none() {
                    *rpr = blank.clone();
                }
                if let Some(r) = rpr {
                    if r.attr("sz").is_none() {
                        r.set_attr("sz", sz);
                    }
                }
            }
        }
    }
}

/// Skriver modellens stycken i `dgm:t` (eller annan textkropp): `a:p` ersätts, resten behålls.
fn write_paras(body: &mut XElem, paras: Vec<XElem>) {
    let at = body.index_of("a:p").unwrap_or(body.children.len());
    body.remove_children("a:p");
    let at = at.min(body.children.len());
    for (k, p) in paras.into_iter().enumerate() {
        body.children.insert(at + k, XNode::Elem(p));
    }
}

/// Datamodellens stycken med texten ur `model` och formateringen ur nodens egen text (`old`):
/// ett stycke per stycke, styckeformat och körningsformat från motsvarande (annars första) stycke.
fn plain_paras(old: &TextModel, model: &TextModel) -> Vec<XElem> {
    text_paras(old, &model.paras.iter().collect::<Vec<_>>(), true)
}

/// Som `plain_paras` för några av styckena; `own_ppr` = styckeformatet ur modellen (annars bara ur
/// nodens egen text: i en form med flera noder har styckena formens nivåer och punkter). Inga
/// stycken ger ett tomt stycke.
fn text_paras(old: &TextModel, paras: &[&TPara], own_ppr: bool) -> Vec<XElem> {
    let first_rpr = |p: &TPara| p.items.iter().find_map(|it| if let Item::Run { rpr, .. } = it { Some(rpr.clone()) } else { None }).flatten();
    let mut m = old.clone();
    let base = old.paras.first().cloned();
    let blank = TextModel::from_body(None, &[], old.prefix()).paras.swap_remove(0);
    let paras: Vec<&TPara> = if paras.is_empty() { vec![&blank] } else { paras.to_vec() };
    m.paras = paras
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let src = old.paras.get(i).or(base.as_ref());
            // Utan körningar (en ny nod) gäller styckets slutformat (`endParaRPr`) för texten.
            let end_rpr = || {
                src.and_then(|s| s.end.clone()).map(|mut e| {
                    let q = match e.qname.split_once(':') {
                        Some((p, _)) => format!("{p}:rPr"),
                        None => "rPr".to_owned(),
                    };
                    e.rename(&q, "a:rPr");
                    e
                })
            };
            let rpr = src.and_then(first_rpr).or_else(|| base.as_ref().and_then(first_rpr)).or_else(end_rpr);
            let text = p.text().replace('\n', " ");
            let items = if text.is_empty() { Vec::new() } else { vec![Item::Run { rpr, text }] };
            // Ett nytt (ändrat) stycke: mallen ur en tom modell har inget original.
            let mut np = blank.clone();
            np.ppr = if own_ppr { p.ppr.clone() } else { None }.or_else(|| src.and_then(|s| s.ppr.clone()));
            np.items = items;
            np.end = src.and_then(|s| s.end.clone());
            np
        })
        .collect();
    m.paras_xml()
}

/// Skriver nodens text: datamodellen och (om den finns) den sparade ritdelen.
pub fn set_text(txn: &mut Txn, t: &Target, model: &TextModel) -> Result<(), String> {
    if !t.nodes.is_empty() {
        return set_nodes_text(txn, t, model);
    }
    let doc = txn.doc(&t.data_part)?;
    let scope = doc.root_scope();
    let a = doc.prefix_for(super::edit::NS_A).unwrap_or_else(|| "a".into());
    let pt = find_mut(&mut doc.root, "dgm:pt", &t.pt).ok_or("noden finns inte längre")?;
    let tbody = t_body(pt, &scope, &a)?;
    let paras = match &t.drawing_part {
        Some(_) => plain_paras(&TextModel::from_body(Some(tbody), &scope, &a), model),
        None => model.paras_xml(),
    };
    write_paras(tbody, paras);
    if let Some(part) = &t.drawing_part {
        let doc = txn.doc(part)?;
        let dsp = doc.prefix_for(NS_DSP).unwrap_or_else(|| "dsp".into());
        let sp = find_mut(&mut doc.root, "p:sp", &t.shape_id).ok_or("formen finns inte längre i ritdelen")?;
        model.write_into(sp, &dsp);
    }
    Ok(())
}

/// Punktens `dgm:t` (skapas om den saknas).
fn t_body<'e>(pt: &'e mut XElem, scope: &[(String, String)], a: &str) -> Result<&'e mut XElem, String> {
    if pt.child("dgm:t").is_none() {
        let dgm = pt.qname.split(':').next().filter(|_| pt.qname.contains(':')).map(|p| format!("{p}:")).unwrap_or_default();
        let q = |l: &str| if a.is_empty() { l.to_owned() } else { format!("{a}:{l}") };
        let el = edit_xml::fragment_in(scope, &format!("<{dgm}t><{}/><{}/></{dgm}t>", q("bodyPr"), q("lstStyle")));
        pt.children.extend(el.into_iter().map(XNode::Elem));
    }
    pt.child_mut("dgm:t").ok_or_else(|| "dgm:t".to_owned())
}

/// Texten i en form med flera noder: varje nods stycken (`t.paras`) till dess `dgm:t` (bara texten,
/// nodens egen formatering), hela modellen till den sparade ritdelen.
fn set_nodes_text(txn: &mut Txn, t: &Target, model: &TextModel) -> Result<(), String> {
    if t.paras.len() != model.paras.len() {
        return Err("styckena stämmer inte med noderna".into());
    }
    let doc = txn.doc(&t.data_part)?;
    let scope = doc.root_scope();
    let a = doc.prefix_for(super::edit::NS_A).unwrap_or_else(|| "a".into());
    for node in &t.nodes {
        let mine: Vec<&TPara> = model.paras.iter().zip(&t.paras).filter(|(_, (n, _))| n == node).map(|(p, _)| p).collect();
        let Some(pt) = find_mut(&mut doc.root, "dgm:pt", node) else { continue };
        // Noder utan text som inte fått något stycke lämnas orörda.
        if mine.is_empty() && !pt.child("dgm:t").is_some_and(has_text) {
            continue;
        }
        let tbody = t_body(pt, &scope, &a)?;
        let paras = text_paras(&TextModel::from_body(Some(tbody), &scope, &a), &mine, false);
        write_paras(tbody, paras);
    }
    if let Some(part) = &t.drawing_part {
        let doc = txn.doc(part)?;
        let dsp = doc.prefix_for(NS_DSP).unwrap_or_else(|| "dsp".into());
        let sp = find_mut(&mut doc.root, "p:sp", &t.shape_id).ok_or("formen finns inte längre i ritdelen")?;
        model.write_into(sp, &dsp);
    }
    Ok(())
}

// ------------------------------------------------------------------ noder

/// Ett nytt `modelId` som inte finns i datamodellen.
fn new_id(doc: &XDoc, salt: u64) -> String {
    let text = String::from_utf8_lossy(&doc.to_bytes()).into_owned();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    loop {
        for b in text.len().to_le_bytes().iter().chain(salt.to_le_bytes().iter()) {
            h = (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3);
        }
        let g = h.rotate_left(17) ^ 0x5bd1_e995;
        let id = format!("{{{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}}}", h >> 32, (h >> 16) & 0xffff, g & 0xfff, (g >> 12) & 0xfff, (g >> 16) & 0xffff_ffff_ffff);
        if !text.contains(&id) {
            return id;
        }
        h = h.wrapping_add(1);
    }
}

fn frag1(doc: &XDoc, xml: &str) -> Result<XElem, String> {
    doc.fragment(xml).into_iter().next().ok_or_else(|| format!("XML: {xml}"))
}

/// `parOf`-kopplingarna (utan typ eller `parOf`) i `dgm:cxnLst`.
fn is_par_of(c: &XElem) -> bool {
    c.name == "dgm:cxn" && c.attr("type").is_none_or(|t| t == "parOf")
}

fn cxn_list(doc: &mut XDoc) -> Result<&mut XElem, String> {
    doc.root.child_mut("dgm:cxnLst").ok_or_else(|| "datamodellen saknar dgm:cxnLst".to_owned())
}

/// (förälder, srcOrd) för noden.
fn parent_of(doc: &XDoc, pt: &str) -> Option<(String, i64)> {
    doc.root.child("dgm:cxnLst")?.elems().find(|c| is_par_of(c) && c.attr("destId").as_deref() == Some(pt)).map(|c| (c.attr("srcId").unwrap_or_default(), c.attr_i64("srcOrd").unwrap_or(0)))
}

/// Barnen till `parent` i `srcOrd`-ordning: (barn, srcOrd).
fn children_of(doc: &XDoc, parent: &str) -> Vec<(String, i64)> {
    let mut v: Vec<(String, i64)> = doc.root.child("dgm:cxnLst").map(|l| l.elems().filter(|c| is_par_of(c) && c.attr("srcId").as_deref() == Some(parent)).map(|c| (c.attr("destId").unwrap_or_default(), c.attr_i64("srcOrd").unwrap_or(0))).collect()).unwrap_or_default();
    v.sort_by_key(|x| x.1);
    v
}

/// Ändrar `srcOrd` med `delta` för barnen till `parent` med `srcOrd` > `after`.
fn shift_after(doc: &mut XDoc, parent: &str, after: i64, delta: i64) -> Result<(), String> {
    for c in cxn_list(doc)?.elems_mut().filter(|c| is_par_of(c) && c.attr("srcId").as_deref() == Some(parent)) {
        let o = c.attr_i64("srcOrd").unwrap_or(0);
        if o > after {
            c.set_attr("srcOrd", &(o + delta).to_string());
        }
    }
    Ok(())
}

fn move_node(doc: &mut XDoc, pt: &str, parent: &str, ord: i64) -> Result<(), String> {
    let c = cxn_list(doc)?.elems_mut().find(|c| is_par_of(c) && c.attr("destId").as_deref() == Some(pt)).ok_or("kopplingen saknas")?;
    c.set_attr("srcId", parent);
    c.set_attr("srcOrd", &ord.to_string());
    Ok(())
}

/// Lägger till, flyttar eller tar bort noden i datamodellen och tar bort den sparade ritdelen. Ger
/// noden som redigeras sedan (den nya, den flyttade, eller den före den borttagna); `None` om inget
/// ändrades (t.ex. Tab på den första noden).
pub fn restructure(txn: &mut Txn, t: &Target, op: Op) -> Result<Option<String>, String> {
    let doc = txn.doc(&t.data_part)?;
    // Dokumentets punkt (t.ex. en rubrik i diagrammet) har ingen förälder: inga syskon eller nivåer.
    let Some((parent, ord)) = parent_of(doc, &t.pt) else { return Ok(None) };
    let next = match op {
        Op::After => {
            let id = new_id(doc, 1);
            let par = new_id(doc, 2);
            let sib = new_id(doc, 3);
            let cxn = new_id(doc, 4);
            let dgm = doc.prefix_for(NS_DGM).map(|p| if p.is_empty() { p } else { format!("{p}:") }).unwrap_or_else(|| "dgm:".into());
            let a = doc.prefix_for(super::edit::NS_A).map(|p| if p.is_empty() { p } else { format!("{p}:") }).unwrap_or_else(|| "a:".into());
            // Den nya noden får nodens egna text- och styckeinställningar (utan text).
            let src = find(&doc.root, "dgm:pt", &t.pt).and_then(|p| p.child("dgm:t")).cloned();
            let mut tbody = match src {
                Some(t) => t,
                None => frag1(doc, &format!("<{dgm}t><{a}bodyPr/><{a}lstStyle/></{dgm}t>"))?,
            };
            // Det som skrivs i den nya noden får nodens körningsformat (första körningen), som i PowerPoint.
            let first_rpr = tbody.elems().filter(|e| e.name == "a:p").find_map(|p| p.elems().find(|r| r.name == "a:r").and_then(|r| r.child("a:rPr").cloned()));
            let end = first_rpr
                .map(|mut r| {
                    let q = if r.qname.contains(':') { format!("{}:endParaRPr", r.qname.split(':').next().unwrap_or("a")) } else { "endParaRPr".to_owned() };
                    r.rename(&q, "a:endParaRPr");
                    r.remove_attr("dirty");
                    r
                })
                .or_else(|| tbody.elems().filter(|e| e.name == "a:p").last().and_then(|p| p.child("a:endParaRPr").cloned()));
            // Egen textformatering (`custT`) följer med, annars skulle texten få motorns storlek.
            let cust = find(&doc.root, "dgm:pt", &t.pt).and_then(|p| p.child("dgm:prSet")).and_then(|s| s.attr("custT")).map(|v| format!(" custT=\"{v}\"")).unwrap_or_default();
            let ppr = tbody.elems().find(|e| e.name == "a:p").and_then(|p| p.child("a:pPr").cloned());
            tbody.remove_children("a:p");
            let mut para = frag1(doc, &format!("<{a}p/>"))?;
            para.children.extend(ppr.into_iter().map(XNode::Elem));
            let end = match end {
                Some(e) => e,
                None => frag1(doc, &format!("<{a}endParaRPr lang=\"sv-SE\"/>"))?,
            };
            para.children.push(XNode::Elem(end));
            tbody.children.push(XNode::Elem(para));
            let mut node = frag1(doc, &format!("<{dgm}pt modelId=\"{id}\"><{dgm}prSet phldrT=\"[Text]\"{cust}/><{dgm}spPr/></{dgm}pt>"))?;
            node.children.push(XNode::Elem(tbody));
            let trans = |kind: &str, tid: &str| format!("<{dgm}pt modelId=\"{tid}\" type=\"{kind}\" cxnId=\"{cxn}\"><{dgm}prSet/><{dgm}spPr/><{dgm}t><{a}bodyPr/><{a}lstStyle/><{a}p><{a}endParaRPr lang=\"sv-SE\"/></{a}p></{dgm}t></{dgm}pt>");
            let mut new_pts = vec![node];
            new_pts.extend(doc.fragment(&trans("parTrans", &par)));
            new_pts.extend(doc.fragment(&trans("sibTrans", &sib)));
            let c = frag1(doc, &format!("<{dgm}cxn modelId=\"{cxn}\" srcId=\"{parent}\" destId=\"{id}\" srcOrd=\"{}\" destOrd=\"0\" parTransId=\"{par}\" sibTransId=\"{sib}\"/>", ord + 1))?;
            shift_after(doc, &parent, ord, 1)?;
            let pts = doc.root.child_mut("dgm:ptLst").ok_or("datamodellen saknar dgm:ptLst")?;
            let at = pts.children.iter().position(|n| matches!(n, XNode::Elem(e) if e.attr("modelId").as_deref() == Some(t.pt.as_str()))).map_or(pts.children.len(), |i| i + 1);
            for (k, p) in new_pts.into_iter().enumerate() {
                pts.children.insert(at + k, XNode::Elem(p));
            }
            cxn_list(doc)?.children.push(XNode::Elem(c));
            Some(id)
        }
        Op::Demote => {
            let sibs = children_of(doc, &parent);
            let Some(prev) = sibs.iter().filter(|s| s.1 < ord).next_back().map(|s| s.0.clone()) else { return Ok(None) };
            let n = children_of(doc, &prev).last().map_or(0, |c| c.1 + 1);
            move_node(doc, &t.pt, &prev, n)?;
            shift_after(doc, &parent, ord, -1)?;
            Some(t.pt.clone())
        }
        Op::Promote => {
            let Some((grand, pord)) = parent_of(doc, &parent) else { return Ok(None) };
            shift_after(doc, &grand, pord, 1)?;
            move_node(doc, &t.pt, &grand, pord + 1)?;
            shift_after(doc, &parent, ord, -1)?;
            Some(t.pt.clone())
        }
        Op::Remove => {
            if !children_of(doc, &t.pt).is_empty() {
                return Ok(None);
            }
            let sibs = children_of(doc, &parent);
            let before = sibs.iter().filter(|s| s.1 < ord).next_back().map(|s| s.0.clone()).or_else(|| sibs.iter().find(|s| s.1 > ord).map(|s| s.0.clone()));
            // Kopplingen, övergångarna, punkten och dess presentationspunkter.
            let cx = cxn_list(doc)?.elems().find(|c| is_par_of(c) && c.attr("destId").as_deref() == Some(t.pt.as_str())).cloned();
            let mut gone: Vec<String> = vec![t.pt.clone()];
            if let Some(c) = &cx {
                gone.extend(c.attr("parTransId"));
                gone.extend(c.attr("sibTransId"));
            }
            let pts = doc.root.child("dgm:ptLst").ok_or("dgm:ptLst")?;
            let pres: Vec<String> = pts.elems().filter(|p| p.attr("type").as_deref() == Some("pres") && p.child("dgm:prSet").and_then(|s| s.attr("presAssocID")).is_some_and(|a| gone.contains(&a))).filter_map(|p| p.attr("modelId")).collect();
            gone.extend(pres);
            let cxn_id = cx.and_then(|c| c.attr("modelId"));
            doc.root.child_mut("dgm:ptLst").ok_or("dgm:ptLst")?.children.retain(|n| !matches!(n, XNode::Elem(e) if e.attr("modelId").is_some_and(|m| gone.contains(&m))));
            cxn_list(doc)?.children.retain(|n| {
                let XNode::Elem(e) = n else { return true };
                let touches = |k: &str| e.attr(k).is_some_and(|v| gone.contains(&v));
                !(touches("srcId") || touches("destId") || cxn_id.is_some() && e.attr("modelId") == cxn_id)
            });
            shift_after(doc, &parent, ord, -1)?;
            before.or(Some(parent.clone()))
        }
    };
    // Utan PowerPoints ritdel ritas diagrammet av motorn: den måste kunna lägga ut det ändrade
    // diagrammet (annars försvinner det; ändringen görs inte).
    let data = super::xml::parse(&txn.doc(&t.data_part)?.to_bytes());
    if !data.as_ref().is_some_and(|d| engine_lays_out(txn.deck, t, d)) {
        return Err(crate::i18n::t("Kladd kan inte lägga ut det här SmartArt-diagrammet, så noderna kan inte ändras (texten kan).").to_owned());
    }
    drop_drawing(txn, t)?;
    Ok(next)
}

/// Kan Kladds motor lägga ut diagrammet med datamodellen `data`?
fn engine_lays_out(deck: &Deck, t: &Target, data: &Node) -> bool {
    let Some(s) = deck.slides.get(t.slide) else { return false };
    smartart::diagram_frames(deck, t.slide).into_iter().any(|(gf, sx, sy)| gf.path(&["a:graphic", "a:graphicData"]).and_then(|gd| smartart::data_part(&s.rels, gd)).as_deref() == Some(t.data_part.as_str()) && smartart::lay_out_frame_with(deck, t.slide, gf, sx, sy, Some(data)).is_some())
}

/// Tar bort den sparade ritdelen: `dsp:dataModelExt` i datamodellen, bladets relation och delen (om
/// inget annat blad pekar på den). Kladds motor lägger sedan ut diagrammet; PowerPoint lägger ut det
/// igen ur datamodellen när filen öppnas.
fn drop_drawing(txn: &mut Txn, t: &Target) -> Result<(), String> {
    let Some(part) = &t.drawing_part else { return Ok(()) };
    let slide_part = edit_ops::slide_part(txn.deck, t.slide)?;
    let doc = txn.doc(&t.data_part)?;
    let mut rel_id = None;
    if let Some(ext) = doc.root.child_mut("dgm:extLst") {
        ext.children.retain(|n| {
            let XNode::Elem(e) = n else { return true };
            let mut found = None;
            e.walk(&mut |x| {
                if x.local() == "dataModelExt" {
                    found = x.attr("relId");
                }
            });
            if found.is_some() {
                rel_id = found;
                return false;
            }
            true
        });
    }
    if doc.root.child("dgm:extLst").is_some_and(|e| e.elems().next().is_none()) {
        doc.root.remove_children("dgm:extLst");
    }
    let rels = txn.rels(&slide_part);
    let rel = rel_id.and_then(|id| rels.iter().find(|r| r.id == id).cloned()).or_else(|| rels.iter().find(|r| r.kind == "diagramDrawing" && &r.target == part).cloned());
    if let Some(r) = rel {
        txn.remove_rel(&slide_part, &r.id)?;
    }
    // Delen tas bort om inget annat blad har en relation till den.
    let used_elsewhere = txn.deck.slides.iter().enumerate().any(|(i, s)| i != t.slide && s.rels.iter().any(|r| &r.target == part));
    if !used_elsewhere {
        txn.remove_part(part)?;
    }
    Ok(())
}

// ------------------------------------------------------------------ duplicera

/// Ger en duplicerad SmartArt-ram (barn `child` i bladets `p:spTree`) egna kopior av diagrammets
/// delar: datamodellen, layouten, snabbformatet, färgerna och den sparade ritdelen, med nya delnamn
/// och relationer (`dgm:relIds` och `dsp:dataModelExt` pekar på kopiorna). `modelId` gäller bara
/// inom datamodellen och behålls.
pub fn copy_parts(txn: &mut Txn, slide_part: &str, child: usize) -> Result<(), String> {
    let doc = txn.doc(slide_part)?;
    let tree = doc.root.path_mut(&["p:cSld", "p:spTree"]).ok_or("p:spTree")?;
    let Some(XNode::Elem(frame)) = tree.children.get(child) else { return Err("ramen saknas".into()) };
    let mut ids = Vec::new();
    frame.walk(&mut |e| {
        if e.name == "dgm:relIds" {
            for a in ["r:dm", "r:lo", "r:qs", "r:cs"] {
                if let Some(id) = e.attr(a).filter(|id| !ids.contains(id)) {
                    ids.push(id);
                }
            }
        }
    });
    let raw = txn.raw_rels(slide_part);
    let rels = txn.rels(slide_part);
    let mut map = std::collections::HashMap::new();
    let mut new_ids = std::collections::HashMap::new();
    for id in &ids {
        let (Some(rel), Some(ty)) = (rels.iter().find(|r| &r.id == id && !r.external), raw.iter().find(|r| &r.0 == id).map(|r| r.1.clone())) else { continue };
        let copy = edit_ops::copy_part(txn, &rel.target, &mut map)?;
        new_ids.insert(id.clone(), new_rel(txn, slide_part, &ty, &copy)?);
        // Datamodellens sparade ritdel (`dsp:dataModelExt relId`, en relation från bladet).
        if rel.kind == "diagramData" {
            copy_drawing(txn, slide_part, &copy, &rels, &raw, &mut map)?;
        }
    }
    let doc = txn.doc(slide_part)?;
    let tree = doc.root.path_mut(&["p:cSld", "p:spTree"]).ok_or("p:spTree")?;
    if let Some(XNode::Elem(frame)) = tree.children.get_mut(child) {
        frame.walk_mut(&mut |e| {
            if e.name == "dgm:relIds" {
                for a in ["r:dm", "r:lo", "r:qs", "r:cs"] {
                    if let Some(n) = e.attr(a).and_then(|id| new_ids.get(&id)) {
                        e.set_attr(a, n);
                    }
                }
            }
        });
    }
    Ok(())
}

/// Kopierar ritdelen som datamodellen `data` (en kopia) pekar på och låter kopian peka på den nya.
fn copy_drawing(txn: &mut Txn, slide_part: &str, data: &str, rels: &[super::edit::RelInfo], raw: &[(String, String, String, bool)], map: &mut std::collections::HashMap<String, String>) -> Result<(), String> {
    let mut rel_id = None;
    txn.doc(data)?.root.walk(&mut |e| {
        if e.local() == "dataModelExt" {
            rel_id = e.attr("relId");
        }
    });
    let Some(id) = rel_id else { return Ok(()) };
    let (Some(rel), Some(ty)) = (rels.iter().find(|r| r.id == id && !r.external), raw.iter().find(|r| r.0 == id).map(|r| r.1.clone())) else { return Ok(()) };
    if !txn.exists(&rel.target) {
        return Ok(());
    }
    let copy = edit_ops::copy_part(txn, &rel.target, map)?;
    let new = new_rel(txn, slide_part, &ty, &copy)?;
    txn.doc(data)?.root.walk_mut(&mut |e| {
        if e.local() == "dataModelExt" {
            e.set_attr("relId", &new);
        }
    });
    Ok(())
}

/// En ny relation med typen `ty` (som den står) från `owner` till `target`; ger dess id.
fn new_rel(txn: &mut Txn, owner: &str, ty: &str, target: &str) -> Result<String, String> {
    let ids: std::collections::HashSet<String> = txn.rels(owner).into_iter().map(|r| r.id).collect();
    let mut n = ids.iter().filter_map(|i| i.strip_prefix("rId").and_then(|s| s.parse::<u64>().ok())).max().unwrap_or(0) + 1;
    while ids.contains(&format!("rId{n}")) {
        n += 1;
    }
    let id = format!("rId{n}");
    let dir = owner.rsplit_once('/').map_or("", |(d, _)| d);
    txn.add_rel_raw(owner, &id, ty, &super::edit::relative(dir, target), false)?;
    Ok(id)
}

// ------------------------------------------------------------------ redigeringsvyn

impl PptxTab {
    /// Börjar redigera SmartArt-noden under punkten; `false` om ingen nod finns där.
    pub(super) fn begin_smart_at(&mut self, slide: usize, x: f32, y: f32) -> bool {
        let Some(t) = target_at(&self.deck, slide, x, y) else { return false };
        if self.edit.text.as_ref().and_then(|ts| ts.smart.as_ref()).is_some_and(|s| s.same(&t)) {
            return true;
        }
        let Some((model, t)) = prepare(&self.deck, t, None) else { return false };
        let carets = carets(&self.deck, &t, &model);
        let caret = carets.as_ref().and_then(|c| c.hit(x, y)).unwrap_or_else(|| model.end());
        self.start_smart(model, t, carets, caret);
        true
    }

    /// Börjar redigera noden med markören sist i dess text.
    pub(super) fn begin_smart(&mut self, t: Target, fresh: bool) {
        let pt = t.pt.clone();
        let Some((model, t)) = prepare(&self.deck, t, fresh.then_some(pt.as_str())) else { return };
        let carets = carets(&self.deck, &t, &model);
        let caret = match t.paras.iter().rposition(|p| p.0 == pt) {
            Some(i) => Pos { para: i, ch: model.paras[i].len() },
            None => model.end(),
        };
        self.start_smart(model, t, carets, caret);
    }

    fn start_smart(&mut self, model: TextModel, t: Target, carets: Option<Carets>, caret: Pos) {
        self.end_text();
        self.edit.sel = Some(t.sel);
        self.edit.more.clear();
        self.edit.text = Some(TextState::for_smart(t.sel, model, caret, carets, t));
    }

    /// Enter, Tab eller Delete på noden: ändrar datamodellen och börjar redigera noden som följer.
    pub(super) fn smart_op(&mut self, t: Target, op: Op) {
        self.end_text();
        let mut next = None;
        let ok = self.apply(None, |txn| {
            next = restructure(txn, &t, op)?;
            Ok(())
        });
        if !ok {
            return;
        }
        let Some(pt) = next else { return };
        // Motorn har lagt ut diagrammet igen: noden hittas i dess ritdel. En ny nod har ingen text och
        // visas inte i en form med flera noder; den får ett tomt stycke där.
        let Some(mut target) = target_of(&self.deck, t.slide, &t.data_part, &pt) else { return };
        let fresh = op == Op::After;
        if !target.nodes.is_empty() {
            target.pt = pt;
        }
        self.begin_smart(target, fresh);
    }
}

/// Noden och ändringen för tangenten vid markören, se `key_op`. I en form med flera noder gäller den
/// styckets nod: Enter i slutet av nodens sista stycke, Backsteg/Delete i en nod med ett tomt stycke.
pub fn key_target(t: &Target, model: &TextModel, caret: Pos, key: egui::Key, shift: bool, command: bool) -> Option<(Target, Op)> {
    if t.nodes.is_empty() {
        return key_op(key, shift, command, caret == model.end(), model.text().is_empty()).map(|op| (t.clone(), op));
    }
    if t.paras.len() != model.paras.len() {
        return None;
    }
    let node = &t.paras.get(caret.para)?.0;
    let mine: Vec<usize> = t.paras.iter().enumerate().filter(|(_, p)| &p.0 == node).map(|(i, _)| i).collect();
    let para = &model.paras[caret.para];
    let at_end = caret.ch == para.len() && mine.last() == Some(&caret.para);
    let empty = para.len() == 0 && mine.len() == 1;
    let op = key_op(key, shift, command, at_end, empty)?;
    Some((Target { pt: node.clone(), ..t.clone() }, op))
}

/// Tangenten som ändrar noderna medan man skriver i en nod: Enter sist i noden (utan Skift) ger ett
/// syskon, Tab/Skift+Tab flyttar noden ned/upp en nivå och Backsteg/Delete i en tom nod tar bort den.
pub fn key_op(key: egui::Key, shift: bool, command: bool, at_end: bool, empty: bool) -> Option<Op> {
    use egui::Key;
    match key {
        Key::Enter if !shift && !command && at_end => Some(Op::After),
        Key::Tab if !command => Some(if shift { Op::Promote } else { Op::Demote }),
        Key::Backspace | Key::Delete if empty && !command => Some(Op::Remove),
        _ => None,
    }
}
