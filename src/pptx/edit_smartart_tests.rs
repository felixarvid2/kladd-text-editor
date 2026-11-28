//! Prov för redigering av SmartArt-text (`edit_smartart.rs`): text i nod med och utan PowerPoints
//! ritdel, nya, flyttade och borttagna noder, former med flera noder, duplicerade ramar, tur och retur
//! och `validate`.

use super::edit::Session;
use super::edit_smartart::{self, Op, Target};
use super::edit_tests::validate;
use super::edit_text::Pos;
use super::smartart_tests::{frame, layout, pptx, DGM, LIN_T};
use super::Deck;

/// Datamodellen: två noder "Ett" (a) och "Två" (b) med övergångar, presentationspunkter Pa/Pb med
/// `presOf`, och (om `drawing`) `dsp:dataModelExt` som pekar på ritdelen.
fn data(drawing: bool) -> String {
    let pt = |id: &str, t: &str| format!(r#"<dgm:pt modelId="{id}"><dgm:prSet phldrT="[Text]"/><dgm:spPr/><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="sv-SE" b="1"/><a:t>{t}</a:t></a:r></a:p></dgm:t></dgm:pt>"#);
    let tr = |id: &str, kind: &str, c: &str| format!(r#"<dgm:pt modelId="{id}" type="{kind}" cxnId="{c}"><dgm:prSet/><dgm:spPr/><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="sv-SE"/></a:p></dgm:t></dgm:pt>"#);
    let pres = |id: &str, of: &str| format!(r#"<dgm:pt modelId="{id}" type="pres"><dgm:prSet presAssocID="{of}" presName="node" presStyleLbl="node1" presStyleIdx="0" presStyleCnt="2"/><dgm:spPr/></dgm:pt>"#);
    let ext = if drawing {
        r#"<dgm:extLst><a:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" relId="rIdW" minVer="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:ext></dgm:extLst>"#
    } else {
        ""
    };
    format!(
        r#"<dgm:dataModel {DGM}><dgm:ptLst><dgm:pt modelId="doc" type="doc"><dgm:prSet csTypeId="urn:prov/colors"/></dgm:pt>{}{}{}{}{}{}{}{}</dgm:ptLst><dgm:cxnLst><dgm:cxn modelId="ca" srcId="doc" destId="a" srcOrd="0" destOrd="0" parTransId="a-p" sibTransId="a-s"/><dgm:cxn modelId="cb" srcId="doc" destId="b" srcOrd="1" destOrd="0" parTransId="b-p" sibTransId="b-s"/><dgm:cxn modelId="xa" type="presOf" srcId="a" destId="Pa" srcOrd="0" destOrd="0"/><dgm:cxn modelId="xb" type="presOf" srcId="b" destId="Pb" srcOrd="0" destOrd="0"/></dgm:cxnLst>{ext}</dgm:dataModel>"#,
        pt("a", "Ett"),
        tr("a-p", "parTrans", "ca"),
        tr("a-s", "sibTrans", "ca"),
        pt("b", "Två"),
        tr("b-p", "parTrans", "cb"),
        tr("b-s", "sibTrans", "cb"),
        pres("Pa", "a"),
        pres("Pb", "b")
    )
}

/// PowerPoints ritdel: Pa överst och Pb under (300 × 80 pt), med text i 20 pt.
fn drawing() -> String {
    let sp = |id: &str, y: i64, t: &str| {
        let e = |v: i64| v * 12_700;
        format!(
            r#"<dsp:sp modelId="{id}"><dsp:nvSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvSpPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="0" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="ED7D31"/></a:solidFill></dsp:spPr><dsp:style><a:lnRef idx="0"><a:scrgbClr r="0" g="0" b="0"/></a:lnRef><a:fillRef idx="1"><a:scrgbClr r="0" g="0" b="0"/></a:fillRef><a:effectRef idx="0"><a:scrgbClr r="0" g="0" b="0"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dsp:style><dsp:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p><a:r><a:rPr lang="sv-SE" sz="2000" b="1"/><a:t>{t}</a:t></a:r></a:p></dsp:txBody><dsp:txXfrm><a:off x="0" y="{}"/><a:ext cx="{}" cy="{}"/></dsp:txXfrm></dsp:sp>"#,
            e(y),
            e(300),
            e(80),
            e(y),
            e(300),
            e(80)
        )
    };
    format!(
        r#"<dsp:drawing xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr><dsp:grpSpPr/>{}{}</dsp:spTree></dsp:drawing>"#,
        sp("Pa", 0, "Ett"),
        sp("Pb", 100, "Två")
    )
}

struct Ed {
    deck: Deck,
    s: Session,
}

impl Ed {
    fn new(bytes: Vec<u8>) -> Ed {
        let deck = Deck::open(&bytes).unwrap();
        let s = Session::new(bytes, &deck);
        Ed { deck, s }
    }

    fn apply<R>(&mut self, f: impl FnOnce(&mut super::edit::Txn) -> Result<R, String>) -> R {
        let mut out = None;
        let a = self
            .s
            .apply(&self.deck, None, |t| {
                out = Some(f(t)?);
                Ok(())
            })
            .unwrap()
            .expect("ändring");
        self.deck = a.deck;
        out.unwrap()
    }

    fn save(&mut self) -> Vec<u8> {
        let (b, d) = self.s.save_bytes(&self.deck, "pptx", "pptx").unwrap();
        if let Some(d) = d {
            self.deck = d;
        }
        let e = validate(&b);
        assert!(e.is_empty(), "ogiltig fil: {e:#?}");
        b
    }

    fn text(&self) -> String {
        super::render::slide_scene(&self.deck, 0).text()
    }
}

fn part(bytes: &[u8], name: &str) -> Option<String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut f = z.by_name(name).ok()?;
    let mut s = String::new();
    std::io::Read::read_to_string(&mut f, &mut s).ok()?;
    Some(s)
}

/// Texten i datamodellens punkt `id`.
fn pt_text(data: &str, id: &str) -> String {
    let start = data.find(&format!(r#"<dgm:pt modelId="{id}""#)).unwrap_or_else(|| panic!("{id} saknas"));
    let end = start + data[start..].find("</dgm:pt>").unwrap();
    let mut out = String::new();
    for piece in data[start..end].split("<a:t>").skip(1) {
        out.push_str(piece.split("</a:t>").next().unwrap_or(""));
    }
    out
}

#[test]
fn text_i_nod_skrivs_till_datamodellen_och_ritdelen() {
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &data(true), &layout(LIN_T), Some(&drawing()));
    let mut ed = Ed::new(orig.clone());
    // Ramen vid (100, 100): Pb ligger på 200–280 pt.
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 240.0).expect("noden under punkten");
    assert_eq!((t.pt.as_str(), t.shape_id.as_str(), t.drawing_part.as_deref()), ("b", "Pb", Some("ppt/diagrams/drawing1.xml")));
    let mut m = edit_smartart::model(&ed.deck, &t).unwrap();
    assert_eq!(m.text(), "Två");
    assert!(edit_smartart::carets(&ed.deck, &t, &m).is_some(), "markörlägen");
    let end = m.end();
    m.insert(end, " och tre");
    ed.apply(|txn| edit_smartart::set_text(txn, &t, &m));
    assert!(ed.text().contains("Två och tre"), "{}", ed.text());
    let out = ed.save();
    // Datamodellen och ritdelen har samma text; datamodellens formatering (fet, utan storlek) behålls,
    // ritdelens storlek likaså.
    let d = part(&out, "ppt/diagrams/data1.xml").unwrap();
    let w = part(&out, "ppt/diagrams/drawing1.xml").unwrap();
    assert_eq!(pt_text(&d, "b"), "Två och tre");
    assert!(d.contains(r#"<a:rPr lang="sv-SE" b="1"/><a:t>Två och tre</a:t>"#), "{d}");
    assert!(w.contains(r#"<a:rPr lang="sv-SE" sz="2000" b="1"/><a:t>Två och tre</a:t>"#), "{w}");
    assert_eq!(pt_text(&d, "a"), "Ett");
    // Övriga delar orörda.
    for n in ["ppt/slides/slide1.xml", "ppt/diagrams/layout1.xml", "ppt/diagrams/colors1.xml"] {
        assert_eq!(part(&out, n), part(&orig, n), "{n}");
    }
    let again = Deck::open(&out).unwrap();
    assert!(super::render::slide_scene(&again, 0).text().contains("Två och tre"));
}

#[test]
fn ny_nod_tar_bort_ritdelen_och_laggs_ut_av_motorn() {
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &data(true), &layout(LIN_T), Some(&drawing()));
    let mut ed = Ed::new(orig);
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 140.0).unwrap();
    assert_eq!(t.pt, "a");
    let new = ed.apply(|txn| edit_smartart::restructure(txn, &t, Op::After)).expect("ny nod");
    // Ritdelen, relationen och hänvisningen är borta; motorn lägger ut tre noder.
    assert!(ed.deck.pkg.read("ppt/diagrams/drawing1.xml").is_none());
    assert!(ed.deck.drawings.keys().any(|k| k.ends_with("#kladd")));
    // Den nya noden går att skriva i (motorns ritdel), och texten syns efter omläggningen.
    let nt = Target { drawing_part: None, shape_id: String::new(), pt: new.clone(), ..t.clone() };
    let mut m = edit_smartart::model(&ed.deck, &nt).unwrap();
    assert_eq!(m.text(), "");
    assert!(edit_smartart::carets(&ed.deck, &nt, &m).is_some(), "den nya nodens form");
    m.insert(Pos::default(), "Ny");
    ed.apply(|txn| edit_smartart::set_text(txn, &nt, &m));
    let text = ed.text();
    let (i1, i2, i3) = (text.find("Ett").unwrap(), text.find("Ny").unwrap(), text.find("Två").unwrap());
    assert!(i1 < i2 && i2 < i3, "{text}");
    let out = ed.save();
    assert!(part(&out, "ppt/diagrams/drawing1.xml").is_none());
    let rels = part(&out, "ppt/slides/_rels/slide1.xml.rels").unwrap();
    assert!(!rels.contains("diagramDrawing"), "{rels}");
    let d = part(&out, "ppt/diagrams/data1.xml").unwrap();
    assert!(!d.contains("dataModelExt"), "{d}");
    assert_eq!(pt_text(&d, &new), "Ny");
    assert!(d.contains(&format!(r#"srcId="doc" destId="{new}" srcOrd="1""#)), "{d}");
    assert!(d.contains(r#"destId="b" srcOrd="2""#), "{d}");
    // Öppnas igen med samma utläggning.
    let again = Deck::open(&out).unwrap();
    let t2 = super::render::slide_scene(&again, 0).text();
    assert!(t2.contains("Ny") && t2.contains("Ett") && t2.contains("Två"), "{t2}");
}

#[test]
fn nod_flyttas_ned_och_upp_och_tom_nod_tas_bort() {
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &data(false), &layout(LIN_T), None);
    let mut ed = Ed::new(orig);
    let tb = edit_smartart::target_at(&ed.deck, 0, 250.0, 290.0).or_else(|| edit_smartart::target_at(&ed.deck, 0, 250.0, 240.0)).expect("noden b");
    assert_eq!((tb.pt.as_str(), tb.drawing_part.as_deref()), ("b", None));
    // Tab: b blir barn till a.
    assert_eq!(ed.apply(|txn| edit_smartart::restructure(txn, &tb, Op::Demote)).as_deref(), Some("b"));
    let d = String::from_utf8(ed.deck.pkg.read("ppt/diagrams/data1.xml").unwrap().to_vec()).unwrap();
    assert!(d.contains(r#"srcId="a" destId="b" srcOrd="0""#), "{d}");
    // Tab på den första noden ändrar inget.
    let ta = Target { pt: "a".into(), ..tb.clone() };
    let r = ed.s.apply(&ed.deck, None, |txn| edit_smartart::restructure(txn, &ta, Op::Demote).map(|r| assert!(r.is_none()))).unwrap();
    assert!(r.is_none(), "inget ändrat");
    // Skift+Tab: b tillbaka efter a.
    ed.apply(|txn| edit_smartart::restructure(txn, &tb, Op::Promote));
    let d = String::from_utf8(ed.deck.pkg.read("ppt/diagrams/data1.xml").unwrap().to_vec()).unwrap();
    assert!(d.contains(r#"srcId="doc" destId="b" srcOrd="1""#), "{d}");
    // En ny tom nod efter a tas bort igen; b behåller sin plats.
    let new = ed.apply(|txn| edit_smartart::restructure(txn, &ta, Op::After)).unwrap();
    let tn = Target { pt: new.clone(), ..tb.clone() };
    assert_eq!(ed.apply(|txn| edit_smartart::restructure(txn, &tn, Op::Remove)).as_deref(), Some("a"));
    let out = ed.save();
    let d = part(&out, "ppt/diagrams/data1.xml").unwrap();
    assert!(!d.contains(&new), "{d}");
    assert!(d.contains(r#"srcId="doc" destId="b" srcOrd="1""#), "{d}");
    // En nod med barn tas inte bort.
    let mut ed = Ed::new(out);
    ed.apply(|txn| edit_smartart::restructure(txn, &tb, Op::Demote));
    assert!(ed.s.apply(&ed.deck, None, |txn| edit_smartart::restructure(txn, &ta, Op::Remove).map(|r| assert!(r.is_none()))).unwrap().is_none());
}

#[test]
fn tangenterna_for_noder() {
    use egui::Key;
    assert_eq!(edit_smartart::key_op(Key::Enter, false, false, true, false), Some(Op::After));
    assert_eq!(edit_smartart::key_op(Key::Enter, false, false, false, false), None, "Enter mitt i texten delar stycket");
    assert_eq!(edit_smartart::key_op(Key::Enter, true, false, true, false), None, "Skift+Enter är radbrytning");
    assert_eq!(edit_smartart::key_op(Key::Tab, false, false, false, false), Some(Op::Demote));
    assert_eq!(edit_smartart::key_op(Key::Tab, true, false, false, false), Some(Op::Promote));
    assert_eq!(edit_smartart::key_op(Key::Backspace, false, false, true, true), Some(Op::Remove));
    assert_eq!(edit_smartart::key_op(Key::Delete, false, false, true, false), None);
}

/// Datamodell med en nod "Rubrik" (a) och barnen "Första" (k1) och "Andra" (k2); presentationspunkten
/// Pk visar båda barnen (`presOf` med `destOrd` 0 och 1), Pa rubriken.
fn multi_data() -> String {
    multi_data_with(&[("k1", "Första"), ("k2", "Andra")])
}

/// Som `multi_data` med barnen `kids`; alla visas i Pk.
fn multi_data_with(kids: &[(&str, &str)]) -> String {
    let pres = r#"<dgm:pt modelId="Pa" type="pres"><dgm:prSet presAssocID="a" presName="parent" presStyleLbl="node1" presStyleIdx="0" presStyleCnt="1"/><dgm:spPr/></dgm:pt><dgm:pt modelId="Pk" type="pres"><dgm:prSet presAssocID="a" presName="kids" presStyleLbl="node1" presStyleIdx="0" presStyleCnt="1"/><dgm:spPr/></dgm:pt>"#;
    let ext = r#"<dgm:extLst><a:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" relId="rIdW" minVer="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:ext></dgm:extLst>"#;
    let d = super::smartart_tests::data(&[("a", "Rubrik", kids)], pres, ext);
    // Kopplingarna i omvänd ordning: ordningen i formen är `destOrd`.
    let mut cx = String::new();
    for (i, (k, _)) in kids.iter().enumerate().rev() {
        cx.push_str(&format!(r#"<dgm:cxn modelId="x{k}" type="presOf" srcId="{k}" destId="Pk" srcOrd="{i}" destOrd="{i}"/>"#));
    }
    d.replace("</dgm:cxnLst>", &format!(r#"<dgm:cxn modelId="xa" type="presOf" srcId="a" destId="Pa" srcOrd="0" destOrd="0"/>{cx}</dgm:cxnLst>"#))
}

/// PowerPoints ritdel för `multi_data`: Pa överst, Pk under med ett stycke (nivå 1, punkt) per barn.
fn multi_drawing() -> String {
    multi_drawing_with(&["Första", "Andra"])
}

/// Som `multi_drawing` med styckena `kids` i Pk (tom text = ett tomt stycke).
fn multi_drawing_with(kids: &[&str]) -> String {
    let e = |v: i64| v * 12_700;
    let sp = |id: &str, y: i64, paras: &str| format!(r#"<dsp:sp modelId="{id}"><dsp:nvSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvSpPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="0" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></dsp:spPr><dsp:style><a:lnRef idx="0"><a:scrgbClr r="0" g="0" b="0"/></a:lnRef><a:fillRef idx="1"><a:scrgbClr r="0" g="0" b="0"/></a:fillRef><a:effectRef idx="0"><a:scrgbClr r="0" g="0" b="0"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="dk1"/></a:fontRef></dsp:style><dsp:txBody><a:bodyPr anchor="t"/><a:lstStyle/>{paras}</dsp:txBody><dsp:txXfrm><a:off x="0" y="{}"/><a:ext cx="{}" cy="{}"/></dsp:txXfrm></dsp:sp>"#, e(y), e(300), e(80), e(y), e(300), e(80));
    let kid = |t: &str| {
        let run = if t.is_empty() { r#"<a:endParaRPr lang="sv-SE" sz="1600"/>"#.to_owned() } else { format!(r#"<a:r><a:rPr lang="sv-SE" sz="1600"/><a:t>{t}</a:t></a:r>"#) };
        format!(r#"<a:p><a:pPr marL="171450" lvl="1" indent="-171450"><a:buChar char="•"/></a:pPr>{run}</a:p>"#)
    };
    format!(
        r#"<dsp:drawing xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr><dsp:grpSpPr/>{}{}</dsp:spTree></dsp:drawing>"#,
        sp("Pa", 0, r#"<a:p><a:r><a:rPr lang="sv-SE" sz="2000"/><a:t>Rubrik</a:t></a:r></a:p>"#),
        sp("Pk", 100, &kids.iter().map(|k| kid(k)).collect::<String>())
    )
}

/// Layout där varje nod är en form med sin text och sina barns (`presOf axis="desOrSelf"`).
const DES_T: &str = r#"<dgm:layoutNode name="root"><dgm:alg type="lin"><dgm:param type="linDir" val="fromT"/></dgm:alg><dgm:shape/><dgm:presOf/>
<dgm:constrLst><dgm:constr type="w" for="ch" forName="node" refType="w"/><dgm:constr type="h" for="ch" forName="node" refType="h"/><dgm:constr type="primFontSz" for="ch" forName="node" op="equ" val="24"/><dgm:constr type="secFontSz" for="ch" forName="node" op="equ" val="18"/></dgm:constrLst>
<dgm:forEach name="f" axis="ch" ptType="node"><dgm:layoutNode name="node" styleLbl="node1"><dgm:varLst><dgm:bulletEnabled val="1"/></dgm:varLst><dgm:alg type="tx"><dgm:param type="stBulletLvl" val="1"/></dgm:alg><dgm:shape type="rect"/><dgm:presOf axis="desOrSelf" ptType="node"/></dgm:layoutNode></dgm:forEach></dgm:layoutNode>"#;

/// Datamodellens text per stycke i punkten `id`.
fn pt_paras(data: &str, id: &str) -> Vec<String> {
    let start = data.find(&format!(r#"<dgm:pt modelId="{id}""#)).unwrap_or_else(|| panic!("{id} saknas"));
    let end = start + data[start..].find("</dgm:pt>").unwrap();
    let seg = data[start..end].replace("<a:p/>", "<a:p></a:p>");
    seg.split("<a:p>").skip(1).map(|p| p.split("<a:t>").skip(1).map(|x| x.split("</a:t>").next().unwrap_or("")).collect()).collect()
}

#[test]
fn flera_noder_i_en_form_med_ritdel() {
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &multi_data(), &layout(LIN_T), Some(&multi_drawing()));
    let mut ed = Ed::new(orig);
    // Pk ligger på 200–280 pt och visar k1 och k2 (efter `destOrd`, inte kopplingarnas ordning).
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 240.0).expect("formen med barnen");
    assert_eq!((t.shape_id.as_str(), t.nodes.clone()), ("Pk", vec!["k1".to_owned(), "k2".to_owned()]));
    let (mut m, t) = edit_smartart::prepare(&ed.deck, t, None).expect("styckena stämmer med noderna");
    assert_eq!(t.paras, vec![("k1".to_owned(), "Första".to_owned()), ("k2".to_owned(), "Andra".to_owned())]);
    assert!(edit_smartart::carets(&ed.deck, &t, &m).is_some(), "markörlägen");
    // Text i första stycket går till k1; Enter mitt i andra stycket delar det, och båda delarna hör till k2.
    m.insert(Pos { para: 0, ch: 6 }, " punkt");
    let t = edit_smartart::remap(t, &m);
    ed.apply(|txn| edit_smartart::set_text(txn, &t, &m));
    m.split_para(Pos { para: 1, ch: 2 });
    let t = edit_smartart::remap(t, &m);
    assert_eq!(t.paras.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["k1", "k2", "k2"]);
    ed.apply(|txn| edit_smartart::set_text(txn, &t, &m));
    let out = ed.save();
    let d = part(&out, "ppt/diagrams/data1.xml").unwrap();
    let w = part(&out, "ppt/diagrams/drawing1.xml").unwrap();
    assert_eq!(pt_paras(&d, "k1"), ["Första punkt"]);
    assert_eq!(pt_paras(&d, "k2"), ["An", "dra"]);
    assert_eq!(pt_text(&d, "a"), "Rubrik");
    // Datamodellen får inte formens nivå och punkter; ritdelen har samma text som datamodellen.
    assert!(!d.contains("lvl=\"1\"") && !d.contains("buChar"), "{d}");
    let start = w.find(r#"modelId="Pk""#).unwrap();
    let shown: Vec<String> = w[start..].split("<a:p>").skip(1).map(|p| p.split("<a:t>").skip(1).map(|x| x.split("</a:t>").next().unwrap()).collect()).collect();
    assert_eq!(shown, ["Första punkt", "An", "dra"]);
    let again = Deck::open(&out).unwrap();
    assert!(super::render::slide_scene(&again, 0).text().contains("Första punkt"));
}

#[test]
fn tom_nod_som_tomt_stycke_och_ensamt_barn() {
    // PowerPoint visar ibland en nod utan text som ett tomt stycke: det hör till noden.
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &multi_data_with(&[("k1", "Första"), ("k2", "Andra"), ("k3", "")]), &layout(LIN_T), Some(&multi_drawing_with(&["Första", "Andra", ""])));
    let mut ed = Ed::new(orig);
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 240.0).unwrap();
    let (mut m, t) = edit_smartart::prepare(&ed.deck, t, None).expect("det tomma stycket hör till k3");
    assert_eq!(t.paras.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["k1", "k2", "k3"]);
    m.insert(Pos { para: 2, ch: 0 }, "Tre");
    let t = edit_smartart::remap(t, &m);
    ed.apply(|txn| edit_smartart::set_text(txn, &t, &m));
    let out = ed.save();
    assert_eq!(pt_paras(&part(&out, "ppt/diagrams/data1.xml").unwrap(), "k3"), ["Tre"]);
    // Ett ensamt barn i en annan nods form (`presAssocID` = föräldern) skrivs som en form med flera noder:
    // utan formens nivå och punkt i datamodellen.
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &multi_data_with(&[("k1", "Första")]), &layout(LIN_T), Some(&multi_drawing_with(&["Första"])));
    let mut ed = Ed::new(orig);
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 240.0).unwrap();
    assert_eq!(t.nodes, ["k1"]);
    let (mut m, t) = edit_smartart::prepare(&ed.deck, t, None).unwrap();
    let end = m.end();
    m.insert(end, " barn");
    let t = edit_smartart::remap(t, &m);
    ed.apply(|txn| edit_smartart::set_text(txn, &t, &m));
    let out = ed.save();
    let d = part(&out, "ppt/diagrams/data1.xml").unwrap();
    assert_eq!(pt_paras(&d, "k1"), ["Första barn"]);
    assert!(!d.contains("lvl=\"1\"") && !d.contains("buChar"), "{d}");
}

#[test]
fn flera_noder_utan_ritdel_enter_ger_syskon() {
    let d = multi_data().replace(r#"<dgm:extLst><a:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" relId="rIdW" minVer="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:ext></dgm:extLst>"#, "");
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &d, &layout(DES_T), None);
    let mut ed = Ed::new(orig);
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 200.0).expect("motorns form");
    assert_eq!((t.drawing_part.as_deref(), t.nodes.clone()), (None, vec!["a".to_owned(), "k1".to_owned(), "k2".to_owned()]));
    let (m, t) = edit_smartart::prepare(&ed.deck, t, None).expect("motorns stycken");
    assert_eq!(m.paras.len(), 3);
    // Enter sist i k1:s stycke ger ett syskon efter k1; Enter mitt i stycket gör det inte.
    use egui::Key;
    assert!(edit_smartart::key_target(&t, &m, Pos { para: 1, ch: 2 }, Key::Enter, false, false).is_none());
    let (tk, op) = edit_smartart::key_target(&t, &m, Pos { para: 1, ch: 6 }, Key::Enter, false, false).expect("Enter");
    assert_eq!((tk.pt.as_str(), op), ("k1", Op::After));
    let new = ed.apply(|txn| edit_smartart::restructure(txn, &tk, op)).expect("ny nod");
    // Den nya, tomma noden visas inte av motorn men får ett tomt stycke i formen under redigeringen.
    let nt = edit_smartart::target_of(&ed.deck, 0, &tk.data_part, &new).expect("formen med den nya noden");
    let (mut m, nt) = edit_smartart::prepare(&ed.deck, Target { pt: new.clone(), ..nt }, Some(&new)).expect("modell");
    assert_eq!(m.paras.iter().map(|p| p.text()).collect::<Vec<_>>(), ["Rubrik", "Första", "", "Andra"]);
    assert!(edit_smartart::carets(&ed.deck, &nt, &m).is_some());
    // Backsteg i den tomma noden tar bort den.
    assert_eq!(edit_smartart::key_target(&nt, &m, Pos { para: 2, ch: 0 }, Key::Backspace, false, false).map(|(t, op)| (t.pt, op)), Some((new.clone(), Op::Remove)));
    m.insert(Pos { para: 2, ch: 0 }, "Ny");
    let nt = edit_smartart::remap(nt, &m);
    ed.apply(|txn| edit_smartart::set_text(txn, &nt, &m));
    let text = ed.text();
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} saknas i {text}"));
    assert!(at("Första") < at("Ny") && at("Ny") < at("Andra"), "{text}");
    let out = ed.save();
    let d = part(&out, "ppt/diagrams/data1.xml").unwrap();
    assert_eq!(pt_paras(&d, &new), ["Ny"]);
    assert_eq!(pt_paras(&d, "k1"), ["Första"]);
    assert!(d.contains(&format!(r#"srcId="a" destId="{new}" srcOrd="1""#)), "{d}");
    // Tab på den nya noden gör den till barn till k1 (och den syns kvar i samma form).
    let (tt, op) = edit_smartart::key_target(&nt, &m, Pos { para: 2, ch: 2 }, Key::Tab, false, false).unwrap();
    assert_eq!(ed.apply(|txn| edit_smartart::restructure(txn, &tt, op)).as_deref(), Some(new.as_str()));
    let t3 = edit_smartart::target_of(&ed.deck, 0, &tt.data_part, &new).expect("samma form");
    assert!(t3.nodes.contains(&"k1".to_owned()));
}

#[test]
fn styckena_foljer_sina_noder() {
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &multi_data(), &layout(LIN_T), Some(&multi_drawing()));
    let ed = Ed::new(orig);
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0, 240.0).unwrap();
    let (m0, t) = edit_smartart::prepare(&ed.deck, t, None).unwrap();
    let nodes = |t: &Target| t.paras.iter().map(|p| p.0.clone()).collect::<Vec<_>>();
    // Backsteg först i andra stycket slår ihop styckena: texten hör till k1.
    let mut m = m0.clone();
    m.delete(Pos { para: 0, ch: 6 }, Pos { para: 1, ch: 0 });
    assert_eq!(nodes(&edit_smartart::remap(t.clone(), &m)), ["k1"]);
    // Allt i första stycket borttaget: stycket (tomt) hör fortfarande till k1.
    let mut m = m0.clone();
    m.delete(Pos { para: 0, ch: 0 }, Pos { para: 0, ch: 6 });
    let t2 = edit_smartart::remap(t.clone(), &m);
    assert_eq!(nodes(&t2), ["k1", "k2"]);
    m.insert(Pos { para: 0, ch: 0 }, "Ny");
    assert_eq!(nodes(&edit_smartart::remap(t2, &m)), ["k1", "k2"]);
    // Inklistrade rader i det sista stycket hör till k2.
    let mut m = m0.clone();
    m.insert(Pos { para: 1, ch: 5 }, "\nTre\nFyra");
    assert_eq!(nodes(&edit_smartart::remap(t, &m)), ["k1", "k2", "k2", "k2"]);
}

#[test]
fn duplicerad_smartart_far_egna_delar() {
    let orig = pptx(&frame(100.0, 100.0, 300.0, 200.0), &data(true), &layout(LIN_T), Some(&drawing()));
    let mut ed = Ed::new(orig);
    let info = super::edit_ops::shapes(&ed.deck, 0).into_iter().find(|s| s.kind == super::edit_ops::Kind::Frame).unwrap();
    ed.apply(|txn| super::edit_ops::duplicate_shape(txn, 0, info.index, info.id));
    let out = ed.save();
    let rels = part(&out, "ppt/slides/_rels/slide1.xml.rels").unwrap();
    for p in ["data2.xml", "layout2.xml", "quickStyle2.xml", "colors2.xml", "drawing2.xml"] {
        assert!(rels.contains(&format!("../diagrams/{p}")), "{p}: {rels}");
        assert_eq!(part(&out, &format!("ppt/diagrams/{p}")).is_some(), true, "{p}");
    }
    // Kopians ram pekar på kopiorna, kopians datamodell på den kopierade ritdelen.
    let slide = part(&out, "ppt/slides/slide1.xml").unwrap();
    let rel_of = |target: &str| {
        let i = rels.find(&format!(r#"Target="../diagrams/{target}""#)).unwrap();
        let s = rels[..i].rfind("<Relationship ").unwrap();
        rels[s..].split("Id=\"").nth(1).unwrap().split('"').next().unwrap().to_owned()
    };
    assert!(slide.contains(&format!(r#"r:dm="{}""#, rel_of("data2.xml"))), "{slide}");
    assert!(slide.contains(&format!(r#"r:cs="{}""#, rel_of("colors2.xml"))), "{slide}");
    assert!(slide.contains(r#"r:dm="rIdD""#), "originalet orört");
    let d2 = part(&out, "ppt/diagrams/data2.xml").unwrap();
    assert!(d2.contains(&format!(r#"relId="{}""#, rel_of("drawing2.xml"))), "{d2}");
    assert!(part(&out, "ppt/diagrams/data1.xml").unwrap().contains(r#"relId="rIdW""#));
    // Båda ritas, och text i kopian ändrar inte originalet.
    let mut ed = Ed::new(out);
    assert_eq!(ed.text().matches("Två").count(), 2, "{}", ed.text());
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0 + 18.0, 240.0 + 18.0).expect("kopians nod");
    assert_eq!(t.data_part, "ppt/diagrams/data2.xml");
    let mut m = edit_smartart::model(&ed.deck, &t).unwrap();
    let end = m.end();
    m.insert(end, " kopia");
    ed.apply(|txn| edit_smartart::set_text(txn, &t, &m));
    let out = ed.save();
    assert_eq!(pt_text(&part(&out, "ppt/diagrams/data2.xml").unwrap(), "b"), "Två kopia");
    assert_eq!(pt_text(&part(&out, "ppt/diagrams/data1.xml").unwrap(), "b"), "Två");
    assert!(part(&out, "ppt/diagrams/drawing2.xml").unwrap().contains("Två kopia"));
    assert!(!part(&out, "ppt/diagrams/drawing1.xml").unwrap().contains("kopia"));
    // En ny nod i kopian tar bort kopians ritdel men inte originalets; kopian läggs ut av motorn och
    // får inte originalets ritdel (bladets enda kvarvarande).
    let mut ed = Ed::new(out);
    let t = edit_smartart::target_at(&ed.deck, 0, 250.0 + 18.0, 240.0 + 18.0).unwrap();
    ed.apply(|txn| edit_smartart::restructure(txn, &t, Op::After));
    let out = ed.save();
    assert!(part(&out, "ppt/diagrams/drawing2.xml").is_none());
    assert!(part(&out, "ppt/diagrams/drawing1.xml").is_some());
    assert!(part(&out, "ppt/slides/_rels/slide1.xml.rels").unwrap().contains(r#"Id="rIdW""#));
    assert!(part(&out, "ppt/diagrams/data1.xml").unwrap().contains(r#"relId="rIdW""#));
    let ed = Ed::new(out);
    let all = edit_smartart::targets(&ed.deck, 0);
    let drawing_of = |data: &str| all.iter().filter(|t| t.data_part == data).map(|t| t.drawing_part.clone()).collect::<Vec<_>>();
    assert_eq!(drawing_of("ppt/diagrams/data1.xml"), [Some("ppt/diagrams/drawing1.xml".to_owned()), Some("ppt/diagrams/drawing1.xml".to_owned())]);
    assert_eq!(drawing_of("ppt/diagrams/data2.xml"), [None, None, None], "kopian: tre noder ur motorn");
}

/// Redigerar SmartArt i alla presentationer under `KLADD_PPTX_SWEEP`: i varje diagram skrivs text i en
/// nod i egen form och i en form med flera noder, filen sparas och
/// valideras; sedan läggs en nod till, och ramen dupliceras; filen sparas, valideras och öppnas igen.
/// `cargo test smartart_alla -- --ignored --nocapture`.
#[test]
#[ignore]
fn smartart_alla() {
    let Some(root) = std::env::var_os("KLADD_PPTX_SWEEP") else { return };
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pptx")) {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(std::path::Path::new(&root), &mut files);
    files.sort();
    let (mut edited, mut multi, mut skipped, mut dup, mut refused, mut problems) = (0, 0, 0, 0, 0, Vec::new());
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else { continue };
        if !bytes.windows(17).any(|w| w == b"ppt/diagrams/data") {
            continue;
        }
        let Ok(deck) = Deck::open(&bytes) else { continue };
        if !validate(&bytes).is_empty() {
            continue;
        }
        let name = f.display().to_string();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(usize, usize, usize, usize, usize), String> {
            let (mut n, mut nm, mut ns, mut nd, mut nr) = (0, 0, 0, 0, 0);
            let check = |ed: &mut Ed, what: &str, slide: usize| -> Result<(), String> {
                let (out, _) = ed.s.save_bytes(&ed.deck, "pptx", "pptx")?;
                let e = validate(&out);
                if !e.is_empty() {
                    return Err(format!("bild {}: {what}: {e:?}", slide + 1));
                }
                Deck::open(&out).map_err(|e| format!("bild {}: {what}: öppnas inte igen: {e}", slide + 1))?;
                Ok(())
            };
            for slide in 0..deck.slides.len() {
                if super::smartart::diagram_frames(&deck, slide).is_empty() {
                    continue;
                }
                // Den första formen med en nod och den första med flera.
                let all = edit_smartart::targets(&deck, slide);
                let one = all.iter().find(|t| t.nodes.is_empty()).cloned();
                let many = all.iter().find(|t| !t.nodes.is_empty()).cloned();
                for t in [one, many].into_iter().flatten() {
                    let is_many = !t.nodes.is_empty();
                    let mut ed = Ed { deck: Deck::open(&bytes).map_err(|e| e.to_string())?, s: Session::new(bytes.clone(), &deck) };
                    let Some((mut m, t)) = edit_smartart::prepare(&ed.deck, t, None) else {
                        ns += 1;
                        continue;
                    };
                    let end = m.end();
                    m.insert(end, " Kladd");
                    let t = edit_smartart::remap(t, &m);
                    let a = ed.s.apply(&ed.deck, None, |txn| edit_smartart::set_text(txn, &t, &m))?.ok_or("ingen ändring")?;
                    ed.deck = a.deck;
                    check(&mut ed, "text", slide)?;
                    let last = t.paras.last().map_or(t.pt.clone(), |p| p.0.clone());
                    let tn = Target { pt: last, ..t.clone() };
                    let mut new = None;
                    let a = match ed.s.apply(&ed.deck, None, |txn| {
                        new = edit_smartart::restructure(txn, &tn, Op::After)?;
                        Ok(())
                    }) {
                        // Diagram som motorn inte kan lägga ut får inga nya noder (texten är redan provad).
                        Err(e) if e.starts_with("Kladd kan inte lägga ut") => {
                            nr += 1;
                            n += 1;
                            nm += usize::from(is_many);
                            continue;
                        }
                        r => r?,
                    };
                    // Ingen ändring: noden är dokumentets punkt (ingen förälder).
                    let Some(a) = a else {
                        n += 1;
                        nm += usize::from(is_many);
                        continue;
                    };
                    ed.deck = a.deck;
                    check(&mut ed, "ny nod", slide)?;
                    // Den nya noden går att skriva i (motorns ritdel, med ett tomt stycke i en form med flera noder).
                    let new = new.ok_or("ingen ny nod")?;
                    let nt = edit_smartart::target_of(&ed.deck, slide, &t.data_part, &new).ok_or("den nya noden syns inte")?;
                    let nt = if nt.nodes.is_empty() { nt } else { Target { pt: new.clone(), ..nt } };
                    let (mut m, nt) = edit_smartart::prepare(&ed.deck, nt, Some(&new)).ok_or("den nya noden går inte att redigera")?;
                    let at = nt.paras.iter().position(|p| p.0 == new).map_or(m.end(), |i| Pos { para: i, ch: 0 });
                    m.insert(at, "Ny");
                    let nt = edit_smartart::remap(nt, &m);
                    let a = ed.s.apply(&ed.deck, None, |txn| edit_smartart::set_text(txn, &nt, &m))?.ok_or("ingen text i den nya noden")?;
                    ed.deck = a.deck;
                    check(&mut ed, "text i ny nod", slide)?;
                    n += 1;
                    nm += usize::from(is_many);
                }
                // Duplicera varje SmartArt-ram på bilden.
                let mut ed = Ed { deck: Deck::open(&bytes).map_err(|e| e.to_string())?, s: Session::new(bytes.clone(), &deck) };
                let frames: Vec<_> = super::edit_ops::shapes(&ed.deck, slide).into_iter().filter(|i| i.kind == super::edit_ops::Kind::Frame && super::edit_ops::node(&ed.deck, slide, i.index).and_then(|g| g.path(&["a:graphic", "a:graphicData"])).and_then(|g| g.attr("uri")).is_some_and(|u| u.ends_with("/diagram"))).collect();
                for i in frames.iter().rev() {
                    let a = ed.s.apply(&ed.deck, None, |txn| super::edit_ops::duplicate_shape(txn, slide, i.index, i.id).map(|_| ()))?.ok_or("ingen kopia")?;
                    ed.deck = a.deck;
                    nd += 1;
                }
                if !frames.is_empty() {
                    check(&mut ed, "duplicerad", slide)?;
                }
            }
            Ok((n, nm, ns, nd, nr))
        }));
        match r {
            Ok(Ok((n, nm, ns, nd, nr))) => {
                refused += nr;
                edited += n;
                multi += nm;
                skipped += ns;
                dup += nd;
            }
            Ok(Err(e)) => problems.push(format!("{name}: {e}")),
            Err(_) => problems.push(format!("{name}: panik")),
        }
    }
    println!("{edited} former redigerade ({multi} med flera noder, {skipped} hoppades över; {refused} diagram kan motorn inte lägga ut, så inga nya noder), {dup} ramar duplicerade");
    assert!(problems.is_empty(), "{problems:#?}");
}
