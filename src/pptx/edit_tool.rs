//! Verktygsfunktioner för assistenten: läsa och ändra presentationen utan gränssnitt. Alla ändringar i
//! ett anrop blir ett ångra-steg och görs helt eller inte alls. Felen är korta meningar riktade till
//! modellen (indatan kommer från en modell och kan vara vad som helst).

use serde_json::{Map, Value, json};

use super::edit::{NS_A, NS_P, Session};
use super::edit_ops::{self, Kind, ShapeInfo, Xf};
use super::edit_text::{self, TextModel};
use super::edit_view::Sel;
use super::edit_xml::{self, XDoc, XElem};
use super::view::PptxTab;
use super::Deck;

/// Högst så många ändringar i ett anrop.
const MAX_EDITS: usize = 100;
/// Högst så många tecken text per form och i anteckningar (vid läsning och skrivning).
const MAX_TEXT: usize = 50_000;
/// Högst så många former som listas för en bild.
const MAX_SHAPES: usize = 500;
/// Största bild som infogas.
const MAX_PICTURE: usize = 20 * 1024 * 1024;
/// Punkter per EMU-enhet.
const EMU_PT: f64 = 12_700.0;
/// Största mått och läge i punkter (en bild är högst 4 000 punkter bred).
const MAX_PT: f64 = 20_000.0;

fn pt(emu: i64) -> f64 {
    (emu as f64 / EMU_PT * 10.0).round() / 10.0
}

fn emu(pt: f64) -> i64 {
    (pt * EMU_PT).round() as i64
}

fn cap(s: String) -> String {
    if s.chars().count() <= MAX_TEXT { s } else { s.chars().take(MAX_TEXT).collect() }
}

fn kind_name(k: Kind, table: bool) -> &'static str {
    match k {
        Kind::Shape => "shape",
        Kind::Connector => "connector",
        Kind::Picture => "picture",
        Kind::Group => "group",
        Kind::Frame if table => "table",
        Kind::Frame | Kind::Other => "frame",
    }
}

fn find_table(e: &XElem) -> Option<&XElem> {
    if e.name == "a:tbl" {
        return Some(e);
    }
    e.elems().find_map(find_table)
}

/// Tabellens text: celler åtskilda av tabb, rader av radslut.
fn table_text(tbl: &XElem, scope: &[(String, String)]) -> String {
    let cell = |tc: &XElem| TextModel::from_body(tc.child("a:txBody"), scope, "a").text().replace('\n', " ");
    let row = |tr: &XElem| tr.elems().filter(|c| c.name == "a:tc").map(cell).collect::<Vec<_>>().join("\t");
    tbl.elems().filter(|r| r.name == "a:tr").map(row).collect::<Vec<_>>().join("\n")
}

/// Formens text och om det är en tabell (`None` = formen har ingen läsbar text).
fn shape_text(doc: Option<&XDoc>, info: &ShapeInfo) -> (Option<String>, bool) {
    let Some(doc) = doc else { return (None, false) };
    let Some(raw) = edit_ops::raw_shape(doc, info.index) else { return (None, false) };
    let scope = doc.root_scope();
    match info.kind {
        Kind::Shape => (Some(TextModel::from_body(raw.child("p:txBody"), &scope, "a").text()), false),
        Kind::Frame => match find_table(raw) {
            Some(tbl) => (Some(table_text(tbl, &scope)), true),
            None => (None, false),
        },
        _ => (None, false),
    }
}

impl PptxTab {
    /// Bild `slide` (från 1; `None` = aktuell) med former, anteckningar och layouter.
    pub fn tool_read(&mut self, slide: Option<usize>) -> Result<Value, String> {
        let n = self.count();
        if n == 0 {
            return Err("Presentationen har inga bilder.".into());
        }
        let i = match slide {
            None => self.current,
            Some(s) if (1..=n).contains(&s) => s - 1,
            Some(s) => return Err(format!("Bild {s} finns inte. Presentationen har {n} bilder.")),
        };
        let infos = self.shapes_on(i);
        let doc = self.deck.pkg.read(&self.deck.slides[i].part).and_then(edit_xml::parse);
        let shapes: Vec<Value> = infos
            .iter()
            .take(MAX_SHAPES)
            .map(|s| {
                let (text, table) = shape_text(doc.as_ref(), s);
                let mut o = json!({
                    "id": s.id,
                    "kind": kind_name(s.kind, table),
                    "x": pt(s.xf.x), "y": pt(s.xf.y), "width": pt(s.xf.cx), "height": pt(s.xf.cy),
                    "editable_text": s.kind == Kind::Shape && !s.alternate,
                });
                if let Some(ph) = &s.ph {
                    o["placeholder"] = ph.as_str().into();
                }
                if s.xf.rot != 0 {
                    o["rotation"] = ((s.xf.rot_deg() as f64 * 10.0).round() / 10.0).into();
                }
                if let Some(text) = text {
                    o["text"] = cap(text).into();
                }
                o
            })
            .collect();
        let layouts: Vec<Value> = self
            .deck
            .layouts
            .iter()
            .enumerate()
            .map(|(k, l)| {
                let name = l.root.child("p:cSld").and_then(|c| c.attr("name")).filter(|n| !n.is_empty());
                json!({"layout": k + 1, "name": name.map_or_else(|| format!("Layout {}", k + 1), str::to_owned)})
            })
            .collect();
        let (w, h) = self.deck.size_emu;
        Ok(json!({
            "slide": i + 1,
            "slides": n,
            "size": [pt(w), pt(h)],
            "hidden": self.deck.slides[i].hidden,
            "shapes": shapes,
            "notes": cap(super::notes::notes_text(&self.deck, i)),
            "layouts": layouts,
        }))
    }

    /// Gör ändringarna i ordning som ett ångra-steg, eller inga alls om någon misslyckas.
    pub fn tool_edit(&mut self, edits: &[Value]) -> Result<String, String> {
        if edits.is_empty() {
            return Err("Inga ändringar angavs.".into());
        }
        if edits.len() > MAX_EDITS {
            return Err(format!("För många ändringar: högst {MAX_EDITS} per anrop."));
        }
        self.end_text();
        let cp = self.edit.session.checkpoint();
        let mut run = Run { session: &mut self.edit.session, base: &self.deck, newest: None, signature: false, last: self.current, info: Vec::new() };
        let mut failed = None;
        for (n, e) in edits.iter().enumerate() {
            if let Err(msg) = run.edit(e) {
                failed = Some(format!("Ändring {}: {msg}", n + 1));
                break;
            }
        }
        let (newest, signature, last, info) = (run.newest.take(), run.signature, run.last, run.info);
        if let Some(msg) = failed {
            // Presentationen i fliken byts först nedan, så den är orörd; bara historiken ska tillbaka.
            let _ = self.edit.session.rollback(newest.as_ref().unwrap_or(&self.deck), cp);
            return Err(format!("{msg} Ingen ändring gjordes."));
        }
        self.edit.session.collapse(cp);
        if !self.editing() {
            self.toggle_edit();
        }
        self.edit.sel = None;
        self.edit.more.clear();
        self.edit.drag = None;
        self.edit.notes = None;
        if let Some(d) = newest {
            if signature {
                self.edit.notices.push((crate::i18n::t("Presentationen var digitalt signerad. Signaturen togs bort eftersom filen ändrades.").to_owned(), false));
            }
            self.set_deck(d);
        }
        self.go_to(last);
        let n = edits.len();
        let mut out = format!("Gjorde {n} {}.", if n == 1 { "ändring" } else { "ändringar" });
        for s in info {
            out.push(' ');
            out.push_str(&s);
        }
        Ok(format!("{out} Bild {} visas.", self.current + 1))
    }

    /// Infogar en bild (PNG, JPEG eller GIF) mitt på aktuell bild.
    pub fn tool_insert_picture(&mut self, bytes: Vec<u8>, name: &str) -> Result<String, String> {
        if bytes.len() > MAX_PICTURE {
            return Err("Bilden är för stor: högst 20 MB.".into());
        }
        if self.count() == 0 {
            return Err("Presentationen har inga bilder.".into());
        }
        self.end_text();
        let slide = self.current;
        let name: String = name.chars().take(100).collect();
        let mut idx = 0;
        let deck = self.deck.clone();
        let applied = self.edit.session.apply(&deck, None, |txn| {
            idx = edit_ops::insert_picture(txn, slide, bytes, &name)?;
            Ok(())
        })?;
        let Some(a) = applied else { return Err("Bilden kunde inte infogas.".into()) };
        if a.signature_removed {
            self.edit.notices.push((crate::i18n::t("Presentationen var digitalt signerad. Signaturen togs bort eftersom filen ändrades.").to_owned(), false));
        }
        self.set_deck(a.deck);
        if !self.editing() {
            self.toggle_edit();
        }
        self.end_text();
        let id = self.shapes_on(slide).into_iter().find(|s| s.index == idx);
        self.edit.more.clear();
        self.edit.sel = id.as_ref().map(|s| Sel { slide, index: s.index, id: s.id });
        let id = id.map_or(String::new(), |s| format!(" med id {}", s.id));
        Ok(format!("Infogade bilden på bild {}{id}.", slide + 1))
    }
}

/// Pågående ändringar: presentationen efter de hittills gjorda (`None` = som i fliken).
struct Run<'a> {
    session: &'a mut Session,
    base: &'a Deck,
    newest: Option<Deck>,
    signature: bool,
    /// Senast ändrade bild (från 0).
    last: usize,
    /// Det modellen behöver veta för att fortsätta (nya bilder och former).
    info: Vec<String>,
}

fn get<'v>(e: &'v Map<String, Value>, key: &str) -> Result<&'v Value, String> {
    e.get(key).ok_or_else(|| format!("fältet ”{key}” saknas."))
}

fn whole(e: &Map<String, Value>, key: &str) -> Result<usize, String> {
    get(e, key)?.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| format!("fältet ”{key}” måste vara ett heltal från 0."))
}

fn string<'v>(e: &'v Map<String, Value>, key: &str) -> Result<&'v str, String> {
    let s = get(e, key)?.as_str().ok_or_else(|| format!("fältet ”{key}” måste vara text."))?;
    if s.chars().count() > MAX_TEXT {
        return Err(format!("fältet ”{key}” är längre än {MAX_TEXT} tecken."));
    }
    Ok(s)
}

/// Ett mått eller läge i punkter (frånvarande = `None`).
fn points(e: &Map<String, Value>, key: &str) -> Result<Option<f64>, String> {
    let Some(v) = e.get(key) else { return Ok(None) };
    match v.as_f64() {
        Some(n) if n.is_finite() && n.abs() <= MAX_PT => Ok(Some(n)),
        _ => Err(format!("fältet ”{key}” måste vara ett tal i punkter (högst {MAX_PT})."))
    }
}

impl Run<'_> {
    fn deck(&self) -> &Deck {
        self.newest.as_ref().unwrap_or(self.base)
    }

    fn apply(&mut self, f: impl FnOnce(&mut super::edit::Txn) -> Result<(), String>) -> Result<(), String> {
        let deck = self.newest.as_ref().unwrap_or(self.base);
        if let Some(a) = self.session.apply(deck, None, f)? {
            self.signature |= a.signature_removed;
            self.newest = Some(a.deck);
        }
        Ok(())
    }

    /// Bildnumret (från 1) som index.
    fn slide(&self, e: &Map<String, Value>) -> Result<usize, String> {
        let n = self.deck().slides.len();
        let s = whole(e, "slide")?;
        if s == 0 || s > n {
            return Err(format!("Bild {s} finns inte. Presentationen har {n} bilder."));
        }
        Ok(s - 1)
    }

    fn shape(&self, slide: usize, e: &Map<String, Value>) -> Result<ShapeInfo, String> {
        let id = whole(e, "shape")?;
        let shapes = edit_ops::shapes(self.deck(), slide);
        shapes.iter().find(|s| s.id as usize == id).cloned().ok_or_else(|| {
            let ids: Vec<String> = shapes.iter().take(MAX_SHAPES).map(|s| s.id.to_string()).collect();
            format!("Bild {} har ingen form med id {id}. Former: {}.", slide + 1, ids.join(", "))
        })
    }

    fn shape_ids(&self, slide: usize) -> String {
        let shapes = edit_ops::shapes(self.deck(), slide);
        let one = |s: &ShapeInfo| match &s.ph {
            Some(ph) => format!("{} ({ph})", s.id),
            None => s.id.to_string(),
        };
        shapes.iter().take(MAX_SHAPES).map(one).collect::<Vec<_>>().join(", ")
    }

    fn edit(&mut self, e: &Value) -> Result<(), String> {
        let e = e.as_object().ok_or("varje ändring måste vara ett objekt med fältet ”op”.")?;
        let op = e.get("op").and_then(Value::as_str).ok_or("fältet ”op” saknas.")?;
        let allowed: &[&str] = match op {
            "new_slide" => &["layout"],
            "duplicate_slide" | "delete_slide" => &[],
            "move_slide" => &["to"],
            "hide_slide" => &["hidden"],
            "set_text" => &["shape", "text"],
            "add_text" => &["text", "x", "y", "width", "height"],
            "move_shape" => &["shape", "x", "y", "width", "height"],
            "delete_shape" => &["shape"],
            "set_notes" => &["text"],
            _ => return Err(format!("okänd åtgärd ”{op}”.")),
        };
        if let Some(k) = e.keys().find(|k| !["op", "slide"].contains(&k.as_str()) && !allowed.contains(&k.as_str())) {
            return Err(format!("okänt fält ”{k}” för {op}."));
        }
        match op {
            "new_slide" => self.new_slide(e),
            "duplicate_slide" => {
                let i = self.slide(e)?;
                self.apply(|txn| edit_ops::duplicate_slide(txn, i).map(|_| ()))?;
                self.last = i + 1;
                self.info.push(format!("Bild {} är en kopia av bild {}.", i + 2, i + 1));
                Ok(())
            }
            "delete_slide" => {
                let i = self.slide(e)?;
                if self.deck().slides.len() < 2 {
                    return Err("den sista bilden kan inte tas bort.".into());
                }
                self.apply(|txn| edit_ops::delete_slide(txn, i))?;
                self.last = i.min(self.deck().slides.len() - 1);
                Ok(())
            }
            "move_slide" => {
                let from = self.slide(e)?;
                let n = self.deck().slides.len();
                let to = whole(e, "to")?;
                if !(1..=n).contains(&to) {
                    return Err(format!("målet ”to” måste vara mellan 1 och {n}."));
                }
                self.apply(|txn| edit_ops::move_slide(txn, from, to - 1))?;
                self.last = to - 1;
                Ok(())
            }
            "hide_slide" => {
                let i = self.slide(e)?;
                let hidden = match e.get("hidden") {
                    None => true,
                    Some(v) => v.as_bool().ok_or("fältet ”hidden” måste vara sant eller falskt.")?,
                };
                self.apply(|txn| edit_ops::set_hidden(txn, i, hidden))?;
                self.last = i;
                Ok(())
            }
            "set_text" => {
                let i = self.slide(e)?;
                let info = self.shape(i, e)?;
                let text = string(e, "text")?;
                self.set_text(i, &info, text)?;
                self.last = i;
                Ok(())
            }
            "add_text" => self.add_text(e),
            "move_shape" => self.move_shape(e),
            "delete_shape" => {
                let i = self.slide(e)?;
                let info = self.shape(i, e)?;
                self.apply(|txn| edit_ops::delete_shape(txn, i, info.index, info.id))?;
                self.last = i;
                Ok(())
            }
            _ => {
                let i = self.slide(e)?;
                let text = string(e, "text")?;
                self.apply(|txn| edit_ops::set_notes(txn, i, text))?;
                self.last = i;
                Ok(())
            }
        }
    }

    fn new_slide(&mut self, e: &Map<String, Value>) -> Result<(), String> {
        let n = self.deck().slides.len();
        let at = whole(e, "slide")?;
        if at > n {
            return Err(format!("Bild {at} finns inte. Presentationen har {n} bilder."));
        }
        let layouts = &self.deck().layouts;
        if layouts.is_empty() {
            return Err("presentationen har inga layouter.".into());
        }
        let layout = match e.get("layout") {
            Some(_) => whole(e, "layout")?.checked_sub(1).filter(|&k| k < layouts.len()).ok_or_else(|| format!("layout måste vara mellan 1 och {}.", layouts.len()))?,
            None => layouts.iter().position(|l| l.root.attr("type") == Some("obj")).unwrap_or(0),
        };
        self.apply(|txn| edit_ops::new_slide(txn, at.checked_sub(1), layout).map(|_| ()))?;
        self.last = at;
        self.info.push(format!("Ny bild {} med former: {}.", at + 1, self.shape_ids(at)));
        Ok(())
    }

    fn set_text(&mut self, slide: usize, info: &ShapeInfo, text: &str) -> Result<(), String> {
        if info.kind != Kind::Shape || info.alternate {
            return Err(format!("formen {} kan inte få text (den är inte en vanlig form).", info.id));
        }
        let part = edit_ops::slide_part(self.deck(), slide)?;
        let (index, id) = (info.index, info.id);
        self.apply(|txn| {
            // DrawingML-prefixet ska vara deklarerat på roten.
            let doc = txn.doc(&part)?;
            if doc.prefix_for(NS_A).is_none() {
                doc.root.set_attr("xmlns:a", NS_A);
            }
            edit_ops::with_shape(txn, slide, index, id, &mut |sp, doc| {
                if sp.local() != "sp" {
                    return Err("Bara text i former kan redigeras.".into());
                }
                let p = doc.prefix_for(NS_P).unwrap_or_else(|| "p".into());
                let a = doc.prefix_for(NS_A).unwrap_or_else(|| "a".into());
                edit_text::set_plain_text(sp, &doc.root_scope(), &p, &a, text)
            })
        })
    }

    fn add_text(&mut self, e: &Map<String, Value>) -> Result<(), String> {
        let i = self.slide(e)?;
        let text = string(e, "text")?;
        let (sw, sh) = self.deck().size_emu;
        let (x, y) = (points(e, "x")?.map_or(sw / 4, emu), points(e, "y")?.map_or(sh * 2 / 5, emu));
        let (w, h) = (points(e, "width")?.map_or(sw / 2, emu), points(e, "height")?.map_or(457_200, emu));
        if w <= 0 || h <= 0 {
            return Err("width och height måste vara större än 0.".into());
        }
        let mut idx = 0;
        self.apply(|txn| {
            idx = edit_ops::insert_textbox(txn, i, Xf { x, y, cx: w, cy: h, ..Default::default() })?;
            Ok(())
        })?;
        let info = edit_ops::shapes(self.deck(), i).into_iter().find(|s| s.index == idx).ok_or("textrutan kunde inte läggas till.")?;
        if !text.is_empty() {
            self.set_text(i, &info, text)?;
        }
        self.last = i;
        self.info.push(format!("Textruta med id {} på bild {}.", info.id, i + 1));
        Ok(())
    }

    fn move_shape(&mut self, e: &Map<String, Value>) -> Result<(), String> {
        let i = self.slide(e)?;
        let info = self.shape(i, e)?;
        let (x, y, w, h) = (points(e, "x")?, points(e, "y")?, points(e, "width")?, points(e, "height")?);
        if [x, y, w, h].iter().all(Option::is_none) {
            return Err("ange minst ett av x, y, width och height.".into());
        }
        if w.is_some_and(|v| v <= 0.0) || h.is_some_and(|v| v <= 0.0) {
            return Err("width och height måste vara större än 0.".into());
        }
        let mut xf = info.xf;
        xf.x = x.map_or(xf.x, emu);
        xf.y = y.map_or(xf.y, emu);
        xf.cx = w.map_or(xf.cx, emu);
        xf.cy = h.map_or(xf.cy, emu);
        self.apply(|txn| edit_ops::set_xf(txn, i, info.index, info.id, xf))?;
        self.last = i;
        Ok(())
    }
}
