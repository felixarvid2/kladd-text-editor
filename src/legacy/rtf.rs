//! RTF-läsare: bygger dokumentmodellen ur en RTF-fil (Word, WordPad, LibreOffice, TextEdit …).
//!
//! Tolkningen följer RTF 1.9.1. Varje grupp `{…}` bär ett tillstånd (destination, tecken- och
//! styckeformat, `\ucN`) som återställs när gruppen stängs. Text hamnar i en "berättelse" (brödtext,
//! fotnot, sidhuvud, textruta), som bygger stycken och tabeller. Tabeller i RTF är stycken med
//! `\intbl` (och `\itapN` för nästlade) som avslutas med `\cell`/`\row` (`\nestcell`/`\nestrow`);
//! raddefinitionen (`\trowd … \cellxN`) ger cellernas högerkanter, som blir tabellens rutnät.
//!
//! Okända destinationer (`{\*\…}`) hoppas över. Allt är begränsat: djup nästling, `\binN` och
//! hexdata räknas mot filens storlek, och bilder ritas om med ett tak per dokument.

use std::collections::HashMap;

use encoding_rs::Encoding;

use super::model::*;

/// Djupare nästling än så här får inget eget tillstånd (skydd mot elaka filer).
const MAX_DEPTH: usize = 1000;
/// Högst så många WMF/EMF ritas om till PNG per dokument (resten hoppas över).
const MAX_METAFILES: usize = 200;
/// Högst så många listor (`\ls`) och gamla `\pn`-listor.
const MAX_LISTS: usize = 2000;

/// Läser RTF-filen till dokumentmodellen.
pub fn read(bytes: &[u8]) -> Result<Doc, String> {
    if !bytes.starts_with(b"{\\rtf") {
        return Err("inte en RTF-fil".into());
    }
    let mut p = Parser::new(bytes);
    p.run();
    Ok(p.finish())
}

// ------------------------------------------------------------------ tillstånd

/// Hur byte i texten avkodas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enc {
    Cp(&'static Encoding),
    /// DOS-teckentabell (437 eller 850, som `encoding_rs` saknar): övre halvan som tecken.
    Oem(&'static str),
    Symbol,
    Wingdings,
}

/// Kodsida 437 (`\pc`) och 850 (`\pca`), byte 0x80–0xFF.
const CP437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
const CP850: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";

/// Teckentabellen för en kodsida, även DOS-tabellerna.
fn cp_enc(cp: i32) -> Option<Enc> {
    match cp {
        437 => Some(Enc::Oem(CP437)),
        850 => Some(Enc::Oem(CP850)),
        _ => codepage(cp).map(Enc::Cp),
    }
}

#[derive(Clone, Debug)]
struct Font {
    name: String,
    enc: Enc,
}

/// Text som samlas för en destination i stället för att hamna i dokumentet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Coll {
    LevelText,
    LevelNumbers,
    Title,
    Author,
    FldInst,
    Bookmark,
    PnTxtA,
    PnTxtB,
    Sn,
    Sv,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dest {
    /// Text till aktuell berättelse.
    Text,
    Skip,
    FontTbl,
    ColorTbl,
    StyleSheet,
    StyleEntry,
    ListTable,
    List,
    ListLevel,
    OverrideTable,
    Override,
    Info,
    Coll(Coll),
    Pict,
    Pn,
    ShpInst,
    Sp,
    /// Bara format (`\*\defchp`), ingen text.
    Props,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HfKind {
    Header,
    HeaderLeft,
    HeaderFirst,
    Footer,
    FooterLeft,
    FooterFirst,
}

/// Vad som ska göras när gruppen stängs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Close {
    None,
    Coll(Coll),
    FontEntry,
    StyleEntry,
    List,
    ListLevel,
    Override,
    Note,
    HdrFtr(HfKind),
    Field,
    Pict,
    Pn,
    Shape,
    ShapeText,
    DefChp,
}

#[derive(Clone, Default, Debug)]
struct Chr {
    rp: RunProps,
    font: Option<i32>,
}

#[derive(Clone, Default, Debug)]
struct PnDef {
    kind: Option<NumKind>,
    cont: bool,
    level: u8,
    start: u32,
    before: String,
    after: String,
    font: Option<i32>,
}

#[derive(Clone, Default, Debug)]
struct Pap {
    pp: ParaProps,
    intbl: bool,
    itap: u32,
    ls: Option<i32>,
    ilvl: u8,
    pn: Option<PnDef>,
    tab_kind: TabKind,
    tab_leader: TabLeader,
    sl: i32,
    slmult: bool,
    cbpat: Option<Rgb>,
    cfpat: Option<Rgb>,
    shading: u32,
}

#[derive(Clone, Debug)]
struct State {
    dest: Dest,
    close: Close,
    chr: Chr,
    pap: Pap,
    uc: usize,
    /// Inne i `\*\nesttableprops` (raddefinitionen gäller en nästlad tabell).
    nest: bool,
    /// Gruppen är `\upr`: första undergruppen (ANSI-versionen) hoppas över, `\*\ud` läses.
    upr: bool,
    upr_child: bool,
}

impl Default for State {
    fn default() -> Self {
        State { dest: Dest::Text, close: Close::None, chr: Chr::default(), pap: Pap::default(), uc: 1, nest: false, upr: false, upr_child: false }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum BorderTarget {
    #[default]
    None,
    Para,
    Cell,
    Row,
}

#[derive(Clone, Debug, Default)]
struct CellDef {
    right: i32,
    /// 1 = första cellen i en vågrät sammanslagning, 2 = sammanslagen med cellen före.
    hmerge: u8,
    vmerge: Option<VMerge>,
    cbpat: Option<Rgb>,
    cfpat: Option<Rgb>,
    shading: u32,
    valign: VAlign,
    borders: bool,
}

#[derive(Clone, Debug, Default)]
struct RowDef {
    left: i32,
    align: Align,
    height: Option<u32>,
    header: bool,
    borders: bool,
    cells: Vec<CellDef>,
}

/// En tabell under uppbyggnad (en nivå).
#[derive(Default, Debug)]
struct TableBuild {
    /// Färdiga rader med cellernas vänster- och högerkant.
    rows: Vec<(Row, Vec<(i32, i32)>)>,
    /// Celler i raden som byggs.
    cells: Vec<Cell>,
    /// Stycken i cellen som byggs.
    blocks: Vec<Block>,
    left: i32,
    align: Align,
    borders: bool,
}

impl TableBuild {
    fn finish(self) -> Table {
        let mut bounds: Vec<i32> = self.rows.iter().flat_map(|(_, b)| b.iter().flat_map(|&(l, r)| [l, r])).collect();
        bounds.sort_unstable();
        // Kanter som ligger nästan på samma ställe räknas som en.
        let mut grid_b: Vec<i32> = Vec::new();
        for b in bounds {
            if grid_b.last().is_none_or(|&l| b as i64 - l as i64 > 10) {
                grid_b.push(b);
            }
        }
        let use_grid = grid_b.len() >= 2 && grid_b.len() <= 64;
        let nearest = |x: i32| grid_b.iter().enumerate().min_by_key(|(_, b)| (x as i64 - **b as i64).unsigned_abs()).map_or(0, |(i, _)| i);
        let mut rows = Vec::with_capacity(self.rows.len());
        for (mut row, b) in self.rows {
            for (cell, &(l, r)) in row.cells.iter_mut().zip(&b) {
                cell.width = Some((r as i64 - l as i64).clamp(1, 63360) as u32);
                cell.span = if use_grid { (nearest(r).saturating_sub(nearest(l))).clamp(1, 63) as u16 } else { 1 };
            }
            rows.push(row);
        }
        let grid = if use_grid { grid_b.windows(2).map(|w| (w[1] as i64 - w[0] as i64).clamp(1, 63360) as u32).collect() } else { Vec::new() };
        Table { rows, grid, borders: self.borders, indent: self.left, align: self.align }
    }
}

/// Brödtexten, en fotnot, ett sidhuvud eller en textruta.
#[derive(Default, Debug)]
struct Story {
    blocks: Vec<Block>,
    /// Stycket som byggs.
    para: Vec<Inline>,
    /// Inlines före detta index får inte slås ihop med ny text (ett fältresultat börjar där).
    seal: usize,
    /// Räknas upp för varje färdigt stycke.
    serial: u64,
    tables: Vec<TableBuild>,
    /// Block (textrutor) som läggs efter stycket som byggs.
    deferred: Vec<Block>,
    endnote: bool,
}

impl Story {
    fn ensure_level(&mut self, level: usize) {
        while self.tables.len() > level {
            self.close_table();
        }
        while self.tables.len() < level {
            self.tables.push(TableBuild::default());
        }
    }

    fn target(&mut self) -> &mut Vec<Block> {
        match self.tables.last_mut() {
            Some(t) => &mut t.blocks,
            None => &mut self.blocks,
        }
    }

    fn close_table(&mut self) {
        let Some(mut t) = self.tables.pop() else { return };
        if !t.blocks.is_empty() {
            let blocks = std::mem::take(&mut t.blocks);
            t.cells.push(Cell { blocks, span: 1, ..Default::default() });
        }
        if !t.cells.is_empty() {
            let cells = std::mem::take(&mut t.cells);
            t.rows.push(build_row(cells, &RowDef::default()));
        }
        if t.rows.is_empty() {
            return;
        }
        let table = t.finish();
        self.target().push(Block::Table(table));
    }

    fn finish(&mut self) -> Vec<Block> {
        self.ensure_level(0);
        let mut b = std::mem::take(&mut self.blocks);
        b.append(&mut self.deferred);
        b
    }

    fn push_inline(&mut self, i: Inline) {
        self.para.push(i);
    }
}

/// En rad av cellerna och raddefinitionen.
fn build_row(cells: Vec<Cell>, def: &RowDef) -> (Row, Vec<(i32, i32)>) {
    let mut out: Vec<(Cell, i32, i32)> = Vec::with_capacity(cells.len());
    let mut left = def.left;
    for (i, mut cell) in cells.into_iter().enumerate() {
        let d = def.cells.get(i).cloned().unwrap_or_else(|| CellDef { right: left.saturating_add(1440), ..Default::default() });
        let right = if d.right > left { d.right } else { left.saturating_add(1) };
        if d.hmerge == 2
            && let Some(last) = out.last_mut()
        {
            last.2 = right;
            left = right;
            continue;
        }
        cell.vmerge = d.vmerge;
        cell.valign = d.valign;
        cell.shading = shade(d.cbpat, d.cfpat, d.shading);
        cell.span = 1;
        out.push((cell, left, right));
        left = right;
    }
    let bounds = out.iter().map(|(_, l, r)| (*l, *r)).collect();
    let row = Row { cells: out.into_iter().map(|(c, _, _)| c).collect(), height: def.height, header: def.header };
    (row, bounds)
}

/// Bakgrundsfärg av mönsterfärg (`cfpat`) över bakgrund (`cbpat`) med täckning i hundradels procent.
fn shade(cb: Option<Rgb>, cf: Option<Rgb>, pct: u32) -> Option<Rgb> {
    match cf {
        Some(f) if pct > 0 => {
            let b = cb.unwrap_or(Rgb(255, 255, 255));
            let p = pct.min(10000) as i32;
            let mix = |b: u8, f: u8| (b as i32 + (f as i32 - b as i32) * p / 10000) as u8;
            Some(Rgb(mix(b.0, f.0), mix(b.1, f.1), mix(b.2, f.2)))
        }
        _ => cb,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum PictKind {
    #[default]
    Unknown,
    Png,
    Jpeg,
    Emf,
    Wmf,
    Dib,
    Gif,
}

#[derive(Default, Debug)]
struct PictBuild {
    kind: PictKind,
    data: Vec<u8>,
    half: Option<u8>,
    picw: i32,
    pich: i32,
    goalw: i32,
    goalh: i32,
    scalex: i32,
    scaley: i32,
    /// Bilden hör till en form (`\shp`), inte till texten.
    shape: bool,
}

#[derive(Default, Debug)]
struct ShapeBuild {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    sn: String,
    image: Option<Image>,
    /// Bilder ur former i en formgrupp (`\shpgrp`).
    children: Vec<Image>,
    text: Vec<Block>,
}

#[derive(Default, Debug)]
struct FieldBuild {
    instr: String,
    /// (berättelse, styckenummer, index i stycket) där resultatet börjar.
    mark: Option<(usize, u64, usize)>,
}

#[derive(Clone, Default, Debug)]
struct LevelBuild {
    nfc: i32,
    start: Option<u32>,
    text: String,
    numbers: String,
}

#[derive(Clone, Default, Debug)]
struct Style {
    chr: Chr,
    pap: Pap,
}

#[derive(Clone, Debug, Default)]
struct SectExtra {
    titlepg: bool,
    header_left: Vec<Block>,
    footer_left: Vec<Block>,
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    st: State,
    stack: Vec<State>,
    overflow: usize,
    star: bool,
    /// Tecken som ska hoppas över efter `\uN`.
    skip: usize,
    /// Byte som väntar på avkodning (`\'hh` och vanlig text).
    pend: Vec<u8>,
    high_surrogate: Option<u16>,

    default_enc: Enc,
    deff: Option<i32>,
    def_size: u16,
    plain: Chr,
    fonts: HashMap<i32, Font>,
    font_entry: (i32, i32, Option<i32>),
    font_name: String,
    colors: Vec<Option<Rgb>>,
    color: [Option<u8>; 3],
    styles: HashMap<i32, Style>,
    cstyles: HashMap<i32, Style>,
    /// Stilposten som läses: (teckenstil?, nummer); `None` för tabellstilar.
    style_entry: Option<(bool, i32)>,

    lists_by_id: HashMap<i32, Vec<ListLevel>>,
    cur_list: (i32, Vec<ListLevel>),
    cur_level: LevelBuild,
    overrides: HashMap<i32, i32>,
    cur_override: (i32, i32),
    ls_map: HashMap<i32, usize>,
    pn_map: Vec<((NumKind, String, u32, u8), usize)>,

    stories: Vec<Story>,
    coll: Vec<String>,
    fields: Vec<FieldBuild>,
    pict: Option<PictBuild>,
    shapes: Vec<ShapeBuild>,
    rowdef: [RowDef; 2],
    celldef: [CellDef; 2],
    border: BorderTarget,
    sect: Section,
    doc_sect: Section,
    sect_extra: SectExtra,
    metafiles: usize,
    doc: Doc,
}

fn on(p: Option<i32>) -> bool {
    p != Some(0)
}

/// Teckentabell för en Windows-kodsida.
fn codepage(cp: i32) -> Option<&'static Encoding> {
    use encoding_rs::*;
    Some(match cp {
        874 => WINDOWS_874,
        932 => SHIFT_JIS,
        936 => GBK,
        949 => EUC_KR,
        950 => BIG5,
        1250 => WINDOWS_1250,
        1251 => WINDOWS_1251,
        1252 => WINDOWS_1252,
        1253 => WINDOWS_1253,
        1254 => WINDOWS_1254,
        1255 => WINDOWS_1255,
        1256 => WINDOWS_1256,
        1257 => WINDOWS_1257,
        1258 => WINDOWS_1258,
        866 => IBM866,
        10000 => MACINTOSH,
        10007 => X_MAC_CYRILLIC,
        20866 => KOI8_R,
        21866 => KOI8_U,
        28591 => WINDOWS_1252,
        28592 => ISO_8859_2,
        28595 => ISO_8859_5,
        28597 => ISO_8859_7,
        28605 => ISO_8859_15,
        65001 => UTF_8,
        _ => return None,
    })
}

/// Teckentabell för `\fcharsetN`.
fn charset(cs: i32) -> Option<&'static Encoding> {
    codepage(match cs {
        0 => 1252,
        77 => 10000,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        _ => return None,
    })
}

/// Tecknet i typsnittet Symbol för byten `b`.
fn symbol_char(b: u8) -> char {
    const UPPER: &str = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
    const LOWER: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
    match b {
        b'A'..=b'Z' => UPPER.chars().nth((b - b'A') as usize).unwrap_or('?'),
        b'a'..=b'z' => LOWER.chars().nth((b - b'a') as usize).unwrap_or('?'),
        0x22 => '∀',
        0x24 => '∃',
        0x27 => '∋',
        0x2A => '∗',
        0x2D => '−',
        0x40 => '≅',
        0x5E => '⊥',
        0xA3 => '≤',
        0xA5 => '∞',
        0xA7 => '♣',
        0xA8 => '♦',
        0xA9 => '♥',
        0xAA => '♠',
        0xAB => '↔',
        0xAC => '←',
        0xAD => '↑',
        0xAE => '→',
        0xAF => '↓',
        0xB0 => '°',
        0xB1 => '±',
        0xB3 => '≥',
        0xB4 => '×',
        0xB6 => '∂',
        0xB7 => '•',
        0xB8 => '÷',
        0xB9 => '≠',
        0xBA => '≡',
        0xBB => '≈',
        0xBC => '…',
        0xC6 => '∅',
        0xC7 => '∩',
        0xC8 => '∪',
        0xCE => '∈',
        0xD0 => '∠',
        0xD1 => '∇',
        0xD6 => '√',
        0xD7 => '⋅',
        0xE0 => '◊',
        0xE5 => '∑',
        0xF2 => '∫',
        0x20..=0x7E => b as char,
        _ => char::from_u32(0xF000 + b as u32).unwrap_or('?'),
    }
}

/// Tecknet i typsnittet Wingdings för byten `b` (de vanliga punkttecknen).
fn wingdings_char(b: u8) -> char {
    match b {
        0x6C => '●',
        0x6E => '■',
        0x71 => '❑',
        0x75 => '◆',
        0x76 => '❖',
        0x77 => '⬥',
        0x9F => '•',
        0xA7 => '▪',
        0xA8 => '◻',
        0xD8 => '➢',
        0xFB => '✗',
        0xFC => '✓',
        0xE0 => '➔',
        _ => char::from_u32(0xF000 + b as u32).unwrap_or('?'),
    }
}

fn map_symbol(enc: Enc, c: char) -> char {
    let v = c as u32;
    let byte = if (0xF000..=0xF0FF).contains(&v) {
        (v - 0xF000) as u8
    } else if v < 0x100 {
        v as u8
    } else {
        return c;
    };
    match enc {
        Enc::Symbol => symbol_char(byte),
        Enc::Wingdings => wingdings_char(byte),
        Enc::Cp(_) | Enc::Oem(_) => c,
    }
}

fn decode(bytes: &[u8], enc: Enc) -> String {
    match enc {
        Enc::Cp(e) => {
            // Moderna program skriver ibland UTF-8 rakt i filen.
            if e == encoding_rs::WINDOWS_1252
                && bytes.iter().any(|&b| b >= 0x80)
                && let Ok(s) = std::str::from_utf8(bytes)
            {
                return s.to_owned();
            }
            e.decode_without_bom_handling(bytes).0.into_owned()
        }
        Enc::Oem(t) => bytes.iter().map(|&b| if b < 0x80 { b as char } else { t.chars().nth(b as usize - 0x80).unwrap_or('?') }).collect(),
        Enc::Symbol | Enc::Wingdings => bytes.iter().map(|&b| map_symbol(enc, b as char)).collect(),
    }
}

/// Rubriknivå ur ett formatmallsnamn ("heading 2", "Rubrik 2", "Überschrift 2" …).
fn heading_from_name(name: &str) -> Option<u8> {
    let low = name.trim().to_lowercase();
    for prefix in ["heading", "rubrik", "überschrift", "titre", "titolo", "encabezado", "título", "kop", "otsikko", "overskrift", "nagłówek", "заголовок"] {
        if let Some(rest) = low.strip_prefix(prefix) {
            let n: u8 = rest.trim().parse().ok()?;
            return (1..=9).contains(&n).then_some(n);
        }
    }
    None
}

/// Fältets instruktion: (namn i versaler, argument utan citattecken, med växlar som egna ord).
fn field_args(instr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = instr.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut s = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                s.push(c);
            }
            out.push(s);
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || c == '"' {
                    break;
                }
                s.push(c);
                chars.next();
            }
            out.push(s);
        }
        if out.len() > 64 {
            break;
        }
    }
    out
}

enum FieldAction {
    Link(String),
    Field(FieldKind),
    /// Text som ersätter ett tomt resultat (EQ-formler, TITLE, AUTHOR).
    Fallback(String),
    Keep,
}

/// Texten i en EQ-formel (`EQ \s\do5(1)`, `EQ \o\ad(\s\up 12(きもん),鬼門)`): växlarna och
/// parenteserna tas bort.
fn eq_text(instr: &str) -> String {
    let rest = instr.trim_start();
    let rest = rest.get(2..).unwrap_or("");
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                while chars.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    chars.next();
                }
                while chars.peek().is_some_and(|c| c.is_ascii_digit() || *c == ' ' || *c == '-') {
                    chars.next();
                }
            }
            '(' | ')' | ',' => {}
            _ => out.push(c),
        }
    }
    out.trim().to_owned()
}

fn field_action(instr: &str) -> FieldAction {
    let args = field_args(instr);
    let Some(name) = args.first() else { return FieldAction::Keep };
    match name.to_uppercase().as_str() {
        "HYPERLINK" => {
            let mut url = String::new();
            let mut anchor = String::new();
            let mut it = args.iter().skip(1);
            while let Some(a) = it.next() {
                if a.eq_ignore_ascii_case("\\l") {
                    anchor = it.next().cloned().unwrap_or_default();
                } else if a.starts_with('\\') {
                    // \o "tips", \t "mål", \m, \n: hoppa över ev. argument.
                    if matches!(a.to_lowercase().as_str(), "\\o" | "\\t") {
                        it.next();
                    }
                } else if url.is_empty() {
                    url = a.clone();
                }
            }
            let url = url.trim().to_owned();
            if !anchor.is_empty() {
                FieldAction::Link(format!("{url}#{anchor}"))
            } else if !url.is_empty() {
                FieldAction::Link(url)
            } else {
                FieldAction::Keep
            }
        }
        "EQ" => FieldAction::Fallback(eq_text(instr)),
        "PAGE" => FieldAction::Field(FieldKind::Page),
        "NUMPAGES" => FieldAction::Field(FieldKind::NumPages),
        "DATE" | "TIME" | "CREATEDATE" | "SAVEDATE" | "PRINTDATE" => FieldAction::Field(FieldKind::Date),
        _ => FieldAction::Keep,
    }
}

impl<'a> Parser<'a> {
    fn new(b: &'a [u8]) -> Self {
        Parser {
            b,
            i: 0,
            st: State::default(),
            stack: Vec::new(),
            overflow: 0,
            star: false,
            skip: 0,
            pend: Vec::new(),
            high_surrogate: None,
            default_enc: Enc::Cp(encoding_rs::WINDOWS_1252),
            deff: None,
            def_size: 24,
            plain: Chr::default(),
            fonts: HashMap::new(),
            font_entry: (0, 0, None),
            font_name: String::new(),
            colors: Vec::new(),
            color: [None; 3],
            styles: HashMap::new(),
            cstyles: HashMap::new(),
            style_entry: None,
            lists_by_id: HashMap::new(),
            cur_list: (0, Vec::new()),
            cur_level: LevelBuild::default(),
            overrides: HashMap::new(),
            cur_override: (0, 0),
            ls_map: HashMap::new(),
            pn_map: Vec::new(),
            stories: vec![Story::default()],
            coll: Vec::new(),
            fields: Vec::new(),
            pict: None,
            shapes: Vec::new(),
            rowdef: [RowDef::default(), RowDef::default()],
            celldef: [CellDef::default(), CellDef::default()],
            border: BorderTarget::None,
            sect: Section::default(),
            doc_sect: Section::default(),
            sect_extra: SectExtra::default(),
            metafiles: 0,
            doc: Doc::default(),
        }
    }

    fn story(&mut self) -> &mut Story {
        if self.stories.is_empty() {
            self.stories.push(Story::default());
        }
        let n = self.stories.len() - 1;
        &mut self.stories[n]
    }

    // -------------------------------------------------------------- läsning

    fn run(&mut self) {
        let n = self.b.len();
        while self.i < n {
            match self.b[self.i] {
                b'{' => {
                    self.flush();
                    self.i += 1;
                    self.open_group();
                }
                b'}' => {
                    self.flush();
                    self.i += 1;
                    self.close_group();
                }
                b'\\' => self.control(),
                _ => self.text_run(),
            }
        }
        self.flush();
        while !self.stack.is_empty() || self.overflow > 0 {
            self.close_group();
        }
    }

    fn text_run(&mut self) {
        let b = self.b;
        let start = self.i;
        let mut j = start;
        while j < b.len() && !matches!(b[j], b'{' | b'}' | b'\\') {
            j += 1;
        }
        self.i = j;
        let run = &b[start..j];
        match self.st.dest {
            Dest::Pict => {
                if let Some(p) = self.pict.as_mut() {
                    for &c in run {
                        let v = match c {
                            b'0'..=b'9' => c - b'0',
                            b'a'..=b'f' => c - b'a' + 10,
                            b'A'..=b'F' => c - b'A' + 10,
                            _ => continue,
                        };
                        match p.half.take() {
                            Some(h) => p.data.push(h << 4 | v),
                            None => p.half = Some(v),
                        }
                    }
                }
            }
            Dest::Skip | Dest::Info | Dest::ListTable | Dest::List | Dest::ListLevel | Dest::OverrideTable | Dest::Override | Dest::ShpInst | Dest::Sp | Dest::Props | Dest::Pn => {}
            _ => {
                for &c in run {
                    if c == b'\r' || c == b'\n' {
                        continue;
                    }
                    if self.skip > 0 {
                        self.skip -= 1;
                        continue;
                    }
                    self.star = false;
                    self.pend.push(c);
                }
            }
        }
    }

    fn control(&mut self) {
        let b = self.b;
        let n = b.len();
        let i = self.i + 1;
        let Some(&d) = b.get(i) else {
            self.i = n;
            return;
        };
        if !d.is_ascii_alphabetic() {
            self.i = i + 1;
            if d == b'\'' {
                let hex = |o: usize| b.get(o).and_then(|c| (*c as char).to_digit(16));
                let mut v = 0u32;
                let mut k = 0;
                while k < 2
                    && let Some(h) = hex(self.i + k)
                {
                    v = v * 16 + h;
                    k += 1;
                }
                self.i += k;
                if self.skip > 0 {
                    self.skip -= 1;
                } else if k > 0 && !matches!(self.st.dest, Dest::Skip | Dest::Pict) {
                    self.pend.push(v as u8);
                }
                return;
            }
            self.flush();
            if d == b'*' {
                self.star = true;
                return;
            }
            if self.skip > 0 {
                self.skip -= 1;
                return;
            }
            self.star = false;
            match d {
                b'\\' | b'{' | b'}' => self.emit(&(d as char).to_string()),
                b'~' => self.emit("\u{a0}"),
                b'_' => self.emit("\u{2011}"),
                b'\n' | b'\r' => self.word("par", None, false),
                b'\t' => self.word("tab", None, false),
                _ => {}
            }
            return;
        }
        let mut j = i;
        while j < n && b[j].is_ascii_alphabetic() && j - i < 32 {
            j += 1;
        }
        let word_end = j;
        while j < n && b[j].is_ascii_alphabetic() {
            j += 1;
        }
        let mut param: Option<i32> = None;
        let neg = j < n && b[j] == b'-' && b.get(j + 1).is_some_and(u8::is_ascii_digit);
        if neg {
            j += 1;
        }
        if j < n && b[j].is_ascii_digit() {
            let mut v: i64 = 0;
            while j < n && b[j].is_ascii_digit() {
                v = (v * 10 + (b[j] - b'0') as i64).min(i32::MAX as i64);
                j += 1;
            }
            param = Some(if neg { -(v as i32) } else { v as i32 });
        }
        if j < n && b[j] == b' ' {
            j += 1;
        }
        self.i = j;
        let word = std::str::from_utf8(&b[i..word_end]).unwrap_or("");
        if word == "bin" {
            self.flush();
            let len = (param.unwrap_or(0).max(0) as usize).min(n - self.i);
            if self.st.dest == Dest::Pict
                && let Some(p) = self.pict.as_mut()
            {
                p.data.extend_from_slice(&b[self.i..self.i + len]);
            }
            self.i += len;
            self.star = false;
            return;
        }
        self.flush();
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        let star = std::mem::take(&mut self.star);
        self.word(word, param, star);
    }

    /// Avkodar väntande byte och skickar texten vidare. Tvåbytestecken (`\'82\'a0`, `\'82a`) hålls
    /// ihop eftersom bufferten bara töms vid styrord och grupper.
    fn flush(&mut self) {
        if self.pend.is_empty() {
            return;
        }
        let enc = self.cur_enc();
        let bytes = std::mem::take(&mut self.pend);
        let s = decode(&bytes, enc);
        self.emit(&s);
    }

    fn font_enc(&self, f: Option<i32>) -> Enc {
        f.or(self.deff).and_then(|f| self.fonts.get(&f)).map_or(self.default_enc, |f| f.enc)
    }

    fn cur_enc(&self) -> Enc {
        match self.st.dest {
            Dest::FontTbl => {
                let (_, cs, cpg) = self.font_entry;
                self.charset_enc(cs, cpg)
            }
            _ => self.font_enc(self.st.chr.font),
        }
    }

    // -------------------------------------------------------------- grupper

    fn open_group(&mut self) {
        self.star = false;
        self.skip = 0;
        if self.stack.len() >= MAX_DEPTH {
            self.overflow += 1;
            return;
        }
        let mut child = self.st.clone();
        child.close = Close::None;
        child.upr = false;
        child.upr_child = false;
        if self.st.upr {
            child.dest = Dest::Skip;
            child.upr_child = true;
        }
        match self.st.dest {
            Dest::FontTbl if self.st.close != Close::FontEntry => child.close = Close::FontEntry,
            Dest::StyleSheet => {
                child.dest = Dest::StyleEntry;
                child.close = Close::StyleEntry;
                child.chr = self.plain.clone();
                child.pap = Pap::default();
                self.style_entry = Some((false, 0));
                self.coll.push(String::new());
            }
            _ => {}
        }
        let parent = std::mem::replace(&mut self.st, child);
        self.stack.push(parent);
    }

    fn close_group(&mut self) {
        self.skip = 0;
        self.star = false;
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        if self.stack.is_empty() {
            return;
        }
        // Sista stycket i filen (utan `\par`) får formatet från innan den yttersta gruppen stängs.
        if self.stack.len() == 1 && self.stories.len() == 1 && !self.story().para.is_empty() {
            let level = self.level();
            self.end_para(level);
        }
        // Berättelser avslutar sitt sista stycke med gruppens eget format.
        if matches!(self.st.close, Close::Note | Close::HdrFtr(_) | Close::ShapeText) && !self.story().para.is_empty() {
            let level = self.level();
            self.end_para(level);
        }
        let parent = self.stack.pop().unwrap_or_default();
        let child = std::mem::replace(&mut self.st, parent);
        match child.close {
            Close::None => {}
            Close::Coll(kind) => {
                let s = self.coll.pop().unwrap_or_default();
                self.finish_coll(kind, s, &child);
            }
            Close::FontEntry => self.commit_font(),
            Close::StyleEntry => {
                let name = self.coll.pop().unwrap_or_default();
                let name = name.trim().trim_end_matches(';').trim();
                if let Some((is_char, n)) = self.style_entry.take() {
                    let mut pap = child.pap.clone();
                    if pap.pp.heading.is_none() {
                        pap.pp.heading = heading_from_name(name);
                    }
                    let style = Style { chr: child.chr.clone(), pap };
                    if is_char {
                        self.cstyles.insert(n, style);
                    } else {
                        self.styles.insert(n, style);
                    }
                }
            }
            Close::List => {
                let (id, levels) = std::mem::take(&mut self.cur_list);
                if self.lists_by_id.len() < MAX_LISTS {
                    self.lists_by_id.insert(id, levels);
                }
            }
            Close::ListLevel => {
                let lb = std::mem::take(&mut self.cur_level);
                let enc = self.font_enc(child.chr.font);
                let lvl = self.cur_list.1.len();
                if lvl < 9 {
                    self.cur_list.1.push(level_def(&lb, enc, &child.pap.pp, lvl));
                }
            }
            Close::Override => {
                let (listid, ls) = self.cur_override;
                if self.overrides.len() < MAX_LISTS {
                    self.overrides.insert(ls, listid);
                }
            }
            Close::Note => {
                let mut story = self.stories.pop().unwrap_or_default();
                let blocks = story.finish();
                let idx = self.doc.notes.len();
                self.doc.notes.push(Note { endnote: story.endnote, blocks });
                if self.st.dest == Dest::Text {
                    let mut rp = self.cur_rp();
                    rp.superscript = false;
                    self.story().push_inline(Inline::NoteRef(idx, rp));
                    let s = self.story();
                    s.seal = s.para.len();
                }
            }
            Close::HdrFtr(kind) => {
                let mut story = self.stories.pop().unwrap_or_default();
                let blocks = story.finish();
                match kind {
                    HfKind::Header => self.sect.header = blocks,
                    HfKind::Footer => self.sect.footer = blocks,
                    HfKind::HeaderFirst => self.sect.first_header = Some(blocks),
                    HfKind::FooterFirst => self.sect.first_footer = Some(blocks),
                    HfKind::HeaderLeft => self.sect_extra.header_left = blocks,
                    HfKind::FooterLeft => self.sect_extra.footer_left = blocks,
                }
            }
            Close::Field => self.finish_field(),
            Close::Pict => {
                if let Some(p) = self.pict.take() {
                    let shape = p.shape;
                    if let Some(img) = self.finish_pict(p) {
                        if shape {
                            if let Some(s) = self.shapes.last_mut() {
                                s.image = Some(img);
                            }
                        } else if self.st.dest == Dest::Text {
                            self.story().push_inline(Inline::Image(img));
                        }
                    }
                }
            }
            Close::Pn => self.st.pap.pn = child.pap.pn.clone(),
            Close::Shape => {
                if let Some(mut s) = self.shapes.pop() {
                    let mut imgs = Vec::new();
                    if let Some(mut img) = s.image.take() {
                        // Formens storlek gäller om bilden saknar egen.
                        let (w, h) = (s.right.saturating_sub(s.left).min(31680), s.bottom.saturating_sub(s.top).min(31680));
                        if w > 0 && h > 0 {
                            img.width = w as u32;
                            img.height = h as u32;
                        }
                        imgs.push(img);
                    }
                    imgs.append(&mut s.children);
                    if self.st.dest == Dest::Text {
                        for img in imgs {
                            self.story().push_inline(Inline::Image(img));
                        }
                    } else if let Some(outer) = self.shapes.last_mut() {
                        outer.children.append(&mut imgs);
                    }
                    let mut text = std::mem::take(&mut s.text);
                    if let Some(outer) = self.shapes.last_mut() {
                        outer.text.append(&mut text);
                    } else {
                        self.story().deferred.append(&mut text);
                    }
                }
            }
            Close::ShapeText => {
                let mut story = self.stories.pop().unwrap_or_default();
                let mut blocks = story.finish();
                match self.shapes.last_mut() {
                    Some(s) => s.text.append(&mut blocks),
                    None => self.story().deferred.append(&mut blocks),
                }
            }
            Close::DefChp => {
                self.plain = child.chr.clone();
                if let Some(sz) = child.chr.rp.size {
                    self.def_size = sz;
                }
                self.plain.rp.size = None;
                self.st.chr = self.plain.clone();
            }
        }
    }

    fn finish_coll(&mut self, kind: Coll, s: String, child: &State) {
        match kind {
            Coll::LevelText => self.cur_level.text = s,
            Coll::LevelNumbers => self.cur_level.numbers = s,
            Coll::Title => self.doc.title = Some(s.trim().to_owned()).filter(|t| !t.is_empty()),
            Coll::Author => self.doc.author = Some(s.trim().to_owned()).filter(|t| !t.is_empty()),
            Coll::FldInst => {
                if let Some(f) = self.fields.last_mut()
                    && f.instr.len() < 4096
                {
                    f.instr.push_str(&s);
                }
            }
            Coll::Bookmark => {
                let name = s.trim();
                if self.st.dest == Dest::Text && !name.is_empty() && name != "_GoBack" {
                    self.story().push_inline(Inline::Bookmark(name.to_owned()));
                }
            }
            Coll::PnTxtA | Coll::PnTxtB => {
                let enc = self.font_enc(child.chr.font);
                let s: String = s.chars().map(|c| map_symbol(enc, c)).collect();
                if let Some(pn) = self.st.pap.pn.as_mut() {
                    if kind == Coll::PnTxtA {
                        pn.after = s;
                    } else {
                        pn.before = s;
                    }
                }
            }
            Coll::Sn => {
                if let Some(sh) = self.shapes.last_mut() {
                    sh.sn = s.trim().to_owned();
                }
            }
            Coll::Sv => {}
        }
    }

    /// Teckentabellen för ett typsnitt: `\cpgN` först, sedan `\fcharsetN`; ANSI och standard följer `\ansicpg`.
    fn charset_enc(&self, cs: i32, cpg: Option<i32>) -> Enc {
        cpg.and_then(cp_enc).or_else(|| if cs == 0 || cs == 1 { None } else { charset(cs).map(Enc::Cp) }).unwrap_or(self.default_enc)
    }

    fn commit_font(&mut self) {
        let name = std::mem::take(&mut self.font_name);
        let name = name.trim().trim_end_matches(';').trim().to_owned();
        if name.is_empty() {
            return;
        }
        let (num, cs, cpg) = self.font_entry;
        let low = name.to_lowercase();
        let enc = if low == "symbol" {
            Enc::Symbol
        } else if low.starts_with("wingdings") || low == "webdings" {
            Enc::Wingdings
        } else if cs == 2 {
            Enc::Symbol
        } else {
            self.charset_enc(cs, cpg)
        };
        if self.fonts.len() < 10_000 {
            self.fonts.insert(num, Font { name, enc });
        }
    }

    // -------------------------------------------------------------- text

    /// Text till den aktuella destinationen.
    fn emit(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        match self.st.dest {
            Dest::Text => {
                // `\'0d`/`\'0a` i texten är styckeslut (som LibreOffice läser dem).
                if !s.contains(['\r', '\n']) {
                    self.push_text(s);
                    return;
                }
                let s = s.replace("\r\n", "\n");
                let mut parts = s.split(['\r', '\n']).peekable();
                while let Some(part) = parts.next() {
                    self.push_text(part);
                    if parts.peek().is_some() {
                        let level = self.level();
                        self.end_para(level);
                    }
                }
            }
            Dest::Coll(_) | Dest::StyleEntry => {
                if let Some(c) = self.coll.last_mut()
                    && c.len() < 65536
                {
                    c.push_str(s);
                }
            }
            Dest::FontTbl => {
                for c in s.chars() {
                    if c == ';' {
                        self.commit_font();
                    } else if self.font_name.len() < 256 {
                        self.font_name.push(c);
                    }
                }
            }
            Dest::ColorTbl => {
                for _ in s.chars().filter(|&c| c == ';') {
                    let [r, g, b] = self.color;
                    let c = if r.is_some() || g.is_some() || b.is_some() { Some(Rgb(r.unwrap_or(0), g.unwrap_or(0), b.unwrap_or(0))) } else { None };
                    if self.colors.len() < 65536 {
                        self.colors.push(c);
                    }
                    self.color = [None; 3];
                }
            }
            _ => {}
        }
    }

    fn cur_rp(&self) -> RunProps {
        let c = &self.st.chr;
        let mut rp = c.rp.clone();
        rp.font = None;
        let f = c.font.or(self.deff);
        if let Some(f) = f
            && Some(f) != self.deff
            && let Some(font) = self.fonts.get(&f)
            && !matches!(font.enc, Enc::Symbol | Enc::Wingdings)
            && !font.name.is_empty()
        {
            rp.font = Some(font.name.clone());
        }
        if rp.size == Some(self.def_size) {
            rp.size = None;
        }
        rp
    }

    fn push_text(&mut self, s: &str) {
        // Dold text (`\v`) visas inte, som i Word (dokumentläget kan inte dölja text).
        if self.st.chr.rp.hidden {
            return;
        }
        let enc = self.font_enc(self.st.chr.font);
        let rp = self.cur_rp();
        let symbolic = matches!(enc, Enc::Symbol | Enc::Wingdings);
        let mut buf = String::with_capacity(s.len());
        let flush_buf = |buf: &mut String, story: &mut Story| {
            if buf.is_empty() {
                return;
            }
            let at = story.para.len();
            if at > story.seal
                && let Some(Inline::Text(t, p)) = story.para.last_mut()
                && *p == rp
            {
                t.push_str(buf);
                buf.clear();
                return;
            }
            story.para.push(Inline::Text(std::mem::take(buf), rp.clone()));
        };
        let n = self.stories.len() - 1;
        let story = &mut self.stories[n];
        for c in s.chars() {
            match c {
                '\t' => {
                    flush_buf(&mut buf, story);
                    story.para.push(Inline::Tab(rp.clone()));
                }
                '\u{0}'..='\u{1F}' | '\u{7F}' => {}
                _ => buf.push(if symbolic { map_symbol(enc, c) } else { c }),
            }
        }
        flush_buf(&mut buf, story);
    }

    fn push_special(&mut self, i: Inline) {
        if self.st.dest == Dest::Text {
            self.story().push_inline(i);
        }
    }

    // -------------------------------------------------------------- stycken och tabeller

    fn level(&self) -> usize {
        let p = &self.st.pap;
        (if p.intbl { p.itap.max(1) } else { p.itap }).min(32) as usize
    }

    fn para_props(&mut self) -> ParaProps {
        let pap = self.st.pap.clone();
        let mut pp = pap.pp;
        pp.line = match (pap.sl, pap.slmult) {
            (0, _) => None,
            (v, true) => Some(LineSpacing::Auto(v.unsigned_abs())),
            (v, false) if v < 0 => Some(LineSpacing::Exact(v.unsigned_abs())),
            (v, false) => Some(LineSpacing::AtLeast(v as u32)),
        };
        pp.shading = shade(pap.cbpat, pap.cfpat, pap.shading);
        pp.list = None;
        if let Some(ls) = pap.ls {
            if let Some(i) = self.list_index(ls) {
                pp.list = Some((i, pap.ilvl.min(8)));
            }
        } else if let Some(pn) = &pap.pn {
            pp.list = self.pn_list(pn).map(|i| (i, pn.level.min(8)));
        }
        pp
    }

    fn list_index(&mut self, ls: i32) -> Option<usize> {
        if let Some(&i) = self.ls_map.get(&ls) {
            return Some(i);
        }
        if self.doc.lists.len() >= MAX_LISTS {
            return None;
        }
        let listid = self.overrides.get(&ls).copied()?;
        let levels = self.lists_by_id.get(&listid)?.clone();
        self.doc.lists.push(ListDef { levels });
        let i = self.doc.lists.len() - 1;
        self.ls_map.insert(ls, i);
        Some(i)
    }

    fn pn_list(&mut self, pn: &PnDef) -> Option<usize> {
        if pn.cont {
            return None;
        }
        let kind = pn.kind?;
        let enc = self.font_enc(pn.font);
        let text = if kind == NumKind::Bullet {
            let t: String = pn.before.chars().map(|c| map_symbol(enc, c)).collect();
            if t.trim().is_empty() { "•".to_owned() } else { t.trim().to_owned() }
        } else {
            format!("{}%{}{}", pn.before, pn.level + 1, pn.after)
        };
        let key = (kind, text.clone(), pn.start.max(1), pn.level);
        if let Some((_, i)) = self.pn_map.iter().find(|(k, _)| *k == key) {
            return Some(*i);
        }
        if self.doc.lists.len() >= MAX_LISTS {
            return None;
        }
        let mut levels: Vec<ListLevel> = (0..9).map(|l| default_level(l as usize)).collect();
        levels[pn.level.min(8) as usize] = ListLevel { kind, text, start: pn.start.max(1), indent: 720 * (pn.level as i32 + 1), hanging: 360 };
        self.doc.lists.push(ListDef { levels });
        let i = self.doc.lists.len() - 1;
        self.pn_map.push((key, i));
        Some(i)
    }

    fn end_para(&mut self, level: usize) {
        let mut props = self.para_props();
        let empty_mark = self.story().para.is_empty();
        if empty_mark {
            props.mark = self.cur_rp();
        }
        let story = self.story();
        let content = std::mem::take(&mut story.para);
        story.seal = 0;
        story.serial += 1;
        story.ensure_level(level);
        story.target().push(Block::Para(Para { props, content }));
        if !story.deferred.is_empty() {
            let mut d = std::mem::take(&mut story.deferred);
            story.target().append(&mut d);
        }
    }

    fn end_cell(&mut self, level: usize) {
        let level = level.max(1);
        self.end_para(level);
        let story = self.story();
        if let Some(t) = story.tables.get_mut(level - 1) {
            let blocks = std::mem::take(&mut t.blocks);
            t.cells.push(Cell { blocks, span: 1, ..Default::default() });
        }
    }

    fn end_row(&mut self, level: usize, nested: bool) {
        let level = level.max(1);
        if !self.story().para.is_empty() {
            self.end_cell(level);
        }
        let def = self.rowdef[usize::from(nested)].clone();
        let story = self.story();
        if story.tables.len() < level {
            return;
        }
        story.ensure_level(level);
        let Some(t) = story.tables.last_mut() else { return };
        if !t.blocks.is_empty() {
            let blocks = std::mem::take(&mut t.blocks);
            t.cells.push(Cell { blocks, span: 1, ..Default::default() });
        }
        let cells = std::mem::take(&mut t.cells);
        if cells.is_empty() {
            return;
        }
        if t.rows.is_empty() {
            t.left = def.left;
            t.align = def.align;
        }
        t.borders |= def.borders || def.cells.iter().any(|c| c.borders);
        t.rows.push(build_row(cells, &def));
    }

    fn end_section(&mut self) {
        if self.stories.len() != 1 {
            return;
        }
        if !self.story().para.is_empty() {
            let level = self.level();
            self.end_para(level);
        }
        let story = self.story();
        story.ensure_level(0);
        let s = self.section_snapshot();
        self.story().blocks.push(Block::Section(s));
    }

    fn section_snapshot(&self) -> Section {
        let mut s = self.sect.clone();
        if !self.sect_extra.titlepg {
            s.first_header = None;
            s.first_footer = None;
        }
        if s.header.is_empty() {
            s.header = self.sect_extra.header_left.clone();
        }
        if s.footer.is_empty() {
            s.footer = self.sect_extra.footer_left.clone();
        }
        s
    }

    // -------------------------------------------------------------- fält och bilder

    fn finish_field(&mut self) {
        let Some(f) = self.fields.pop() else { return };
        let mut action = field_action(&f.instr);
        if let FieldAction::Keep = action {
            match field_args(&f.instr).first().map(|a| a.to_uppercase()).as_deref() {
                Some("TITLE") => action = FieldAction::Fallback(self.doc.title.clone().unwrap_or_default()),
                Some("AUTHOR") => action = FieldAction::Fallback(self.doc.author.clone().unwrap_or_default()),
                _ => {}
            }
        }
        // Utan resultat (eller utan `\fldrslt`): ersättningstexten där fältet står.
        let empty = match f.mark {
            None => true,
            Some((si, serial, at)) => si + 1 == self.stories.len() && self.story().serial == serial && at >= self.story().para.len(),
        };
        if empty {
            if let FieldAction::Fallback(t) = &action
                && !t.is_empty()
                && self.st.dest == Dest::Text
            {
                let t = t.clone();
                self.push_text(&t);
            }
            return;
        }
        let Some((si, serial, at)) = f.mark else { return };
        if si + 1 != self.stories.len() {
            return;
        }
        let story = self.story();
        if story.serial != serial || at > story.para.len() {
            return;
        }
        let content: Vec<Inline> = story.para.drain(at..).collect();
        match action {
            FieldAction::Link(target) if !content.is_empty() => {
                // Inga länkar i länkar: en inre länk blir bara sitt innehåll.
                let mut flat = Vec::with_capacity(content.len());
                for i in content {
                    match i {
                        Inline::Link { content, .. } => flat.extend(content),
                        other => flat.push(other),
                    }
                }
                story.para.push(Inline::Link { target, content: flat });
            }
            FieldAction::Field(kind) => {
                let text = Para { props: ParaProps::default(), content: content.clone() }.plain();
                let rp = content.iter().find_map(|i| if let Inline::Text(_, rp) = i { Some(rp.clone()) } else { None }).unwrap_or_default();
                story.para.push(Inline::Field(kind, text.trim().to_owned(), rp));
            }
            _ => story.para.extend(content),
        }
        story.seal = story.para.len();
    }

    fn finish_pict(&mut self, p: PictBuild) -> Option<Image> {
        if p.data.is_empty() {
            return None;
        }
        let metafile = matches!(p.kind, PictKind::Emf | PictKind::Wmf) && !p.data.starts_with(b"\x89PNG") && !p.data.starts_with(&[0xFF, 0xD8, 0xFF]) && !p.data.starts_with(b"GIF8");
        // Naturlig storlek i twips: bitmappar i bildpunkter (96 dpi), metafiler i 0,01 mm.
        let natural = |v: i32| -> u32 {
            let v = v.max(0) as u64;
            (if metafile { v * 1440 / 2540 } else { v * 15 }).min(31680) as u32
        };
        let (mut w, mut h) = (if p.goalw > 0 { p.goalw as u32 } else { natural(p.picw) }, if p.goalh > 0 { p.goalh as u32 } else { natural(p.pich) });
        // Innehållet avgör när det är en vanlig bildfil (en del program skriver PNG under `\wmetafile`).
        let kind = if p.data.starts_with(b"\x89PNG") {
            PictKind::Png
        } else if p.data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            PictKind::Jpeg
        } else if p.data.starts_with(b"GIF8") {
            PictKind::Gif
        } else {
            p.kind
        };
        let (data, ext): (Vec<u8>, &'static str) = match kind {
            PictKind::Gif => (p.data, "gif"),
            PictKind::Png => (p.data, "png"),
            PictKind::Jpeg => (p.data, "jpeg"),
            PictKind::Dib => (super::pict::dib_to_png(&p.data)?, "png"),
            PictKind::Emf | PictKind::Wmf => {
                if self.metafiles >= MAX_METAFILES {
                    return None;
                }
                self.metafiles += 1;
                if w == 0 || h == 0 {
                    w = 1440;
                    h = 1440;
                }
                let sx = if p.scalex > 0 { p.scalex as u32 } else { 100 };
                let sy = if p.scaley > 0 { p.scaley as u32 } else { 100 };
                let (dw, dh) = ((w as u64 * sx as u64 / 100).clamp(15, 31680) as u32, (h as u64 * sy as u64 / 100).clamp(15, 31680) as u32);
                (super::pict::metafile_to_png(&p.data, dw, dh)?, "png")
            }
            PictKind::Unknown => return None,
        };
        if w == 0 || h == 0 {
            let (pw, ph) = super::pict::pixel_size(&data)?;
            w = pw.saturating_mul(15);
            h = ph.saturating_mul(15);
        }
        let sx = if p.scalex > 0 { p.scalex as u32 } else { 100 };
        let sy = if p.scaley > 0 { p.scaley as u32 } else { 100 };
        let w = (w as u64 * sx as u64 / 100).clamp(15, 31680) as u32;
        let h = (h as u64 * sy as u64 / 100).clamp(15, 31680) as u32;
        Some(Image { data, ext, width: w, height: h, alt: None })
    }

    // -------------------------------------------------------------- styrord

    /// Byter destination. En grupp kan bara äga en avslutande åtgärd: har den redan en (trasig fil,
    /// t.ex. `{\footnote\header …}`) hoppas resten av gruppen över och `false` ges.
    fn set_dest(&mut self, d: Dest, c: Close) -> bool {
        if c != Close::None && self.st.close != Close::None {
            self.st.dest = Dest::Skip;
            return false;
        }
        self.st.dest = d;
        if c != Close::None {
            self.st.close = c;
        }
        true
    }

    fn open_coll(&mut self, kind: Coll) {
        if self.set_dest(Dest::Coll(kind), Close::Coll(kind)) {
            self.coll.push(String::new());
        }
    }

    /// Ny berättelse (fotnot, sidhuvud, textruta) med eget styckeformat.
    fn open_story(&mut self, c: Close) {
        if self.set_dest(Dest::Text, c) {
            self.stories.push(Story::default());
            self.st.pap = Pap::default();
        }
    }

    /// Destinationer. `true` om ordet var en.
    fn destination(&mut self, w: &str, star: bool) -> bool {
        let dest = self.st.dest;
        let text = dest == Dest::Text;
        match w {
            "fonttbl" => {
                self.set_dest(Dest::FontTbl, Close::None);
            }
            "colortbl" => {
                self.color = [None; 3];
                self.set_dest(Dest::ColorTbl, Close::None);
            }
            "stylesheet" => {
                self.set_dest(Dest::StyleSheet, Close::None);
            }
            "info" => {
                self.set_dest(Dest::Info, Close::None);
            }
            "title" if dest == Dest::Info => self.open_coll(Coll::Title),
            "author" if dest == Dest::Info => self.open_coll(Coll::Author),
            "listtable" => {
                self.set_dest(Dest::ListTable, Close::None);
            }
            "list" if dest == Dest::ListTable => {
                if self.set_dest(Dest::List, Close::List) {
                    self.cur_list = (0, Vec::new());
                }
            }
            "listlevel" if dest == Dest::List => {
                if self.set_dest(Dest::ListLevel, Close::ListLevel) {
                    self.cur_level = LevelBuild::default();
                    self.st.pap = Pap::default();
                    self.st.chr = Chr::default();
                }
            }
            "leveltext" if dest == Dest::ListLevel => self.open_coll(Coll::LevelText),
            "levelnumbers" if dest == Dest::ListLevel => self.open_coll(Coll::LevelNumbers),
            "listoverridetable" => {
                self.set_dest(Dest::OverrideTable, Close::None);
            }
            "listoverride" if dest == Dest::OverrideTable => {
                if self.set_dest(Dest::Override, Close::Override) {
                    self.cur_override = (0, 0);
                }
            }
            "footnote" if text => self.open_story(Close::Note),
            "header" | "headerr" | "headerl" | "headerf" | "footer" | "footerr" | "footerl" | "footerf" if text => {
                if self.stories.len() != 1 {
                    self.set_dest(Dest::Skip, Close::None);
                    return true;
                }
                let kind = match w {
                    "header" | "headerr" => HfKind::Header,
                    "headerl" => HfKind::HeaderLeft,
                    "headerf" => HfKind::HeaderFirst,
                    "footer" | "footerr" => HfKind::Footer,
                    "footerl" => HfKind::FooterLeft,
                    _ => HfKind::FooterFirst,
                };
                self.open_story(Close::HdrFtr(kind));
            }
            "field" if text => {
                if self.fields.len() < 64 && self.set_dest(Dest::Text, Close::Field) {
                    self.fields.push(FieldBuild::default());
                }
            }
            "fldinst" => {
                if text && !self.fields.is_empty() {
                    self.open_coll(Coll::FldInst);
                } else if !matches!(dest, Dest::Coll(_)) {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "fldrslt" => {
                if text && let Some(f) = self.fields.last_mut() {
                    let si = self.stories.len() - 1;
                    let story = &mut self.stories[si];
                    f.mark = Some((si, story.serial, story.para.len()));
                    story.seal = story.para.len();
                }
            }
            "pict" => {
                let shape = dest == Dest::Coll(Coll::Sv) && self.shapes.last().is_some_and(|s| s.sn == "pib");
                if text || shape {
                    if self.set_dest(Dest::Pict, Close::Pict) {
                        self.pict = Some(PictBuild { shape, ..Default::default() });
                    }
                } else {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "shppict" | "object" | "result" | "ud" => {}
            "upr" => self.st.upr = true,
            "shp" | "shpgrp" if text || dest == Dest::ShpInst => {
                if self.shapes.len() < 32 {
                    if self.set_dest(Dest::Text, Close::Shape) {
                        self.shapes.push(ShapeBuild::default());
                    }
                } else {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "shpinst" => {
                if (text || dest == Dest::ShpInst) && !self.shapes.is_empty() {
                    self.set_dest(Dest::ShpInst, Close::None);
                } else {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            // Word 6/95-ritobjekt: bara textrutornas text tas med.
            "do" if text => {
                if self.shapes.len() < 32 && self.set_dest(Dest::ShpInst, Close::Shape) {
                    self.shapes.push(ShapeBuild::default());
                } else {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "dptxbxtext" if dest == Dest::ShpInst => self.open_story(Close::ShapeText),
            "sp" if dest == Dest::ShpInst => {
                self.set_dest(Dest::Sp, Close::None);
            }
            "sn" if dest == Dest::Sp => self.open_coll(Coll::Sn),
            "sv" if dest == Dest::Sp => self.open_coll(Coll::Sv),
            "shptxt" => {
                if dest == Dest::ShpInst {
                    self.open_story(Close::ShapeText);
                } else {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "shprslt" => {
                // Reservbilden behövs bara när formen inte gav något själv.
                if self.shapes.last().is_some_and(|s| s.image.is_some() || !s.children.is_empty() || !s.text.is_empty()) || !text {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "bkmkstart" => {
                if text {
                    self.open_coll(Coll::Bookmark);
                } else {
                    self.set_dest(Dest::Skip, Close::None);
                }
            }
            "pn" if text => {
                if self.set_dest(Dest::Pn, Close::Pn) {
                    self.st.pap.pn = Some(PnDef { start: 1, ..Default::default() });
                }
            }
            "pntxta" if dest == Dest::Pn => self.open_coll(Coll::PnTxtA),
            "pntxtb" if dest == Dest::Pn => self.open_coll(Coll::PnTxtB),
            "defchp" => {
                if self.set_dest(Dest::Props, Close::DefChp) {
                    self.st.chr = Chr::default();
                }
            }
            "defpap" => {
                self.set_dest(Dest::Props, Close::None);
            }
            "nesttableprops" => self.st.nest = true,
            "cs" | "ds" | "ts" if dest == Dest::StyleEntry => {
                if w == "cs" {
                    self.style_entry = Some((true, 0));
                } else {
                    self.style_entry = None;
                }
                return false;
            }
            "nonesttables" | "nonshppict" | "pntext" | "listtext" | "annotation" | "atnid" | "atnauthor" | "atndate" | "atnicn" | "atnref" | "atntime" | "atrfstart" | "atrfend" | "bkmkend" | "buptim" | "comment" | "creatim" | "doccomm" | "docvar" | "falt" | "fchars" | "lchars" | "filetbl" | "ftncn" | "ftnsep" | "ftnsepc" | "aftncn" | "aftnsep" | "aftnsepc" | "generator" | "keywords" | "listname" | "listpicture" | "lfolevel" | "nextfile" | "objclass" | "objdata" | "objname" | "objtime" | "operator" | "pgdsctbl" | "printim" | "private" | "pxe" | "revtbl" | "revtim" | "rsidtbl" | "rxe" | "subject" | "tc" | "tcn" | "template" | "txe" | "userprops" | "xe" | "xmlnstbl" | "latentstyles" | "datastore" | "themedata" | "colorschememapping" | "mmathPr" | "panose" | "fname" | "hlinkbase" | "company" | "category" | "manager" | "background" | "formfield" | "datafield" | "blipuid" | "picprop" | "macpict" | "pmmetafile" => {
                self.set_dest(Dest::Skip, Close::None);
            }
            _ => {
                let _ = star;
                return false;
            }
        }
        true
    }

    fn word(&mut self, w: &str, p: Option<i32>, star: bool) {
        let dest = self.st.dest;
        if dest == Dest::Skip {
            if w == "ud"
                && self.st.upr_child
                && let Some(parent) = self.stack.last()
            {
                self.st.dest = parent.dest;
                self.st.upr_child = false;
            }
            return;
        }
        if self.destination(w, star) {
            return;
        }
        if star && !matches!(w, "cs" | "ds" | "ts") {
            // Okänd destination: hoppa över hela gruppen.
            self.set_dest(Dest::Skip, Close::None);
            return;
        }
        let v = p.unwrap_or(0);
        match dest {
            Dest::Pict => {
                if let Some(pb) = self.pict.as_mut() {
                    match w {
                        "pngblip" => pb.kind = PictKind::Png,
                        "jpegblip" => pb.kind = PictKind::Jpeg,
                        "emfblip" => pb.kind = PictKind::Emf,
                        "wmetafile" => pb.kind = PictKind::Wmf,
                        "dibitmap" => pb.kind = PictKind::Dib,
                        "picw" => pb.picw = v,
                        "pich" => pb.pich = v,
                        "picwgoal" => pb.goalw = v,
                        "pichgoal" => pb.goalh = v,
                        "picscalex" => pb.scalex = v,
                        "picscaley" => pb.scaley = v,
                        _ => {}
                    }
                }
                return;
            }
            Dest::FontTbl => {
                match w {
                    "f" => {
                        if !self.font_name.trim().is_empty() {
                            self.commit_font();
                        }
                        self.font_name.clear();
                        self.font_entry = (v, 0, None);
                    }
                    "fcharset" => self.font_entry.1 = v,
                    "cpg" => self.font_entry.2 = Some(v),
                    _ => {}
                }
                return;
            }
            Dest::ColorTbl => {
                let c = v.clamp(0, 255) as u8;
                match w {
                    "red" => self.color[0] = Some(c),
                    "green" => self.color[1] = Some(c),
                    "blue" => self.color[2] = Some(c),
                    _ => {}
                }
                return;
            }
            Dest::List => {
                if w == "listid" {
                    self.cur_list.0 = v;
                }
                return;
            }
            Dest::Override => {
                match w {
                    "listid" => self.cur_override.0 = v,
                    "ls" => self.cur_override.1 = v,
                    _ => {}
                }
                return;
            }
            Dest::ListLevel => match w {
                "levelnfc" | "levelnfcn" => {
                    self.cur_level.nfc = v;
                    return;
                }
                "levelstartat" => {
                    self.cur_level.start = Some(v.max(0) as u32);
                    return;
                }
                _ => {}
            },
            Dest::StyleEntry => match w {
                "s" => {
                    self.style_entry = Some((false, v));
                    return;
                }
                "cs" => {
                    if let Some(e) = self.style_entry.as_mut() {
                        *e = (true, v);
                    }
                    return;
                }
                "ds" | "ts" => {
                    self.style_entry = None;
                    return;
                }
                _ => {}
            },
            Dest::Pn => {
                if let Some(pn) = self.st.pap.pn.as_mut() {
                    match w {
                        "pnlvlblt" => pn.kind = Some(NumKind::Bullet),
                        "pnlvlbody" => {
                            pn.level = 0;
                            pn.kind.get_or_insert(NumKind::Decimal);
                        }
                        "pnlvlcont" => pn.cont = true,
                        "pnlvl" => {
                            pn.level = v.saturating_sub(1).clamp(0, 8) as u8;
                            pn.kind.get_or_insert(NumKind::Decimal);
                        }
                        "pndec" => pn.kind = Some(NumKind::Decimal),
                        "pnucltr" => pn.kind = Some(NumKind::UpperLetter),
                        "pnlcltr" => pn.kind = Some(NumKind::LowerLetter),
                        "pnucrm" => pn.kind = Some(NumKind::UpperRoman),
                        "pnlcrm" => pn.kind = Some(NumKind::LowerRoman),
                        "pnstart" => pn.start = v.max(0) as u32,
                        "pnf" => pn.font = Some(v),
                        _ => {}
                    }
                }
                return;
            }
            Dest::ShpInst => {
                let v = v.clamp(-63360, 63360);
                if let Some(s) = self.shapes.last_mut() {
                    match w {
                        "shpleft" => s.left = v,
                        "shpright" => s.right = v,
                        "shptop" => s.top = v,
                        "shpbottom" => s.bottom = v,
                        _ => {}
                    }
                }
                return;
            }
            Dest::Info | Dest::ListTable | Dest::OverrideTable | Dest::Sp => {
                return;
            }
            _ => {}
        }
        self.props(w, p);
    }

    /// Tecken-, stycke-, tabell-, avsnitts- och dokumentformat samt specialtecken.
    fn props(&mut self, w: &str, p: Option<i32>) {
        let v = p.unwrap_or(0);
        // Mått i twips hålls inom rimliga gränser (inga spill i räkningen sedan).
        let tw = v.clamp(-63360, 63360);
        let text = self.st.dest == Dest::Text;
        let nest = usize::from(self.st.nest);
        let color = |s: &Self, n: i32| if n <= 0 { None } else { s.colors.get(n as usize).copied().flatten() };
        match w {
            // ---- tecken
            "plain" => self.st.chr = self.plain.clone(),
            "b" => self.st.chr.rp.bold = on(p),
            "i" => self.st.chr.rp.italic = on(p),
            "ul" => {
                self.st.chr.rp.underline = on(p);
                self.st.chr.rp.double_underline = false;
            }
            "ulnone" => {
                self.st.chr.rp.underline = false;
                self.st.chr.rp.double_underline = false;
            }
            "uld" | "uldash" | "uldashd" | "uldashdd" | "ulhwave" | "ulth" | "ulw" | "ulwave" | "ulldash" | "ulthd" | "ulthdash" | "ulthdashd" | "ulthdashdd" | "ulthldash" | "ululdbwave" => {
                self.st.chr.rp.underline = on(p);
                self.st.chr.rp.double_underline = false;
            }
            "uldb" => {
                self.st.chr.rp.double_underline = on(p);
                self.st.chr.rp.underline = on(p);
            }
            // Spårade borttagningar visas överstrukna (som Word med markeringar).
            "strike" | "striked" | "deleted" => self.st.chr.rp.strike = on(p),
            "super" => {
                self.st.chr.rp.superscript = on(p);
                self.st.chr.rp.subscript = false;
            }
            "sub" => {
                self.st.chr.rp.subscript = on(p);
                self.st.chr.rp.superscript = false;
            }
            "nosupersub" => {
                self.st.chr.rp.superscript = false;
                self.st.chr.rp.subscript = false;
            }
            "up" => {
                self.st.chr.rp.superscript = v > 0;
                self.st.chr.rp.subscript = false;
            }
            "dn" => {
                self.st.chr.rp.subscript = v > 0;
                self.st.chr.rp.superscript = false;
            }
            "scaps" => self.st.chr.rp.small_caps = on(p),
            "caps" => self.st.chr.rp.caps = on(p),
            "v" => self.st.chr.rp.hidden = on(p),
            "f" => self.st.chr.font = Some(v),
            "fs" => self.st.chr.rp.size = Some(v.clamp(2, 3276) as u16),
            "cf" => self.st.chr.rp.color = color(self, v),
            "highlight" | "chcbpat" | "cb" => self.st.chr.rp.highlight = color(self, v),
            "cs" if text => {
                if let Some(s) = self.cstyles.get(&v) {
                    let chr = s.chr.clone();
                    merge_chr(&mut self.st.chr, &chr);
                }
            }
            // ---- stycken
            "pard" => {
                self.st.pap = Pap::default();
            }
            "s" if text => {
                if let Some(s) = self.styles.get(&v) {
                    let (intbl, itap) = (self.st.pap.intbl, self.st.pap.itap);
                    let chr = s.chr.clone();
                    self.st.pap = Pap { intbl, itap, pn: self.st.pap.pn.take(), ..s.pap.clone() };
                    merge_chr(&mut self.st.chr, &chr);
                }
            }
            "ql" => self.st.pap.pp.align = Align::Left,
            "qc" => self.st.pap.pp.align = Align::Center,
            "qr" => self.st.pap.pp.align = Align::Right,
            "qj" | "qd" => self.st.pap.pp.align = Align::Justify,
            "li" | "lin" => self.st.pap.pp.indent_left = tw,
            "ri" | "rin" => self.st.pap.pp.indent_right = tw,
            "fi" => self.st.pap.pp.first_line = tw,
            "sb" => self.st.pap.pp.space_before = (tw > 0).then_some(tw as u32),
            "sa" => self.st.pap.pp.space_after = (tw > 0).then_some(tw as u32),
            "sl" => self.st.pap.sl = tw,
            "slmult" => self.st.pap.slmult = on(p),
            "keepn" => self.st.pap.pp.keep_next = on(p),
            "keep" => self.st.pap.pp.keep_lines = on(p),
            "pagebb" => self.st.pap.pp.page_break_before = on(p),
            "intbl" => self.st.pap.intbl = on(p),
            "itap" => self.st.pap.itap = v.clamp(0, 32) as u32,
            "ls" => self.st.pap.ls = Some(v),
            "ilvl" => self.st.pap.ilvl = v.clamp(0, 8) as u8,
            "outlinelevel" => self.st.pap.pp.heading = (0..9).contains(&v).then_some(v as u8 + 1),
            "tqr" => self.st.pap.tab_kind = TabKind::Right,
            "tqc" => self.st.pap.tab_kind = TabKind::Center,
            "tqdec" => self.st.pap.tab_kind = TabKind::Decimal,
            "tldot" | "tlmdot" => self.st.pap.tab_leader = TabLeader::Dot,
            "tlhyph" => self.st.pap.tab_leader = TabLeader::Hyphen,
            "tlul" | "tlth" => self.st.pap.tab_leader = TabLeader::Underscore,
            "tleq" => self.st.pap.tab_leader = TabLeader::None,
            "tx" | "tb" => {
                let pap = &mut self.st.pap;
                if w == "tx" && pap.pp.tabs.len() < 64 {
                    pap.pp.tabs.push(TabStop { pos: tw, kind: pap.tab_kind, leader: pap.tab_leader });
                }
                pap.tab_kind = TabKind::Left;
                pap.tab_leader = TabLeader::None;
            }
            "cbpat" => self.st.pap.cbpat = color(self, v),
            "cfpat" => self.st.pap.cfpat = color(self, v),
            "shading" => self.st.pap.shading = v.clamp(0, 10000) as u32,
            // ---- ramar
            "brdrt" | "brdrb" | "brdrl" | "brdrr" | "box" => self.border = BorderTarget::Para,
            "clbrdrt" | "clbrdrb" | "clbrdrl" | "clbrdrr" => self.border = BorderTarget::Cell,
            "trbrdrt" | "trbrdrb" | "trbrdrl" | "trbrdrr" | "trbrdrh" | "trbrdrv" => self.border = BorderTarget::Row,
            "brdrnone" | "brdrtbl" | "brdrnil" => {}
            "brdrw" => {
                if self.border == BorderTarget::Para
                    && let Some(b) = self.st.pap.pp.border.as_mut()
                {
                    b.width = (v.clamp(0, 10000) * 2 / 5).clamp(2, 96) as u16;
                }
            }
            "brdrcf" => {
                let c = color(self, v);
                if self.border == BorderTarget::Para
                    && let Some(b) = self.st.pap.pp.border.as_mut()
                {
                    b.color = c;
                }
            }
            _ if w.starts_with("brdr") && !matches!(w, "brdrsp" | "brdrbtw" | "brdrbar") => {
                match self.border {
                    BorderTarget::Para => {
                        let b = self.st.pap.pp.border.get_or_insert(Border { width: 4, color: None, double: false });
                        b.double = w == "brdrdb";
                    }
                    BorderTarget::Cell => self.celldef[nest].borders = true,
                    BorderTarget::Row => self.rowdef[nest].borders = true,
                    BorderTarget::None => {}
                }
            }
            // ---- tabeller
            "trowd" => {
                self.rowdef[nest] = RowDef::default();
                self.celldef[nest] = CellDef::default();
                self.border = BorderTarget::None;
            }
            "trleft" => self.rowdef[nest].left = tw,
            "trqc" => self.rowdef[nest].align = Align::Center,
            "trqr" => self.rowdef[nest].align = Align::Right,
            "trql" => self.rowdef[nest].align = Align::Left,
            "trrh" => self.rowdef[nest].height = (v != 0).then_some(v.unsigned_abs().min(31680)),
            "trhdr" => self.rowdef[nest].header = on(p),
            "clmgf" => self.celldef[nest].hmerge = 1,
            "clmrg" => self.celldef[nest].hmerge = 2,
            "clvmgf" => self.celldef[nest].vmerge = Some(VMerge::Start),
            "clvmrg" => self.celldef[nest].vmerge = Some(VMerge::Continue),
            "clvertalt" => self.celldef[nest].valign = VAlign::Top,
            "clvertalc" => self.celldef[nest].valign = VAlign::Center,
            "clvertalb" => self.celldef[nest].valign = VAlign::Bottom,
            "clcbpat" => self.celldef[nest].cbpat = color(self, v),
            "clcfpat" => self.celldef[nest].cfpat = color(self, v),
            "clshdng" => self.celldef[nest].shading = v.clamp(0, 10000) as u32,
            "cellx" => {
                let mut d = std::mem::take(&mut self.celldef[nest]);
                d.right = tw;
                if self.rowdef[nest].cells.len() < 256 {
                    self.rowdef[nest].cells.push(d);
                }
                self.border = BorderTarget::None;
            }
            "cell" if text => self.end_cell(1),
            "nestcell" if text => {
                let l = self.level().max(2);
                self.end_cell(l);
            }
            "row" if text => self.end_row(1, false),
            "nestrow" if text => {
                let l = self.level().max(2);
                self.end_row(l, true);
            }
            // ---- avsnitt och sidformat
            "sect" if text => self.end_section(),
            "sectd" => {
                let (header, footer, fh, ff) = (std::mem::take(&mut self.sect.header), std::mem::take(&mut self.sect.footer), self.sect.first_header.take(), self.sect.first_footer.take());
                self.sect = Section { header, footer, first_header: fh, first_footer: ff, ..self.doc_sect.clone() };
                self.sect_extra.titlepg = false;
            }
            "sbknone" => self.sect.new_page = false,
            "sbkpage" | "sbkodd" | "sbkeven" => self.sect.new_page = true,
            "sbkcol" => self.sect.new_page = false,
            "cols" => self.sect.columns = v.clamp(1, 10) as u16,
            "colsx" => self.sect.column_gap = v.clamp(0, 15840) as u32,
            "titlepg" => self.sect_extra.titlepg = on(p),
            "paperw" | "pgwsxn" => {
                let x = v.clamp(1440, 31680) as u32;
                self.sect.page_width = x;
                if w == "paperw" {
                    self.doc_sect.page_width = x;
                }
            }
            "paperh" | "pghsxn" => {
                let x = v.clamp(1440, 31680) as u32;
                self.sect.page_height = x;
                if w == "paperh" {
                    self.doc_sect.page_height = x;
                }
            }
            "margl" | "marglsxn" => {
                let x = v.clamp(0, 15840) as u32;
                self.sect.margin_left = x;
                if w == "margl" {
                    self.doc_sect.margin_left = x;
                }
            }
            "margr" | "margrsxn" => {
                let x = v.clamp(0, 15840) as u32;
                self.sect.margin_right = x;
                if w == "margr" {
                    self.doc_sect.margin_right = x;
                }
            }
            "margt" | "margtsxn" => {
                let x = v.clamp(0, 15840) as u32;
                self.sect.margin_top = x;
                if w == "margt" {
                    self.doc_sect.margin_top = x;
                }
            }
            "margb" | "margbsxn" => {
                let x = v.clamp(0, 15840) as u32;
                self.sect.margin_bottom = x;
                if w == "margb" {
                    self.doc_sect.margin_bottom = x;
                }
            }
            "landscape" => {
                self.sect.landscape = true;
                self.doc_sect.landscape = true;
            }
            "lndscpsxn" => self.sect.landscape = on(p),
            // ---- dokument
            "ansicpg" => {
                if let Some(e) = cp_enc(v) {
                    self.default_enc = e;
                }
            }
            "mac" => self.default_enc = Enc::Cp(encoding_rs::MACINTOSH),
            "pc" => self.default_enc = Enc::Oem(CP437),
            "pca" => self.default_enc = Enc::Oem(CP850),
            "deff" => {
                self.deff = Some(v);
                self.plain.font = None;
            }
            "uc" => self.st.uc = v.clamp(0, 16) as usize,
            "ftnalt" => {
                if self.stories.len() > 1 {
                    self.story().endnote = true;
                }
            }
            // ---- specialtecken
            "par" if text => {
                let level = self.level();
                self.end_para(level);
            }
            "line" => self.push_special(Inline::Break),
            "tab" => {
                if text {
                    let rp = self.cur_rp();
                    self.story().push_inline(Inline::Tab(rp));
                } else {
                    self.emit(" ");
                }
            }
            "page" => self.push_special(Inline::PageBreak),
            "column" => self.push_special(Inline::ColumnBreak),
            "chpgn" => {
                let rp = self.cur_rp();
                self.push_special(Inline::Field(FieldKind::Page, "1".into(), rp));
            }
            "chdate" => {
                let rp = self.cur_rp();
                self.push_special(Inline::Field(FieldKind::Date, String::new(), rp));
            }
            "emdash" => self.emit("\u{2014}"),
            "endash" => self.emit("\u{2013}"),
            "emspace" => self.emit("\u{2003}"),
            "enspace" => self.emit("\u{2002}"),
            "qmspace" => self.emit("\u{2005}"),
            "bullet" => self.emit("\u{2022}"),
            "lquote" => self.emit("\u{2018}"),
            "rquote" => self.emit("\u{2019}"),
            "ldblquote" => self.emit("\u{201C}"),
            "rdblquote" => self.emit("\u{201D}"),
            "zwj" => self.emit("\u{200D}"),
            "zwnj" => self.emit("\u{200C}"),
            "u" => {
                let v = if v < 0 { v + 65536 } else { v };
                let v = v.clamp(0, 0xFFFF) as u32;
                let ch = if (0xD800..0xDC00).contains(&v) {
                    self.high_surrogate = Some(v as u16);
                    None
                } else if (0xDC00..0xE000).contains(&v) {
                    self.high_surrogate.take().and_then(|h| char::from_u32(0x10000 + ((h as u32 - 0xD800) << 10) + (v - 0xDC00)))
                } else {
                    self.high_surrogate = None;
                    char::from_u32(v)
                };
                if let Some(c) = ch {
                    let c = map_symbol(self.font_enc(self.st.chr.font), c);
                    self.emit(&c.to_string());
                }
                self.skip = self.st.uc;
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------- slut

    fn finish(mut self) -> Doc {
        self.stories.truncate(1);
        if !self.story().para.is_empty() {
            let level = self.level();
            self.end_para(level);
        }
        let mut body = self.story().finish();
        // Ett avsnittsslut sist i filen ger inget tomt avsnitt efter.
        let mut last = self.section_snapshot();
        while let Some(Block::Section(_)) = body.last() {
            if let Some(Block::Section(s)) = body.pop() {
                last = s;
            }
        }
        self.doc.body = body;
        self.doc.last_section = last;
        self.doc.default_font = self.deff.and_then(|f| self.fonts.get(&f)).filter(|f| !matches!(f.enc, Enc::Symbol | Enc::Wingdings)).map(|f| f.name.clone());
        self.doc.default_size = Some(self.def_size);
        self.doc
    }
}

/// Lägger formatmallens teckenformat ovanpå det aktuella (det som mallen sätter vinner).
fn merge_chr(cur: &mut Chr, style: &Chr) {
    let (c, s) = (&mut cur.rp, &style.rp);
    c.bold |= s.bold;
    c.italic |= s.italic;
    c.underline |= s.underline;
    c.double_underline |= s.double_underline;
    c.strike |= s.strike;
    c.superscript |= s.superscript;
    c.subscript |= s.subscript;
    c.small_caps |= s.small_caps;
    c.caps |= s.caps;
    c.hidden |= s.hidden;
    if s.size.is_some() {
        c.size = s.size;
    }
    if s.color.is_some() {
        c.color = s.color;
    }
    if s.highlight.is_some() {
        c.highlight = s.highlight;
    }
    if style.font.is_some() {
        cur.font = style.font;
    }
}

fn default_level(lvl: usize) -> ListLevel {
    ListLevel { kind: NumKind::Bullet, text: "•".into(), start: 1, indent: 720 * (lvl as i32 + 1), hanging: 360 }
}

/// En listnivå ur `\listlevel`.
fn level_def(lb: &LevelBuild, enc: Enc, pp: &ParaProps, lvl: usize) -> ListLevel {
    let kind = match lb.nfc {
        1 => NumKind::UpperRoman,
        2 => NumKind::LowerRoman,
        3 => NumKind::UpperLetter,
        4 => NumKind::LowerLetter,
        23 | 255 => NumKind::Bullet,
        _ => NumKind::Decimal,
    };
    // `\leveltext`: första tecknet är längden, platshållarna \'00–\'08 är nivåernas nummer.
    let raw: Vec<char> = lb.text.trim_end_matches(';').chars().collect();
    let mut text = String::new();
    if let Some((&len, rest)) = raw.split_first() {
        let len = (len as usize).min(rest.len());
        let rest = if (len as u32) < 32 && len > 0 { &rest[..len] } else { rest };
        for &c in rest {
            match c as u32 {
                0..=8 => text.push_str(&format!("%{}", c as u32 + 1)),
                0x09..=0x1F => {}
                _ => text.push(map_symbol(enc, c)),
            }
        }
    }
    if kind == NumKind::Bullet {
        if lb.nfc == 23 && text.trim().is_empty() {
            text = "•".into();
        }
        // Symbol-teckensnittens punkter som inte gick att översätta.
        if text.chars().any(|c| ('\u{F000}'..='\u{F0FF}').contains(&c)) {
            text = "•".into();
        }
    } else if text.is_empty() {
        text = format!("%{}.", lvl + 1);
    }
    let indent = if pp.indent_left != 0 { pp.indent_left } else { 720 * (lvl as i32 + 1) };
    let hanging = if pp.first_line < 0 { pp.first_line.saturating_neg() } else { 360 };
    ListLevel { kind, text, start: lb.start.unwrap_or(1), indent, hanging }
}

#[cfg(test)]
#[path = "rtf_tests.rs"]
mod tests;
