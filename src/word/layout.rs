//! Bygger en `LayoutJob` som får Markdown-texten i en `TextEdit` att se ut som ett Word-dokument.
//!
//! Jobbets text är exakt Markdown-strängen (TextEdit-bufferten), och sektionerna täcker den
//! utan glapp. Markup (`**`, `# `, `](url)` …) döljs genom att göras transparent och 1 px
//! hög utom där markören står (`Params::reveal`), där den visas dämpad.

use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use egui::epaint::text::FontsView;
use egui::text::{ByteIndex, LayoutJob, LayoutSection, TextFormat};
use egui::{Color32, FontFamily, FontId, Galley, Rect, Stroke, Vec2};

use super::anchor::{self, Anchor, PageCtx, Pos, VAt, Wrap};
use super::codeblock;
use super::grid::{self, TableGeom};
use super::markup::{self, Align, Analysis, Block, DocDefaults, Float, Piece};
use super::pbox::{self, LineRule, PPr};
use crate::theme::{self, Palette};

#[path = "layout_notes.rs"]
mod notes;
#[path = "layout_lazy.rs"]
mod lazy;
#[path = "layout_memo.rs"]
mod memo;
#[path = "layout_resume.rs"]
mod resume;
pub use lazy::budget as lazy_budget;

/// Punkter till pixlar vid zoom (96 dpi).
/// Words standardavstånd mellan tabbstopp (0,5 tum).
pub const TAB_STOP_PT: f32 = 36.0;

pub fn px(zoom: f32, pt: f32) -> f32 {
    pt * 96.0 / 72.0 * zoom
}

pub struct Params<'a> {
    pub palette: &'a Palette,
    pub zoom: f32,
    /// Byteintervall där markup visas (markörens rader); tomt = dölj all markup.
    pub reveal: Range<usize>,
    /// Bildkälla -> visningsstorlek i px (redan zoomad).
    pub image_size: &'a dyn Fn(&str) -> Option<Vec2>,
    /// Textbredd i px för en sträng i ett typsnitt (för tabellkolumner och listindrag).
    pub measure: &'a dyn Fn(&str, FontId) -> f32,
    /// Egui-familj för (typsnittsnamn, fet, kursiv). Ren uppslagning: typsnitten är redan
    /// registrerade (se `needed_fonts`); okända namn ger Carlito.
    pub font_family: &'a dyn Fn(Option<&str>, bool, bool) -> FontFamily,
    /// `DocFonts::generation()`: ändras när ett typsnitt blivit klart, så att layouten görs om.
    pub fonts_gen: u64,
}

/// Snabb, enkel hashfunktion (FxHash) för cachenycklar: SipHash är för långsam för att hasha
/// hela texten och alla bitar varje gång något ändras.
#[derive(Default)]
struct Fx(u64);

impl Fx {
    #[inline]
    fn add(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes(c.try_into().unwrap()));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(buf) ^ ((rest.len() as u64) << 56));
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// Hasher för nycklar som redan är hashar (`u64`): slår upp utan att hasha om.
#[derive(Default, Clone, Copy)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(*b);
        }
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = i;
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type IdBuild = std::hash::BuildHasherDefault<IdHasher>;

/// Snabb hash av en sträng (för cachenycklar).
pub fn fast_hash(s: &str) -> u64 {
    let mut h = Fx::default();
    s.hash(&mut h);
    h.finish()
}

/// Ett stycke eller en hel tabell som läggs ut och cachas för sig.
struct Unit {
    galleys: Arc<Vec<Arc<Galley>>>,
    /// Tabellens geometri (relativ till fönstret) om enheten är en tabell.
    geom: Option<Arc<TableGeom>>,
    /// Bildruta då enheten senast användes (oanvända enheter rensas).
    used: u64,
}

/// Mätvärden från senaste omläggningen (för tester och `KLADD_TIMING`): träffar och missar i
/// styckecachen och tid (ms) i varje steg, summerat över varven.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutStats {
    pub hits: usize,
    pub misses: usize,
    pub varv: usize,
    /// Stycken, fotnotsplan och gruppering.
    pub plan_ms: f64,
    /// Styckeloopen (nycklar, textformning av missar).
    pub loop_ms: f64,
    /// Sammanfogning av galleriet.
    pub concat_ms: f64,
    /// Sidindelning och fotnoter.
    pub pages_ms: f64,
    /// Tid (ms) som gick åt till att lägga ut stycken som inte fanns i cachen.
    pub miss_ms: f64,
    /// Stycken (grupper) som ersattes av platshållare, och alla grupper (stegvis utläggning).
    pub stubs: usize,
    pub groups: usize,
    /// Första raden (i det sidindelade galleriet: radnummer före sidindelningen) som är en platshållare.
    pub lazy_row: Option<usize>,
    /// Textens byte där platshållarna börjar (för uppskattningen av sidantalet).
    pub lazy_byte: usize,
    /// Styckena, grupperna och nycklarna återanvändes från förra omläggningen (`layout_memo`).
    pub reused: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    /// Varför förra omläggningens stycken inte återanvändes (0 = ingen anledning, `memo::no`); för mätning.
    pub memo_why: usize,
    /// Sammanfogningen och sidindelningen återupptogs från förra omläggningen (`resume`).
    pub resumed: bool,
    /// Varför det inte gick att återuppta (0 = ingen anledning; `resume::Fast::start` och `finish_fast`); för mätning.
    pub resume_why: usize,
    /// Grupper som togs från förra varvet förskjutna i y (`resume::Fast::splice_shifted`).
    pub shifted: usize,
    /// Platshållare som gjordes i det här varvet (`stubs` räknar också dem som togs från förra varvet).
    pub stubs_made: usize,
}

/// Markup-analysen av en text, gjord utanför gränssnittstråden (inläsningen av ett stort Word-dokument), så att den
/// första bildrutan slipper den (`Cache::preload`).
pub struct Prepared {
    analysis: Analysis,
    hash: u64,
    len: usize,
}

impl Prepared {
    pub fn new(text: &str) -> Self {
        Self { analysis: markup::analyze(text), hash: fast_hash(text), len: text.len() }
    }

    /// Gäller analysen exakt den här texten?
    pub fn matches(&self, text: &str) -> bool {
        self.len == text.len() && self.hash == fast_hash(text)
    }
}

/// Stämplar för texten i ett `DocState`: unika i hela programmet och nya vid varje ändring (se `Seen`).
static STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_stamp() -> u64 {
    STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Extra kontroller i debugbyggen som kostar en genomgång av hela dokumentet (t.ex. att texten med en `Seen` verkligen är
/// cachens). Mätningarna (`bench`) slår av dem för att mäta som i ett optimerat bygge.
#[cfg(debug_assertions)]
pub static CHECKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// En text som cachen redan har jämfört med sin kopia (`Cache::seen`). Så länge den lånas kan texten inte ändras, så anrop
/// med den i stället för `&str` behöver inte jämföra hela texten igen (en `memcmp` av hela dokumentet per anrop, flera
/// gånger per bildruta): stämpeln räcker. I debugbyggen jämförs ändå.
#[derive(Clone, Copy)]
pub struct Seen<'t> {
    text: &'t str,
    stamp: u64,
}

impl<'t> Seen<'t> {
    pub fn text(&self) -> &'t str {
        self.text
    }
}

/// Texten som `Cache`:s metoder tar: en vanlig sträng (jämförs med cachens kopia) eller en `Seen`.
pub trait DocText {
    fn as_text(&self) -> &str;
    /// Stämpeln från `Cache::seen` (0 = ingen).
    fn stamp(&self) -> u64 {
        0
    }
}

impl DocText for str {
    fn as_text(&self) -> &str {
        self
    }
}

impl DocText for String {
    fn as_text(&self) -> &str {
        self
    }
}

impl DocText for Seen<'_> {
    fn as_text(&self) -> &str {
        self.text
    }
    fn stamp(&self) -> u64 {
        self.stamp
    }
}

/// Allt som cachas för ett dokument.
struct DocState {
    stats: LayoutStats,
    /// Senaste omläggningen blev inte klar (platshållare kvar): `frame` gäller inte.
    partial: bool,
    /// Senast sedda texten: ändringsdetektorn är en jämförelse (memcmp), inte en hash.
    text: String,
    /// Räknas upp varje gång texten ändrats.
    rev: u64,
    /// Ny (unik) varje gång texten ändrats, för `Seen`.
    stamp: u64,
    analysis: Arc<Analysis>,
    tables: Option<Arc<Vec<Table>>>,
    images: Option<Arc<Vec<markup::ImageRef>>>,
    /// Bildernas storleksnycklar (`images::size_key`), i samma ordning som `images`.
    image_keys: Option<Arc<Vec<String>>>,
    headings: Option<Arc<Vec<super::nav::Heading>>>,
    /// Stycken med styckeutseende (`<!--k:pp …-->`) och rutorna de bildar, se `pbox`.
    pspecs: Option<Arc<(Vec<pbox::ParaSpec>, Vec<pbox::BoxRun>)>>,
    fonts: Option<Arc<BTreeSet<(String, bool, bool)>>>,
    /// Hela galleriet för förra bildrutan, med nyckeln det byggdes med.
    frame: Option<(u64, Arc<Galley>)>,
    /// Utlagda stycken, nycklade på allt som påverkar dem.
    units: HashMap<u64, Unit, IdBuild>,
    /// Förra omläggningens stycken, grupper och nycklar (`layout_memo`) och texten de gäller för, samt området
    /// som ändrats sedan dess (om analysen bara uppdaterats inkrementellt; annars är minnet ogiltigt).
    memo: Option<memo::Memo>,
    memo_text: String,
    /// Minnet gäller `text` (som då inte kopieras till `memo_text`): sant efter en omläggning tills texten ändras.
    memo_same: bool,
    hull: Option<(usize, usize)>,
    /// Antal inkrementella ändringar som `hull` är sammansatt av sedan förra omläggningen.
    hull_n: usize,
    /// Förekomster i texten som gör att en ändring kan påverka hela analysen (`incr::Facts`), om kända.
    facts: Option<super::incr::Facts>,
    /// Fotnotsreferenser eller -definitioner har ändrats sedan `memo` byggdes.
    notes_changed: bool,
    /// Summan av ändringarna i det som kan komma med i en innehållsförteckning sedan `memo` byggdes (`incr::Delta::toc_delta`).
    toc_delta: isize,
    /// Tabellernas geometri i senaste omläggningen (absoluta byteintervall).
    geoms: Arc<Vec<TableGeom>>,
    tick: u64,
    /// Flytande bilder i senaste utläggningen: bildens byteläge och sida.
    float_starts: Vec<(usize, Float, usize)>,
    /// Arken i senaste utläggningen (läge, mått och spalter), se `secpages`.
    page_boxes: Arc<Vec<super::secpages::PageBox>>,
    /// Fotnoterna som ritas längst ned på sidorna i senaste utläggningen (se `fnotes`).
    notes: Arc<Vec<super::fnotes::NoteLayout>>,
    /// Inhägnade kodblock med sin färgning (`codeblock`); görs om när texten ändrats.
    code: Option<Arc<Vec<codeblock::Block>>>,
    /// Förra utläggningsvarvet, för att kunna återuppta nästa (`resume`).
    trace: Option<resume::Trace>,
    /// Stegvis utläggning pågår: platshållarnas kalibrering och det ofullständiga galleriet (för att återuppta nästa varv).
    stubs: Option<lazy::Stubs>,
    partial_galley: Option<Arc<Galley>>,
}

#[derive(Default)]
pub struct Cache {
    docs: HashMap<u64, DocState>,
    jobs: HashMap<u64, (u64, LayoutJob)>,
}

impl DocState {
    fn new(text: &str, analysis: Analysis) -> Self {
        DocState {
            text: text.to_owned(),
            rev: 0,
            stamp: next_stamp(),
            stats: LayoutStats::default(),
            partial: false,
            analysis: Arc::new(analysis),
            tables: None,
            images: None,
            image_keys: None,
            headings: None,
            pspecs: None,
            fonts: None,
            frame: None,
            units: HashMap::default(),
            memo: None,
            memo_text: String::new(),
            memo_same: false,
            hull: None,
            hull_n: 0,
            facts: None,
            notes_changed: false,
            toc_delta: 0,
            geoms: Arc::default(),
            tick: 0,
            float_starts: Vec::new(),
            page_boxes: Arc::default(),
            notes: Arc::default(),
            code: None,
            trace: None,
            stubs: None,
            partial_galley: None,
        }
    }

    fn tables(&mut self) -> Arc<Vec<Table>> {
        let (text, a) = (&self.text, &self.analysis);
        self.tables.get_or_insert_with(|| Arc::new(tables(text, a))).clone()
    }

    fn code_blocks(&mut self) -> Arc<Vec<codeblock::Block>> {
        let (text, a) = (&self.text, &self.analysis);
        self.code.get_or_insert_with(|| Arc::new(codeblock::blocks(text, a))).clone()
    }

    fn images(&mut self) -> Arc<Vec<markup::ImageRef>> {
        let a = &self.analysis;
        self.images.get_or_insert_with(|| Arc::new(a.pieces.iter().filter_map(|pc| pc.image.clone()).collect())).clone()
    }

    /// Storleksnycklarna för bilderna (bildernas storlek ingår i nycklarna för hela galleriet).
    fn image_keys(&mut self) -> Arc<Vec<String>> {
        if self.image_keys.is_none() || self.images.is_none() {
            let keys = self.images().iter().map(super::images::size_key).collect();
            self.image_keys = Some(Arc::new(keys));
        }
        self.image_keys.clone().unwrap_or_default()
    }
}

impl Cache {
    /// Registrerar en analys som gjorts i förväg (inläsningstråden) för `text`; ignoreras om den inte gäller texten
    /// eller om dokumentet redan finns i cachen.
    pub fn preload(&mut self, doc_id: u64, text: &str, pre: Prepared) {
        if pre.matches(text) && !self.docs.contains_key(&doc_id) {
            self.docs.insert(doc_id, DocState::new(text, pre.analysis));
        }
    }

    /// Jämför texten med cachens kopia en gång (och uppdaterar analysen om den ändrats); anropen med den `Seen` som ges
    /// slipper sedan jämförelsen så länge texten lånas.
    pub fn seen<'t>(&mut self, doc_id: u64, text: &'t str) -> Seen<'t> {
        let stamp = self.state(doc_id, text).stamp;
        Seen { text, stamp }
    }

    /// Håller dokumentets tillstånd i takt med texten. En ändring kostar en jämförelse av
    /// texten och en ny analys; är texten oförändrad görs ingenting.
    fn state<T: DocText + ?Sized>(&mut self, doc_id: u64, src: &T) -> &mut DocState {
        let text = src.as_text();
        let st = self.docs.entry(doc_id).or_insert_with(|| DocState::new(text, markup::analyze(text)));
        let stamp = src.stamp();
        if stamp != 0 && stamp == st.stamp {
            #[cfg(debug_assertions)]
            if CHECKS.load(std::sync::atomic::Ordering::Relaxed) {
                assert!(st.text == text, "Seen med en annan text än cachens");
            }
            return st;
        }
        if st.text != text {
            st.stamp = next_stamp();
            // Stora dokument: tolka bara om stycket med ändringen (samma resultat som `analyze`) och
            // behåll tabeller, bilder och typsnitt som ändringen inte rört.
            let t_an = std::time::Instant::now();
            let delta = match Arc::get_mut(&mut st.analysis) {
                Some(a) => super::incr::analyze_incremental_with(&st.text, a, text, &mut st.facts),
                None => None,
            };
            let incr = delta.is_some();
            // Styckenas utseende (`<!--k:pp …-->`) kan läsas om bara i fönstret om markörerna där slutar på sin rad (se
            // `pspecs_patch`); det avgörs på den gamla texten innan den byts.
            let pp_old_ok = delta.as_ref().is_some_and(|d| pspecs_local(&st.text[d.ws..d.we_old]));
            // Den gamla texten behövs för minnet (`memo`): byt buffert i stället för att kopiera den efter varje omläggning.
            if std::mem::take(&mut st.memo_same) {
                std::mem::swap(&mut st.memo_text, &mut st.text);
            }
            st.text.clear();
            st.text.push_str(text);
            st.rev += 1;
            match delta {
                Some(d) => {
                    st.hull = Some(memo::compose_hull(st.hull, d.ws, d.we_old, d.we_new));
                    st.hull_n += 1;
                    st.notes_changed |= d.notes_changed;
                    st.toc_delta += d.toc_delta;
                    // Tabellerna efter fönstret flyttas med texten (de före är oförändrade); rör fönstret en tabell, eller
                    // börjar en direkt efter det (raden före kan ha ändrat formatet), byggs de om.
                    let dd = d.we_new as isize - d.we_old as isize;
                    if d.touched_table || st.tables.as_ref().is_some_and(|t| t.iter().any(|x| x.region.end > d.ws && x.region.start <= d.we_old)) {
                        st.tables = None;
                    } else if let Some(t) = st.tables.as_mut().filter(|_| dd != 0) {
                        let mv = |x: usize| (x as isize + dd) as usize;
                        for x in Arc::make_mut(t).iter_mut().filter(|x| x.region.start > d.we_old) {
                            x.region = mv(x.region.start)..mv(x.region.end);
                            for r in &mut x.rows {
                                r.line = mv(r.line.start)..mv(r.line.end);
                            }
                        }
                    }
                    if !d.same_images {
                        st.images = None;
                        st.image_keys = None;
                    }
                    // Kodblocken efter fönstret flyttas med texten (ett staket i fönstret ger full analys); rör fönstret
                    // ett block byggs de om.
                    match st.code.as_mut().and_then(Arc::get_mut) {
                        Some(v) if !v.iter().any(|b| b.whole().end >= d.ws && b.whole().start <= d.we_old) => {
                            let mv = |x: usize| (x as isize + dd) as usize;
                            for b in v.iter_mut().filter(|b| b.open.start > d.we_old) {
                                b.open = mv(b.open.start)..mv(b.open.end);
                                b.content = mv(b.content.start)..mv(b.content.end);
                                b.close = b.close.as_ref().map(|c| mv(c.start)..mv(c.end));
                            }
                        }
                        _ => st.code = None,
                    }
                    if st.fonts.as_ref().is_some_and(|f| !d.fonts.is_subset(f)) {
                        st.fonts = None;
                    }
                    st.pspecs = st.pspecs.take().and_then(|ps| if pp_old_ok { pspecs_patch(ps, text, &d) } else { None });
                    st.headings = st.headings.take().and_then(|h| headings_patch(h, text, &st.analysis, &d));
                }
                None => {
                    st.memo = None;
                    st.hull = None;
                    st.hull_n = 0;
                    st.facts = None;
                    st.analysis = Arc::new(markup::analyze(text));
                    st.tables = None;
                    st.images = None;
                    st.image_keys = None;
                    st.code = None;
                    st.fonts = None;
                    st.pspecs = None;
                    st.headings = None;
                }
            }
            if crate::timing::enabled() {
                crate::timing::mark(&format!("analys efter ändring: {:.1} ms ({})", t_an.elapsed().as_secs_f64() * 1000.0, if incr { "inkrementell" } else { "full" }));
            }
        }
        st
    }

    #[cfg(test)]
    /// Mätvärden från senaste omläggningen av dokumentet.
    pub fn stats(&self, doc_id: u64) -> LayoutStats {
        self.docs.get(&doc_id).map(|s| s.stats).unwrap_or_default()
    }

    /// Mätvärden och gränsen för det utlagda i senaste omläggningen (se `LayoutStats`).
    pub fn lazy_row(&self, doc_id: u64) -> Option<usize> {
        self.docs.get(&doc_id).filter(|s| s.partial).and_then(|s| s.stats.lazy_row)
    }

    /// Underkanten (galleriets y) på det som är utlagt på riktigt under stegvis utläggning: platshållarna börjar efter den.
    /// Raderna före första platshållaren avgör (en rad i en textruta kan ligga högre upp än den raden).
    pub fn lazy_front(&self, doc_id: u64, g: &Galley) -> Option<f32> {
        let row = self.lazy_row(doc_id)?;
        Some(g.rows.get(..row)?.iter().map(|r| r.pos.y + r.row.size.y).fold(0.0, f32::max))
    }

    /// Uppskattat antal sidor under stegvis utläggning: sidorna som är utlagda på riktigt, delat med den del av texten
    /// de utgör (platshållarnas egna höjder ger ryckiga sidantal, t.ex. för spalter som ännu inte jämnats ut).
    /// `None` när utläggningen är klar eller för tidigt för en uppskattning.
    pub fn estimated_pages(&self, doc_id: u64, text_len: usize, g: &Galley, boxes: &[super::secpages::PageBox]) -> Option<usize> {
        let st = self.docs.get(&doc_id).filter(|s| s.partial)?;
        let y = self.lazy_front(doc_id, g)?;
        let frac = st.stats.lazy_byte as f32 / text_len.max(1) as f32;
        if boxes.is_empty() || frac < 0.08 {
            return None;
        }
        let i = super::secpages::page_index(boxes, y);
        let b = &boxes[i];
        let laid = i as f32 + ((y - b.text_top()) / (b.text_bottom() - b.text_top()).max(1.0)).clamp(0.0, 1.0);
        Some(((laid / frac).round() as usize).max(i + 1))
    }

    /// Är dokumentets senaste utläggning ofullständig (stegvis utläggning pågår)?
    pub fn partial(&self, doc_id: u64) -> bool {
        self.docs.get(&doc_id).is_some_and(|s| s.partial)
    }

    /// Hur stor del (0..1) av dokumentet som är utlagt på riktigt.
    pub fn progress(&self, doc_id: u64) -> f32 {
        match self.docs.get(&doc_id) {
            Some(s) if s.partial && s.stats.groups > 0 => 1.0 - s.stats.stubs as f32 / s.stats.groups as f32,
            _ => 1.0,
        }
    }

    /// Revisionsnummer: ändras exakt när texten ändrats sedan förra anropet.
    pub fn rev<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> u64 {
        self.state(doc_id, text).rev
    }

    /// Arken från senaste omläggningen av `text` (tom om den inte gjorts med sidbrytning).
    pub fn page_boxes<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Vec<super::secpages::PageBox>> {
        self.state(doc_id, text).page_boxes.clone()
    }

    /// Fotnoterna från senaste omläggningen av `text`: `PageBox::notes` pekar in i listan.
    pub fn notes<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Vec<super::fnotes::NoteLayout>> {
        self.state(doc_id, text).notes.clone()
    }

    /// Dokumentets inhägnade kodblock (färgningen läggs till när syntaxerna är inlästa).
    pub fn code_blocks<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Vec<codeblock::Block>> {
        self.state(doc_id, text).code_blocks()
    }

    pub fn analysis<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Analysis> {
        self.state(doc_id, text).analysis.clone()
    }

    #[cfg(test)]
    /// Dokumentets tabeller (räknas om bara när texten ändrats).
    pub fn tables<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Vec<Table>> {
        self.state(doc_id, text).tables()
    }

    /// Tabellernas rutnät från senaste utläggningen av `text` och galleriet som visas, om
    /// utläggningen gjordes för just den här texten (annars `None`).
    pub fn table_view<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Option<(Arc<Galley>, Arc<Vec<TableGeom>>)> {
        let st = self.docs.get(&doc_id)?;
        if (text.stamp() == 0 || text.stamp() != st.stamp) && st.text != text.as_text() {
            return None;
        }
        let (_, g) = st.frame.as_ref()?;
        Some((g.clone(), st.geoms.clone()))
    }

    /// Bilderna i ordning (räknas om bara när texten ändrats).
    pub fn images<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Vec<markup::ImageRef>> {
        self.state(doc_id, text).images()
    }

    /// Sidan (och radnumret i galleriet som bilden är förankrad vid) om bilden som börjar vid
    /// `byte` flyter i den senaste utläggningen. Bilder som inte får plats bredvid texten är
    /// vanliga bilder (`None`).
    pub fn float_side<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T, byte: usize) -> Option<(Float, usize)> {
        let st = self.state(doc_id, text);
        st.float_starts.iter().find(|f| f.0 == byte).map(|f| (f.1, f.2))
    }

    /// Stycken med styckeutseende och deras rutor (räknas om bara när texten ändrats).
    pub fn para_boxes<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<(Vec<pbox::ParaSpec>, Vec<pbox::BoxRun>)> {
        let st = self.state(doc_id, text);
        let t = &st.text;
        st.pspecs
            .get_or_insert_with(|| {
                let specs = if t.contains(pbox::MARK) { pbox::scan(t) } else { Vec::new() };
                let runs = pbox::box_runs(t, &specs);
                Arc::new((specs, runs))
            })
            .clone()
    }

    /// Rubrikerna i ordning (räknas om bara när texten ändrats).
    pub fn headings<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<Vec<super::nav::Heading>> {
        let st = self.state(doc_id, text);
        let (t, a) = (&st.text, &st.analysis);
        st.headings.get_or_insert_with(|| Arc::new(super::nav::headings(t, a))).clone()
    }

    /// Typsnitten dokumentet använder (räknas om bara när texten ändrats).
    pub fn fonts<T: DocText + ?Sized>(&mut self, doc_id: u64, text: &T) -> Arc<BTreeSet<(String, bool, bool)>> {
        let st = self.state(doc_id, text);
        let a = &st.analysis;
        st.fonts.get_or_insert_with(|| Arc::new(needed_fonts(a))).clone()
    }

    #[cfg(test)]
    /// Nyckeln: revision, reveal, zoom, dark, typsnittsgeneration.
    fn job_key(rev: u64, p: &Params) -> u64 {
        let mut h = Fx::default();
        rev.hash(&mut h);
        p.reveal.start.hash(&mut h);
        p.reveal.end.hash(&mut h);
        p.zoom.to_bits().hash(&mut h);
        p.palette.dark.hash(&mut h);
        p.fonts_gen.hash(&mut h);
        h.finish()
    }

    #[cfg(test)]
    /// Hela dokumentets galleri, utlagt stycke för stycke (justering, hängande indrag).
    pub fn galley<T: DocText + ?Sized>(&mut self, ctx: &egui::Context, doc_id: u64, text: &T, p: &Params, wrap_width: f32) -> Arc<Galley> {
        self.galley_paged(ctx, doc_id, text, p, wrap_width, None)
    }

    #[cfg(test)]
    /// Som `galley`, men med raderna uppdelade på sidor enligt `pages` (se `pages::paginate`).
    ///
    /// Oförändrad bildruta: en jämförelse av texten och en hash av parametrarna. Efter en
    /// ändring läggs bara de stycken ut som ändrats (eller vars parametrar ändrats); övriga
    /// hämtas ur styckecachen. Sedan fogas styckena ihop och sidbryts.
    pub fn galley_paged<T: DocText + ?Sized>(
        &mut self,
        ctx: &egui::Context,
        doc_id: u64,
        text: &T,
        p: &Params,
        wrap_width: f32,
        pages: Option<&super::pages::Geom>,
    ) -> Arc<Galley> {
        self.galley_paged_lazy(ctx, doc_id, text, p, wrap_width, pages, None)
    }

    /// Som `galley_paged`, men med en tidsbudget för utläggningen av stycken som inte finns i
    /// styckecachen (stegvis utläggning, se `layout_lazy`): är budgeten slut ersätts resten av
    /// dokumentet av platshållare och `partial` blir sant. Anropa igen nästa bildruta tills det är
    /// klart; då är galleriet detsamma som utan budget. Med `None` läggs allt ut direkt.
    #[allow(clippy::too_many_arguments)]
    pub fn galley_paged_lazy<T: DocText + ?Sized>(
        &mut self,
        ctx: &egui::Context,
        doc_id: u64,
        src: &T,
        p: &Params,
        wrap_width: f32,
        pages: Option<&super::pages::Geom>,
        budget: Option<std::time::Duration>,
    ) -> Arc<Galley> {
        let text = src.as_text();
        let ppp = ctx.pixels_per_point();
        // En nyregistrerad familj bygger om typsnittsatlasen: gamla galleri kan bli ogiltiga.
        let families = ctx.fonts(|f| f.families().len());
        let st = self.state(doc_id, src);

        // Parametrar som gäller alla stycken.
        let mut e = Fx::default();
        p.zoom.to_bits().hash(&mut e);
        format!("{:?}", p.palette).hash(&mut e);
        p.fonts_gen.hash(&mut e);
        wrap_width.to_bits().hash(&mut e);
        ppp.to_bits().hash(&mut e);
        families.hash(&mut e);
        let env = e.finish();

        let mut h = Fx::default();
        env.hash(&mut h);
        st.rev.hash(&mut h);
        p.reveal.start.hash(&mut h);
        p.reveal.end.hash(&mut h);
        if let Some(g) = pages {
            g.hash_into(&mut h);
        }
        // Bildstorlekar kan bli kända först efter att bilden lästs in.
        for k in st.image_keys().iter() {
            (p.image_size)(k).map(|s| (s.x.to_bits(), s.y.to_bits())).hash(&mut h);
        }
        let key = h.finish();
        if let Some((k, g)) = &st.frame {
            if *k == key {
                return g.clone();
            }
        }

        let g = Arc::new(relayout(st, ctx, text, p, wrap_width, ppp, env, pages, budget));
        // Ett ofullständigt galleri cachas inte: nästa bildruta lägger ut mer (och återupptar varvet från det).
        st.frame = if st.partial { None } else { Some((key, g.clone())) };
        st.partial_galley = st.partial.then(|| g.clone());
        g
    }

    #[cfg(test)]
    pub fn job(&mut self, doc_id: u64, text: &str, p: &Params) -> LayoutJob {
        let st = self.state(doc_id, text);
        let key = Self::job_key(st.rev, p);
        let a = st.analysis.clone();
        if let Some((k, job)) = self.jobs.get(&doc_id) {
            if *k == key {
                return job.clone();
            }
        }
        let job = layout_job(text, &a, p);
        self.jobs.insert(doc_id, (key, job.clone()));
        job
    }

    pub fn forget(&mut self, doc_id: u64) {
        self.docs.remove(&doc_id);
        self.jobs.remove(&doc_id);
    }

    /// Bildernas storlekar blev kända: det som lagts ut förut gäller inte längre. Har inget lagts ut ännu (första
    /// bildrutan efter öppning, då alla bilder blir kända) finns inget att kassera; analysen beror inte på bildernas
    /// storlek och behålls i stället för att tolkas om (det var det mesta av gapet efter inläsningen).
    pub fn images_sized(&mut self, doc_id: u64) {
        let untouched = self.docs.get(&doc_id).is_some_and(|st| st.frame.is_none() && st.memo.is_none() && st.units.is_empty());
        if !(untouched && !self.jobs.contains_key(&doc_id)) {
            self.forget(doc_id);
        }
    }
}

/// Slutar varje styckemarkör (`<!--k:pp …-->`) i fönstret på sin egen rad? Då läser `pbox::scan` fönstret likadant för
/// sig som i hela texten (annars kan en markör sträcka sig över flera rader och fönstrets kant).
fn pspecs_local(w: &str) -> bool {
    w.match_indices(pbox::MARK).all(|(i, _)| w[i..].split('\n').next().is_some_and(|l| l.contains("-->")))
}

/// Styckenas utseende efter en inkrementell ändring (`incr::Delta`): markörerna i fönstret läses om, de före behålls
/// och de efter flyttas; rutorna (`box_runs`) görs om. Fönstret ska ha tomma rader runt sig (så att inget stycke går över
/// kanten) och markörerna i det sluta på sin rad, annars `None` (allt läses om när det behövs).
fn pspecs_patch(ps: Arc<(Vec<pbox::ParaSpec>, Vec<pbox::BoxRun>)>, text: &str, d: &super::incr::Delta) -> Option<Arc<(Vec<pbox::ParaSpec>, Vec<pbox::BoxRun>)>> {
    let (ws, we_old, we_new) = (d.ws, d.we_old, d.we_new);
    let blank_before = ws == 0 || text[..ws].ends_with("\n\n");
    let blank_after = we_new >= text.len() || text[we_new..].starts_with('\n');
    let win = text.get(ws..we_new)?;
    if !blank_before || !blank_after || !pspecs_local(win) {
        return None;
    }
    let (specs, _) = Arc::try_unwrap(ps).unwrap_or_else(|a| (*a).clone());
    let dd = we_new as isize - we_old as isize;
    let i0 = specs.partition_point(|s| s.range.start < ws);
    let i1 = specs.partition_point(|s| s.range.start < we_old);
    let mut out = specs;
    let tail: Vec<pbox::ParaSpec> = out.split_off(i1);
    out.truncate(i0);
    out.extend(pbox::scan(win).into_iter().map(|s| pbox::ParaSpec { range: s.range.start + ws..s.range.end + ws, ..s }));
    out.extend(tail.into_iter().map(|s| pbox::ParaSpec { range: (s.range.start as isize + dd) as usize..(s.range.end as isize + dd) as usize, ..s }));
    let runs = pbox::box_runs(text, &out);
    Some(Arc::new((out, runs)))
}

/// Rubrikerna efter en inkrementell ändring: de i fönstret hämtas ur de nya bitarna, de före behålls och de efter flyttas.
/// Fönstret ska ha tomma rader runt sig (ingen rubrik går över kanten), annars `None` (alla räknas om när de behövs).
fn headings_patch(old: Arc<Vec<super::nav::Heading>>, text: &str, a: &Analysis, d: &super::incr::Delta) -> Option<Arc<Vec<super::nav::Heading>>> {
    let (ws, we_old, we_new) = (d.ws, d.we_old, d.we_new);
    let blank_before = ws == 0 || text[..ws].ends_with("\n\n");
    let blank_after = we_new >= text.len() || text[we_new..].starts_with('\n');
    if !blank_before || !blank_after {
        return None;
    }
    let mut v = Arc::try_unwrap(old).unwrap_or_else(|a| (*a).clone());
    let dd = we_new as isize - we_old as isize;
    let i0 = v.partition_point(|h| h.start < ws);
    let i1 = v.partition_point(|h| h.start < we_old);
    let mut tail = v.split_off(i1);
    v.truncate(i0);
    let p0 = a.pieces.partition_point(|pc| pc.range.end <= ws);
    let p1 = a.pieces.partition_point(|pc| pc.range.start < we_new);
    v.extend(super::nav::headings_in(text, &a.pieces[p0..p1.max(p0)]));
    for h in &mut tail {
        h.start = (h.start as isize + dd) as usize;
    }
    v.extend(tail);
    Some(Arc::new(v))
}

#[cfg(test)]
/// Hashar det som påverkar hur ett fönster av texten ser ut efter layout: texten, styckenas
/// geometri, bitarna (relativt fönstret) och hur markören/sökträffarna träffar dem. Delas i en statisk del
/// (text, bitar, markör, träffar: `unit_key_static`, som `layout_memo` sparar mellan omläggningar) och en
/// del för styckena (`unit_key_paras`, som ändras av flytande bilder och fotnotsdefinitioner under utläggningen).
fn unit_key(env: u64, text: &str, a: &Analysis, p: &Params, w: &Range<usize>, paras: &[Para]) -> u64 {
    unit_key_with(env, unit_key_static(text, a, p, w), w, paras)
}

fn unit_key_with(env: u64, skey: u64, w: &Range<usize>, paras: &[Para]) -> u64 {
    let mut h = Fx(env);
    skey.hash(&mut h);
    unit_key_paras(&mut h, w, paras);
    h.finish()
}

fn unit_key_paras(h: &mut Fx, w: &Range<usize>, paras: &[Para]) {
    for para in paras {
        (para.range.start - w.start.min(para.range.start)).hash(h);
        para.range.len().hash(h);
        (para.align as u8).hash(h);
        match para.list {
            Some(l) => {
                1u8.hash(h);
                l.text_x.to_bits().hash(h);
                l.marker_chars.hash(h);
            }
            None => 0u8.hash(h),
        }
        para.image_w.to_bits().hash(h);
        para.collapse.hash(h);
        para.float.map(|f| (f.side, f.size.x.to_bits(), f.size.y.to_bits(), f.alone)).hash(h);
        para.reserve.map(f32::to_bits).hash(h);
        para.toc_h.to_bits().hash(h);
        (para.space_before.to_bits(), para.first_indent.to_bits()).hash(h);
        para.gap.map(f32::to_bits).hash(h);
        match para.line {
            Some(LineRule::Auto(v)) => (1u8, v.to_bits()).hash(h),
            Some(LineRule::Exact(v)) => (2u8, v.to_bits()).hash(h),
            Some(LineRule::AtLeast(v)) => (3u8, v.to_bits()).hash(h),
            None => 0u8.hash(h),
        }
        (para.ind_left.to_bits(), para.ind_right.to_bits(), para.hang.to_bits()).hash(h);
        if let Some(f) = para.look.as_ref().and_then(|l| l.frame) {
            (f.w.to_bits(), f.pl.to_bits(), f.pr.to_bits(), format!("{:?}", f.x)).hash(h);
            (para.room.0.to_bits(), para.room.1.to_bits()).hash(h);
        }
        para.empty_h.map(f32::to_bits).hash(h);
    }
}

fn unit_key_static(text: &str, a: &Analysis, p: &Params, w: &Range<usize>) -> u64 {
    let mut h = Fx(0);
    text[w.clone()].hash(&mut h);
    // Tabellformatet (kommentarsraden före en tabell) ändrar utläggningen.
    if let Some((r, _)) = super::tablefmt::before(text, w.start) {
        text[r].hash(&mut h);
    }
    // Markörens rader i förhållande till fönstret.
    if intersects(&p.reveal, w) {
        (p.reveal.start.max(w.start) - w.start).hash(&mut h);
        (p.reveal.end.min(w.end) - w.start).hash(&mut h);
    }
    for pc in pieces_in(a, w) {
        (pc.range.start.max(w.start) - w.start).hash(&mut h);
        (pc.range.end.min(w.end) - w.start).hash(&mut h);
        let flags = u16::from(pc.bold)
            | u16::from(pc.italic) << 1
            | u16::from(pc.underline) << 2
            | u16::from(pc.strike) << 3
            | u16::from(pc.code) << 4
            | u16::from(pc.link) << 5
            | u16::from(pc.markup) << 6
            | u16::from(pc.list_marker) << 7
            | u16::from(pc.range.start < w.start) << 8
            | u16::from(pc.range.end > w.end) << 9
            | u16::from(intersects(&pc.range, &p.reveal)) << 10
            | u16::from(pc.image.is_some()) << 11
            | (pc.align as u16) << 12;
        flags.hash(&mut h);
        match pc.block {
            Block::Normal => 0u8,
            Block::Heading(n) => 10 + n,
            Block::Quote => 1,
            Block::Title => 20,
            Block::Subtitle => 21,
            Block::Bullet => 2,
            Block::Numbered => 3,
            Block::Code => 4,
            Block::Table => 5,
            Block::Footnote => 6,
        }
        .hash(&mut h);
        pc.object.hash(&mut h);
        pc.rev.map(|r| (r.kind, r.color)).hash(&mut h);
        (pc.comment.is_some() && crate::review::comments_visible()).hash(&mut h);
        pc.footnote_ref.is_some().hash(&mut h);
        pc.footnote_def.is_some().hash(&mut h);
        note_label_text(pc, a).hash(&mut h);
        pc.image.as_ref().and_then(|i| i.align).hash(&mut h);
        if let Some(i) = pc.image.as_ref().filter(|i| i.anchor.is_some() || i.crop.is_some()) {
            format!("{:?}{:?}", i.anchor, i.crop).hash(&mut h);
        }
        if let Some(s) = &pc.span {
            s.font_family.hash(&mut h);
            s.font_size.map(f32::to_bits).hash(&mut h);
            s.color.hash(&mut h);
            s.background.hash(&mut h);
        }
        if let Some(img) = &pc.image {
            (p.image_size)(&super::images::size_key(img)).map(|s| (s.x.to_bits(), s.y.to_bits())).hash(&mut h);
        }
    }
    h.finish()
}

/// Lägger ut dokumentet från styckecachen och fogar ihop det. `env` = hash av parametrarna
/// som gäller alla stycken.
///
/// Avsnitt med olika breda spalter som följs av ett löpande avsnitt på samma ark jämnas ut på sista
/// arket (som Word och LibreOffice): stycken kan inte flyttas mellan spalter utan att brytas om, så
/// den lägsta spalthöjden som ryms i avsnittets spalter söks genom att lägga ut om dokumentet med
/// olika höjder (utläggningen av oförändrade stycken kommer ur styckecachen).
#[allow(clippy::too_many_arguments)]
fn relayout(
    st: &mut DocState,
    ctx: &egui::Context,
    text: &str,
    p: &Params,
    wrap_width: f32,
    ppp: f32,
    env: u64,
    pages: Option<&super::pages::Geom>,
    budget: Option<std::time::Duration>,
) -> Galley {
    st.stats = LayoutStats::default();
    let t0 = std::time::Instant::now();
    let a = st.analysis.clone();
    let grid = st.tables();
    let cb = st.code_blocks();
    let env = {
        let mut h = Fx(env);
        format!("{:?}", a.defaults).hash(&mut h);
        h.finish()
    };
    // Det som gäller för återanvändning av förra omläggningens stycken och nycklar: allt utom texten.
    let sig = {
        let mut h = Fx(env);
        pages.is_some().hash(&mut h);
        if let Some(g) = pages {
            g.hash_into(&mut h);
        }
        crate::review::comments_visible().hash(&mut h);
        for k in st.image_keys().iter() {
            (p.image_size)(k).map(|s| (s.x.to_bits(), s.y.to_bits())).hash(&mut h);
        }
        // Ett ```mermaid-block som ritas som diagram kollapsar sina rader (`paragraphs_in`); det ändras med markören
        // och när diagrammet blivit ritat, inte bara med texten.
        for b in cb.iter() {
            diagram_height(b, text, p).map(f32::to_bits).hash(&mut h);
        }
        h.finish()
    };
    let prep = match st.memo.take() {
        Some(m) if !st.notes_changed => {
            let old_text = if st.memo_same { text } else { st.memo_text.as_str() };
            memo::reuse(m, old_text, st.hull, st.rev, text, &a, p, sig, &grid, &cb, Some(st.toc_delta), st.hull_n > 1)
        }
        Some(_) => None,
        None => None,
    };
    let reused = prep.is_some();
    #[cfg(test)]
    {
        st.stats.memo_why = memo::WHY.with(|w| w.borrow_mut().drain(..).next_back().unwrap_or(0));
    }
    let prep = prep.unwrap_or_else(|| memo::fresh(text, &a, p, pages.is_some(), &grid, &cb));
    st.stats.plan_ms += t0.elapsed().as_secs_f64() * 1000.0;
    st.stats.reused = reused;
    drop(a);
    let g = relayout_inner(st, ctx, text, p, wrap_width, ppp, env, pages, budget, &prep, sig);
    st.memo_same = true;
    st.hull = None;
    st.hull_n = 0;
    st.notes_changed = false;
    st.toc_delta = 0;
    if crate::timing::enabled() {
        crate::timing::mark(&format!(
            "omläggning: {:.1} ms (förberedelse {:.1}, grupper {}, omlagda {}, platshållare {}, återanvänd förberedelse: {}, återupptagen: {} ({}))",
            t0.elapsed().as_secs_f64() * 1000.0,
            st.stats.plan_ms,
            st.stats.groups,
            st.stats.misses,
            st.stats.stubs,
            reused,
            st.stats.resumed,
            st.stats.resume_why
        ));
    }
    st.memo = Some(memo::Memo { sig, rev: st.rev, reveal: p.reveal.clone(), prep });
    g
}

#[allow(clippy::too_many_arguments)]
fn relayout_inner(
    st: &mut DocState,
    ctx: &egui::Context,
    text: &str,
    p: &Params,
    wrap_width: f32,
    ppp: f32,
    env: u64,
    pages: Option<&super::pages::Geom>,
    budget: Option<std::time::Duration>,
    prep: &memo::Prep,
    sig: u64,
) -> Galley {
    use super::secpages::Balance;
    let (g, runs) = relayout_pass(st, ctx, text, p, wrap_width, ppp, env, pages, &Balance::new(), budget, prep, sig);
    // Ofullständig: jämnandet av spalter görs när allt är utlagt.
    if st.partial {
        return g;
    }
    let Some(geom) = pages.filter(|g| g.multi() && g.unequal_cols()) else { return g };
    let cands: Vec<(usize, super::secpages::SecRun)> = runs.iter().filter(|(s, _)| geom.balance_candidate(**s)).map(|(s, r)| (*s, *r)).collect();
    if cands.is_empty() {
        return g;
    }
    // Minsta höjd: lika fördelat; största: som den är nu.
    let mut lo: HashMap<usize, f32> = cands.iter().map(|(s, r)| (*s, r.used / geom.sec(*s).cols as f32)).collect();
    let mut hi: HashMap<usize, f32> = cands.iter().map(|(s, r)| (*s, r.used)).collect();
    for _ in 0..8 {
        if cands.iter().all(|(s, _)| hi[s] - lo[s] < 2.0) {
            break;
        }
        let bal: Balance = cands.iter().map(|(s, r)| (*s, (r.sheets, (lo[s] + hi[s]) / 2.0))).collect();
        let (_, run) = relayout_pass(st, ctx, text, p, wrap_width, ppp, env, pages, &bal, None, prep, sig);
        for (s, r) in &cands {
            let mid = (lo[s] + hi[s]) / 2.0;
            // Ryms allt på sista arket (inga fler arkbyten)?
            if run.get(s).is_some_and(|x| x.sheets == r.sheets) {
                hi.insert(*s, mid);
            } else {
                lo.insert(*s, mid);
            }
        }
    }
    // Några px marginal: sidbrytningen avrundar raderna något annorlunda än uppskattningen.
    let bal: Balance = cands.iter().map(|(s, r)| (*s, (r.sheets, hi[s] + 2.0))).collect();
    relayout_pass(st, ctx, text, p, wrap_width, ppp, env, pages, &bal, None, prep, sig).0
}

/// Ett utläggningsvarv (se `relayout`); ger också hur varje avsnitt med olika breda spalter fyllde arken.
#[allow(clippy::too_many_arguments)]
fn relayout_pass(
    st: &mut DocState,
    ctx: &egui::Context,
    text: &str,
    p: &Params,
    wrap_width: f32,
    ppp: f32,
    env: u64,
    pages: Option<&super::pages::Geom>,
    balance: &super::secpages::Balance,
    budget: Option<std::time::Duration>,
    prep: &memo::Prep,
    sig: u64,
) -> (Galley, HashMap<usize, super::secpages::SecRun>) {
    use resume::{BoxSt, FloatBox};
    st.tick += 1;
    st.stats.varv += 1;
    let t0 = std::time::Instant::now();
    let tick = st.tick;
    let a = st.analysis.clone();
    let grid = st.tables();
    let cb = st.code_blocks();
    // Styckena, fotnotsdefinitionerna (ritas längst ned på sidan; i flödet blir de dolda rader) och grupperna.
    let (paras, defs, groups) = (&prep.paras, &prep.defs, &prep.groups);
    let min_h = px(p.zoom, a.defaults.size()) * 1.4;

    // Grupperna läggs ut i ordning: en flytande bild påverkar bredden på stycken efter den, och
    // hur högt dessa är avgör var bilden slutar.
    let mut active: Vec<FloatBox> = Vec::new();
    // Förankrade textrutor med omflöde: stycken i rutan tar ingen höjd (`y`), efter rutan dras texten upp
    // till rutans överkant (`pulls`: första raden som dras upp, höjd) och rutans rader flyttas till sitt läge
    // (`shifts`: rader, förskjutning). Se `apply_pulls`.
    let mut boxst: Option<BoxSt> = None;
    let mut y = 0.0f32;
    let mut row_no = 0usize;
    // Det varvet lägger till grupp för grupp (gallerier, ankare, tabeller, fotnoter …), se `resume::Out`.
    let mut out = resume::Out::default();
    // Avsnitt och spaltbrytningar per rad (för dokument med avsnitt).
    let multi = pages.is_some_and(|g| g.multi());
    let page_wrap = wrap_width;
    // Uppskattad sidbrytning (som `pages::paginate`) så att bilder som placeras mot sidan eller
    // marginalen vet var på arket stycket ligger.
    let mut sim = pages.filter(|_| !multi).map(PageSim::new);
    // Olika breda spalter: spaltfyllnaden följs i förväg så att varje stycke får sin spalts bredd.
    let unequal = multi && pages.is_some_and(|g| g.unequal_cols());
    let mut csim = super::secpages::ColSim::with_balance(balance.clone());
    st.stats.plan_ms += t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = std::time::Instant::now();
    st.stats.groups = groups.len();
    // Stegvis utläggning: när tiden för utlagda (inte cachade) stycken överstiger budgeten, och all övrig
    // tid i varvet, ersätts stycken som saknas i cachen av platshållare.
    let mut lazy = false;
    // Platshållarnas kalibrering följer med mellan bildrutorna under stegvis utläggning (fryst, se `Stubs::freeze`), så att
    // ett varv bara behöver lägga ut de nya grupperna och tar platshållarna för resten från förra varvet.
    let mut stubs = if budget.is_some() { st.stubs.take().unwrap_or_default() } else { lazy::Stubs::default() };
    stubs.freeze();
    let mut stub_from = groups.len();
    let mut stub_key = 0u64;
    let mut def_i = 0;
    // Återupptaget varv (`resume`): förra varvets tillstånd och listor fram till den första ändrade gruppen, och sträckor
    // av oförändrade grupper som tas från förra varvet när tillståndet före dem är detsamma som då.
    let resumable = balance.is_empty() && !unequal;
    let psig = resume::pass_sig(sig, wrap_width, ppp, multi);
    let mut rec = resume::Rec::with_capacity(groups.len(), sim.is_some());
    let mut fast = if resumable { resume::Fast::start(st, prep, psig, &mut out, &mut rec, stubs.key()) } else { None };
    st.trace = None;
    // Utan budget i ett återupptaget varv efter ett komplett: bara de ändrade grupperna läggs ut. Fanns platshållare
    // fortsätter den stegvisa utläggningen där förra varvet slutade.
    let budget = match &fast {
        Some(f) if f.stub_from >= f.n_old => None,
        _ => budget,
    };
    let mut gi = 0;
    let mut replaced_done = 0usize;
    let mut fresh_keys: Vec<u64> = Vec::new();
    if let Some(f) = &fast {
        let d0 = f.d0;
        row_no = f.old.rec.row[d0];
        f.restore_at(d0, &mut y, &mut sim, &mut active, &mut boxst, row_no);
        st.stats.hits += d0;
        gi = d0;
        replaced_done = d0;
    }
    // Oförändrade grupper i följd som inte haft samma tillstånd som förut (höjden har ändrats): blir de många ges det
    // återupptagna varvet upp och resten görs som ett vanligt.
    let mut misses_in_row = 0usize;
    let was_fast = fast.is_some();
    while gi < groups.len() {
        let mut give_up = false;
        if let Some(f) = fast.as_mut() {
            if let Some(gj) = f.old_of(prep, gi, lazy).filter(|&gj| gj >= replaced_done) {
                if f.matches(gj, y, sim.as_ref(), &active, boxst.as_ref(), row_no) {
                    misses_in_row = 0;
                    let len = f.run_len(prep, gi, gj, lazy);
                    st.stats.stubs += f.stubs_in(gj, len);
                    f.replaced_upto(gj, &mut replaced_done);
                    let db = groups[gi].1.start as isize - f.old.rec.wstart[gj] as isize;
                    row_no = f.splice(&mut out, &mut rec, gi, gj, len, row_no, db, multi);
                    replaced_done = gj + len;
                    f.restore_at(gj + len, &mut y, &mut sim, &mut active, &mut boxst, row_no);
                    st.stats.hits += len;
                    gi += len;
                    continue;
                }
                // Samma grupper men ett annat läge (en grupp före har fått annan höjd): grupper som inte beror på sitt
                // läge tas från förra varvet, och bara lägena räknas om (`splice_shifted`).
                let plain_state = active.is_empty() && boxst.is_none();
                let len = if plain_state { f.plain_len(prep, gi, gj, lazy) } else { 0 };
                if len > 0 {
                    misses_in_row = 0;
                    st.stats.stubs += f.stubs_in(gj, len);
                    f.replaced_upto(gj, &mut replaced_done);
                    let db = groups[gi].1.start as isize - f.old.rec.wstart[gj] as isize;
                    row_no = f.splice_shifted(&mut out, &mut rec, gi, gj, len, row_no, db, multi, &mut y, &mut sim);
                    replaced_done = gj + len;
                    st.stats.hits += len;
                    st.stats.shifted += len;
                    gi += len;
                    continue;
                }
                misses_in_row += 1;
                give_up = misses_in_row > resume::give_up_after();
            }
        }
        if give_up {
            if let Some(f) = fast.take() {
                f.abandon(&mut rec, gi, &mut st.units, tick);
                rec.fast = false;
                st.stats.resume_why = 30;
            }
        }
        let (pr, w, tbl) = &groups[gi];
        let plain_before = active.is_empty() && boxst.is_none();
        rec.state(gi, y, sim.as_ref(), &active, boxst.as_ref(), row_no, out.counts());
        rec.begin(w.start);
        let mut used_key: u64;
        let mut made_stub = false;
        if let (false, Some(b)) = (lazy, budget) {
            let spent = st.stats.miss_ms;
            let other = t0.elapsed().as_secs_f64() * 1000.0 - spent;
            if stubs.ready() && spent > (b.as_secs_f64() * 1000.0).max(other) {
                lazy = true;
                st.stats.lazy_row = Some(row_no);
                st.stats.lazy_byte = w.start;
                stub_from = gi;
                stub_key = stubs.key();
            }
        }
        // Stycken i ett avsnitt läggs ut med avsnittets spaltbredd.
        let sec = if multi { super::sections::index_at(&a.sections, w.start) } else { 0 };
        let mut wrap_width = match pages {
            Some(g) if unequal => csim.start(g, sec, paras[pr.start].col_break),
            Some(g) if multi => g.wrap_for(sec),
            _ => page_wrap,
        };
        active.retain(|f| f.bottom > y + 0.5);
        let table = tbl.is_some();
        let opened = !table && paras[pr.start].tbox.is_some();
        if let (true, Some(tb)) = (opened, paras[pr.start].tbox) {
            boxst = Some(BoxSt { tb, content_h: 0.0, first_row: usize::MAX });
        }
        let closing = !table && paras[pr.start].tbox_end && boxst.is_some();
        let in_box = !table && !opened && !closing && boxst.is_some();
        let mut gp: Vec<Para> = paras[pr.clone()].to_vec();
        // Marginalerna: en textruta får stå ut i dem (`Frame::span`).
        let room = pages.map_or((0.0, 0.0), |g| if multi { let s = g.sec(sec); (s.left, s.right) } else { (g.left, g.right) });
        gp.iter_mut().for_each(|q| q.room = room);
        while def_i < defs.len() && defs[def_i].para < pr.start {
            def_i += 1;
        }
        let note_def = defs.get(def_i).filter(|d| d.para == pr.start && !table);
        if let Some(d) = note_def {
            let tn = std::time::Instant::now();
            let miss0 = st.units.len();
            if let Some(nl) = notes::layout_def(st, ctx, text, &a, p, &grid, w, &paras[pr.start], page_wrap, ppp, env, d, lazy, prep.skeys[gi]) {
                out.notes.push(nl);
            }
            if st.units.len() != miss0 {
                st.stats.miss_ms += tn.elapsed().as_secs_f64() * 1000.0;
            }
            gp[0].collapse = true;
        }
        let mut anchor: Option<(FloatSpec, FloatPlan)> = None;
        if let (Some(f), false) = (gp[0].float, table) {
            let ctx = match pages {
                Some(g) => PageCtx { page_w: g.page_w, page_h: g.page_h, margin: [g.top, g.right, g.bottom, g.left], col_left: g.left, col_w: wrap_width },
                None => PageCtx::column_only(wrap_width),
            };
            let page_y = sim.as_ref().map(|s| s.sheet_y(y));
            let mut plan = plan_float(&f, p.zoom, wrap_width, &ctx, page_y, min_h);
            let used: f32 = active.iter().filter(|a| a.side != Side::Full).map(|f| f.w).fold(0.0, f32::max);
            let same = active.iter().any(|a| Some(a.side) == plan.side && f.anchor.is_none());
            let room = |pl: &FloatPlan| pl.side.is_some_and(|s| s != Side::Full) && wrap_width - used.max(pl.w) < FLOAT_MIN_ROOM * p.zoom;
            if f.anchor.is_none() && (same || room(&plan)) {
                // Ryms inte bredvid texten: en ensam bild får en egen rad, annars ritas den på texten.
                gp[0].float = None;
                if f.alone {
                    gp[0].collapse = false;
                    gp[0].reserve = Some(f.size.y);
                }
            } else {
                if room(&plan) {
                    // Förankrad bild utan plats vid sidan: texten fortsätter under den.
                    plan.side = Some(Side::Full);
                }
                anchor = Some((f, plan));
            }
        } else if gp[0].float.is_some() {
            gp[0].float = None;
        }
        // Stycket flyter också runt sin egen bild (om det har text).
        let own = anchor
            .filter(|(f, _)| !f.alone || f.anchor.is_some())
            .and_then(|(_, pl)| pl.side.map(|side| FloatBox { side, w: pl.w, top: y + pl.top, bottom: y + pl.bottom }));
        let rel: Vec<ActiveFloat> = if table {
            Vec::new()
        } else {
            let half = |v: f32| (v * 2.0).round() / 2.0;
            active
                .iter()
                .chain(own.iter())
                .map(|f| ActiveFloat { side: f.side, w: f.w, top: half(f.top - y), bottom: half(f.bottom - y) })
                .collect()
        };
        let mut retry = false;
        // Stycket delas vid spaltgränsen när det går in i en smalare spalt (raderna bryts i sin spalts bredd).
        let mut by_cols = false;
        let (galleys, tgeom): (Arc<Vec<Arc<Galley>>>, Option<Arc<TableGeom>>) = loop {
        let key = {
            let mut h = Fx(unit_key_with(env, prep.skeys[gi], w, &gp));
            codeblock::sig(&cb, text, w).hash(&mut h);
            for b in codeblock::in_range(&cb, w) {
                diagram_height(b, text, p).map(f32::to_bits).hash(&mut h);
            }
            wrap_width.to_bits().hash(&mut h);
            if by_cols {
                csim.state_key().hash(&mut h);
            }
            for f in &rel {
                (f.side, f.w.to_bits(), f.top.to_bits(), f.bottom.to_bits()).hash(&mut h);
            }
            h.finish()
        };
        used_key = key;
        let laid_out: (Arc<Vec<Arc<Galley>>>, Option<Arc<TableGeom>>) = if let Some(u) = st.units.get_mut(&key) {
            st.stats.hits += 1;
            u.used = tick;
            (u.galleys.clone(), u.geom.clone())
        } else if let Some(gs) = lazy.then(|| gp.iter().enumerate().map(|(k, q)| stubs.para(q, text, wrap_width, &a, p, ppp, table, k)).collect::<Option<Vec<_>>>()).flatten() {
            // Platshållare (ingen cachepost): rätt antal rader med uppskattad höjd.
            st.stats.stubs += 1;
            st.stats.stubs_made += 1;
            made_stub = true;
            (Arc::new(gs), None)
        } else {
            st.stats.misses += 1;
            let tm = std::time::Instant::now();
            let mut job = LayoutJob { text: text[w.clone()].to_owned(), ..Default::default() };
            job.sections = build_sections(text, &a, p, &grid, w.clone(), &cb);
            for s in &mut job.sections {
                s.byte_range = ByteIndex(s.byte_range.start.0 - w.start)..ByteIndex(s.byte_range.end.0 - w.start);
            }
            if note_def.is_some() {
                notes::hide_all(&mut job, (p.font_family)(Some(a.defaults.font()), false, false));
            }
            let relp: Vec<Para> =
                gp.iter().map(|q| Para { range: q.range.start - w.start..q.range.end - w.start, ..q.clone() }).collect();
            // Kolumnbredder mäts före `fonts_mut` (måttet tar själv fontlåset).
            let geom = tbl.map(|_| {
                let lines: Vec<Range<usize>> = paras[pr.clone()].iter().map(|q| q.range.clone()).collect();
                Arc::new(grid::plan(text, &a, &lines, p, wrap_width).rel(w.start))
            });
            let laid: Vec<Arc<Galley>> = ctx.fonts_mut(|f| match (&geom, pages) {
                (Some(g), _) => layout_table_lines(f, &job, &relp, g, p, wrap_width, ppp, min_h),
                (None, Some(pg)) if by_cols => {
                    let mut sim = csim.clone();
                    relp.iter().map(|q| layout_para_cols(f, &job, q, wrap_width, ppp, &mut sim, pg, sec)).collect()
                }
                (None, _) => relp.iter().map(|q| layout_para_floats(f, &job, q, wrap_width, ppp, &rel)).collect(),
            });
            let gs = Arc::new(laid);
            st.units.insert(key, Unit { galleys: gs.clone(), geom: geom.clone(), used: tick });
            st.stats.miss_ms += tm.elapsed().as_secs_f64() * 1000.0;
            (gs, geom)
        };
        // Hamnar stycket delvis i en smalare spalt läggs det ut en gång till med den bredden.
        if let (true, Some(g), false, false) = (unequal, pages, retry, table) {
            let mut t = csim.clone();
            let hs: Vec<f32> = laid_out.0.iter().flat_map(|lg| lg.rows.iter().map(|r| r.row.size.y)).collect();
            let min_w = t.place(g, sec, hs);
            if min_w < wrap_width - 0.5 {
                // Utan flytande bilder delas stycket vid spaltgränsen; annars får hela stycket den smalaste bredden.
                if rel.is_empty() {
                    by_cols = true;
                } else {
                    wrap_width = min_w;
                }
                retry = true;
                continue;
            }
        }
        break laid_out;
        };
        if !lazy && budget.is_some() {
            if table {
                // En tabellrad är ett stycke med ett galleri per rad.
                for (k, (q, lg)) in gp.iter().zip(galleys.iter()).enumerate() {
                    stubs.note(q, text, &a, wrap_width, std::slice::from_ref(lg), true, k);
                }
            } else if gp.len() == 1 {
                stubs.note(&gp[0], text, &a, wrap_width, &galleys, false, 0);
            }
        }
        if let (true, Some(g), false) = (unequal, pages, in_box) {
            let hs: Vec<f32> = if table {
                vec![galleys.iter().map(|lg| lg.rect.height()).sum()]
            } else {
                galleys.iter().flat_map(|lg| lg.rows.iter().map(|r| r.row.size.y)).collect()
            };
            csim.place(g, sec, hs);
        }
        if multi {
            let n: usize = galleys.iter().map(|g| g.rows.len()).sum();
            out.row_sec.extend(std::iter::repeat(sec as u32).take(n));
        }
        {
            let mut r = row_no;
            for (q, lg) in gp.iter().zip(galleys.iter()) {
                if multi && q.col_break {
                    out.col_breaks.push(r);
                }
                if q.page_break {
                    out.page_breaks.push(r);
                }
                r += lg.rows.len();
            }
        }
        if let Some(g) = &tgeom {
            out.geoms.push(g.abs(w.start));
            out.geom_rows.push(row_no);
            for lg in galleys.iter().filter(|lg| lg.rows.len() > 1) {
                let _ = lg;
            }
            let mut r = row_no;
            for lg in galleys.iter() {
                if lg.rows.len() > 1 {
                    out.row_groups.push(r..r + lg.rows.len());
                }
                r += lg.rows.len();
            }
        }
        let anchor_none = anchor.is_none();
        if let Some((f, pl)) = anchor {
            // Sidbrytningen räknar bilden som en rad av dess höjd (om den ligger vid stycket).
            if pl.side.is_some() && (f.anchor.is_none() || (pl.para_rel && pl.top > -0.5)) {
                out.anchors.push((row_no, f.size.y + pl.top.max(0.0)));
            }
            if let Some(pc) = pieces_in(&a, &gp[0].range).iter().find(|pc| pc.image.as_ref().is_some_and(|i| i.align.is_some())) {
                out.starts.push((pc.range.start, f.side, row_no));
            }
            if let Some(side) = pl.side {
                active.push(FloatBox { side, w: pl.w, top: y + pl.top, bottom: y + pl.bottom });
            }
        }
        let gh: f32 = galleys.iter().map(|g| g.rect.height()).sum();
        let close_rows: usize = galleys.iter().map(|g| g.rows.len()).sum();
        if let Some(b) = boxst.take_if(|_| closing) {
            // Rutan är klar: texten efter den dras upp till rutans överkant och flyter runt den.
            let ctx = match pages {
                Some(g) => PageCtx { page_w: g.page_w, page_h: g.page_h, margin: [g.top, g.right, g.bottom, g.left], col_left: g.left, col_w: wrap_width },
                None => PageCtx::column_only(wrap_width),
            };
            let z = p.zoom;
            let w_z = if b.tb.w > 0.0 { b.tb.w * z } else { wrap_width * 0.5 };
            let h_z = (b.tb.h * z).max(b.content_h);
            let page_y = sim.as_ref().map(|s| s.sheet_y(y));
            // Samma läge som ritningen (`Frame::span`): rutan får stå ut i marginalen men klämms mot papperets kant;
            // texten flyter bara runt den del som ligger i spalten (`anchor::reserve`).
            let mut tb_anchor = b.tb.anchor;
            if let Pos::Off(_) = tb_anchor.h {
                let x = tb_anchor.scaled(z).x_in_column(w_z, &ctx).clamp(-ctx.col_left, (ctx.page_w - ctx.col_left - w_z).max(-ctx.col_left));
                tb_anchor.h = Pos::Off((x - tb_anchor.scaled(z).h_ref_left(&ctx)) / z);
            }
            let spec = FloatSpec { side: Float::Right, anchor: Some(tb_anchor), size: egui::vec2(w_z, h_z), alone: false };
            let mut plan = plan_float(&spec, z, wrap_width, &ctx, page_y, min_h);
            let a = tb_anchor.scaled(z);
            let top = match a.y_at(h_z, &ctx) {
                VAt::Para(o) => o,
                VAt::Page(py) => page_y.map_or(0.0, |s| py - s),
            }
            .max(0.0);
            if plan.side.is_some_and(|s| s != Side::Full) && wrap_width - plan.w < FLOAT_MIN_ROOM * z {
                plan.side = Some(Side::Full);
            }
            if let Some(side) = plan.side {
                // Raden som delvis ligger över rutans överkant flyter också runt den.
                active.push(FloatBox { side, w: plan.w, top: y + top - a.dist[0] - (min_h - 1.0).max(0.0), bottom: y + top + h_z + a.dist[2] });
            }
            if b.first_row <= row_no {
                out.pulls.push((row_no, b.content_h));
                out.shifts.push((b.first_row..row_no, top));
                if multi {
                    out.box_rows.push(b.first_row..row_no);
                } else if b.first_row < row_no {
                    out.row_groups.push(b.first_row..row_no);
                }
            }
            out.anchors.push((row_no + close_rows, h_z + top));
        }
        row_no += close_rows;
        if let (true, Some(b)) = (opened, boxst.as_mut()) {
            b.first_row = row_no;
        }
        match boxst.as_mut() {
            Some(b) if in_box => b.content_h += gh,
            _ => {
                if let Some(sm) = sim.as_mut() {
                    let mut gy = y;
                    for g in galleys.iter() {
                        for r in &g.rows {
                            sm.place(gy + r.pos.y, r.row.size.y);
                        }
                        gy += g.rect.height();
                    }
                }
                y += gh;
            }
        }
        out.all.extend(galleys.iter().cloned());
        if let Some(k) = rec.key.last_mut() {
            *k = used_key;
        }
        if let Some(sb) = rec.stub.last_mut() {
            *sb = made_stub;
        }
        if let Some(pl) = rec.plain.last_mut() {
            // En bild i stycket kan bero på var på sidan det står, även om den inte blir flytande.
            let no_float = table || paras[pr.start].float.is_none();
            *pl = plain_before && no_float && anchor_none && !opened && !closing && !in_box && active.is_empty() && boxst.is_none();
        }
        if fast.is_some() {
            fresh_keys.push(used_key);
        }
        gi += 1;
    }
    rec.state(groups.len(), y, sim.as_ref(), &active, boxst.as_ref(), row_no, out.counts());
    if let Some(f) = fast.as_mut() {
        // Bara de ersatta gruppernas poster släpps (resten av styckecachen har inte gåtts igenom).
        let n_old = f.old.rec.key.len();
        f.replaced_upto(n_old, &mut replaced_done);
        let fresh: std::collections::HashSet<u64, IdBuild> = fresh_keys.iter().copied().collect();
        for k in &f.replaced {
            if !fresh.contains(k) {
                st.units.remove(k);
            }
        }
    }
    if !was_fast {
        st.units.retain(|_, u| u.used == tick);
    } else if st.units.len() > 2 * groups.len() + 4096 {
        // Blir cachen ändå för stor rensas den som i ett vanligt varv.
        for k in &rec.key {
            if let Some(u) = st.units.get_mut(k) {
                u.used = tick;
            }
        }
        st.units.retain(|_, u| u.used == tick);
    }
    if let Some(f) = fast.as_mut() {
        f.finish_rec(&mut rec, groups.len());
    }
    st.stats.loop_ms += t1.elapsed().as_secs_f64() * 1000.0;
    st.partial = lazy;
    st.stubs = lazy.then_some(stubs);
    let t2 = std::time::Instant::now();

    // Texten fylls i när galleriet byggs (ett återupptaget varv återanvänder det gamla galleriets buffert).
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    job.sections.push(LayoutSection {
        leading_space: 0.0,
        byte_range: ByteIndex(0)..ByteIndex(text.len()),
        format: TextFormat::default(),
    });
    let single = !multi;
    // Återupptagen sammanfogning och sidindelning (ett avsnitt med sidor): bara de ändrade sidorna. Under stegvis
    // utläggning cachas inte galleriet som bildrutans (`frame`), men det sparas för att kunna återuppta nästa varv.
    let old_frame = st.frame.take().or_else(|| st.partial_galley.take().map(|g| (0, g)));
    if let (Some(f), Some(geom), true) = (fast.as_mut(), pages, single) {
        match resume::finish_fast(f, &out, &rec, groups, text, &a, p.zoom, geom, ppp, wrap_width, job, old_frame) {
            Ok((g, pt, touched)) => {
                st.stats.concat_ms += t2.elapsed().as_secs_f64() * 1000.0;
                st.stats.resumed = true;
                // Arken: bara fotnoterna på de omräknade sidorna ändras om antalet sidor är detsamma.
                let count = super::pages::page_count(&g, geom);
                let pout = &pt.pout;
                let fill = |b: &mut super::secpages::PageBox, k: usize| {
                    let x = pout.get(k);
                    b.notes = x.map(|x| x.notes.clone()).unwrap_or_default();
                    b.reserved = x.map_or(0.0, |x| x.reserved);
                };
                match Arc::get_mut(&mut st.page_boxes).filter(|b| b.len() == count && touched.end != usize::MAX) {
                    Some(boxes) => {
                        for k in touched.start.min(count)..touched.end.min(count) {
                            fill(&mut boxes[k], k);
                        }
                    }
                    None => {
                        let mut boxes = geom.uniform_boxes(count);
                        for (k, b) in boxes.iter_mut().enumerate() {
                            fill(b, k);
                        }
                        st.page_boxes = Arc::new(boxes);
                    }
                }
                st.geoms = Arc::new(std::mem::take(&mut out.geoms));
                st.notes = Arc::new(std::mem::take(&mut out.notes));
                st.float_starts = std::mem::take(&mut out.starts);
                st.trace = Some(resume::Trace { sig: psig, rev: st.rev, rec, out, page: Some(pt), stub_from, stub_key });
                return (g, csim.runs);
            }
            Err((j, why)) => {
                job = j;
                st.stats.resume_why = why;
            }
        }
    }
    let n = groups.len();
    // Sammanfogningen (som `Galley::concat`), grupp för grupp.
    let mut rows: Vec<egui::epaint::text::PlacedRow> = Vec::with_capacity(row_no);
    let mut g_rect: Vec<Rect> = Vec::with_capacity(n + 1);
    let mut g_chars: Vec<usize> = Vec::with_capacity(n + 1);
    let (mut g_nv, mut g_ni, mut g_el): (Vec<u32>, Vec<u32>, Vec<bool>) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    let mut g_x: Vec<[f32; 2]> = Vec::with_capacity(n);
    let mut rect = Rect::ZERO;
    let mut mesh = Rect::NOTHING;
    let (mut nv, mut ni, mut elided, mut chars) = (0usize, 0usize, false, 0usize);
    for gi in 0..n {
        let r0 = rows.len();
        g_rect.push(rect);
        g_chars.push(chars);
        let (r, v, i, e, x) = resume::concat_group(&out.all[rec.gall[gi]..rec.gall[gi + 1]], rect, ppp, gi + 1 == n, &mut rows);
        rect = r;
        g_x.push(x);
        g_nv.push(v as u32);
        g_ni.push(i as u32);
        g_el.push(e);
        nv += v;
        ni += i;
        elided |= e;
        for pr in &rows[r0..] {
            mesh |= pr.row.visuals.mesh_bounds.translate(pr.pos.to_vec2());
            chars += pr.char_count_including_newline().0;
        }
    }
    g_rect.push(rect);
    g_chars.push(chars);
    if job.text.len() != text.len() {
        job.text = text.to_owned();
    }
    let mut g = resume::galley_from(job, rows, resume::round_rect(rect, wrap_width), mesh, nv, ni, elided, ppp);
    apply_pulls(&mut g, &out.pulls, &out.shifts, ppp);
    let g_urect: Vec<Rect> = if out.pulls.is_empty() { Vec::new() } else { (0..n).map(|gi| resume::rect_of(&g.rows[rec.row[gi]..rec.row[gi + 1]])).collect() };
    st.stats.concat_ms += t2.elapsed().as_secs_f64() * 1000.0;
    let t3 = std::time::Instant::now();
    let spec = match pages {
        Some(geom) if !out.notes.is_empty() => {
            let all = &out.all;
            let gall = &rec.gall;
            resume::spec(
                &out.notes,
                groups,
                &|gi| (g_chars[gi], rec.row[gi]),
                &|gi, k| resume::row_counts(&all[gall[gi]..gall[gi + 1]], gi + 1 == n, k),
                text,
                &a,
                p.zoom,
                geom.text_h() * 0.5,
                g.rows.len(),
            )
        }
        // Utan fotnoter: samma luft och tak som med (de används inte då), så att ett återupptaget varv känner igen dem.
        Some(geom) => super::fnotes::NoteSpec { sep: px(p.zoom, 9.0), cap: geom.text_h() * 0.5, ..Default::default() },
        None => super::fnotes::NoteSpec::default(),
    };
    let mut page_trace = None;
    match pages {
        Some(geom) if multi => {
            let paged = super::secpages::paginate_sections(&mut g, geom, ppp, &out.anchors, &out.row_groups, &out.row_sec, &out.col_breaks, &out.page_breaks, &spec, balance, &out.box_rows);
            // Tabellernas kolumnkanter följer med raderna i sidled.
            for (t, r) in out.geoms.iter_mut().zip(&out.geom_rows) {
                let dx = paged.dx.get(*r).copied().unwrap_or(0.0);
                t.col_x.iter_mut().for_each(|x| *x += dx);
            }
            st.page_boxes = Arc::new(paged.boxes);
        }
        Some(geom) => {
            let (pn, snaps, pb, fb) = if g.rows.is_empty() {
                (Vec::new(), Vec::new(), f32::NEG_INFINITY, f32::NEG_INFINITY)
            } else {
                resume::paginate_all(&mut g, geom, ppp, &out.anchors, &out.row_groups, &out.page_breaks, &spec)
            };
            let mut g_fmesh: Vec<Rect> = Vec::with_capacity(n);
            if !g.rows.is_empty() {
                g.rect.max.y = g.rect.max.y.max(pb).max(fb);
                let mut m = Rect::NOTHING;
                for gi in 0..n {
                    g_fmesh.push(resume::mesh_of(&g.rows[rec.row[gi]..rec.row[gi + 1]]));
                    m |= g_fmesh[gi];
                }
                g.mesh_bounds = m;
            }
            let mut boxes = geom.uniform_boxes(super::pages::page_count(&g, geom));
            for (b, n) in boxes.iter_mut().zip(&pn) {
                b.notes = n.notes.clone();
                b.reserved = n.reserved;
            }
            st.page_boxes = Arc::new(boxes);
            {
                page_trace = Some(resume::PageTrace {
                    rect: g_rect,
                    chars: g_chars,
                    urect: g_urect,
                    fmesh: g_fmesh,
                    nv: g_nv,
                    ni: g_ni,
                    elided: g_el,
                    xr: g_x,
                    snaps,
                    pout: pn,
                    end: (pb, fb),
                    spec,
                    pulls: out.pulls.clone(),
                    sums: Vec::new(),
                });
                if let Some(pt) = page_trace.as_mut() {
                    pt.sums = resume::sums_of(&pt.nv, &pt.ni, &pt.elided, &pt.fmesh, &pt.urect, &pt.xr);
                }
            }
        }
        None => st.page_boxes = Arc::default(),
    }
    st.geoms = Arc::new(std::mem::take(&mut out.geoms));
    st.notes = Arc::new(std::mem::take(&mut out.notes));
    st.float_starts = std::mem::take(&mut out.starts);
    st.stats.pages_ms += t3.elapsed().as_secs_f64() * 1000.0;
    if resumable {
        st.trace = Some(resume::Trace { sig: psig, rev: st.rev, rec, out, page: page_trace, stub_from, stub_key });
    }
    (g, csim.runs)
}

/// Textrutornas omflöde: rader från `pulls` (första raden, höjd) och framåt flyttas uppåt så att texten efter
/// en ruta börjar vid rutans överkant, och rutans egna rader (`shifts`) flyttas ned till sitt läge.
fn apply_pulls(g: &mut Galley, pulls: &[(usize, f32)], shifts: &[(Range<usize>, f32)], ppp: f32) {
    if pulls.is_empty() {
        return;
    }
    let round = |v: f32| (v * ppp).round() / ppp;
    let mut cum = 0.0f32;
    let mut next = 0;
    // Rutornas radintervall ligger i stigande ordning utan överlapp (en ruta i taget): gå igenom dem i takt med raderna
    // i stället för att söka i alla för varje rad. Annars som förut (första intervallet som innehåller raden).
    let ordered = shifts.windows(2).all(|w| w[0].0.end <= w[1].0.start);
    let mut sh = 0;
    for (i, r) in g.rows.iter_mut().enumerate() {
        while next < pulls.len() && pulls[next].0 <= i {
            cum += pulls[next].1;
            next += 1;
        }
        let dy = if ordered {
            while sh < shifts.len() && shifts[sh].0.end <= i {
                sh += 1;
            }
            shifts.get(sh).filter(|(rg, _)| rg.contains(&i)).map_or(0.0, |(_, d)| *d)
        } else {
            shifts.iter().find(|(rg, _)| rg.contains(&i)).map_or(0.0, |(_, d)| *d)
        };
        r.pos.y = round(r.pos.y - cum + dy);
    }
    let mut rect = Rect::ZERO;
    g.mesh_bounds = Rect::NOTHING;
    for r in &g.rows {
        rect |= Rect::from_min_size(r.pos, r.row.size);
        g.mesh_bounds |= r.row.visuals.mesh_bounds.translate(r.pos.to_vec2());
    }
    g.rect = rect;
}

/// Stycken som läggs ut tillsammans: ett vanligt stycke, eller alla rader i en tabell.
/// Ger (styckesindex, textfönster, tabellindex).
fn group_paras(text: &str, paras: &[Para], grid: &[Table]) -> Vec<(Range<usize>, Range<usize>, Option<usize>)> {
    let mut groups = Vec::new();
    let mut ti = 0;
    let mut i = 0;
    while i < paras.len() {
        let r = &paras[i].range;
        while ti < grid.len() && grid[ti].region.end <= r.start {
            ti += 1;
        }
        let mut last = i + 1;
        let mut table = None;
        if let Some(t) = grid.get(ti).filter(|t| t.region.start < r.end && r.start < t.region.end) {
            while last < paras.len() && paras[last].range.start < t.region.end {
                last += 1;
            }
            table = Some(ti);
        }
        let start = paras[i].range.start;
        let end = (paras[last - 1].range.end + 1).min(text.len());
        // En avslutande tom rad hämtar formatet från radbrytningen före.
        let start = if start == text.len() && start > 0 { start - 1 } else { start };
        groups.push((i..last, start..end.max(start), table));
        i = last;
    }
    groups
}

/// Lägger ut en tabells rader: avgränsarraden (rad 1) som ett vanligt stycke, övriga som rutnät.
#[allow(clippy::too_many_arguments)]
fn layout_table_lines(
    fonts: &mut FontsView<'_>,
    job: &LayoutJob,
    paras: &[Para],
    geom: &TableGeom,
    p: &Params,
    wrap_width: f32,
    ppp: f32,
    min_h: f32,
) -> Vec<Arc<Galley>> {
    let mut row = 0;
    paras
        .iter()
        .enumerate()
        .map(|(i, q)| {
            if i == 1 || row >= geom.rows.len() {
                layout_para(fonts, job, q, wrap_width, ppp)
            } else {
                row += 1;
                grid::layout_line(fonts, job, 0, geom, row - 1, q.range.clone(), ppp, p, min_h)
            }
        })
        .collect()
}

/// Radhöjd för enkelt radavstånd, gånger teckenstorleken (formatmallarnas `line-spacing`).
pub const LINE_SINGLE: f32 = 1.25;

/// Storlek (pt) för blockets text; `body` = dokumentets brödtextstorlek.
fn block_size_pt(b: Block, mono: bool, body: f32) -> f32 {
    if mono {
        return 10.0;
    }
    match b {
        Block::Heading(1) => 18.0,
        Block::Heading(2) => 15.0,
        Block::Heading(3) => 13.0,
        Block::Title => 28.0,
        Block::Subtitle => 14.0,
        Block::Heading(4) => 12.0,
        Block::Heading(_) => 11.0,
        Block::Footnote => body * 0.85,
        _ => body,
    }
}

fn intersects(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// Dold markup får den minsta teckenstorlek som typsnittet klarar: tecknen får då i praktiken
/// bredd noll (mätt: 25 tecken < 1 px) men finns kvar för markören.
pub const HIDDEN_PX: f32 = 0.01;

/// Cellmarginal i tabeller (pt).
pub(super) const CELL_PAD_PT: f32 = 5.4;
/// Minsta bredd (em) på en kolumn där alla celler är tomma.
pub(super) const EMPTY_COL_EM: f32 = 3.0;

fn hidden_format(family: FontFamily) -> TextFormat {
    TextFormat {
        font_id: FontId::new(HIDDEN_PX, family),
        color: Color32::TRANSPARENT,
        line_height: None,
        ..Default::default()
    }
}

/// Formelns mått i px för brödtext med `em` px: bredd, radhöjd, och avståndet från radens
/// underkant till baslinjen.
#[derive(Clone, Copy, Debug)]
pub struct MathGeom {
    pub w: f32,
    pub line_h: f32,
    pub below: f32,
}

pub fn math_geom(src: &str, display: bool, em: f32) -> Option<MathGeom> {
    let (w, asc, desc) = crate::math::gui::metrics(src, display, em)?;
    let (top, below) = if display { (0.45 * em, desc.max(0.0) + 0.45 * em) } else { (1.0, desc.max(0.3 * em)) };
    Some(MathGeom { w, line_h: top + asc + below, below })
}

/// Teckenstorleken (px) som formeln i `pc` läggs ut med.
pub fn piece_font_size(pc: &Piece, p: &Params, d: &DocDefaults) -> f32 {
    piece_format(pc, false, None, p, d).font_id.size
}

/// Måtten för formeln i biten `pc` (`None` om biten inte är en tolkbar formel).
pub fn piece_math_geom(pc: &Piece, p: &Params, d: &DocDefaults) -> Option<MathGeom> {
    let m = pc.math.as_ref()?;
    math_geom(&m.src, m.display, piece_format(pc, false, None, p, d).font_id.size)
}

/// Storleken (px) på ett notnummer: 0,65 av texten i flödet och 0,8 i notlistan (där texten redan är liten),
/// aldrig under 7,5 pt, så att tecken som `II` och `†` går att läsa.
pub(crate) fn note_label_size(text_px: f32, in_list: bool, zoom: f32) -> f32 {
    (text_px * if in_list { 0.8 } else { 0.65 }).max(px(zoom, 7.5))
}

/// Numret som en fot- eller slutnotsetikett visas som i dokumentets talformat; `None` = etiketten själv.
pub(crate) fn note_label_text(pc: &Piece, a: &Analysis) -> Option<String> {
    pc.footnote_ref.as_deref().or(pc.footnote_def.as_deref()).and_then(|l| a.defaults.notes.display(l))
}

/// Det som vyn ritar för ett nummer i annat talformat: texten, dess typsnitt och färg.
#[derive(Clone)]
pub struct NoteLabelOv {
    pub text: String,
    pub font: FontId,
    pub color: Color32,
}

/// Numret för biten `pc` (`None` när etiketten visas som den står, eller när biten visas som källa).
pub fn note_label_ov(pc: &Piece, a: &Analysis, p: &Params) -> Option<NoteLabelOv> {
    if intersects(&pc.range, &p.reveal) {
        return None;
    }
    let text = note_label_text(pc, a)?;
    let f = piece_format(pc, false, None, p, &a.defaults);
    Some(NoteLabelOv { text, font: f.font_id, color: f.color })
}

/// Format för en bit. `hide` = bitens markup ska döljas. `grid` = bitens tabell visas som rutnät
/// (`Some(true)` = rubrikraden). Brödtextens typsnitt och storlek kommer från `d`, och en
/// `<span>` på biten (`pc.span`) går före både dem och rubrikens värden.
fn piece_format(pc: &Piece, hide: bool, grid: Option<bool>, p: &Params, d: &DocDefaults) -> TextFormat {
    let pal = p.palette;
    let zoom = p.zoom;
    let table_raw = pc.block == Block::Table && grid.is_none();
    let mono = pc.code || matches!(pc.block, Block::Code) || table_raw;
    // Titel och underrubrik delar rubrikernas typsnitt och radhöjd, men är inte feta som standard.
    let heading = matches!(pc.block, Block::Heading(_) | Block::Title | Block::Subtitle);
    let bold_default = matches!(pc.block, Block::Heading(_));
    let body_family = |bold: bool, italic: bool| (p.font_family)(Some(d.font()), bold, italic);
    let ov = if mono { None } else { d.styles.for_block(pc.block) };
    let block_pt = ov.and_then(|o| o.size).unwrap_or_else(|| block_size_pt(pc.block, mono, d.size()));
    let lh_for = |size: f32| match ov.and_then(|o| o.line_spacing) {
        Some(m) => size * LINE_SINGLE * m,
        None if heading => size * 1.3,
        None => size * 1.4,
    };
    let family_plain = if mono { FontFamily::Monospace } else { body_family(false, false) };

    if pc.markup {
        let size = px(zoom, block_pt);
        if hide {
            // Punktmarkören behåller brödtextens radhöjd så att en tom punkt inte kollapsar.
            if pc.list_marker {
                let mut f = hidden_format(body_family(false, false));
                f.line_height = Some(px(zoom, d.size()) * 1.4);
                return f;
            }
            return hidden_format(family_plain);
        }
        return TextFormat {
            font_id: FontId::new(size, family_plain),
            color: pal.page_markup,
            line_height: Some(lh_for(size)),
            ..Default::default()
        };
    }

    let span = pc.span.as_deref();
    let size = px(zoom, span.and_then(|s| s.font_size).unwrap_or(block_pt));
    let header = grid == Some(true);
    let bold = pc.bold || ov.and_then(|o| o.bold).unwrap_or(bold_default) || header;
    let italic = pc.italic || ov.and_then(|o| o.italic).unwrap_or(matches!(pc.block, Block::Quote));
    let family = if mono {
        FontFamily::Monospace
    } else {
        match span.and_then(|s| s.font_family.as_deref()) {
            Some(name) => (p.font_family)(Some(name), bold, italic),
            None if ov.is_some_and(|o| o.font_family.is_some()) => {
                (p.font_family)(ov.and_then(|o| o.font_family.as_deref()), bold, italic)
            }
            // Rubriker behåller Kladds eget typsnitt (Carlito) om inte texten har ett eget.
            None if heading => theme::doc_font(bold, italic),
            None => body_family(bold, italic),
        }
    };
    let mut color = match pc.block {
        Block::Heading(1) => pal.page_heading1,
        Block::Title => pal.page_heading1,
        Block::Heading(6) => pal.page_muted,
        Block::Heading(_) => pal.page_heading,
        Block::Quote | Block::Subtitle => pal.page_muted,
        _ => pal.page_text,
    };
    if let Some(c) = ov.and_then(|o| o.color) {
        color = adapt_text_color(c, pal.page, pal.dark);
    }
    if let Some(c) = span.and_then(|s| s.color) {
        color = adapt_text_color(c, pal.page, pal.dark);
    }
    if pc.link {
        color = pal.page_link;
    }
    let mut f = TextFormat {
        font_id: FontId::new(size, family),
        line_height: Some(lh_for(size)),
        color,
        extra_letter_spacing: ov.and_then(|o| o.letter_spacing).map_or(0.0, |s| px(zoom, s)),
        ..Default::default()
    };
    // Fotnotsnummer (referens och definition): litet, upphöjt och i länkfärg. Med egen radhöjd
    // centreras texten alltid, så upphöjningen kräver `line_height: None` och `valign: TOP`.
    if pc.footnote_ref.is_some() || pc.footnote_def.is_some() {
        f.font_id.size = note_label_size(f.font_id.size, pc.footnote_def.is_some(), zoom);
        f.line_height = None;
        f.valign = egui::Align::TOP;
        f.color = pal.page_link;
    }
    if pc.code && pc.block != Block::Table {
        f.background = pal.page_code_bg;
    }
    if let Some(b) = span.and_then(|s| s.background) {
        f.background = adapt_background(b, pal.dark);
    }
    let stroke = Stroke::new(zoom.max(1.0), color);
    if pc.underline || pc.link {
        f.underline = stroke;
    }
    if pc.strike {
        f.strikethrough = stroke;
    }
    // Spårade ändringar: infogat understryks och raderat stryks, i författarens färg.
    if let Some(r) = pc.rev {
        let rc = crate::review::AUTHOR_COLORS[usize::from(r.color) % crate::review::AUTHOR_COLORS.len()];
        let c = adapt_text_color(rc, pal.page, pal.dark);
        f.color = c;
        let st = Stroke::new(zoom.max(1.0), c);
        match r.kind {
            crate::review::RevKind::Ins => f.underline = st,
            crate::review::RevKind::Del => f.strikethrough = st,
            crate::review::RevKind::Fmt => {}
        }
    }
    // Kommentarens område markeras som med en överstrykningspenna.
    if pc.comment.is_some() && crate::review::comments_visible() {
        f.background = if pal.dark { Color32::from_rgb(84, 74, 24) } else { Color32::from_rgb(255, 240, 168) };
    }
    f
}

// ------------------------------------------------------------------ färger

/// Relativ luminans (WCAG).
fn luminance(c: [u8; 3]) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// Kontrastförhållande (1..21) mellan två färger.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// RGB -> (nyans 0..360, mättnad 0..1, ljushet 0..1).
fn rgb_to_hsl(c: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let q = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [q(r), q(g), q(b)]
}

/// Textfärg ur dokumentet. I mörkt tema får färger med för låg kontrast mot sidan (< 3:1)
/// omvänd HSL-ljushet (nyans och mättnad behålls): svart blir vitt, mörkblå ljusblå.
pub fn adapt_text_color(c: [u8; 3], page: Color32, dark: bool) -> Color32 {
    let mut out = c;
    if dark && contrast(c, [page.r(), page.g(), page.b()]) < 3.0 {
        let (h, s, l) = rgb_to_hsl(c);
        let mut nl = 1.0 - l;
        out = hsl_to_rgb(h, s, nl);
        // Mellanljusa färger (ren blå) ändras knappt av inversionen: ljusa upp tills de syns.
        while contrast(out, [page.r(), page.g(), page.b()]) < 3.0 && nl < 0.9 {
            nl += 0.05;
            out = hsl_to_rgb(h, s, nl);
        }
    }
    Color32::from_rgb(out[0], out[1], out[2])
}

/// Markerings-/skuggningsfärg. I mörkt tema mörknas och avmättas ljusa färger så att den
/// ljusa texten går att läsa (gult blir mörkt olivgrönt); mörka färger lämnas som de är.
pub fn adapt_background(c: [u8; 3], dark: bool) -> Color32 {
    let mut out = c;
    if dark && luminance(c) > 0.2 {
        let (h, s, l) = rgb_to_hsl(c);
        out = hsl_to_rgb(h, s * 0.7, (l * 0.4).min(0.35));
    }
    Color32::from_rgb(out[0], out[1], out[2])
}

/// De typsnitt (namn, fet, kursiv) som layouten kommer att be om, så att `word_page` kan
/// registrera dem hos egui innan layouten körs.
pub fn needed_fonts(a: &Analysis) -> BTreeSet<(String, bool, bool)> {
    let d = &a.defaults;
    let mut set = BTreeSet::new();
    set.insert((d.font().to_owned(), false, false));
    for pc in &a.pieces {
        if pc.markup || pc.code || matches!(pc.block, Block::Code) {
            continue;
        }
        let heading = matches!(pc.block, Block::Heading(_) | Block::Title | Block::Subtitle);
        let bold_default = matches!(pc.block, Block::Heading(_));
        let ov = d.styles.for_block(pc.block);
        let span_font = pc.span.as_deref().and_then(|s| s.font_family.as_deref());
        let style_font = ov.and_then(|o| o.font_family.as_deref());
        if heading && span_font.is_none() && style_font.is_none() {
            continue; // Carlito
        }
        let name = span_font.or(style_font).unwrap_or(d.font()).to_owned();
        let italic = pc.italic || ov.and_then(|o| o.italic).unwrap_or(matches!(pc.block, Block::Quote));
        set.insert((name.clone(), pc.bold || ov.and_then(|o| o.bold).unwrap_or(bold_default), italic));
        if pc.block == Block::Table {
            set.insert((name.clone(), true, false));
            set.insert((name, false, false));
        }
    }
    set
}

/// Radbrytning som är hela innehållet på en tom rad: ska bli Words "space after" på 8 pt.
fn spacing_format(zoom: f32) -> TextFormat {
    TextFormat {
        line_height: Some(px(zoom, 8.0)),
        ..hidden_format(theme::doc_font(false, false))
    }
}

// ------------------------------------------------------------------ listor

/// Nivå för ett listobjekt: ett tabbtecken eller fyra blanksteg per nivå i radens indrag.
pub fn list_level(text: &str, marker_start: usize) -> usize {
    let ls = text[..marker_start].rfind('\n').map_or(0, |i| i + 1);
    let mut spaces = 0;
    let mut level = 0;
    for c in text[ls..marker_start].chars() {
        match c {
            '\t' => {
                level += 1;
                spaces = 0;
            }
            ' ' => {
                spaces += 1;
                if spaces == 4 {
                    level += 1;
                    spaces = 0;
                }
            }
            _ => break,
        }
    }
    level
}

/// Textens startposition (px från marginalen) för ett listobjekt på nivå `level`: Words
/// punktlista har texten 0,5" in och sedan 0,25" till per nivå.
pub fn list_text_x(zoom: f32, level: usize) -> f32 {
    px(zoom, 18.0 * (level as f32 + 2.0))
}

// ------------------------------------------------------------------ tabeller

/// En tabellrad: radens byteintervall (utan radbrytning).
#[derive(Debug, Clone)]
pub struct TableRow {
    pub line: Range<usize>,
    /// Avgränsarraden (`| --- | --- |`), som döljs helt.
    pub delimiter: bool,
}

#[derive(Debug, Clone)]
pub struct Table {
    /// Från första till sista tabellbiten.
    pub region: Range<usize>,
    pub rows: Vec<TableRow>,
    /// Kladd gör rubrikraden fet (tabeller utan Word-format).
    pub header_bold: bool,
}

/// Alla tabeller i texten (sammanhängande tabellbitar), rad för rad.
pub fn tables(text: &str, a: &Analysis) -> Vec<Table> {
    let mut regions: Vec<Range<usize>> = Vec::new();
    let mut cur: Option<Range<usize>> = None;
    for pc in &a.pieces {
        if pc.block == Block::Table {
            match &mut cur {
                Some(r) if r.end == pc.range.start => r.end = pc.range.end,
                _ => {
                    regions.extend(cur.take());
                    cur = Some(pc.range.clone());
                }
            }
        } else {
            regions.extend(cur.take());
        }
    }
    regions.extend(cur);
    let mut out = Vec::new();
    for region in regions {
        let mut rows = Vec::new();
        let mut pos = region.start;
        let mut idx = 0;
        while pos < region.end {
            let le = text[pos..region.end].find('\n').map_or(region.end, |i| pos + i);
            if le > pos {
                let line = pos..le;
                rows.push(TableRow { line, delimiter: idx == 1 });
            }
            idx += 1;
            pos = le + 1;
        }
        let header_bold = super::tablefmt::before(text, region.start).is_none_or(|(_, f)| f.header_bold);
        out.push(Table { region, rows, header_bold });
    }
    out
}

/// Sektionsbyggare: delar bitar vid `cuts` och lägger över `marks` (egna format för intervall).
struct Builder {
    secs: Vec<(Range<usize>, TextFormat)>,
    cuts: BTreeSet<usize>,
    marks: Vec<(Range<usize>, TextFormat)>,
    /// Formler: (byte där sektionen börjar, formelns bredd) som `leading_space`.
    lead: Vec<(usize, f32)>,
    /// Bara sektioner inom fönstret byggs (hela texten för `layout_job`, ett stycke för cachen).
    win: Range<usize>,
}

impl Builder {
    fn push(&mut self, r: Range<usize>, f: &TextFormat) {
        let r = r.start.max(self.win.start)..r.end.min(self.win.end);
        if r.start >= r.end {
            return;
        }
        let mut start = r.start;
        let cuts: Vec<usize> = self.cuts.range(r.start + 1..r.end).copied().collect();
        for end in cuts.into_iter().chain([r.end]) {
            self.push_marked(start..end, f);
            start = end;
        }
    }

    fn push_marked(&mut self, r: Range<usize>, f: &TextFormat) {
        let mut pos = r.start;
        let i = self.marks.partition_point(|m| m.0.end <= r.start);
        for (mr, mf) in &self.marks[i..] {
            if mr.start >= r.end {
                break;
            }
            let (s, e) = (mr.start.max(pos), mr.end.min(r.end));
            if pos < s {
                self.secs.push((pos..s, f.clone()));
            }
            self.secs.push((s..e, mf.clone()));
            pos = e;
        }
        if pos < r.end {
            self.secs.push((pos..r.end, f.clone()));
        }
    }
}

/// Format för en tabell som visas som rutnät: blanksteg runt cellernas innehåll döljs, en tom
/// cell behåller radhöjden och avgränsarraden döljs och kollapsar till 1 px höjd. Kolumnernas
/// bredd och cellernas placering görs av `grid` när raderna läggs ut.
fn grid_table(text: &str, a: &Analysis, t: &Table, p: &Params, bld: &mut Builder) {
    let z = p.zoom;
    let size = px(z, a.defaults.size());
    let hid = hidden_format(theme::doc_font(false, false));
    let b = text.as_bytes();
    for row in t.rows.iter().filter(|r| !r.delimiter) {
        let mut start = row.line.start;
        while start < row.line.end && matches!(b[start], b' ' | b'\t' | b'>') {
            start += 1;
        }
        let (segs, _, _) = markup::table_line_cells(text, start, row.line.end);
        for seg in segs {
            let s = &text[seg.clone()];
            let lead_ws = s.len() - s.trim_start().len();
            let trail_ws = s.len() - s.trim_end().len();
            if lead_ws == s.len() {
                if !s.is_empty() {
                    // Tom cell: behåll radhöjden så att en helt tom rad inte kollapsar.
                    let mut f = hid.clone();
                    f.line_height = Some(size * 1.4);
                    bld.marks.push((seg.clone(), f));
                }
            } else {
                if lead_ws > 0 {
                    bld.marks.push((seg.start..seg.start + lead_ws, hid.clone()));
                }
                if trail_ws > 0 {
                    bld.marks.push((seg.end - trail_ws..seg.end, hid.clone()));
                }
            }
        }
    }
    for row in t.rows.iter().filter(|r| r.delimiter) {
        let nl = usize::from(text.as_bytes().get(row.line.end) == Some(&b'\n'));
        let mut f = hid.clone();
        f.line_height = Some(px(z, 1.0));
        bld.marks.push((row.line.start..row.line.end + nl, f));
    }
}

#[cfg(test)]
pub fn layout_job(text: &str, a: &Analysis, p: &Params) -> LayoutJob {
    let grid = tables(text, a);
    let cb = codeblock::blocks(text, a);
    let secs = build_sections(text, a, p, &grid, 0..text.len(), &cb);
    LayoutJob { text: text.to_owned(), sections: secs, ..Default::default() }
}

/// Bitarna som överlappar `w`.
fn pieces_in<'a>(a: &'a Analysis, w: &Range<usize>) -> &'a [Piece] {
    let i = a.pieces.partition_point(|pc| pc.range.end <= w.start);
    let n = a.pieces[i..].partition_point(|pc| pc.range.start < w.end);
    &a.pieces[i..i + n]
}

/// Lägger `r` i sektioner med `fmt`, delat efter kodfärgningen `segs` (färg, fet, kursiv per token).
fn push_code(bld: &mut Builder, r: Range<usize>, fmt: &TextFormat, segs: Option<&[codeblock::Seg]>, cc: &crate::codehl::CodeColors) {
    let Some(segs) = segs else { return bld.push(r, fmt) };
    let i = segs.partition_point(|sg| sg.range.end <= r.start);
    let mut at = r.start;
    for sg in segs[i..].iter().take_while(|sg| sg.range.start < r.end) {
        let (a, b) = (sg.range.start.max(r.start), sg.range.end.min(r.end));
        if at < a {
            bld.push(at..a, fmt);
        }
        let mut f = fmt.clone();
        f.color = cc.color(sg.class);
        f.italics = f.italics || sg.italic;
        if sg.bold {
            f.font_id.family = theme::mono_medium();
        }
        bld.push(a..b, &f);
        at = b;
    }
    if at < r.end {
        bld.push(at..r.end, fmt);
    }
}

/// Sektionerna (med byteoffset i hela texten) för fönstret `win`, som måste börja och sluta
/// på radgränser (eller täcka hela tabeller). Samma kod bygger hela dokumentet och ett enskilt
/// stycke; bitar som sticker ut ur fönstret beskärs men bedöms med sitt hela intervall.
fn build_sections(text: &str, a: &Analysis, p: &Params, grid: &[Table], win: Range<usize>, cb: &[codeblock::Block]) -> Vec<LayoutSection> {
    let bytes = text.as_bytes();
    let mut bld = Builder { secs: Vec::new(), cuts: BTreeSet::new(), marks: Vec::new(), lead: Vec::new(), win: win.clone() };
    let pcs = pieces_in(a, &win);
    let code_colors = crate::codehl::CodeColors::from_palette(p.palette);
    // Tabeller är alltid rutnät, också med markören i dem: bara inline-markup i markörens cell
    // visas (via `reveal`), aldrig pipor eller avgränsarrad.
    for t in grid.iter().filter(|t| intersects(&t.region, &win)) {
        grid_table(text, a, t, p, &mut bld);
    }
    // Listor: indraget före markören döljs. Själva hängande indraget (texten börjar 0,5" in,
    // +0,25" per nivå) görs i `layout_galley` när stycket läggs ut.
    for pc in pcs {
        if !pc.list_marker || pc.range.is_empty() || intersects(&pc.range, &p.reveal) {
            continue;
        }
        let ls = text[..pc.range.start].rfind('\n').map_or(0, |i| i + 1);
        if pc.range.start > ls && text[ls..pc.range.start].chars().all(|c| c == ' ' || c == '\t') {
            bld.marks.push((ls..pc.range.start, hidden_format(theme::doc_font(false, false))));
        }
    }
    bld.marks.sort_by_key(|m| m.0.start);

    // Slutet på raden med den senast placerade flytande bilden: fler på samma rad är vanliga.
    let mut float_line_end = 0usize;
    for pc in pcs {
        let r = pc.range.clone();
        if r.is_empty() {
            continue;
        }
        let revealed = intersects(&r, &p.reveal);
        let hide = !revealed;
        // Tabellpipor förblir dolda också när markören står i cellen bredvid.
        let hide = hide || (pc.block == Block::Table && pc.markup && (&text[r.clone()] == "|" || markup::is_br_tag(&text[r.clone()])));
        let grid_hdr = if pc.block == Block::Table {
            grid.iter()
                .find(|t| t.region.start <= r.start && r.start < t.region.end)
                .map(|t| t.header_bold && t.rows.first().is_some_and(|row| r.start <= row.line.end))
        } else {
            None
        };

        // Ett kodat tabbtecken (`&#9;`, se `docx::escape_line_start`): dolt, men ger luft fram till
        // nästa tabbstopp (Words standard: var 36:e punkt, räknat från styckets början).
        if hide && &text[r.clone()] == "&#9;" {
            let fam = (p.font_family)(Some(a.defaults.font()), false, false);
            bld.lead.push((r.start, px(p.zoom, TAB_STOP_PT)));
            bld.push(r, &hidden_format(fam));
            continue;
        }
        // Formel: källtexten är dold och första tecknet reserverar formelns bredd och höjd.
        if let (Some(m), true) = (&pc.math, hide) {
            let _ = m;
            if let Some(g) = piece_math_geom(pc, p, &a.defaults) {
                let fam = (p.font_family)(Some(a.defaults.font()), false, false);
                let first = text[r.clone()].chars().next().map_or(1, char::len_utf8);
                let mut f1 = hidden_format(fam.clone());
                f1.line_height = Some(g.line_h);
                bld.lead.push((r.start, g.w));
                bld.push(r.start..r.start + first, &f1);
                if r.start + first < r.end {
                    bld.push(r.start + first..r.end, &hidden_format(fam));
                }
                continue;
            }
        }
        // Fot- och slutnoternas nummer i dokumentets talformat: etiketten är dold och reserverar bredden,
        // numret ritas av vyn ovanpå (`note_label_ov`).
        if let (Some(shown), true) = (note_label_text(pc, a), hide) {
            let f = piece_format(pc, false, None, p, &a.defaults);
            let w = (p.measure)(&shown, f.font_id.clone());
            let first = text[r.clone()].chars().next().map_or(1, char::len_utf8);
            let fam = (p.font_family)(Some(a.defaults.font()), false, false);
            bld.lead.push((r.start, w));
            bld.push(r.start..r.start + first, &hidden_format(fam.clone()));
            if r.start + first < r.end {
                bld.push(r.start + first..r.end, &hidden_format(fam));
            }
            continue;
        }
        if let Some(img) = &pc.image {
            if hide {
                if let Some(h) = (p.image_size)(&super::images::size_key(img)).map(|s| s.y) {
                    // Dold text, men första tecknet reserverar bildens höjd.
                    let first = text[r.clone()].chars().next().map_or(1, char::len_utf8);
                    let fam = (p.font_family)(Some(a.defaults.font()), false, false);
                    if img.align.is_some() && r.start >= float_line_end {
                        // Flytande bild: osynlig och utan höjd; layouten reserverar rutan vid kanten.
                        float_line_end = text[r.end..].find('\n').map_or(text.len(), |i| r.end + i);
                        bld.push(r, &hidden_format(fam));
                        continue;
                    }
                    let mut f1 = hidden_format(fam.clone());
                    f1.line_height = Some(h);
                    bld.push(r.start..r.start + first, &f1);
                    if r.start + first < r.end {
                        bld.push(r.start + first..r.end, &hidden_format(fam));
                    }
                } else {
                    // Ingen bild att visa: visa alternativtexten.
                    let size = px(p.zoom, a.defaults.size());
                    let f = TextFormat {
                        font_id: FontId::new(size, (p.font_family)(Some(a.defaults.font()), false, true)),
                        color: p.palette.page_muted,
                        line_height: Some(size * 1.4),
                        ..Default::default()
                    };
                    bld.push(r, &f);
                }
            } else {
                let mut f = piece_format(pc, false, None, p, &a.defaults);
                f.color = p.palette.page_markup;
                f.line_height = Some(px(p.zoom, a.defaults.size()) * 1.4);
                bld.push(r, &f);
            }
            continue;
        }

        // Ett diagram (```mermaid) ersätter blocket: texten är dold och första tecknet reserverar diagrammets höjd
        // (som en bild); vyn ritar diagrammet där (`codeui`).
        if pc.block == Block::Code {
            if let Some((b, h)) = codeblock::find(cb, r.start).and_then(|b| diagram_height(b, text, p).map(|h| (b, h))) {
                let fam = FontFamily::Monospace;
                if r.start == b.open.start {
                    let first = text[r.clone()].chars().next().map_or(1, char::len_utf8);
                    let mut f1 = hidden_format(fam.clone());
                    f1.line_height = Some(h + px(p.zoom, CODE_PAD_PT) * 2.0);
                    bld.push(r.start..r.start + first, &f1);
                    if r.start + first < r.end {
                        bld.push(r.start + first..r.end, &hidden_format(fam));
                    }
                } else {
                    bld.push(r, &hidden_format(fam));
                }
                continue;
            }
        }
        let fmt = piece_format(pc, hide, grid_hdr, p, &a.defaults);
        // Kodblock med känt språk: koden får färg per token (texten är densamma).
        let code_segs = if pc.block == Block::Code && pc.code && !pc.markup {
            codeblock::find_content(cb, r.start).map(|b| b.segs(text)).filter(|s| !s.is_empty())
        } else {
            None
        };
        let code_segs = code_segs.as_deref().map(|v| v.as_slice());
        // Tomradsbrytningar blir egna sektioner med 8 pt radhöjd.
        let rc = r.start.max(win.start)..r.end.min(win.end);
        let mut start = rc.start;
        for (off, c) in text[rc.clone()].char_indices() {
            let i = rc.start + off;
            if c == '\n' && (i == 0 || bytes[i - 1] == b'\n') {
                if start < i {
                    push_code(&mut bld, start..i, &fmt, code_segs, &code_colors);
                }
                bld.push(i..i + 1, &spacing_format(p.zoom));
                start = i + 1;
            }
        }
        if start < rc.end {
            push_code(&mut bld, start..rc.end, &fmt, code_segs, &code_colors);
        }
    }

    // Slå ihop angränsande sektioner med samma format (inte där en sektion har leading_space).
    let mut job = LayoutJob { text: String::new(), ..Default::default() };
    for (range, format) in bld.secs {
        let lead = bld.lead.iter().find(|(s, _)| *s == range.start).map_or(0.0, |(_, w)| *w);
        if let Some(last) = job.sections.last_mut() {
            if lead == 0.0 && last.format == format && last.byte_range.end.0 == range.start {
                last.byte_range.end = ByteIndex(range.end);
                continue;
            }
        }
        job.sections.push(LayoutSection {
            leading_space: lead,
            byte_range: ByteIndex(range.start)..ByteIndex(range.end),
            format,
        });
    }

    job.sections
}


// ------------------------------------------------------------------ stycken

/// Hängande indrag för ett listobjekt.
#[derive(Debug, Clone, Copy)]
struct ListGeom {
    /// Textens startposition (px från marginalen).
    text_x: f32,
    /// Antal tecken från styckets början till och med markören (`- `, `1. `).
    marker_chars: usize,
}

/// Ett stycke (texten mellan två `\n`) och det som behövs för att lägga ut det.
#[derive(Debug, Clone)]
struct Para {
    /// Byteintervall utan avslutande `\n`.
    range: Range<usize>,
    align: Align,
    list: Option<ListGeom>,
    /// Bredd (px) på en bild som ritas på stycket, för centrering och högerjustering.
    image_w: f32,
    /// Dold taggrad (div, standardkommentaren) eller tom rad intill en: ~0 höjd.
    collapse: bool,
    /// Stycket har en flytande bild (`<img align>`). Layouten reserverar en ruta vid textkanten
    /// som stycket självt och följande stycken flyter runt.
    float: Option<FloatSpec>,
    /// Bildens höjd när en flytande bild som står ensam inte får plats bredvid texten: den får
    /// en egen rad.
    reserve: Option<f32>,
    /// Innehållsförteckning (`<!-- kladd: toc -->`, dold): radens höjd i px, annars 0.
    toc_h: f32,
    /// Formatmallens luft ovanför stycket (px). Luften under föregående stycke ligger här också:
    /// egui:s `Galley::concat` staplar styckena efter radernas höjd, så den kan bara läggas ovanför.
    space_before: f32,
    /// Formatmallens indrag av styckets första rad (px).
    first_indent: f32,
    /// Spaltbrytning (`<!-- kladd: spaltbrytning -->`).
    col_break: bool,
    /// Sidbrytningsraden (`<!-- kladd: sidbrytning -->`): raden börjar en ny sida.
    page_break: bool,
    /// Styckeutseende ur markören `<!--k:pp …-->` (`pbox`): avstånd, indrag, ram och skuggning.
    look: Option<Arc<PPr>>,
    /// Höjd (px) på den tomma raden mellan två stycken när avståndet kommer från `look`.
    gap: Option<f32>,
    /// Radavstånd ur `look` (exakt och minst i px).
    line: Option<LineRule>,
    /// Indrag från vänster, höger (px) och hängande första rad (px, positivt tal).
    ind_left: f32,
    ind_right: f32,
    hang: f32,
    /// Pixlar per punkt, för indrag som först räknas ut när spaltbredden är känd (ramar med egen bredd).
    ppx: f32,
    /// Hur långt papperet når utanför spalten (vänster, höger; px): en ruta får stå ut i marginalen (`Frame::span`).
    room: (f32, f32),
    /// Tomt Word-stycke (`<!--k:ep-->`): radens höjd (px).
    empty_h: Option<f32>,
    /// Öppningsraden till en förankrad textruta med omflöde (`<!--k:tb N …-->`): rutans stycken ligger ovanpå
    /// texten bredvid (`relayout`).
    tbox: Option<TBox>,
    /// Stängningsraden till en sådan ruta.
    tbox_end: bool,
}

/// En förankrad textruta ur öppningsraden: ankare, bredd och fast höjd (px vid 100 %).
#[derive(Debug, Clone, Copy, PartialEq)]
struct TBox {
    anchor: Anchor,
    w: f32,
    h: f32,
}

#[derive(Debug, Clone, Copy)]
struct FloatSpec {
    side: Float,
    /// Dialektens ankare (`<img x= y= …>`); `None` för den äldre kortformen `align`.
    anchor: Option<Anchor>,
    size: Vec2,
    /// Raden innehåller bara bilden (då kollapsar den).
    alone: bool,
}

/// Luft mellan en flytande bild och texten (px vid 100 %).
const FLOAT_GAP: f32 = 12.0;
/// Minsta textbredd (px vid 100 %) bredvid en flytande bild; smalare och bilden får en egen rad.
const FLOAT_MIN_ROOM: f32 = 96.0;

/// Sant om raden som `pc` står på bara innehåller bilden (en flytande bild står ensam).
fn is_float_line(text: &str, pc: &Piece) -> bool {
    let ls = text[..pc.range.start].rfind('\n').map_or(0, |i| i + 1);
    let le = text[pc.range.end..].find('\n').map_or(text.len(), |i| pc.range.end + i);
    text[ls..le].trim().len() == pc.range.len()
}

#[cfg(test)]
/// Styckena i texten. En avslutande `\n` ger ett tomt sista stycke.
fn paragraphs(text: &str, a: &Analysis, p: &Params) -> Vec<Para> {
    paragraphs_in(text, a, p, None, &codeblock::blocks(text, a))
}

/// Som `paragraphs`, men bara för styckena i `win` (byteintervall från ett styckes början till ett styckes slut,
/// utan radbrytning). Styckena närmast kanterna kan få fel luft och radbrytningsstatus eftersom grannarna utanför
/// fönstret saknas; anroparen (`layout_memo`) lägger kontrollstycken utanför det som används. `cb` är hela textens
/// kodblock.
fn paragraphs_in(text: &str, a: &Analysis, p: &Params, win: Option<Range<usize>>, cb: &[codeblock::Block]) -> Vec<Para> {
    paragraphs_toc(text, a, p, win, cb, &[])
}

/// Som `paragraphs_in`, med kända höjder för innehållsförteckningar (radens text, höjd) från förra omläggningen
/// (`layout_memo`, när rubrikerna som kan komma med är desamma): annars kostar en förteckning i fönstret en genomgång
/// av alla rubriker i dokumentet.
fn paragraphs_toc(text: &str, a: &Analysis, p: &Params, win: Option<Range<usize>>, cb: &[codeblock::Block], toc_known: &[(String, f32)]) -> Vec<Para> {
    let (mut s, win_end, doc_start) = match &win {
        Some(w) => (w.start, w.end, w.start == 0),
        None => (0, usize::MAX, true),
    };
    // 0 = vanligt stycke, 1 = dold öppningstagg/kommentar, 2 = dold stängningstagg.
    let mut tag: Vec<u8> = Vec::new();
    let mut out: Vec<Para> = Vec::new();
    // Innehållsförteckningens höjd räknas först när en sådan rad hittas (beror på rubrikerna; en rad per förteckning).
    let mut toc_heads: Option<Vec<super::nav::Heading>> = None;
    // Formatmallarnas "luft efter" per stycke, flyttas till nästa synliga stycke nedan.
    let mut after: Vec<f32> = Vec::new();
    loop {
        let e = text[s..].find('\n').map_or(text.len(), |i| s + i);
        let range = s..e;
        let first = a.pieces.partition_point(|pc| pc.range.end <= s);
        let ps: Vec<&Piece> = if e > s {
            a.pieces[first..].iter().take_while(|pc| pc.range.start < e).collect()
        } else {
            Vec::new()
        };
        let body = |pc: &Piece| &text[pc.range.start.max(s)..pc.range.end.min(e)];

        let t = text[range.clone()].trim();
        // Tomt Word-stycke: ett eget stycke med ett styckes höjd (inte en dold taggrad).
        let ep = if intersects(&range, &p.reveal) {
            None
        } else {
            pbox::parse_empty(t).map(|(pp, sz)| {
                let size = px(p.zoom, sz.unwrap_or_else(|| a.defaults.size()));
                let h = match pp.line {
                    Some(LineRule::Auto(m)) => size * 1.22 * m,
                    Some(LineRule::Exact(v)) => px(p.zoom, v),
                    Some(LineRule::AtLeast(v)) => (size * 1.22).max(px(p.zoom, v)),
                    None => size * 1.4,
                };
                (pp, h)
            })
        };
        let is_tag = ep.is_none()
            && (t.starts_with("<div") || t.starts_with("</div") || t.starts_with("<!--"))
            && ps.iter().all(|pc| pc.markup || body(pc).trim().is_empty());
        let shown_tag = is_tag && !intersects(&range, &p.reveal);
        let tbox = if shown_tag {
            crate::docx_tbox::parse_head(t).and_then(|(_, h)| h.anchor.filter(|a| a.wrap != Wrap::TopBottom).map(|anchor| TBox { anchor, w: h.w, h: h.h }))
        } else {
            None
        };
        let tbox_end = shown_tag && t == crate::docx_tbox::CLOSE;
        tag.push(if !is_tag || intersects(&range, &p.reveal) {
            0
        } else if t.starts_with("</div") || t == crate::docx_tbox::CLOSE {
            2
        } else {
            1
        });

        let lead = ps.iter().find(|pc| !pc.markup && !body(pc).trim().is_empty()).or(ps.first());
        // Formatmallens justering gäller när stycket inte har en egen (`<div align>`).
        let style = lead.filter(|_| !is_tag).and_then(|pc| a.defaults.styles.for_block(pc.block).map(|o| (pc.block, o)));
        let mut align = lead.map_or(Align::Left, |pc| pc.align);
        // En rad som bara är en `$$…$$`-formel centreras (när källan är dold).
        if !intersects(&range, &p.reveal)
            && ps.iter().any(|pc| pc.math.as_ref().is_some_and(|m| m.display))
            && ps.iter().all(|pc| pc.markup || pc.math.is_some() || body(pc).trim().is_empty())
        {
            align = Align::Center;
        }
        if align == Align::Left {
            align = style.and_then(|(_, o)| o.align).unwrap_or(Align::Left);
        }
        // Luft och indrag gäller vanliga stycken, rubriker och citat (inte listor).
        let (space_before, space_after, first_indent) = match style {
            Some((Block::Normal | Block::Heading(_) | Block::Quote | Block::Title | Block::Subtitle, o)) => (
                px(p.zoom, o.space_before.unwrap_or(0.0)),
                px(p.zoom, o.space_after.unwrap_or(0.0)),
                px(p.zoom, o.first_indent.unwrap_or(0.0)),
            ),
            _ => (0.0, 0.0, 0.0),
        };
        after.push(space_after);
        let list = ps.iter().find(|pc| pc.list_marker && pc.range.start >= s && !pc.range.is_empty()).and_then(|pc| {
            if !text[s..pc.range.start].chars().all(|c| c == ' ' || c == '\t') {
                return None; // t.ex. ett objekt i ett citat: ingen indragning
            }
            let level = list_level(text, pc.range.start);
            Some(ListGeom { text_x: list_text_x(p.zoom, level), marker_chars: text[s..pc.range.end].chars().count() })
        });
        let image_w = ps
            .iter()
            .filter(|pc| !intersects(&pc.range, &p.reveal))
            .filter_map(|pc| pc.image.as_ref())
            .filter_map(|img| (p.image_size)(&super::images::size_key(img)))
            .map(|sz| sz.x)
            .sum();
        // Första flytande bilden på raden (fler på samma rad är vanliga bilder).
        let mut float = None;
        if !intersects(&range, &p.reveal) {
            let first = ps.iter().find(|pc| pc.image.as_ref().is_some_and(|i| i.align.is_some()));
            if let Some((pc, img)) = first.and_then(|pc| pc.image.as_ref().map(|i| (*pc, i))) {
                float = (p.image_size)(&super::images::size_key(img)).zip(img.align).map(|(size, side)| FloatSpec {
                    side,
                    anchor: img.anchor,
                    size,
                    alone: is_float_line(text, pc),
                });
            }
        }
        let collapse = tag.last() != Some(&0) || float.is_some_and(|f| f.alone);
        let toc = match super::nav::parse_toc(t).filter(|_| tag.last() != Some(&0)) {
            Some(_) if toc_known.iter().any(|k| k.0 == t) => toc_known.iter().find(|k| k.0 == t).map(|k| k.1),
            Some(spec) => {
                let heads = toc_heads.get_or_insert_with(|| super::nav::headings(text, a));
                let n = super::nav::toc_items(text, heads, &spec).len();
                Some(super::nav::toc_size_for(p.zoom, &a.defaults, n).1)
            }
            None => None,
        };
        let col_break = super::sections::is_column_break(t);
        let page_break = super::sections::is_page_break(t);
        out.push(Para {
            range,
            align,
            list,
            image_w,
            collapse,
            toc_h: toc.unwrap_or(0.0),
            float,
            reserve: None,
            space_before,
            first_indent,
            col_break,
            page_break,
            look: None,
            gap: None,
            line: None,
            ind_left: 0.0,
            ind_right: 0.0,
            hang: 0.0,
            ppx: 0.0,
            room: (0.0, 0.0),
            empty_h: ep.as_ref().map(|(_, h)| *h),
            tbox,
            tbox_end,
        });
        if e >= text.len() || e >= win_end {
            break;
        }
        s = e + 1;
    }
    let before0: Vec<f32> = out.iter().map(|q| q.space_before).collect();
    let mut carry = 0.0;
    for (para, a) in out.iter_mut().zip(&after) {
        if para.collapse {
            continue;
        }
        para.space_before += carry;
        carry = *a;
    }
    // Tomma rader närmast en dold taggrad (efter en öppning, före en stängning) kollapsar också,
    // så att en centrerad div inte får fyra gånger så stort radavstånd som vanliga stycken.
    for i in 0..out.len() {
        if !out[i].range.is_empty() {
            continue;
        }
        let after_open = i > 0 && tag[i - 1] == 1;
        let before_close = tag.get(i + 1) == Some(&2);
        out[i].collapse = after_open || before_close;
    }
    // En ruta utan stängningsrad är vanlig text.
    let mut open: Option<usize> = None;
    for i in 0..out.len() {
        if out[i].tbox.is_some() {
            if let Some(o) = open.replace(i) {
                out[o].tbox = None;
            }
        } else if out[i].tbox_end {
            if open.take().is_none() {
                out[i].tbox_end = false;
            } else if let Some(next) = out.get_mut(i + 1).filter(|q| q.range.is_empty()) {
                // Blankraden efter en flytande ruta: rutan tar ingen plats i flödet, så den behövs inte.
                next.collapse = true;
            }
        }
    }
    if let Some(o) = open {
        out[o].tbox = None;
    }
    // Kodblock: luft ovanför första och under sista kodraden (rutan ritas i vyn, se `codeblock`).
    let pad = px(p.zoom, CODE_PAD_PT);
    let span = win.clone().unwrap_or(0..usize::MAX);
    for b in codeblock::in_range(cb, &span).filter(|b| !b.content.is_empty()) {
        let at = |out: &[Para], pos: usize| out.binary_search_by(|q| q.range.start.cmp(&pos)).ok();
        // Ett diagram tar bara den första radens plats (höjden sätts i `build_sections`): resten kollapsar.
        if diagram_height(b, text, p).is_some() {
            let w = b.whole();
            for q in out.iter_mut().filter(|q| q.range.start > w.start && q.range.start < w.end.max(w.start + 1)) {
                q.collapse = true;
            }
            continue;
        }
        if let Some(i) = at(&out, b.content.start) {
            out[i].space_before += pad;
        }
        if let Some(i) = b.close.as_ref().and_then(|c| at(&out, c.start)) {
            out[i].space_before += pad;
        }
    }
    empty_looks(text, &mut out);
    let scan = &text[win.as_ref().map_or(0, |w| w.start)..win.as_ref().map_or(text.len(), |w| (w.end + 1).min(text.len()))];
    apply_looks(scan, win.as_ref().map_or(0, |w| w.start), &mut out, &before0, &after, p.zoom, doc_start);
    out
}

/// Luft (pt) över och under koden i en kodruta.
pub const CODE_PAD_PT: f32 = 4.0;

/// Höjden (px) på diagrammet som ersätter ett ```mermaid-block, om det visas som diagram: vyn har ritat det
/// (storleken finns bland bildstorlekarna) och markören står inte i blocket (då visas koden).
fn diagram_height(b: &codeblock::Block, text: &str, p: &Params) -> Option<f32> {
    let key = b.diagram_key(text)?;
    if intersects(&p.reveal, &b.whole()) {
        return None;
    }
    (p.image_size)(&key).map(|s| s.y)
}

/// `Para::look` för tomma stycken kommer ur deras egen markör.
fn empty_looks(text: &str, out: &mut [Para]) {
    for q in out.iter_mut().filter(|q| q.empty_h.is_some()) {
        if let Some((pp, _)) = pbox::parse_empty(text[q.range.clone()].trim()) {
            if pp.has_spacing() {
                q.look = Some(Arc::new(pp));
            }
        }
    }
}

/// Styckeutseendet (`pbox`): avstånd mellan stycken, radavstånd och indrag från markörerna
/// `<!--k:pp …-->`. Avståndet läggs på den tomma raden mellan två stycken (`Para::gap`) och blir
/// största av "efter" och "före" plus rutans luft; `before0`/`after` är formatmallarnas luft (px).
/// `scan` är texten som markörerna söks i (hela texten, eller fönstret) och `base` dess läge i dokumentet.
/// `doc_start`: styckena börjar vid dokumentets början (det första innehållsstycket får då sin luft ovanför).
#[allow(clippy::too_many_arguments)]
fn apply_looks(scan: &str, base: usize, out: &mut [Para], before0: &[f32], after: &[f32], zoom: f32, doc_start: bool) {
    if !scan.contains(pbox::MARK) && !scan.contains(pbox::EMPTY) {
        return;
    }
    let ppx = px(zoom, 1.0);
    for mut spec in pbox::scan(scan) {
        spec.range = spec.range.start + base..spec.range.end + base;
        let mut i = out.partition_point(|q| q.range.start < spec.range.start);
        while i < out.len() && out[i].range.end <= spec.range.end {
            let q = &mut out[i];
            i += 1;
            if q.collapse || q.range.is_empty() || q.list.is_some() {
                continue;
            }
            q.look = Some(spec.pp.clone());
        }
    }
    // Indrag och radavstånd per stycke.
    for q in out.iter_mut() {
        let Some(l) = q.look.clone() else { continue };
        q.ind_left = l.left.unwrap_or(0.0).max(0.0) * ppx;
        q.ind_right = l.right.unwrap_or(0.0).max(0.0) * ppx;
        q.ppx = ppx;
        match l.first {
            Some(f) if f < 0.0 => {
                q.hang = -f * ppx;
                q.first_indent = 0.0;
            }
            Some(f) => q.first_indent = f * ppx,
            None => {}
        }
        q.line = l.line.map(|r| match r {
            LineRule::Auto(m) => LineRule::Auto(m),
            LineRule::Exact(v) => LineRule::Exact(v * ppx),
            LineRule::AtLeast(v) => LineRule::AtLeast(v * ppx),
        });
    }
    // Avståndet: för varje par av innehållsstycken med minst en tom rad emellan.
    let content: Vec<usize> = (0..out.len()).filter(|&i| !out[i].collapse && !out[i].range.is_empty()).collect();
    if let Some(&f) = content.first().filter(|_| doc_start) {
        if let Some(l) = out[f].look.clone() {
            let pad = if l.has_box() { l.pad_top() } else { 0.0 };
            out[f].space_before = (l.before.unwrap_or(0.0) + pad) * ppx;
        }
    }
    for w in content.windows(2) {
        let (a, b) = (w[0], w[1]);
        if out[a].look.is_none() && out[b].look.is_none() {
            continue;
        }
        // Första tomma raden mellan dem (utan att något annat än tomma rader och dolda taggar ligger emellan).
        let Some(k) = (a + 1..b).find(|&k| out[k].range.is_empty() && !out[k].collapse) else { continue };
        let la = out[a].look.clone();
        let lb = out[b].look.clone();
        // Utan eget avstånd: tomma raden (8 pt) plus formatmallens luft.
        let a_after = pbox::BASE_AFTER + after[a] / ppx;
        let b_before = before0[b] / ppx;
        let gap = pbox::gap_pt(la.as_deref(), lb.as_deref(), a_after, b_before);
        out[k].gap = Some(gap * ppx);
        out[b].space_before = 0.0;
    }
}

/// Utsnitt av `full` för byteintervallet `r`, med sektionerna omräknade till 0. Ett tomt
/// intervall får en tom sektion med formatet där stycket börjar (det ger radhöjden).
pub(super) fn clip_job(full: &LayoutJob, r: Range<usize>) -> LayoutJob {
    let mut j = LayoutJob {
        text: full.text[r.clone()].to_owned(),
        wrap: full.wrap.clone(),
        round_output_to_gui: full.round_output_to_gui,
        break_on_newline: full.break_on_newline,
        keep_trailing_whitespace: full.keep_trailing_whitespace,
        ..Default::default()
    };
    let i = full.sections.partition_point(|s| s.byte_range.end.0 <= r.start);
    if r.is_empty() {
        if let Some(sec) = full.sections.get(i).or(full.sections.last()) {
            j.sections.push(LayoutSection {
                leading_space: 0.0,
                byte_range: ByteIndex(0)..ByteIndex(0),
                format: sec.format.clone(),
            });
        }
        return j;
    }
    for sec in &full.sections[i..] {
        let (s, e) = (sec.byte_range.start.0, sec.byte_range.end.0);
        if s >= r.end {
            break;
        }
        j.sections.push(LayoutSection {
            // Ledigt utrymme hör till sektionens början: hamnar den före utsnittet försvinner det.
            leading_space: if s >= r.start { sec.leading_space } else { 0.0 },
            byte_range: ByteIndex(s.max(r.start) - r.start)..ByteIndex(e.min(r.end) - r.start),
            format: sec.format.clone(),
        });
    }
    j
}

/// Högsta x för radens sista synliga (icke-blanka) tecken; 0 för en blank rad.
fn content_end(row: &egui::epaint::text::Row) -> f32 {
    row.glyphs.iter().rposition(|g| !g.chr.is_whitespace()).map_or(0.0, |i| row.glyphs[i].max_x())
}

pub(super) fn is_hidden_format(f: &TextFormat) -> bool {
    f.font_id.size <= HIDDEN_PX * 2.0
}

/// Marginaljustering av en rad: lägger ut raden igen utan radbrytning, med extra
/// `leading_space` efter varje synligt blanksteg inne i raden (så att dold markup inte räknas
/// som mellanrum). `row_chars` = radens tecken i `pj`, `target` = önskad bredd från radens
/// vänsterkant. `None` om raden inte kan eller behöver justeras.
fn justify_row(
    fonts: &mut FontsView<'_>,
    pj: &LayoutJob,
    char_off: usize,
    row: &egui::epaint::text::Row,
    target: f32,
) -> Option<Arc<egui::epaint::text::Row>> {
    let n = row.glyphs.len();
    if n < 2 || !target.is_finite() {
        return None;
    }
    let bstart = pj.text.char_indices().nth(char_off).map_or(pj.text.len(), |(b, _)| b);
    let chars: Vec<(usize, char)> = pj.text[bstart..].char_indices().take(n).collect();
    if chars.len() != n {
        return None;
    }
    let visible = |b: usize| {
        let i = pj.sections.partition_point(|s| s.byte_range.end.0 <= bstart + b);
        pj.sections.get(i).is_some_and(|s| !is_hidden_format(&s.format))
    };
    let vis_chars: Vec<usize> = (0..n).filter(|&i| !chars[i].1.is_whitespace() && visible(chars[i].0)).collect();
    let (&first, &last) = (vis_chars.first()?, vis_chars.last()?);
    let cuts: Vec<usize> = (first + 1..last).filter(|&i| chars[i].1 == ' ' && visible(chars[i].0)).map(|i| chars[i].0 + 1).collect();
    if cuts.is_empty() {
        return None;
    }
    let extra = (target - row.glyphs[last].max_x()) / cuts.len() as f32;
    if extra < 0.25 {
        return None;
    }
    let bend = chars.last().map_or(bstart, |&(b, c)| bstart + b + c.len_utf8());
    let base = clip_job(pj, bstart..bend);
    let layout_with = |fonts: &mut FontsView<'_>, extra: f32| {
        let mut sub = LayoutJob { sections: Vec::new(), ..base.clone() };
        sub.wrap.max_width = f32::INFINITY;
        for sec in &base.sections {
            let (s0, e0) = (sec.byte_range.start.0, sec.byte_range.end.0);
            let mut bounds = vec![s0];
            bounds.extend(cuts.iter().copied().filter(|&c| c > s0 && c < e0));
            bounds.push(e0);
            for w in bounds.windows(2) {
                let mut lead = if w[0] == s0 { sec.leading_space } else { 0.0 };
                if cuts.contains(&w[0]) {
                    lead += extra;
                }
                sub.sections.push(LayoutSection {
                    leading_space: lead,
                    byte_range: ByteIndex(w[0])..ByteIndex(w[1]),
                    format: sec.format.clone(),
                });
            }
        }
        let g = fonts.layout_job(sub);
        (g.rows.len() == 1 && g.rows[0].glyphs.len() == n).then(|| g.rows[0].row.clone())
    };
    let mut best = layout_with(fonts, extra)?;
    // Glyferna avrundas till hela pixlar: räkna om en gång med det som blev över.
    let miss = target - content_end(&best);
    if miss.abs() > 0.4 {
        if let Some(r) = layout_with(fonts, extra + miss / cuts.len() as f32) {
            if (target - content_end(&r)).abs() < miss.abs() {
                best = r;
            }
        }
    }
    Some(best)
}

/// En flytande bild som är aktiv vid ett stycke: sida, upptagen bredd (bild + luft) och
/// understa kanten i px under styckets överkant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActiveFloat {
    pub side: Side,
    /// Bredd från den egna kanten (bild + luft, och förskjutning från kanten).
    pub w: f32,
    /// Övre och understa kanten i px under styckets överkant (kan vara negativ).
    pub top: f32,
    pub bottom: f32,
}

/// Vilken del av raden en flytande bild tar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Side {
    Left,
    Right,
    /// Hela radens bredd: texten hoppar förbi bilden.
    Full,
}

/// Var en flytande bild tar plats relativt stycket den är förankrad vid.
#[derive(Clone, Copy, Debug)]
struct FloatPlan {
    /// `None` om bilden inte påverkar texten (bakom/framför).
    side: Option<Side>,
    w: f32,
    top: f32,
    bottom: f32,
    /// Bilden är placerad relativt stycket (inte sidan).
    para_rel: bool,
}

/// Planen för en flytande bild: den äldre kortformen sitter vid textkanten överst i stycket;
/// ett ankare räknas mot spalten/sidan (se `anchor`) och ger sida, bredd och lodrät utsträckning.
/// Idén med att texten tar den bredare sidan och att en bild utan plats trycker texten under den
/// motsvarar hur WordCraft (crates/layout) hanterar omflöde.
fn plan_float(f: &FloatSpec, zoom: f32, col_w: f32, ctx: &PageCtx, page_y: Option<f32>, line_h: f32) -> FloatPlan {
    let Some(a) = f.anchor.map(|a| a.scaled(zoom)) else {
        let side = if f.side == Float::Left { Side::Left } else { Side::Right };
        return FloatPlan { side: Some(side), w: f.size.x + FLOAT_GAP * zoom, top: 0.0, bottom: f.size.y, para_rel: true };
    };
    let (w, h) = (f.size.x, f.size.y);
    let x = a.x_in_column(w, ctx);
    let (top, para_rel) = match a.y_at(h, ctx) {
        VAt::Para(o) => (o, true),
        VAt::Page(py) => (page_y.map_or(0.0, |s| py - s), false),
    };
    let (t, b) = (top - a.dist[0], top + h + a.dist[2]);
    let (side, rw) = match a.wrap {
        Wrap::Behind | Wrap::Front => (None, 0.0),
        Wrap::TopBottom => (Some(Side::Full), 0.0),
        Wrap::Square => match anchor::reserve(&a, x, w, col_w) {
            anchor::Reserve::Left(r) => (Some(Side::Left), r),
            anchor::Reserve::Right(r) => (Some(Side::Right), r),
            anchor::Reserve::Full => (Some(Side::Full), 0.0),
        },
    };
    // En rad som börjar strax ovanför en bild över hela bredden skulle överlappa den: den hoppar också.
    let t = if side == Some(Side::Full) { t - line_h } else { t };
    FloatPlan { side, w: rw, top: t, bottom: b, para_rel }
}

/// Uppskattning av var på arket en rad hamnar: samma regel som `pages::paginate` (en rad som inte
/// ryms flyttas till nästa sida), utan tabellgrupper och bildhöjder.
struct PageSim {
    text_h: f32,
    stride: f32,
    top: f32,
    page: usize,
    shift: f32,
}

impl PageSim {
    fn new(g: &super::pages::Geom) -> Self {
        PageSim { text_h: g.text_h(), stride: g.stride(), top: g.top, page: 0, shift: 0.0 }
    }

    /// Radens läge på arket (från arkets överkant) för galleriets y före sidbrytning.
    fn sheet_y(&self, y: f32) -> f32 {
        let mut page = self.page;
        let mut shift = self.shift;
        // En rad som inte längre ryms går till nästa sida: håll fast vid sidans början.
        if y + shift > page as f32 * self.stride + self.text_h {
            page += 1;
            shift = page as f32 * self.stride - y;
        }
        y + shift - page as f32 * self.stride + self.top
    }

    fn place(&mut self, y0: f32, h: f32) {
        let top = y0 + self.shift;
        let page_top = self.page as f32 * self.stride;
        if top + h > page_top + self.text_h + 0.5 && top > page_top + 0.5 {
            self.page += 1;
            self.shift = self.page as f32 * self.stride - y0;
        }
    }
}

/// Lägger ut ett stycke och placerar dess rader: hängande indrag, centrering, högerjustering
/// och marginaljustering.
fn layout_para(fonts: &mut FontsView<'_>, full: &LayoutJob, para: &Para, avail: f32, ppp: f32) -> Arc<Galley> {
    layout_piece(fonts, full, para, avail, 0.0, ppp, None, false, true).0
}

/// Som `layout_para`, men stycket flyter runt flytande bilder: rader vars överkant ligger ovanför
/// en bilds underkant läggs ut smalare (och förskjuts åt höger vid vänsterbilder); stycket delas
/// vid första raden som börjar under bilden och resten läggs ut igen med full (eller nästa
/// bilds) bredd. Alltså per rad, inte per stycke.
fn layout_para_floats(
    fonts: &mut FontsView<'_>,
    full: &LayoutJob,
    para: &Para,
    avail: f32,
    ppp: f32,
    floats: &[ActiveFloat],
) -> Arc<Galley> {
    // Dolda taggrader (`<div>`, `<!--k:/tb-->` …) är nästan höjdlösa: de släpper förbi en ruta/bild över hela
    // bredden utan att ta dess "hoppa förbi"-avstånd, annars förbrukas hoppet av raden och texten ritas över rutan.
    if floats.is_empty() || para.range.is_empty() || para.collapse || !avail.is_finite() {
        return layout_para(fonts, full, para, avail, ppp);
    }
    let mut pieces: Vec<Arc<Galley>> = Vec::new();
    let mut cur = para.clone();
    let mut y = 0.0f32;
    loop {
        let act: Vec<&ActiveFloat> = floats.iter().filter(|f| f.bottom > y + 0.25 && f.top <= y + 0.25).collect();
        // Bild över hela bredden: texten hoppar till under bilden (luft ovanför nästa del).
        let skip = act.iter().filter(|f| f.side == Side::Full).map(|f| f.bottom).fold(f32::NEG_INFINITY, f32::max);
        let gap = if skip.is_finite() { skip - y } else { 0.0 };
        let y_text = y + gap;
        let act: Vec<&ActiveFloat> = if gap > 0.0 {
            floats.iter().filter(|f| f.bottom > y_text + 0.25 && f.top <= y_text + 0.25).collect()
        } else {
            act
        };
        let wide = |side: Side| act.iter().filter(|f| f.side == side).map(|f| f.w).fold(0.0, f32::max);
        let (lw, rw) = (wide(Side::Left), wide(Side::Right));
        // Nästa gräns där bredden ändras: en bild slutar eller börjar.
        let next = floats
            .iter()
            .flat_map(|f| [f.top, f.bottom])
            .filter(|t| *t > y_text + 0.25)
            .fold(f32::INFINITY, f32::min);
        let cut = next.is_finite().then(|| next - y_text);
        let eff = (avail - lw - rw).max(24.0);
        let (g, consumed) = layout_piece(fonts, full, &cur, eff, lw, ppp, cut, !pieces.is_empty(), true);
        let g = add_space(g, gap);
        y += g.rect.height();
        pieces.push(g);
        let Some(n) = consumed else { break };
        // Resten av stycket börjar efter de n första tecknen.
        let text = &full.text[cur.range.clone()];
        let Some((off, _)) = text.char_indices().nth(n) else { break };
        cur.range.start += off;
        cur.list = cur.list.map(|l| ListGeom { marker_chars: 0, ..l });
        if cur.range.is_empty() {
            break;
        }
    }
    if pieces.len() == 1 {
        return pieces.pop().unwrap_or_else(|| unreachable!());
    }
    let whole = Arc::new(clip_job(full, para.range.clone()));
    let mut g = Galley::concat(whole, &pieces, ppp);
    // Delningen är ingen radbrytning i texten.
    let mut at = 0;
    for pc in &pieces[..pieces.len() - 1] {
        at += pc.rows.len();
        g.rows[at - 1].ends_with_newline = false;
    }
    Arc::new(g)
}

/// Lägger ut ett stycke som går över flera spalter med olika bredd: raderna i varje spalt bryts i den
/// spaltens bredd (stycket delas vid spaltgränsen, som i Word och LibreOffice). `sim` är spaltfyllnaden
/// där stycket börjar och följer med genom stycket; `first_w` är bredden på spalten stycket börjar i.
#[allow(clippy::too_many_arguments)]
fn layout_para_cols(
    fonts: &mut FontsView<'_>,
    full: &LayoutJob,
    para: &Para,
    first_w: f32,
    ppp: f32,
    sim: &mut super::secpages::ColSim,
    geom: &super::pages::Geom,
    sec: usize,
) -> Arc<Galley> {
    if para.range.is_empty() || !first_w.is_finite() {
        return layout_para(fonts, full, para, first_w, ppp);
    }
    let mut pieces: Vec<Arc<Galley>> = Vec::new();
    let mut cur = para.clone();
    let mut width = first_w;
    // Varje varv går vidare en spalt eller lägger ut resten av stycket; taket skyddar mot oändlig slinga.
    for _ in 0..2000 {
        let cont = !pieces.is_empty();
        let (g, _) = layout_piece(fonts, full, &cur, width, 0.0, ppp, None, cont, true);
        let hs: Vec<f32> = g.rows.iter().map(|r| r.row.size.y).collect();
        match sim.probe(geom, sec, &hs) {
            // Hela resten går till nästa spalt: lägg ut den i den spaltens bredd.
            Some((0, w2)) => {
                sim.advance(geom, sec);
                if (w2 - width).abs() < 0.5 {
                    // Samma bredd: utläggningen gäller redan.
                    sim.place(geom, sec, hs.iter().copied());
                    pieces.push(g);
                    break;
                }
                width = w2;
            }
            // Raderna före `k` ryms i spalten; resten läggs ut i nästa spalts bredd.
            Some((k, w2)) => {
                let before = if cont { 0.0 } else { para.space_before };
                let cut_y = g.rows[k].pos.y - before;
                let (g1, consumed) = layout_piece(fonts, full, &cur, width, 0.0, ppp, Some(cut_y), cont, false);
                sim.place(geom, sec, g1.rows.iter().map(|r| r.row.size.y));
                pieces.push(g1);
                let Some(n) = consumed else { break };
                let text = &full.text[cur.range.clone()];
                let Some((off, _)) = text.char_indices().nth(n) else { break };
                cur.range.start += off;
                cur.list = cur.list.map(|l| ListGeom { marker_chars: 0, ..l });
                sim.advance(geom, sec);
                width = w2;
                if cur.range.is_empty() {
                    break;
                }
            }
            None => {
                sim.place(geom, sec, hs.iter().copied());
                pieces.push(g);
                break;
            }
        }
    }
    if pieces.is_empty() {
        return layout_para(fonts, full, para, first_w, ppp);
    }
    if pieces.len() == 1 {
        return pieces.pop().unwrap_or_else(|| unreachable!());
    }
    let whole = Arc::new(clip_job(full, para.range.clone()));
    let mut g = Galley::concat(whole, &pieces, ppp);
    // Delningen vid spaltgränsen är ingen radbrytning i texten.
    let mut at = 0;
    for pc in &pieces[..pieces.len() - 1] {
        at += pc.rows.len();
        g.rows[at - 1].ends_with_newline = false;
    }
    Arc::new(g)
}

/// Lägger ut (en del av) ett stycke i bredden `avail` från vänsterkanten `x0`. Med `cut` delas
/// stycket före första raden vars överkant ligger på eller under `cut`; då är andra delen
/// antalet tecken som lades ut. `cont` = delen är en fortsättning (ingen första rad med
/// listmarkör), `last` = delen innehåller styckets sista rad (marginaljustering lämnar den).
#[allow(clippy::too_many_arguments)]
fn layout_piece(
    fonts: &mut FontsView<'_>,
    full: &LayoutJob,
    para: &Para,
    avail: f32,
    x0: f32,
    ppp: f32,
    cut: Option<f32>,
    cont: bool,
    last: bool,
) -> (Arc<Galley>, Option<usize>) {
    let mut pj = clip_job(full, para.range.clone());
    if para.collapse {
        let h = if para.toc_h > 0.0 {
            para.toc_h
        } else if para.range.is_empty() {
            1.0
        } else {
            HIDDEN_PX
        };
        for s in &mut pj.sections {
            s.format.line_height = Some(h);
        }
    } else if let Some(h) = para.reserve {
        for s in &mut pj.sections {
            s.format.line_height = Some(h);
        }
    } else if let Some(h) = para.empty_h {
        for s in &mut pj.sections {
            s.format.line_height = Some(h);
        }
    } else if let (Some(g), true) = (para.gap, para.range.is_empty()) {
        for s in &mut pj.sections {
            s.format.line_height = Some(g.max(HIDDEN_PX));
        }
    } else if let Some(rule) = para.line {
        // Radavstånd ur styckeutseendet: bara textrader (inte bilder med egen höjd).
        for s in &mut pj.sections {
            let size = s.format.font_id.size;
            if let Some(_) = s.format.line_height.filter(|h| *h <= size * 2.0 && size > 1.0) {
                let single = size * 1.22;
                s.format.line_height = Some(match rule {
                    LineRule::Auto(m) => single * m,
                    LineRule::Exact(v) => v,
                    LineRule::AtLeast(v) => single.max(v),
                });
            }
        }
    }
    let list = para.list;
    // Indrag från vänster och höger (listor har sitt eget).
    let (mut ind_l, mut ind_r) = if list.is_none() && !para.collapse { (para.ind_left, para.ind_right) } else { (0.0, 0.0) };
    // Ram med egen bredd och eget läge (textruta): indragen räknas mot spaltens bredd.
    if let (true, true, Some(g)) = (list.is_none() && !para.collapse, avail.is_finite() && para.ppx > 0.0, para.look.as_ref().and_then(|l| l.frame_geom(avail / para.ppx.max(0.001), (para.room.0 / para.ppx.max(0.001), para.room.1 / para.ppx.max(0.001))))) {
        ind_l = g.0 * para.ppx;
        ind_r = g.1 * para.ppx;
    }
    let wrap_w = match list {
        Some(l) => (avail - l.text_x).max(24.0),
        None => (avail - ind_l - ind_r).max(24.0).min(avail),
    };
    pj.wrap.max_width = wrap_w;
    if para.first_indent > 0.0 && !cont && list.is_none() && !para.collapse {
        if let Some(s) = pj.sections.first_mut() {
            s.leading_space = para.first_indent;
        }
    }
    let mut g = fonts.layout_job(pj.clone());

    let mut consumed = None;
    let mut last = last;
    if let Some(cut) = cut {
        if let Some(idx) = g.rows.iter().position(|r| r.pos.y >= cut - 0.01).filter(|&i| i > 0) {
            let gm = Arc::make_mut(&mut g);
            consumed = Some(gm.rows[..idx].iter().map(|r| r.row.glyphs.len()).sum());
            gm.rows.truncate(idx);
            gm.rect = Rect::ZERO;
            gm.mesh_bounds = Rect::NOTHING;
            for r in &gm.rows {
                gm.rect |= r.rect();
                gm.mesh_bounds |= r.row.visuals.mesh_bounds.translate(r.pos.to_vec2());
            }
            last = false;
        }
    }

    let finite = avail.is_finite();
    let shifts = finite && (list.is_some() || para.align != Align::Left || x0 != 0.0 || ind_l != 0.0 || ind_r != 0.0 || para.hang != 0.0);
    // Formatmallens luft: ovanför första delen.
    let before = if cont { 0.0 } else { para.space_before };
    if !shifts {
        return (add_space(g, before), consumed);
    }
    let round = |x: f32| (x * ppp).round() / ppp;
    let gm = Arc::make_mut(&mut g);
    let n = gm.rows.len();
    let mut char_off = 0;
    for i in 0..n {
        let row = gm.rows[i].row.clone();
        let end = content_end(&row);
        // Radens vänsterkant och bredd som raden ska fylla.
        let left = match list {
            Some(l) if i == 0 && !cont => {
                let prefix = row.glyphs.get(l.marker_chars).map_or(row.size.x, |g| g.pos.x);
                (l.text_x - prefix).max(0.0)
            }
            Some(l) => l.text_x,
            None if i == 0 && !cont => ind_l - para.hang,
            None => ind_l,
        };
        let target = (avail - ind_r - left).max(1.0);
        let mut x = left;
        match para.align {
            Align::Center if list.is_none() => x += ((target - end.max(para.image_w)) / 2.0).max(0.0),
            Align::Right if list.is_none() => x += (target - end.max(para.image_w)).max(0.0),
            Align::Justify if i + 1 < n || !last => {
                if let Some(r) = justify_row(fonts, &pj, char_off, &row, target) {
                    gm.rows[i].row = r;
                }
            }
            _ => {}
        }
        gm.rows[i].pos.x = round(x + x0);
        char_off += row.glyphs.len();
    }
    (add_space(g, before), consumed)
}

/// Lägger `before` px ovanför ett utlagt stycke (formatmallens luft).
fn add_space(mut g: Arc<Galley>, before: f32) -> Arc<Galley> {
    if before <= 0.0 || g.rows.is_empty() {
        return g;
    }
    let gm = Arc::make_mut(&mut g);
    for r in &mut gm.rows {
        r.pos.y += before;
    }
    gm.rect.max.y += before;
    gm.mesh_bounds = gm.mesh_bounds.translate(Vec2::new(0.0, before));
    g
}

#[cfg(test)]
/// Lägger ut hela jobbet stycke för stycke och fogar ihop styckena till ett galleri som
/// TextEdit kan använda som vilket annat: tecken och markörlägen stämmer med texten.
pub fn layout_galley(fonts: &mut FontsView<'_>, job: LayoutJob, a: &Analysis, p: &Params, wrap_width: f32, ppp: f32) -> Galley {
    layout_galley_full(fonts, job, a, p, wrap_width, ppp, None, None).0
}

#[cfg(test)]
/// Tabellernas rutnät för hela texten (i tur och ordning). Mäter med `p.measure`, så anropas
/// utanför `fonts_mut`; resultatet kan ges till `layout_galley_full`.
pub fn plan_tables(text: &str, a: &Analysis, p: &Params, wrap_width: f32) -> Vec<TableGeom> {
    let paras = paragraphs(text, a, p);
    let grid = tables(text, a);
    group_paras(text, &paras, &grid)
        .into_iter()
        .filter(|g| g.2.is_some())
        .map(|(pr, _, _)| {
            let lines: Vec<Range<usize>> = paras[pr].iter().map(|q| q.range.clone()).collect();
            grid::plan(text, a, &lines, p, wrap_width)
        })
        .collect()
}

#[cfg(test)]
/// Som `layout_galley`, men sidbruten enligt `pages` och med tabellernas geometri.
pub fn layout_galley_full(
    fonts: &mut FontsView<'_>,
    mut job: LayoutJob,
    a: &Analysis,
    p: &Params,
    wrap_width: f32,
    ppp: f32,
    pages: Option<&super::pages::Geom>,
    plans: Option<&[TableGeom]>,
) -> (Galley, Vec<TableGeom>) {
    job.wrap.max_width = wrap_width;
    let full = Arc::new(job);
    let paras = paragraphs(&full.text, a, p);
    let grid = tables(&full.text, a);
    let min_h = px(p.zoom, a.defaults.size()) * 1.4;
    let mut galleys: Vec<Arc<Galley>> = Vec::new();
    let mut geoms = Vec::new();
    let mut row_groups: Vec<Range<usize>> = Vec::new();
    let mut row = 0;
    for (pr, _, tbl) in group_paras(&full.text, &paras, &grid) {
        let gs: Vec<Arc<Galley>> = if tbl.is_some() {
            let lines: Vec<Range<usize>> = paras[pr.clone()].iter().map(|q| q.range.clone()).collect();
            let geom = match plans.and_then(|v| v.get(geoms.len())) {
                Some(g) => g.clone(),
                None => grid::plan(&full.text, a, &lines, p, wrap_width),
            };
            let gs = layout_table_lines(fonts, &full, &paras[pr.clone()], &geom, p, wrap_width, ppp, min_h);
            for lg in &gs {
                if lg.rows.len() > 1 {
                    row_groups.push(row..row + lg.rows.len());
                }
                row += lg.rows.len();
            }
            geoms.push(geom);
            gs
        } else {
            let gs: Vec<Arc<Galley>> = paras[pr].iter().map(|para| layout_para(fonts, &full, para, wrap_width, ppp)).collect();
            row += gs.iter().map(|g| g.rows.len()).sum::<usize>();
            gs
        };
        galleys.extend(gs);
    }
    let mut g = Galley::concat(full, &galleys, ppp);
    if let Some(geom) = pages {
        super::pages::paginate(&mut g, geom, ppp, &[], &row_groups);
    }
    (g, geoms)
}

#[cfg(test)]
#[path = "pbox_layout_tests.rs"]
mod pbox_layout_tests;

#[cfg(test)]
#[path = "toc_pages_tests.rs"]
mod toc_pages_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn no_img(_: &str) -> Option<Vec2> {
        None
    }

    fn fam(_: Option<&str>, bold: bool, italic: bool) -> FontFamily {
        theme::doc_font(bold, italic)
    }

    /// Fast teckenbredd (7 px) så att testerna inte behöver typsnitt.
    fn measure(s: &str, _: FontId) -> f32 {
        s.chars().count() as f32 * 7.0
    }

    fn build(text: &str, reveal: Range<usize>, _query: &str) -> LayoutJob {
        let pal = theme::palette(false);
        let img = |_: &str| Some(Vec2::new(100.0, 50.0));
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal,
            image_size: &img,
            measure: &measure,
            font_family: &fam,
            fonts_gen: 0,
        };
        layout_job(text, &markup::analyze(text), &p)
    }

    fn sec_at(job: &LayoutJob, byte: usize) -> &LayoutSection {
        job.sections
            .iter()
            .find(|s| s.byte_range.start.0 <= byte && byte < s.byte_range.end.0)
            .expect("sektion")
    }

    const DOC: &str = "# Rubrik\n\nText med **fet** och *kursiv*.\n\n- punkt\n\n![alt](bild.png)\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";

    #[test]
    fn text_and_contiguity() {
        for reveal in [0..0, 0..DOC.len()] {
            let job = build(DOC, reveal, "");
            assert_eq!(job.text, DOC);
            let mut pos = 0;
            for s in &job.sections {
                assert_eq!(s.byte_range.start.0, pos);
                assert!(s.byte_range.end.0 > pos);
                pos = s.byte_range.end.0;
            }
            assert_eq!(pos, DOC.len());
        }
    }

    #[test]
    fn markup_hidden_and_revealed() {
        let t = "Hej **fet** x";
        let hidden = build(t, 0..0, "");
        let s = sec_at(&hidden, 4);
        assert_eq!(s.format.color, Color32::TRANSPARENT);
        assert_eq!(s.format.font_id.size, HIDDEN_PX);
        assert_eq!(s.format.line_height, None);
        let shown = build(t, 0..t.len(), "");
        let s = sec_at(&shown, 4);
        assert_eq!(s.format.color, theme::palette(false).page_markup);
        assert_eq!(s.format.font_id.size, px(1.0, 11.0));
    }

    #[test]
    fn heading_and_bold() {
        let pal = theme::palette(false);
        let t = "# Rubrik\n\nett **fet** ord";
        let job = build(t, 0..0, "");
        let h = sec_at(&job, 3);
        assert_eq!(h.format.font_id.size, px(1.0, 18.0));
        assert_eq!(h.format.color, pal.page_heading1);
        assert_eq!(h.format.font_id.family, theme::doc_font(true, false));
        let at_fet = t.find("fet").unwrap();
        let b = sec_at(&job, at_fet);
        assert_eq!(b.format.font_id.family, theme::doc_font(true, false));
        assert_eq!(b.format.color, pal.page_text);
        let n = sec_at(&job, t.find("ett").unwrap());
        assert_eq!(n.format.font_id.family, theme::doc_font(false, false));
    }

    #[test]
    fn bullet_keeps_line_height() {
        let job = build("- punkt\n", 0..0, "");
        let s = sec_at(&job, 0);
        assert_eq!(s.format.font_id.size, HIDDEN_PX);
        assert_eq!(s.format.line_height, Some(px(1.0, 11.0) * 1.4));
        assert_eq!(s.format.color, Color32::TRANSPARENT);
    }

    #[test]
    fn image_reserves_height() {
        let t = "![alt](bild.png)\n";
        let job = build(t, 0..0, "");
        assert_eq!(sec_at(&job, 0).format.line_height, Some(50.0));
        assert_eq!(sec_at(&job, 0).format.color, Color32::TRANSPARENT);
        assert_eq!(sec_at(&job, 3).format.line_height, None);
        // Utan bild visas alternativtexten.
        let pal = theme::palette(false);
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &no_img,
            measure: &measure,
            font_family: &fam,
            fonts_gen: 0,
        };
        let job = layout_job(t, &markup::analyze(t), &p);
        assert_eq!(sec_at(&job, 0).format.color, pal.page_muted);
        // Visad: ingen reserverad höjd.
        let job = build(t, 0..t.len(), "");
        assert_eq!(sec_at(&job, 0).format.color, pal.page_markup);
        assert_ne!(sec_at(&job, 0).format.line_height, Some(50.0));
    }

    #[test]
    fn table_stays_grid_with_caret_inside() {
        let pal = theme::palette(false);
        let t = "| a | **b** |\n|---|---|\n| 1 | 2 |\n";
        // Markören i cellen "b": bara dess `**` visas, pipor och avgränsarrad förblir dolda.
        let b = t.find('b').unwrap();
        let job = build(t, b - 2..b + 3, "");
        assert_eq!(sec_at(&job, 0).format.color, Color32::TRANSPARENT);
        assert_eq!(sec_at(&job, b - 2).format.color, pal.page_markup);
        assert_eq!(sec_at(&job, t.find("|---").unwrap()).format.color, Color32::TRANSPARENT);
        assert_ne!(sec_at(&job, t.find('1').unwrap()).format.font_id.family, FontFamily::Monospace);
        // Även en markering över hela tabellen avslöjar inga pipor.
        let job = build(t, 0..t.len(), "");
        assert_eq!(sec_at(&job, 0).format.color, Color32::TRANSPARENT);
        // `<br>` förblir dold också på markörens rad.
        let t = "| a<br>b | c |\n|---|---|\n| 1 | 2 |\n";
        let job = build(t, 0..t.len(), "");
        assert_eq!(sec_at(&job, t.find("<br>").unwrap()).format.color, Color32::TRANSPARENT);
    }

    #[test]
    fn empty_columns_keep_a_minimum_width() {
        let t = "| a |  |\n| --- | --- |\n| 1 |  |\n";
        let job = build(t, 0..0, "");
        // Den tomma cellen behåller radhöjden så att en helt tom rad syns.
        let blank = t.rfind("|  |").unwrap() + 1;
        assert!(sec_at(&job, blank).format.line_height.unwrap_or(0.0) >= px(1.0, 11.0));
        // Den tomma kolumnen är minst 3 em bred.
        with_grid(t, 1000.0, |_, gs, _| {
            let w = gs[0].col_x[2] - gs[0].col_x[1];
            assert!(w >= 3.0 * px(1.0, 11.0), "{w}");
        });
    }

    #[test]
    fn blank_line_row_height() {
        let t = "a\n\nb";
        let job = build(t, 0..0, "");
        let s = sec_at(&job, 2);
        assert_eq!(s.format.line_height, Some(px(1.0, 8.0)));
        assert_eq!(s.byte_range, ByteIndex(2)..ByteIndex(3));

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut heights = Vec::new();
        for _ in 0..2 {
            let out = ctx.run_ui(Default::default(), |ui| {
                let ctx = ui.ctx().clone();
                let g = ctx.fonts_mut(|f| f.layout_job(job.clone()));
                heights = g.rows.iter().map(|r| r.height()).collect();
            });
            std::mem::forget(out); // TexturesDelta får inte släppas utan att tas om hand
        }
        eprintln!("rader: {heights:?}");
        assert_eq!(heights.len(), 3);
        assert!((heights[1] - px(1.0, 8.0)).abs() < 0.5, "{heights:?}");
        assert!(heights[0] > 14.0);
    }

    /// Lägger ut `job` med riktiga typsnitt och ger galleriet till `f`.
    fn with_galley<R>(job: LayoutJob, f: impl FnOnce(&egui::Galley) -> R) -> R {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut f = Some(f);
        let mut res = None;
        for _ in 0..2 {
            let out = ctx.run_ui(Default::default(), |ui| {
                let g = ui.ctx().fonts_mut(|fo| fo.layout_job(job.clone()));
                if let Some(f) = f.take() {
                    res = Some(f(&g));
                }
            });
            std::mem::forget(out); // TexturesDelta får inte släppas utan att tas om hand
        }
        res.unwrap()
    }

    #[test]
    fn hidden_markup_has_no_width() {
        let hidden = "](https://example.com)x__y";
        let mut job = LayoutJob::default();
        let f = hidden_format(theme::doc_font(false, false));
        assert_eq!(f.underline, Stroke::NONE);
        assert_eq!(f.strikethrough, Stroke::NONE);
        assert_eq!(f.background, Color32::TRANSPARENT);
        job.append(&hidden[..25], 0.0, f);
        assert_eq!(job.text.chars().count(), 25);
        let (w, n) = with_galley(job, |g| {
            (g.size().x, g.rows.iter().map(|r| r.char_count_including_newline().0).sum::<usize>())
        });
        assert!(w < 1.0, "bredd {w}");
        assert_eq!(n, 25, "markören ska kunna placeras på varje tecken");
    }

    #[test]
    fn link_has_no_gap() {
        let pal = theme::palette(false);
        let t = "[länk](https://example.com).";
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &no_img,
            measure: &measure,
            font_family: &fam,
            fonts_gen: 0,
        };
        let job = layout_job(t, &markup::analyze(t), &p);
        let gap = with_galley(job, |g| {
            let cc = |b: usize| egui::text::CCursor::new(t[..b].chars().count());
            let x_dot = g.pos_from_cursor(cc(t.len() - 1)).left();
            let x_end = g.pos_from_cursor(cc(t.find(']').unwrap())).left();
            x_dot - x_end
        });
        assert!(gap < 1.0, "glapp {gap} före punkten");
    }

    #[test]
    fn list_levels_and_hidden_indent() {
        let t = "- ett\n    - två\n1. tre\n";
        let job = build(t, 0..0, "");
        // Punktmarkören och radens indrag är dolda; ingen sektion bär längre leading_space.
        assert_eq!(sec_at(&job, 0).format.color, Color32::TRANSPARENT);
        let l1 = t.find("    - två").unwrap();
        let s1 = sec_at(&job, l1);
        assert_eq!(s1.byte_range.start.0, l1);
        assert_eq!(s1.format.color, Color32::TRANSPARENT);
        assert!(job.sections.iter().all(|s| s.leading_space == 0.0));
        assert_eq!(list_level(t, l1 + 4), 1);
        assert_eq!(list_level("\t\t- x", 2), 2);
        // Numrerad: markören syns.
        assert_ne!(sec_at(&job, t.find("1. tre").unwrap()).format.color, Color32::TRANSPARENT);
        // Markörens rad visar rå markup.
        let rev = build(t, l1..l1 + 9, "");
        assert_ne!(sec_at(&rev, l1).format.color, Color32::TRANSPARENT);
    }

    /// Lägger ut `text` med `layout_galley` (riktiga typsnitt, fast `measure`) och ger galleriet till `f`.
    fn with_doc_galley<R>(
        text: &str,
        reveal: Range<usize>,
        dark: bool,
        wrap: f32,
        font_family: &dyn Fn(Option<&str>, bool, bool) -> FontFamily,
        f: impl FnOnce(&Galley, &LayoutJob) -> R,
    ) -> R {
        let pal = theme::palette(dark);
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let img = |_: &str| Some(Vec2::new(100.0, 50.0));
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal,
            image_size: &img,
            measure: &measure,
            font_family,
            fonts_gen: 0,
        };
        let a = markup::analyze(text);
        let job = layout_job(text, &a, &p);
        let mut f = Some(f);
        let mut res = None;
        for frame in 0..2 {
            let out = ctx.run_ui(Default::default(), |ui| {
                let g = ui.ctx().fonts_mut(|fo| layout_galley(fo, job.clone(), &a, &p, wrap, 1.0));
                if frame == 1 {
                    res = Some((f.take().unwrap())(&g, &job));
                }
            });
            std::mem::forget(out); // TexturesDelta får inte släppas utan att tas om hand
        }
        res.unwrap()
    }

    /// (förstatecken, antal tecken) för varje rad.
    fn row_chars(g: &Galley) -> Vec<(usize, usize)> {
        let mut at = 0;
        g.rows
            .iter()
            .map(|r| {
                let n = r.char_count_including_newline().0;
                at += n;
                (at - n, n)
            })
            .collect()
    }

    fn ci(t: &str, needle: &str) -> usize {
        t[..t.find(needle).unwrap()].chars().count()
    }

    const LONG: &str = "Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua Ut enim ad minim veniam quis nostrud exercitation";

    fn doc_text() -> String {
        format!(
            "{LONG}\n\n- punkt {LONG}\n\n1. nummer {LONG}\n\n<div align=\"center\">\n\nMitten\n\n</div>\n\n<div align=\"justify\">\n\n{LONG}\n\n{LONG}\n\n</div>\n\n<div align=\"right\">\n\nHöger\n\n</div>\n\nSlut"
        )
    }

    #[test]
    fn hanging_indent_on_wrapped_list_rows() {
        let t = doc_text();
        with_doc_galley(&t, 0..0, false, 400.0, &fam, |g, _| {
            let lst = list_text_x(1.0, 0);
            for needle in ["punkt Lorem", "nummer Lorem"] {
                let start = ci(&t, needle);
                // Första radens text (efter markören) och alla följande rader börjar på textpositionen.
                let x = g.pos_from_cursor(egui::text::CCursor::new(start)).left();
                assert!((x - lst).abs() < 1.5, "{needle}: text vid {x}, väntade {lst}");
                let row0 = g.layout_from_cursor(egui::text::CCursor::new(start)).row;
                let mut last = row0;
                while !g.rows[last].ends_with_newline {
                    last += 1;
                }
                assert!(last > row0 + 1, "stycket ska brytas över flera rader");
                for k in row0 + 1..=last {
                    let left = g.rows[k].pos.x + g.rows[k].glyphs[0].pos.x;
                    assert!((left - lst).abs() < 1.5, "{needle}: rad {k} börjar på {left}, väntade {lst}");
                }
            }
        });
    }

    #[test]
    fn revealed_list_keeps_text_position() {
        let t = "- ett\n    - två lång rad\n1. tre\n";
        let l1 = t.find("    - två").unwrap();
        for reveal in [0..0, l1..l1 + 9] {
            with_doc_galley(t, reveal, false, 400.0, &fam, |g, _| {
                let x = g.pos_from_cursor(egui::text::CCursor::new(ci(t, "två"))).left();
                assert!((x - list_text_x(1.0, 1)).abs() < 1.5, "två vid {x}");
            });
        }
    }

    #[test]
    fn alignment_and_cursor_mapping() {
        let t = doc_text();
        let wrap = 400.0;
        with_doc_galley(&t, 0..0, false, wrap, &fam, |g, _| {
            let total = t.chars().count();
            // Tecknen i raderna summerar till texten (TextEdit förutsätter det).
            let rows = row_chars(g);
            let sum: usize = rows.iter().map(|r| r.1).sum();
            assert_eq!(sum, total, "tecken i raderna");
            assert_eq!(g.job.text, t);
            // Radnummer och kolumn för varje tecken hänger ihop.
            for i in 0..=total {
                let lc = g.layout_from_cursor(egui::text::CCursor::new(i));
                let pos = g.pos_from_cursor(egui::text::CCursor::new(i));
                let r = &g.rows[lc.row];
                assert!(pos.top() >= r.min_y() - 0.01 && pos.top() <= r.max_y() + 0.01);
                assert!(rows[lc.row].0 + lc.column.0 == i, "tecken {i}");
            }
            // Klick på första tecknet i varje ord (osynlig markup hoppas över) ger tillbaka tecknet.
            let mut checked = 0;
            for (i, c) in t.chars().enumerate() {
                let line_start = t.chars().take(i).collect::<String>().rfind('\n').map_or(0, |k| k + 1);
                let in_tag = t[line_start..].starts_with('<');
                if !in_tag && c.is_alphabetic() && (i == 0 || t.chars().nth(i - 1).is_some_and(|p| p == ' ')) {
                    let r = g.pos_from_cursor(egui::text::CCursor::new(i));
                    let back = g.cursor_from_pos((r.left_center() + egui::vec2(1.0, 0.0)).to_vec2()).index.0;
                    assert_eq!(back, i, "tecken {i}");
                    checked += 1;
                }
            }
            assert!(checked > 20);

            // Centrerat, högerjusterat och marginaljusterat.
            let row_of = |needle: &str| g.layout_from_cursor(egui::text::CCursor::new(ci(&t, needle))).row;
            let mid = &g.rows[row_of("Mitten")];
            let (l, r) = (mid.pos.x, mid.pos.x + content_end(&mid.row));
            assert!(((l + r) / 2.0 - wrap / 2.0).abs() < 1.5, "mitt {l}..{r}");
            let hog = &g.rows[row_of("Höger")];
            assert!((hog.pos.x + content_end(&hog.row) - wrap).abs() < 1.5);
            // Vänsterstycket börjar vid 0.
            assert_eq!(g.rows[0].pos.x, 0.0);
        });
    }

    #[test]
    fn justified_rows_fill_the_width() {
        let t = doc_text();
        let wrap = 400.0;
        with_doc_galley(&t, 0..0, false, wrap, &fam, |g, _| {
            let rows = row_chars(g);
            // De två justerade styckena: första raden i "Lorem" efter justify-diven.
            let start = t.find("<div align=\"justify\">").unwrap();
            let s_ci = t[..start].chars().count();
            let r0 = g.layout_from_cursor(egui::text::CCursor::new(s_ci)).row;
            let end_ci = ci(&t, "</div>\n\n<div align=\"right\">");
            let r1 = g.layout_from_cursor(egui::text::CCursor::new(end_ci)).row;
            let mut justified = 0;
            for i in r0..r1 {
                let row = &g.rows[i];
                if row.glyphs.is_empty() || row.ends_with_newline {
                    continue; // tomrad eller styckets sista rad
                }
                let edge = row.pos.x + content_end(&row.row);
                assert!((edge - wrap).abs() <= 1.0, "rad {i} slutar vid {edge} (bredd {wrap})");
                assert_eq!(rows[i].1, row.glyphs.len());
                justified += 1;
            }
            assert!(justified >= 3, "{justified}");
        });
        // Samma antal tecken som utan justering.
        let plain = t.replace("align=\"justify\"", "align=\"left\"");
        let n = |s: &str| with_doc_galley(s, 0..0, false, wrap, &fam, |g, _| g.rows.iter().map(|r| r.char_count_including_newline().0).sum::<usize>());
        assert_eq!(n(&t), t.chars().count());
        assert_eq!(n(&plain), plain.chars().count());
    }

    #[test]
    fn hidden_tag_lines_collapse() {
        let t = "<!-- kladd: font-size: 12pt -->\n\n<div align=\"center\">\n\nMitten\n\n</div>\n\nSlut";
        let heights = |reveal: Range<usize>| {
            with_doc_galley(t, reveal, false, 400.0, &fam, |g, _| {
                let h = |needle: &str| g.rows[g.layout_from_cursor(egui::text::CCursor::new(ci(t, needle))).row].height();
                (h("<!--"), h("<div"), h("Mitten"), h("</div>"), g.rect.height())
            })
        };
        let (c, d, m, e, total) = heights(0..0);
        assert!(c < 1.0 && d < 1.0 && e < 1.0, "{c} {d} {e}");
        assert!(m > 14.0);
        // Raderna däremellan är ihopkrympta, så hela blocket är lågt: text + ett mellanrum före "Slut".
        assert!(total < 60.0, "total {total}");
        // Med markören på taggraden visas den.
        let at = t.find("<div").unwrap();
        let (_, d2, ..) = heights(at..at + 20);
        assert!(d2 > 10.0, "{d2}");
    }

    #[test]
    fn toc_line_reserves_height_and_headings_map_to_pages() {
        use crate::word::{nav, pages};
        let filler = "Brödtext som fyller sidan. ".repeat(12);
        let mut t = format!("# Början\n\n{}\n\n", nav::TOC_LINE);
        for i in 0..4 {
            t.push_str(&format!("## Avsnitt {i}\n\n"));
            for _ in 0..14 {
                t.push_str(&format!("{filler}\n\n"));
            }
        }
        t.push_str("### Slut\n\nsista\n");
        let a = markup::analyze(&t);
        let heads = nav::headings(&t, &a);
        let n = nav::toc_entries(&heads).len();
        assert_eq!(n, 6);
        let want = nav::toc_size_for(1.0, &a.defaults, n).1;
        let geom = pages::Geom::new(1.0, &a.defaults);
        let pg = theme::palette(false);
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let img = |_: &str| None;
        let run = |reveal: Range<usize>| {
            let p = Params {
                palette: &pg,
                zoom: 1.0,
                reveal,
                    image_size: &img,
                measure: &measure,
                font_family: &fam,
                fonts_gen: 0,
            };
            let job = layout_job(&t, &a, &p);
            let mut res = None;
            for _ in 0..2 {
                let out = ctx.run_ui(Default::default(), |ui| {
                    let mut g = ui.ctx().fonts_mut(|fo| layout_galley(fo, job.clone(), &a, &p, geom.text_w(), 1.0));
                    pages::paginate(&mut g, &geom, 1.0, &[], &[]);
                    let row_h = |needle: &str| {
                        let c = egui::text::CCursor::new(ci(&t, needle));
                        g.rows[g.layout_from_cursor(c).row].height()
                    };
                    let page_of = |h: &nav::Heading| {
                        let c = egui::text::CCursor::new(t[..h.start].chars().count());
                        geom.page_of(g.pos_from_cursor(c).min.y)
                    };
                    res = Some((row_h("<!-- kladd"), heads.iter().map(page_of).collect::<Vec<_>>()));
                });
                std::mem::forget(out);
            }
            res.unwrap()
        };
        let (h, pages_of) = run(0..0);
        assert!((h - want).abs() < 0.5, "{h} != {want}");
        assert_eq!(pages_of[0], 0);
        assert!(pages_of.windows(2).all(|w| w[0] <= w[1]), "{pages_of:?}");
        assert!(*pages_of.last().unwrap() >= 3, "{pages_of:?}");
        // Markören på raden visar kommentaren i stället (vanlig radhöjd).
        let at = t.find("<!-- kladd").unwrap();
        let (h2, _) = run(at..at + 5);
        assert!(h2 < 40.0, "{h2}");
    }

    #[test]
    fn style_overrides_change_heading_and_body() {
        let t = "<!-- kladd: h1: \"Georgia\" 30pt nobold #FF0000 line-spacing 2; body: 14pt italic -->\n\n# Rubrik\n\nBrödtext\n\n> citat\n";
        let georgia = FontFamily::Name("georgia".into());
        let ff = |n: Option<&str>, b: bool, i: bool| match n {
            Some("Georgia") => georgia.clone(),
            _ => theme::doc_font(b, i),
        };
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &img,
            measure: &measure,
            font_family: &ff,
            fonts_gen: 0,
        };
        let a = markup::analyze(t);
        let job = layout_job(t, &a, &p);
        let h = sec_at(&job, t.find("Rubrik").unwrap());
        assert_eq!(h.format.font_id.size, px(1.0, 30.0));
        assert_eq!(h.format.font_id.family, georgia);
        assert_eq!(h.format.color, Color32::from_rgb(255, 0, 0));
        assert_eq!(h.format.line_height, Some(px(1.0, 30.0) * LINE_SINGLE * 2.0));
        let b = sec_at(&job, t.find("Brödtext").unwrap());
        assert_eq!(b.format.font_id.size, px(1.0, 14.0));
        assert_eq!(b.format.line_height, Some(px(1.0, 14.0) * 1.4));
        assert!(needed_fonts(&a).contains(&("Georgia".to_owned(), false, false)));
        // Utan formatmallar gäller Kladds eget utseende.
        let plain = "# Rubrik\n";
        let job = layout_job(plain, &markup::analyze(plain), &p);
        assert_eq!(sec_at(&job, 2).format.font_id.size, px(1.0, 18.0));
        assert_eq!(sec_at(&job, 2).format.line_height, Some(px(1.0, 18.0) * 1.3));
    }

    #[test]
    fn style_spacing_align_and_indent_reach_paragraphs() {
        let t = "<!-- kladd: h1: center space-before 12pt space-after 6pt; body: indent 18pt -->\n\n# Rubrik\n\nBrödtext\n";
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &img,
            measure: &measure,
            font_family: &fam,
            fonts_gen: 0,
        };
        let a = markup::analyze(t);
        let paras = paragraphs(t, &a, &p);
        let h = paras.iter().find(|q| t[q.range.clone()].starts_with("# Rubrik")).unwrap();
        assert_eq!((h.space_before, h.align), (px(1.0, 12.0), Align::Center));
        // Luften under rubriken ligger ovanför nästa (tomma) stycke.
        let hi = paras.iter().position(|q| std::ptr::eq(q, h)).unwrap();
        assert_eq!(paras[hi + 1].space_before, px(1.0, 6.0));
        let b = paras.iter().find(|q| &t[q.range.clone()] == "Brödtext").unwrap();
        assert_eq!((b.first_indent, b.space_before), (px(1.0, 18.0), 0.0));
        // Kommentarraden får ingen luft.
        assert_eq!(paras[0].space_before, 0.0);
        // Galleriet blir högre med luften.
        let height = |text: &str| {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut out = 0.0;
            for _ in 0..2 {
                let o = ctx.run_ui(Default::default(), |ui| {
                    ui.ctx().fonts_mut(|f| {
                        let an = markup::analyze(text);
                        let job = layout_job(text, &an, &p);
                        out = layout_galley(f, job, &an, &p, 400.0, 1.0).rect.height();
                    });
                });
                std::mem::forget(o);
            }
            out
        };
        let plain = t.replace("space-before 12pt space-after 6pt", "");
        assert!((height(t) - height(&plain) - px(1.0, 18.0)).abs() < 0.5);
    }

    #[test]
    fn span_font_size_color_and_background() {
        let t = "<!-- kladd: font-family: \"Times New Roman\"; font-size: 12pt -->\n\nStandard <span style=\"font-family: Arial; font-size: 16pt; color: #FF0000; background-color: #FFFF00\">röd</span> slut\n\n# Rubrik <span style=\"color: #0000FF\">blå</span>\n";
        let times = FontFamily::Name("times".into());
        let arial = FontFamily::Name("arial".into());
        let ff = |n: Option<&str>, b: bool, i: bool| match n {
            Some("Times New Roman") => times.clone(),
            Some("Arial") => arial.clone(),
            _ => theme::doc_font(b, i),
        };
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &img,
            measure: &measure,
            font_family: &ff,
            fonts_gen: 0,
        };
        let job = layout_job(t, &markup::analyze(t), &p);
        let std = sec_at(&job, t.find("Standard").unwrap());
        assert_eq!(std.format.font_id.family, times);
        assert_eq!(std.format.font_id.size, px(1.0, 12.0));
        let red = sec_at(&job, t.find("röd").unwrap());
        assert_eq!(red.format.font_id.family, arial);
        assert_eq!(red.format.font_id.size, px(1.0, 16.0));
        assert_eq!(red.format.color, Color32::from_rgb(255, 0, 0));
        assert_eq!(red.format.background, Color32::from_rgb(255, 255, 0));
        // Rubrik: Kladds stil, men spanens färg vinner.
        let h = sec_at(&job, t.find("Rubrik").unwrap());
        assert_eq!(h.format.font_id.size, px(1.0, 18.0));
        assert_eq!(h.format.font_id.family, theme::doc_font(true, false));
        assert_eq!(h.format.color, pal.page_heading1);
        let b = sec_at(&job, t.find("blå").unwrap());
        assert_eq!(b.format.color, Color32::from_rgb(0, 0, 255));
        assert_eq!(b.format.font_id.size, px(1.0, 18.0));
        // De efterfrågade typsnitten: grundtypsnittet och spanens, i rätt variant.
        let need = needed_fonts(&markup::analyze(t));
        assert!(need.contains(&("Times New Roman".to_owned(), false, false)));
        assert!(need.contains(&("Arial".to_owned(), false, false)));
        assert!(need.contains(&("Times New Roman".to_owned(), true, false)) == false);
    }

    #[test]
    fn dark_mode_color_adaptation() {
        let page = theme::palette(true).page;
        let rgb = |c: Color32| [c.r(), c.g(), c.b()];
        let black = adapt_text_color([0, 0, 0], page, true);
        assert!(contrast(rgb(black), rgb(page)) > 7.0, "{black:?}");
        let navy = adapt_text_color([0, 0, 128], page, true);
        assert!(navy.b() > 200 && navy.r() > 100, "{navy:?}");
        assert!(contrast(rgb(navy), rgb(page)) >= 3.0);
        let blue = adapt_text_color([0, 0, 255], page, true);
        assert!(contrast(rgb(blue), rgb(page)) >= 3.0 && blue.b() > 200, "{blue:?}");
        // Redan synliga färger och ljust tema lämnas.
        assert_eq!(adapt_text_color([255, 128, 0], page, true), Color32::from_rgb(255, 128, 0));
        assert_eq!(adapt_text_color([0, 0, 0], theme::palette(false).page, false), Color32::BLACK);
        // Gult markeringsfärg blir mörk olivgrön i mörkt tema, orörd i ljust.
        let y = adapt_background([255, 255, 0], true);
        assert!(y.g() < 120 && y.r() < 120 && y.b() < 60 && y.g() > 40, "{y:?}");
        assert_eq!(adapt_background([255, 255, 0], false), Color32::from_rgb(255, 255, 0));
        // Mörka skuggningar lämnas.
        assert_eq!(adapt_background([0, 0, 128], true), Color32::from_rgb(0, 0, 128));
        // HSL-rundresa.
        for c in [[200u8, 30, 90], [10, 200, 120], [128, 128, 128]] {
            let (h, s, l) = rgb_to_hsl(c);
            let back = hsl_to_rgb(h, s, l);
            for k in 0..3 {
                assert!((back[k] as i32 - c[k] as i32).abs() <= 1, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn galley_cache_hit_and_miss() {
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &img,
            measure: &measure,
            font_family: &fam,
            fonts_gen: 0,
        };
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut c = Cache::default();
        let t = "Hej **du**\n\nandra";
        let mut res = Vec::new();
        for _ in 0..2 {
            let out = ctx.run_ui(Default::default(), |ui| {
                let ctx = ui.ctx().clone();
                let a = c.galley(&ctx, 1, t, &p, 300.0);
                let b = c.galley(&ctx, 1, t, &p, 300.0);
                let d = c.galley(&ctx, 1, t, &p, 200.0);
                res = vec![Arc::ptr_eq(&a, &b), Arc::ptr_eq(&a, &d)];
            });
            std::mem::forget(out);
        }
        assert_eq!(res, vec![true, false]);
        c.forget(1);
        assert!(c.docs.is_empty());
    }

    #[test]
    fn table_grid_layout() {
        let pal = theme::palette(false);
        let t = "| Namn | Id |\n| --- | --- |\n| Alexandra | 7 |\n\nefter";
        let job = build(t, 0..0, "");
        // Pipor och cellblanksteg är dolda.
        assert_eq!(sec_at(&job, 0).format.color, Color32::TRANSPARENT);
        assert_eq!(sec_at(&job, 1).format.color, Color32::TRANSPARENT);
        let namn = t.find("Namn").unwrap();
        assert_eq!(sec_at(&job, namn).format.font_id.family, theme::doc_font(true, false));
        assert_eq!(sec_at(&job, namn).format.color, pal.page_text);
        let alex = t.find("Alexandra").unwrap();
        assert_eq!(sec_at(&job, alex).format.font_id.family, theme::doc_font(false, false));
        // Avgränsarraden kollapsar, även radbrytningen.
        let d = t.find("| ---").unwrap();
        assert_eq!(sec_at(&job, d).format.line_height, Some(px(1.0, 1.0)));
        // Kolumnerna är innehållets bredd plus cellmarginal; texten efter tabellen är orörd.
        let pad = px(1.0, CELL_PAD_PT);
        with_grid(t, 1000.0, |_, gs, _| {
            let g = &gs[0];
            assert_eq!(g.cols(), 2);
            assert!(g.col_x[1] > 2.0 * pad + 40.0 && g.col_x[1] < 200.0, "{:?}", g.col_x);
            assert!(g.col_x[2] - g.col_x[1] > 2.0 * pad, "{:?}", g.col_x);
            assert_eq!(g.rows.len(), 2);
            assert_eq!(g.delim, Some(t.find("| ---").unwrap()..t.find("| ---").unwrap() + 13));
        });
    }

    /// Lägger ut `text` som i dokumentläget (sidbruten om `pages`) och ger galleriet, tabellernas
    /// geometri och texten till `f`. Mäter kolumner med verkligt typsnitt.
    fn with_grid<R>(text: &str, wrap: f32, f: impl FnOnce(&Galley, &[grid::TableGeom], &LayoutJob) -> R) -> R {
        with_grid_paged(text, wrap, None, f)
    }

    fn with_grid_paged<R>(
        text: &str,
        wrap: f32,
        pages: Option<&super::super::pages::Geom>,
        f: impl FnOnce(&Galley, &[grid::TableGeom], &LayoutJob) -> R,
    ) -> R {
        let pal = theme::palette(false);
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let meas = |s: &str, f: FontId| ctx.fonts_mut(|fo| fo.layout_no_wrap(s.to_owned(), f, Color32::WHITE).size().x);
        let p = Params {
            palette: &pal,
            zoom: 1.0,
            reveal: 0..0,
            image_size: &no_img,
            measure: &meas,
            font_family: &fam,
            fonts_gen: 0,
        };
        let a = markup::analyze(text);
        let job = layout_job(text, &a, &p);
        let mut f = Some(f);
        let mut res = None;
        for frame in 0..2 {
            let out = ctx.run_ui(Default::default(), |ui| {
                let plans = plan_tables(text, &a, &p, wrap);
                let (g, geoms) =
                    ui.ctx().fonts_mut(|fo| layout_galley_full(fo, job.clone(), &a, &p, wrap, 1.0, pages, Some(&plans)));
                if frame == 1 {
                    res = Some((f.take().unwrap())(&g, &geoms, &job));
                }
            });
            std::mem::forget(out);
        }
        res.unwrap()
    }

    /// Cellens rektangel i galleriet: x från kolumngränserna, y från radens rader.
    fn cell_rect(text: &str, g: &Galley, t: &grid::TableGeom, row: usize, cell: usize) -> egui::Rect {
        let idx = grid::GalleyIndex::new(text, g);
        let (y0, y1) = grid::row_extent(g, &idx, t, row);
        let (x0, x1) = t.cell_x(&t.rows[row].cells[cell]);
        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    }

    const WRAPPING: &str = "| Namn | Beskrivning | Id |\n| --- | --- | --- |\n| Alex | Det här är en riktigt lång cell som måste brytas flera gånger inuti sin kolumn, och därför skriver vi fler ord så att den blir ännu längre än den var förut, och längre än så också | 7 |\n| Bo<br>Cee<br>Dee | kort | 8 |\n\nefter";

    #[test]
    fn table_cells_wrap_inside_their_column() {
        with_grid(WRAPPING, 400.0, |g, gs, _| {
            let t = &gs[0];
            // Tabellen blir inte bredare än textbredden.
            assert!(*t.col_x.last().unwrap() <= 400.0 + 0.01, "{:?}", t.col_x);
            // Den långa cellen bryts: raden är högre än en enkel rad.
            let idx = grid::GalleyIndex::new(WRAPPING, g);
            let (h0, h0b) = grid::row_extent(g, &idx, t, 0);
            let (h1, h1b) = grid::row_extent(g, &idx, t, 1);
            assert!(h1b - h1 > 2.5 * (h0b - h0), "{} vs {}", h1b - h1, h0b - h0);
            // Alla cellens rader ligger inom kolumnen.
            let cell = &t.rows[1].cells[1];
            let (x0, x1) = t.cell_x(cell);
            let cr = grid::cell_rows(&idx, cell);
            assert!(cr.len() >= 3, "{cr:?}");
            for i in cr {
                let r = &g.rows[i];
                assert!(r.pos.x >= x0 - 0.01 && r.pos.x + r.row.size.x <= x1 + 0.5, "rad {i}: {} {}", r.pos.x, r.row.size.x);
            }
            // Raden är lika hög som den högsta cellen: nästa rad börjar där den slutar.
            assert!((h1b - h1) > 0.0 && (grid::row_extent(g, &idx, t, 2).0 - h1b).abs() < 1.0);
        });
    }

    #[test]
    fn table_br_breaks_lines_in_a_cell() {
        with_grid(WRAPPING, 400.0, |g, gs, _| {
            let t = &gs[0];
            let idx = grid::GalleyIndex::new(WRAPPING, g);
            let cell = &t.rows[2].cells[0];
            let cr = grid::cell_rows(&idx, cell);
            let cr_start = cr.start;
            assert_eq!(cr.len(), 3);
            let ys: Vec<f32> = cr.clone().map(|i| g.rows[i].pos.y).collect();
            assert!(ys[0] < ys[1] && ys[1] < ys[2], "{ys:?}");
            let xs: Vec<f32> = cr.map(|i| g.rows[i].pos.x).collect();
            assert!((xs[0] - xs[1]).abs() < 0.01 && (xs[1] - xs[2]).abs() < 0.01);
            // Raden är tre rader hög.
            let (a, b) = grid::row_extent(g, &idx, t, 2);
            let one = g.rows[cr_start].row.size.y;
            assert!((b - a - 3.0 * one).abs() < 1.0, "{} {}", b - a, one);
        });
    }

    #[test]
    fn table_char_counts_stay_exact() {
        for t in [
            WRAPPING,
            "| a || b |\n| --- | --- | --- |\n| 1 | 2<br>x | 3 |\n",
            "A | B\n--|--\n1 | 2\n\nefter",
            "| ö |\n| - |\n| <br> |\n| x<br><br>y |",
        ] {
            with_grid(t, 300.0, |g, _, job| {
                let total: usize = g.rows.iter().map(|r| r.char_count_including_newline().0).sum();
                assert_eq!(total, job.text.chars().count(), "{t:?}");
                assert_eq!(g.text(), t);
                // Bara radslut efter hela rader i texten: antalet rader med radslut = antal \n.
                let nl = g.rows.iter().filter(|r| r.ends_with_newline).count();
                assert_eq!(nl, t.matches('\n').count(), "{t:?}");
            });
        }
    }

    #[test]
    fn table_cursor_positions_land_in_their_cell() {
        with_grid(WRAPPING, 400.0, |g, gs, job| {
            let t = &gs[0];
            let text = &job.text;
            let ci = |b: usize| text[..b].chars().count();
            let mut checked = 0;
            for (ri, row) in t.rows.iter().enumerate() {
                for (k, c) in row.cells.iter().enumerate() {
                    let rect = cell_rect(text, g, t, ri, k);
                    // Varje tecken i cellens innehåll (utom dolda taggar).
                    let br = markup::br_tags(&text[c.seg.clone()]);
                    for (off, _) in text[c.seg.clone()].char_indices() {
                        let b = c.seg.start + off;
                        if br.iter().any(|t| t.contains(&off)) || text[c.seg.clone()].trim().is_empty() {
                            continue;
                        }
                        let r = g.pos_from_cursor(egui::text::CCursor::new(ci(b)));
                        assert!(
                            rect.x_range().contains(r.min.x + 0.5) && rect.y_range().contains(r.center().y),
                            "tecken {b} ({:?}) i ({ri},{k}): {r:?} utanför {rect:?}",
                            &text[b..b + 1]
                        );
                        checked += 1;
                    }
                }
            }
            assert!(checked > 60, "{checked}");
        });
    }

    #[test]
    fn table_hit_round_trips_every_character() {
        with_grid(WRAPPING, 400.0, |g, gs, job| {
            let text = &job.text;
            let t = &gs[0];
            let idx = grid::GalleyIndex::new(text, g);
            let ci = |b: usize| text[..b].chars().count();
            let mut checked = 0;
            for row in &t.rows {
                for c in &row.cells {
                    let br = markup::br_tags(&text[c.seg.clone()]);
                    for (off, ch) in text[c.seg.clone()].char_indices() {
                        let b = c.seg.start + off;
                        if ch == ' ' || br.iter().any(|t| t.contains(&off)) {
                            continue;
                        }
                        // Mitt i tecknets ruta.
                        let cc = |i: usize| {
                            let mut c = egui::text::CCursor::new(i);
                            c.prefer_next_row = true;
                            c
                        };
                        let r = g.pos_from_cursor(cc(ci(b)));
                        let next = g.pos_from_cursor(cc(ci(b) + 1));
                        // Ligaturer (Carlitos "ti") ger andra tecknet bredd noll: det går inte att peka på.
                        if (next.min.y - r.min.y).abs() < 1.0 && (next.min.x - r.min.x).abs() < 0.01 {
                            continue;
                        }
                        let x = if (next.min.y - r.min.y).abs() < 1.0 { r.min.x + (next.min.x - r.min.x) * 0.25 } else { r.min.x + 0.5 };
                        let got = grid::hit(g, &idx, t, Vec2::new(x, r.center().y));
                        assert_eq!(got, Some(b), "tecken {b} {:?}: r {r:?} next {next:?} x {x}", ch);
                        checked += 1;
                    }
                }
            }
            assert!(checked > 60, "{checked}");
            // Utanför tabellen träffar den inte.
            assert_eq!(grid::hit(g, &idx, t, Vec2::new(10.0, -20.0)), None);
            assert_eq!(grid::hit(g, &idx, t, Vec2::new(10.0, 5000.0)), None);
            // Mellan kolumnerna och till höger om tabellen hamnar den i närmaste cell.
            let h = grid::hit(g, &idx, t, Vec2::new(399.0, 5.0)).unwrap();
            assert!(t.rows[0].cells.last().unwrap().seg.contains(&h) || h == t.rows[0].cells.last().unwrap().seg.end);
        });
    }

    #[test]
    fn table_up_down_moves_between_cells_and_out() {
        let text = format!("före\n\n{WRAPPING}");
        with_grid(&text, 400.0, |g, gs, job| {
            let text = &job.text;
            let t = &gs[0];
            let at = |needle: &str| text.find(needle).unwrap();
            // Ned från "Alex" (rad 1, kolumn 0) hamnar i "Bo" (rad 2, kolumn 0).
            let b = grid::vertical(text, g, gs, at("Alex") + 1, false).unwrap();
            assert!(t.rows[2].cells[0].seg.contains(&b), "{b} {:?}", t.rows[2].cells[0]);
            // Upp därifrån tillbaka.
            let b2 = grid::vertical(text, g, gs, b, true).unwrap();
            assert!(t.rows[1].cells[0].seg.contains(&b2) || b2 == t.rows[1].cells[0].seg.end);
            // I den långa cellen går Ned rad för rad inuti cellen innan den lämnar den.
            let long = &t.rows[1].cells[1];
            let first = at("Det här") + 2;
            let mut pos = first;
            let mut steps = 0;
            loop {
                let n = grid::vertical(text, g, gs, pos, false).unwrap();
                if !long.seg.contains(&n) && n != long.seg.end {
                    assert!(t.rows[2].cells[1].seg.contains(&n) || n == t.rows[2].cells[1].seg.end, "{n}");
                    break;
                }
                assert!(n > pos, "fastnade vid {pos}");
                pos = n;
                steps += 1;
                assert!(steps < 20);
            }
            assert!(steps >= 2, "{steps}");
            // I "Bo<br>Cee<br>Dee": Ned flyttar mellan delarna, aldrig in i taggen.
            let bo = at("Bo");
            let n1 = grid::vertical(text, g, gs, bo, false).unwrap();
            assert_eq!(&text[n1..n1 + 3], "Cee");
            let n2 = grid::vertical(text, g, gs, n1, false).unwrap();
            assert_eq!(&text[n2..n2 + 3], "Dee");
            // Från sista raden ned: ut ur tabellen till raden efter.
            let out = grid::vertical(text, g, gs, at("Dee"), false).unwrap();
            assert!(out > t.region.end, "{out} {}", t.region.end);
            // Från första raden upp: ut till raden före.
            let up = grid::vertical(text, g, gs, at("Namn") + 1, true).unwrap();
            assert!(up < t.region.start, "{up}");
            // Utanför en tabell: ingen träff.
            assert_eq!(grid::vertical(text, g, gs, 1, false), None);
        });
    }

    #[test]
    fn table_up_down_at_document_edges_stays() {
        let t = "| a | b |\n| --- | --- |\n| 1 | 2 |";
        with_grid(t, 400.0, |g, gs, job| {
            let text = &job.text;
            assert_eq!(grid::vertical(text, g, gs, 2, true), Some(2));
            let last = text.rfind('2').unwrap();
            assert_eq!(grid::vertical(text, g, gs, last, false), Some(last));
        });
    }

    #[test]
    fn table_dash_counts_set_proportional_widths() {
        let t = "| A | B | C |\n| ---- | -- | -- |\n| x | y | z |\n";
        with_grid(t, 400.0, |_, gs, _| {
            let w: Vec<f32> = gs[0].col_x.windows(2).map(|p| p[1] - p[0]).collect();
            assert!((w.iter().sum::<f32>() - 400.0).abs() < 0.01, "{w:?}");
            assert!((w[0] / w[1] - 2.0).abs() < 0.01 && (w[1] - w[2]).abs() < 0.01, "{w:?}");
        });
        // Lika många streck: automatisk bredd (innehållets), alltså smalare än texten.
        let t = "| A | B | C |\n| --- | --- | --- |\n| x | y | z |\n";
        with_grid(t, 400.0, |_, gs, _| assert!(*gs[0].col_x.last().unwrap() < 200.0, "{:?}", gs[0].col_x));
    }

    #[test]
    fn table_merged_cell_spans_columns() {
        let t = "| Rubrik över två || x |\n| --- | --- | --- |\n| a | b | c |\n";
        with_grid(t, 600.0, |g, gs, job| {
            let tg = &gs[0];
            assert_eq!(tg.cols(), 3);
            let head = &tg.rows[0].cells;
            assert_eq!(head.len(), 2);
            assert_eq!((head[0].col, head[0].span), (0, 2));
            assert_eq!((head[1].col, head[1].span), (2, 1));
            // Den sammanfogade cellens rektangel täcker kolumn 0 och 1.
            let r = cell_rect(&job.text, g, tg, 0, 0);
            assert!((r.right() - tg.col_x[2]).abs() < 0.01 && r.left() == 0.0);
            // Rubriktexten ryms utan att bryta (kolumnerna växer tillsammans).
            let idx = grid::GalleyIndex::new(&job.text, g);
            assert_eq!(grid::cell_rows(&idx, &head[0]).len(), 1);
            // Brödraden har tre celler och kolumn 3 ligger på samma x som "x".
            assert_eq!(tg.rows[1].cells.len(), 3);
        });
    }

    #[test]
    fn table_columns_align_in_galley() {
        let t = "| A | Bee |\n| --- | --- |\n| Mycket långt | d |\n";
        with_grid(t, 600.0, |g, gs, _| {
            let ci = |needle: &str| t[..t.find(needle).unwrap()].chars().count();
            let x = |needle: &str| g.pos_from_cursor(egui::text::CCursor::new(ci(needle))).left();
            let (xb, xd) = (x("Bee"), x("d |"));
            assert!((xb - xd).abs() < 1.5, "kolumn 2 linjerar inte: {xb} vs {xd}");
            assert!((xb - (gs[0].col_x[1] + px(1.0, CELL_PAD_PT))).abs() < 1.5);
        });
    }

    #[test]
    fn table_rows_page_break_as_a_unit() {
        use super::super::pages;
        // Många höga rader (långa celler) över flera sidor: en tabellrads celler hamnar på samma sida.
        let mut t = String::from("| A | B |\n| --- | --- |\n");
        for i in 0..40 {
            t.push_str(&format!("| rad {i} | {} |\n", "ord ".repeat(30)));
        }
        let geom = pages::Geom::new(1.0, &markup::analyze(&t).defaults);
        with_grid_paged(&t, geom.text_w(), Some(&geom), |g, gs, job| {
            assert!(pages::page_count(g, &geom) >= 2, "{}", pages::page_count(g, &geom));
            let idx = grid::GalleyIndex::new(&job.text, g);
            for r in 0..gs[0].rows.len() {
                let rows = idx.rows(idx.chr(gs[0].rows[r].line.start), idx.chr(gs[0].rows[r].line.end));
                let pages_of: std::collections::BTreeSet<usize> = rows.map(|i| geom.page_of(g.rows[i].pos.y)).collect();
                assert_eq!(pages_of.len(), 1, "rad {r} delades: {pages_of:?}");
            }
        });
    }

    #[test]
    fn cache_hit_and_miss() {
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let mk = |reveal: Range<usize>| Params {
            palette: &pal,
            zoom: 1.0,
            reveal,
            image_size: &img,
            measure: &measure,
            font_family: &fam,
            fonts_gen: 0,
        };
        let mut c = Cache::default();
        let t = "Hej **du**";
        let a = c.job(1, t, &mk(0..0));
        let b = c.job(1, t, &mk(0..0));
        assert_eq!(a.sections.len(), b.sections.len());
        assert!(a.sections.iter().zip(&b.sections).all(|(x, y)| x.format == y.format));
        assert!(Arc::ptr_eq(&c.analysis(1, t), &c.analysis(1, t)));
        let d = c.job(1, t, &mk(0..t.len()));
        assert_ne!(a.sections[1].format.color, d.sections[1].format.color);
        c.forget(1);
        assert!(c.jobs.is_empty());
    }

    /// Rad för rad: (position, antal tecken, ends_with_newline).
    fn shape(g: &Galley) -> Vec<(i32, i32, usize, bool)> {
        g.rows
            .iter()
            .map(|r| {
                (
                    (r.pos.x * 100.0).round() as i32,
                    (r.pos.y * 100.0).round() as i32,
                    r.char_count_including_newline().0,
                    r.ends_with_newline,
                )
            })
            .collect()
    }

    const EXTRA: &str = "> Ett citat\n> andra raden\n\n```\nkod ** inte fet\n\nkod två\n```\n\n<div align=\"center\">\n\nMitten **fet**\n\n</div>\n\n<div align=\"justify\">\n\nLorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua\n\n</div>\n\n1. ett\n2. två\n    - nästlat\n\n";

    /// Det inkrementella galleriet (styckecache, med markörrader och sökträffar) ska vara
    /// identiskt med en full omläggning efter slumpmässiga ändringar.
    #[test]
    fn incremental_layout_equals_full_layout() {
        use super::super::{bench, pages};
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut rng = bench::Rng(12345);
        let mut text = format!("{EXTRA}{}", bench::big_markdown(40_000, 3));
        let mut cache = Cache::default();
        let geom = pages::Geom::new(1.0, &markup::analyze(&text).defaults);
        let mut checked = 0;
        for step in 0..40 {
            if step > 0 {
                // Slumpad ändring: infoga, ta bort eller klistra in en strukturtecken-rad.
                let mut at = rng.below(text.len());
                while !text.is_char_boundary(at) {
                    at += 1;
                }
                match rng.below(5) {
                    0 => text.insert(at, 'x'),
                    1 => text.insert_str(at, "**"),
                    2 => text.insert_str(at, "\n\n"),
                    3 => text.insert_str(at, "\n| a | b |\n| - | - |\n| c | d |\n"),
                    _ => {
                        if let Some(c) = text[at..].chars().next() {
                            text.replace_range(at..at + c.len_utf8(), "");
                        }
                    }
                }
            }
            let mut rv = rng.below(text.len());
            while !text.is_char_boundary(rv) {
                rv += 1;
            }
            let reveal = if step % 3 == 0 { 0..0 } else { super::super::tables::reveal_range(&text, rv..rv) };
            let measure_fn = |s: &str, f: FontId| ctx.fonts_mut(|fo| fo.layout_no_wrap(s.to_owned(), f, Color32::WHITE).size().x);
            let p = Params {
                palette: &pal,
                zoom: 1.0,
                reveal,
                image_size: &img,
                measure: &measure_fn,
                font_family: &fam,
                fonts_gen: 0,
            };
            let a = markup::analyze(&text);
            let wrap = geom.text_w();
            let mut inc = None;
            let mut full = None;
            let out = ctx.run_ui(Default::default(), |_| {
                let plans = plan_tables(&text, &a, &p, wrap);
                let g = cache.galley_paged(&ctx, 1, &text, &p, wrap, Some(&geom));
                // Andra anropet i samma läge ska träffa bildrutecachen.
                assert!(Arc::ptr_eq(&g, &cache.galley_paged(&ctx, 1, &text, &p, wrap, Some(&geom))));
                inc = Some(shape(&g));
                let job = layout_job(&text, &a, &p);
                let (f, _) = ctx.fonts_mut(|fo| layout_galley_full(fo, job, &a, &p, wrap, 1.0, Some(&geom), Some(&plans)));
                full = Some(shape(&f));
            });
            std::mem::forget(out);
            assert_eq!(inc, full, "steg {step}");
            checked += 1;
        }
        assert_eq!(checked, 40);
    }

    /// Markören som byter rad ska bara lägga om de berörda styckena.
    #[test]
    fn caret_move_relayouts_only_two_paragraphs() {
        let pal = theme::palette(false);
        let img = |_: &str| None;
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let text = (0..200).map(|i| format!("Stycke {i} med **fetstil** och text\n\n")).collect::<String>();
        let mut cache = Cache::default();
        let measure_fn = |s: &str, f: FontId| ctx.fonts_mut(|fo| fo.layout_no_wrap(s.to_owned(), f, Color32::WHITE).size().x);
        let mut counts = Vec::new();
        for reveal in [0..0, 40..41, 80..81] {
            let p = Params {
                palette: &pal,
                zoom: 1.0,
                reveal,
                    image_size: &img,
                measure: &measure_fn,
                font_family: &fam,
                fonts_gen: 0,
            };
            let before: Vec<u64> = cache.docs.get(&1).map(|d| d.units.keys().copied().collect()).unwrap_or_default();
            let out = ctx.run_ui(Default::default(), |_| {
                cache.galley_paged(&ctx, 1, &text, &p, 500.0, None);
            });
            std::mem::forget(out);
            let after: Vec<u64> = cache.docs[&1].units.keys().copied().collect();
            counts.push(after.iter().filter(|k| !before.contains(k)).count());
        }
        // Första gången läggs allt ut; sedan en ny enhet per berört stycke (det nya, markörens).
        assert!(counts[0] > 150);
        assert!(counts[1] <= 3, "{counts:?}");
        assert!(counts[2] <= 3, "{counts:?}");
    }

    // ---------------------------------------------------------------- tabellformat

    use super::super::tablefmt::{TableFmt, VAlign};

    fn with_meta(f: &TableFmt, table: &str) -> String {
        format!("{}\n\n{table}", f.to_comment())
    }

    const SMALL: &str = "| a | b |\n| - | - |\n| c | d |\n";

    #[test]
    fn table_format_line_is_hidden_and_sets_the_width() {
        let mut f = TableFmt::word_base();
        f.width = super::super::tablefmt::Width::Pct(50);
        let t = with_meta(&f, SMALL);
        let a = markup::analyze(&t);
        // Raden är dold markup; den hör till ingen tabell.
        assert!(a.pieces.iter().any(|p| p.markup && p.range.start == 0 && p.range.end >= f.to_comment().len()));
        with_grid(&t, 400.0, |_, gs, _| {
            assert_eq!(gs.len(), 1);
            assert!(gs[0].fmt.is_some());
            // Halva textbredden, lika breda kolumner.
            assert!((gs[0].col_x[2] - gs[0].col_x[0] - 200.0).abs() < 1.0, "{:?}", gs[0].col_x);
            assert!(((gs[0].col_x[1] - gs[0].col_x[0]) - 100.0).abs() < 1.0);
        });
    }

    #[test]
    fn table_width_alignment_and_indent() {
        use super::super::tablefmt::{TAlign, Width};
        let mut f = TableFmt::word_base();
        f.width = Width::Pt(150);
        f.align = TAlign::Center;
        with_grid(&with_meta(&f, SMALL), 400.0, |_, gs, _| {
            let t = &gs[0];
            // 150 pt = 200 px, centrerad i 400 px.
            assert!((t.col_x[0] - 100.0).abs() < 1.0 && (t.col_x[2] - 300.0).abs() < 1.0, "{:?}", t.col_x);
        });
        f.align = TAlign::Right;
        with_grid(&with_meta(&f, SMALL), 400.0, |_, gs, _| assert!((gs[0].col_x[2] - 400.0).abs() < 1.0));
        f.align = TAlign::Left;
        f.indent = 18.0;
        with_grid(&with_meta(&f, SMALL), 400.0, |_, gs, _| assert!((gs[0].col_x[0] - 24.0).abs() < 1.0));
        // Bredare än spalten: aldrig bredare än spalten.
        f.indent = 0.0;
        f.width = Width::Pt(900);
        with_grid(&with_meta(&f, SMALL), 400.0, |_, gs, _| assert!(*gs[0].col_x.last().unwrap() <= 400.01));
    }

    #[test]
    fn format_header_row_is_not_bold_unless_asked() {
        let f = TableFmt::word_base();
        let t = with_meta(&f, SMALL);
        let a = markup::analyze(&t);
        let job = layout_job(&t, &a, &Params {
            palette: &theme::palette(false),
            zoom: 1.0,
            reveal: 0..0,
            image_size: &no_img,
            measure: &|s: &str, _| s.len() as f32 * 7.0,
            font_family: &fam,
            fonts_gen: 0,
        });
        let at = t.find("| a").unwrap() + 2;
        let sec = job.sections.iter().find(|s| s.byte_range.start.0 <= at && at < s.byte_range.end.0).unwrap();
        assert_eq!(sec.format.font_id.family, theme::doc_font(false, false));
        // Utan formatrad är rubrikraden fet som förut.
        let plain = markup::analyze(SMALL);
        let job = layout_job(SMALL, &plain, &Params {
            palette: &theme::palette(false),
            zoom: 1.0,
            reveal: 0..0,
            image_size: &no_img,
            measure: &|s: &str, _| s.len() as f32 * 7.0,
            font_family: &fam,
            fonts_gen: 0,
        });
        let at = SMALL.find("a").unwrap();
        let sec = job.sections.iter().find(|s| s.byte_range.start.0 <= at && at < s.byte_range.end.0).unwrap();
        assert_eq!(sec.format.font_id.family, theme::doc_font(true, false));
    }

    #[test]
    fn row_height_cell_padding_and_vertical_alignment() {
        let mut f = TableFmt::word_base();
        f.pad = [5.4, 5.4, 6.0, 6.0];
        f.rows.insert(0, super::super::tablefmt::RowFmt { h: 60, exact: false, head: false });
        f.cell_mut(0, 1).valign = VAlign::Center;
        let t = with_meta(&f, SMALL);
        let plain = with_meta(&TableFmt::word_base(), SMALL);
        let (h_plain, y_plain) = with_grid(&plain, 400.0, |g, gs, _| {
            let idx = grid::GalleyIndex::new(&plain, g);
            (g.rect.height(), grid::row_extent(g, &idx, &gs[0], 0).0)
        });
        with_grid(&t, 400.0, |g, gs, _| {
            let idx = grid::GalleyIndex::new(&t, g);
            let (top, bottom) = grid::row_extent(g, &idx, &gs[0], 0);
            let (top1, _) = grid::row_extent(g, &idx, &gs[0], 1);
            // Raden är minst 60 pt (80 px) hög: nästa rad börjar efter den.
            assert!(top1 - (top - px(1.0, 6.0)) >= 80.0 - 1.0, "{top} {top1}");
            assert!(g.rect.height() > h_plain + 60.0);
            // Överkantsmarginalen flyttar texten ned; den vertikalt centrerade cellen ligger lägre än den vänstra.
            assert!(top >= y_plain + px(1.0, 6.0) - 0.5);
            assert!(bottom > top);
            let left_y = g.rows[g.rows.iter().position(|r| r.pos.x < gs[0].col_x[1]).unwrap()].pos.y;
            let right_y = g.rows[g.rows.iter().position(|r| r.pos.x >= gs[0].col_x[1]).unwrap()].pos.y;
            assert!(right_y > left_y + 10.0, "{left_y} {right_y}");
        });
    }

    #[test]
    fn centered_cell_text_moves_inside_the_cell() {
        use super::super::tablefmt::TAlign;
        let mut f = TableFmt::word_base();
        f.width = super::super::tablefmt::Width::Pt(150);
        f.cell_mut(0, 0).halign = TAlign::Center;
        let t = with_meta(&f, "| a | b |\n| - | - |\n| c | d |\n");
        let base = with_meta(&TableFmt { width: super::super::tablefmt::Width::Pt(150), ..TableFmt::word_base() }, "| a | b |\n| - | - |\n| c | d |\n");
        let x_of = |text: &str, g: &Galley| {
            let idx = grid::GalleyIndex::new(text, g);
            g.rows[idx.row_of(idx.chr(text.find("| a").unwrap() + 2))].pos.x
        };
        let x0 = with_grid(&base, 400.0, |g, _, _| x_of(&base, g));
        with_grid(&t, 400.0, |g, gs, _| {
            // Cellen är 100 px bred: den enda bokstaven hamnar mitt i den.
            let x = x_of(&t, g);
            assert!(x > x0 + 35.0, "{x} {x0}");
            assert!(x < gs[0].col_x[1]);
        });
    }

    #[test]
    fn cache_key_follows_the_format_line() {
        let mut f = TableFmt::word_base();
        f.cell_mut(0, 0).fill = Some([1, 2, 3]);
        let a = with_meta(&f, SMALL);
        f.cell_mut(0, 0).fill = Some([9, 9, 9]);
        let b = with_meta(&f, SMALL);
        let key = |t: &str| {
            let an = markup::analyze(t);
            let pal = theme::palette(false);
            let p = Params {
                palette: &pal,
                zoom: 1.0,
                reveal: 0..0,
                    image_size: &no_img,
                measure: &|s: &str, _| s.len() as f32,
                font_family: &fam,
                fonts_gen: 0,
            };
            let start = t.find("| a").unwrap();
            unit_key(0, t, &an, &p, &(start..t.len()), &[])
        };
        assert_ne!(key(&a), key(&b));
    }

    // ---------------------------------------------------------------- kodblock

    const CODE_DOC: &str = "Före\n\n```rust\nfn main() {\n    let s = \"hej\"; // x\n}\n```\n\n```\nbara text\n```\n\nEfter\n";

    fn code_params<'a>(pal: &'a Palette, reveal: Range<usize>) -> Params<'a> {
        Params {
            palette: pal,
            zoom: 1.0,
            reveal,
            image_size: &no_img,
            measure: &|s: &str, _| s.len() as f32 * 7.0,
            font_family: &fam,
            fonts_gen: 0,
        }
    }

    #[test]
    fn code_block_is_colored_per_token_without_changing_the_text() {
        crate::highlight::syntaxes_wait();
        let pal = theme::palette(false);
        let a = markup::analyze(CODE_DOC);
        let job = layout_job(CODE_DOC, &a, &code_params(&pal, 0..0));
        // Texten är oförändrad och sektionerna täcker den utan glapp.
        assert_eq!(job.text, CODE_DOC);
        let mut at = 0;
        for s in &job.sections {
            assert_eq!(s.byte_range.start.0, at);
            at = s.byte_range.end.0;
        }
        assert_eq!(at, CODE_DOC.len());
        let cc = crate::codehl::CodeColors::from_palette(&pal);
        let kw = sec_at(&job, CODE_DOC.find("fn main").unwrap());
        assert_eq!(kw.format.color, cc.color(crate::codehl::Class::Keyword));
        let st = sec_at(&job, CODE_DOC.find("hej").unwrap());
        assert_eq!(st.format.color, cc.color(crate::codehl::Class::Str));
        let cm = sec_at(&job, CODE_DOC.find("// x").unwrap());
        assert_eq!(cm.format.color, cc.color(crate::codehl::Class::Comment));
        assert!(cm.format.italics);
        // Monospace med blockets bakgrund; ett block utan språk är ofärgat.
        assert_eq!(kw.format.font_id.family, FontFamily::Monospace);
        let plain = sec_at(&job, CODE_DOC.find("bara text").unwrap());
        assert_eq!(plain.format.color, pal.page_text);
        // Inhägnadens rader är dold markup: utan markör i dem syns de inte.
        let fence = sec_at(&job, CODE_DOC.find("```rust").unwrap());
        assert_eq!(fence.format.color, Color32::TRANSPARENT);
        // Med markören på raden visas de dämpade.
        let at = CODE_DOC.find("```rust").unwrap();
        let shown = layout_job(CODE_DOC, &a, &code_params(&pal, at..at + 7));
        assert_eq!(sec_at(&shown, at).format.color, pal.page_markup);
    }

    #[test]
    fn code_block_uses_the_light_syntax_colors_on_white_paper() {
        crate::highlight::syntaxes_wait();
        // Vita sidor i mörkt tema: koden färgas som i det ljusa temat.
        let paper = theme::skymning().paper();
        let a = markup::analyze(CODE_DOC);
        let job = layout_job(CODE_DOC, &a, &code_params(&paper, 0..0));
        let kw = sec_at(&job, CODE_DOC.find("fn main").unwrap());
        assert_eq!(kw.format.color, theme::gryning().syntax.keyword);
        // Mörkt tema utan vita sidor: mörka sidans färger.
        let dark = theme::skymning();
        let job = layout_job(CODE_DOC, &a, &code_params(&dark, 0..0));
        let kw = sec_at(&job, CODE_DOC.find("fn main").unwrap());
        assert_eq!(kw.format.color, dark.syntax.keyword);
    }

    #[test]
    fn code_block_gets_air_above_and_below() {
        let pal = theme::palette(false);
        let a = markup::analyze(CODE_DOC);
        let p = code_params(&pal, 0..0);
        let paras = paragraphs(CODE_DOC, &a, &p);
        let first = CODE_DOC.find("fn main").unwrap();
        let close = CODE_DOC.find("```\n\n```\n").unwrap();
        let sb = |at: usize| paras.iter().find(|q| q.range.start == at).unwrap().space_before;
        assert!(sb(first) >= px(1.0, CODE_PAD_PT) - 0.01);
        assert!(sb(close) >= px(1.0, CODE_PAD_PT) - 0.01);
        // Raderna mitt i blocket får ingen extra luft.
        assert!(sb(CODE_DOC.find("    let s").unwrap()) < 0.01);
    }

    #[test]
    fn typing_in_another_paragraph_does_not_relayout_or_recolor_code() {
        crate::highlight::syntaxes_wait();
        let pal = theme::palette(false);
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let measure = |s: &str, f: FontId| ctx.fonts_mut(|fo| fo.layout_no_wrap(s.to_owned(), f, Color32::WHITE).size().x);
        let mut cache = Cache::default();
        let mut run = |text: &str| -> usize {
            let p = Params { measure: &measure, ..code_params(&pal, 0..0) };
            let before: Vec<u64> = cache.docs.get(&1).map(|d| d.units.keys().copied().collect()).unwrap_or_default();
            let out = ctx.run_ui(Default::default(), |_| {
                cache.galley_paged(&ctx, 1, text, &p, 500.0, None);
            });
            std::mem::forget(out);
            cache.docs[&1].units.keys().filter(|k| !before.contains(k)).count()
        };
        let text = CODE_DOC.replace("fn main()", "fn recolor_test()");
        assert!(run(&text) > 5);
        let runs = crate::codehl::runs();
        let edited = text.replace("Före", "Före och mer");
        let new_units = run(&edited);
        assert!(new_units <= 2, "bara stycket som skrevs i ska läggas ut om, fick {new_units}");
        assert_eq!(crate::codehl::runs(), runs, "oförändrade kodblock färgas inte om");
        // Ändras koden läggs blocket ut om och färgas om.
        let changed = edited.replace("\"hej\"", "\"hejdå\"");
        assert!(run(&changed) >= 1);
        assert_eq!(crate::codehl::runs(), runs + 1);
    }

    const MERMAID_DOC: &str = "Före\n\n```mermaid\ngraph TD\n    A --> B\n```\n\nEfter\n";

    #[test]
    fn mermaid_block_with_a_known_size_becomes_a_reserved_gap() {
        let pal = theme::palette(false);
        let a = markup::analyze(MERMAID_DOC);
        let cb = codeblock::blocks(MERMAID_DOC, &a);
        let key = cb[0].diagram_key(MERMAID_DOC).unwrap();
        let size = |k: &str| (k == key).then(|| Vec2::new(200.0, 120.0));
        let mk = |reveal: Range<usize>, with_size: bool| {
            let p = Params {
                palette: &pal,
                zoom: 1.0,
                reveal,
                    image_size: if with_size { &size } else { &no_img },
                measure: &|s: &str, _| s.len() as f32 * 7.0,
                font_family: &fam,
                fonts_gen: 0,
            };
            let paras = paragraphs_in(MERMAID_DOC, &a, &p, None, &cb);
            let secs = build_sections(MERMAID_DOC, &a, &p, &[], 0..MERMAID_DOC.len(), &cb);
            (paras, secs)
        };
        let open = MERMAID_DOC.find("```mermaid").unwrap();
        let (paras, secs) = mk(0..0, true);
        // Första tecknet reserverar diagrammets höjd; allt annat i blocket är dolt och kollapsar.
        let first = secs.iter().find(|s| s.byte_range.start.0 == open).unwrap();
        assert!(first.format.line_height.unwrap() >= 120.0);
        let code = secs.iter().find(|s| s.byte_range.start.0 <= MERMAID_DOC.find("A --> B").unwrap() && MERMAID_DOC.find("A --> B").unwrap() < s.byte_range.end.0).unwrap();
        assert_eq!(code.format.color, Color32::TRANSPARENT);
        let collapsed: Vec<bool> = paras.iter().filter(|q| q.range.start > open && q.range.start < MERMAID_DOC.find("Efter").unwrap() - 2).map(|q| q.collapse).collect();
        assert!(!collapsed.is_empty() && collapsed.iter().all(|c| *c), "{collapsed:?}");
        // Texten är densamma.
        // Står markören i blocket visas koden, och utan känd storlek (ej ritat än) likaså.
        let (paras, secs) = mk(open + 3..open + 4, true);
        assert!(paras.iter().all(|q| !q.collapse));
        assert!(secs.iter().all(|s| s.format.line_height.unwrap_or(0.0) < 100.0));
        let (paras, _) = mk(0..0, false);
        assert!(paras.iter().all(|q| !q.collapse));
    }
}
