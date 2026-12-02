//! Format i Word-binära filer ([MS-DOC]): sprm-tolkning, formatmallar (STSH), teckensnittstabellen
//! (SttbfFfn), FKP-sidorna med tecken- och styckeformat och listorna (PlfLst/PlfLfo).
//!
//! Word 97–2003 har sprm-koder på två byte där storleken står i koden; Word 6/95 har koder på en
//! byte med en tabell över storlekarna. Word 6-koderna översätts till Word 97-koder med samma
//! betydelse så att resten av läsaren bara behöver känna en uppsättning.

use crate::legacy::model::*;

// ------------------------------------------------------------------ byte

pub fn u8_at(d: &[u8], o: usize) -> u8 {
    d.get(o).copied().unwrap_or(0)
}

pub fn u16_at(d: &[u8], o: usize) -> u16 {
    d.get(o..o.saturating_add(2)).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

pub fn i16_at(d: &[u8], o: usize) -> i16 {
    u16_at(d, o) as i16
}

pub fn u32_at(d: &[u8], o: usize) -> u32 {
    d.get(o..o.saturating_add(4)).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn i32_at(d: &[u8], o: usize) -> i32 {
    u32_at(d, o) as i32
}

/// Delen `[o, o+n)` av `d`, avkortad till det som finns.
pub fn slice(d: &[u8], o: usize, n: usize) -> &[u8] {
    let s = o.min(d.len());
    let e = o.saturating_add(n).min(d.len());
    &d[s..e]
}

/// Word 6/95 eller Word 97 och senare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ver {
    W6,
    W97,
}

// ------------------------------------------------------------------ sprm

/// En sprm med Word 97-kod och operand.
#[derive(Debug, Clone, Copy)]
pub struct Sprm<'a> {
    pub op: u16,
    pub arg: &'a [u8],
}

/// Alla sprm i en grpprl. Slutar vid första sprm som inte går att tolka.
pub fn sprms(g: &[u8], ver: Ver) -> Vec<Sprm<'_>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < g.len() && out.len() < 4096 {
        let (op, len, data_at) = match ver {
            Ver::W97 => {
                if i + 2 > g.len() {
                    break;
                }
                let op = u16_at(g, i);
                let at = i + 2;
                let len = match op >> 13 {
                    0 | 1 => 1,
                    2 | 4 | 5 => 2,
                    3 => 4,
                    7 => 3,
                    _ => match op {
                        // sprmTDefTable/sprmTDefTable10: längd på två byte, ökad med ett.
                        0xD608 | 0xD606 => (u16_at(g, at) as usize + 1).max(2),
                        0xC615 => chg_tabs_len(g, at),
                        _ => 1 + u8_at(g, at) as usize,
                    },
                };
                (op, len, at)
            }
            Ver::W6 => {
                let code = g[i];
                let at = i + 1;
                let Some(len) = w6_len(code, g, at) else { break };
                (w6_to_97(code), len, at)
            }
        };
        if data_at + len > g.len() {
            break;
        }
        out.push(Sprm { op, arg: &g[data_at..data_at + len] });
        i = data_at + len;
    }
    out
}

/// Storleken på sprmPChgTabs (specialfall när längdbyten är 255).
fn chg_tabs_len(g: &[u8], at: usize) -> usize {
    let cb = u8_at(g, at) as usize;
    if cb != 255 {
        return 1 + cb;
    }
    let del = u8_at(g, at + 1) as usize;
    let add = u8_at(g, at + 2 + 4 * del) as usize;
    1 + 2 + 4 * del + 3 * add
}

/// Operandens storlek för en Word 6-sprm (`None` = okänd kod, sluta tolka).
fn w6_len(code: u8, g: &[u8], at: usize) -> Option<usize> {
    let var = || Some(1 + u8_at(g, at) as usize);
    Some(match code {
        0 => 0,
        2 | 16..=19 | 21 | 22 | 26..=28 | 30..=36 | 38..=43 | 45..=49 => 2,
        4..=11 | 13 | 14 | 24 | 25 | 29 | 37 | 44 | 50 | 51 | 53..=63 => 1,
        52 => 0,
        3 | 12 | 64 | 68 | 74 | 76..=79 | 81 | 82 | 103 | 105 | 106 | 108 | 113 | 115 | 116 | 133 | 179 | 181 | 191 | 207 => return var(),
        15 | 23 => chg_tabs_len(g, at),
        20 => 4,
        65..=67 | 71 | 75 | 85..=92 | 94 | 98 | 100 | 102 | 104 | 117..=119 => 1,
        69 | 72 | 80 | 93 | 96 | 97 | 99 | 101 | 107 | 109..=112 | 121..=124 => 2,
        70 => 4,
        73 | 95 => 3,
        83 | 84 => 0,
        120 => 12,
        131 | 132 | 138 | 139 | 142 | 143 | 146 | 147 | 150..=153 | 158 | 159 | 162 => 1,
        136 | 137 => 3,
        140 | 141 | 144 | 145 | 148 | 149 | 154..=157 | 160 | 161 | 164..=171 => 2,
        163 => 0,
        182..=184 | 189 | 195 | 197 | 198 => 2,
        185 | 186 => 1,
        187 => 12,
        188 | 190 => (u16_at(g, at) as usize + 1).max(2),
        192 | 194 | 196 | 200 => 4,
        193 | 199 => 5,
        _ => return None,
    })
}

/// Word 6-kod → Word 97-kod med samma operand (0 = ingen motsvarighet som läsaren använder).
fn w6_to_97(code: u8) -> u16 {
    match code {
        2 => 0x4600,
        5 => 0x2403,
        7 => 0x2405,
        8 => 0x2406,
        9 => 0x2407,
        15 => 0xC60D,
        16 => 0x840E,
        17 => 0x840F,
        18 => 0x4610,
        19 => 0x8411,
        20 => 0x6412,
        21 => 0xA413,
        22 => 0xA414,
        23 => 0xC615,
        24 => 0x2416,
        25 => 0x2417,
        65 => 0x0800,
        67 => 0x0802,
        // sprmCPicLocation har längdbyte i Word 6; operanden behandlas särskilt.
        68 => 0xFF68,
        80 => 0x4A30,
        83 => 0x2A33,
        85 => 0x0835,
        86 => 0x0836,
        87 => 0x0837,
        88 => 0x0838,
        89 => 0x0839,
        90 => 0x083A,
        91 => 0x083B,
        92 => 0x083C,
        93 => 0x4A4F,
        94 => 0x2A3E,
        98 => 0x2A42,
        99 => 0x4A43,
        104 => 0x2A48,
        117 => 0x0855,
        118 => 0x0856,
        142 => 0x3009,
        143 => 0x300A,
        144 => 0x500B,
        145 => 0x900C,
        162 => 0x301D,
        164 => 0xB01F,
        165 => 0xB020,
        166 => 0xB021,
        167 => 0xB022,
        168 => 0x9023,
        169 => 0x9024,
        182 => 0x5400,
        183 => 0x9601,
        186 => 0x3404,
        189 => 0x9407,
        190 => 0xFF90,
        _ => 0,
    }
}

/// Word 6:s sprmTDefTable (TC på 10 byte) har en egen kod så att tabelläsaren vet storleken.
pub const W6_TDEFTABLE: u16 = 0xFF90;
pub const W6_PICLOCATION: u16 = 0xFF68;

// ------------------------------------------------------------------ färger

/// Färg för ett `ico`-index (Word 97:s 16 färger); 0 = automatisk.
pub fn ico(i: u8) -> Option<Rgb> {
    Some(match i {
        1 => Rgb(0, 0, 0),
        2 => Rgb(0, 0, 0xFF),
        3 => Rgb(0, 0xFF, 0xFF),
        4 => Rgb(0, 0xFF, 0),
        5 => Rgb(0xFF, 0, 0xFF),
        6 => Rgb(0xFF, 0, 0),
        7 => Rgb(0xFF, 0xFF, 0),
        8 => Rgb(0xFF, 0xFF, 0xFF),
        9 => Rgb(0, 0, 0x80),
        10 => Rgb(0, 0x80, 0x80),
        11 => Rgb(0, 0x80, 0),
        12 => Rgb(0x80, 0, 0x80),
        13 => Rgb(0x80, 0, 0),
        14 => Rgb(0x80, 0x80, 0),
        15 => Rgb(0x80, 0x80, 0x80),
        16 => Rgb(0xC0, 0xC0, 0xC0),
        _ => return None,
    })
}

/// COLORREF (r, g, b, fAuto); `None` för automatisk färg.
pub fn colorref(b: &[u8]) -> Option<Rgb> {
    if b.len() < 4 || b[3] == 0xFF {
        return None;
    }
    Some(Rgb(b[0], b[1], b[2]))
}

/// Bakgrundsfärgen i en Shd (cvFore, cvBack, ipat) – `None` för genomskinlig.
pub fn shd(b: &[u8]) -> Option<Rgb> {
    let ipat = u16_at(b, 8);
    if ipat == 0xFFFF {
        return None;
    }
    if ipat == 1 {
        return colorref(slice(b, 0, 4));
    }
    colorref(slice(b, 4, 4)).filter(|c| *c != Rgb(0xFF, 0xFF, 0xFF))
}

/// Bakgrundsfärgen i en SHD80 (ico för förgrund/bakgrund och mönster).
pub fn shd80(v: u16) -> Option<Rgb> {
    let (fore, back, ipat) = ((v & 0x1F) as u8, ((v >> 5) & 0x1F) as u8, v >> 10);
    match ipat {
        0 => ico(back).filter(|c| *c != Rgb(0xFF, 0xFF, 0xFF)),
        1 => ico(fore).or(Some(Rgb(0, 0, 0))),
        _ => ico(back).or_else(|| ico(fore)).filter(|c| *c != Rgb(0xFF, 0xFF, 0xFF)),
    }
}

/// Ram ur en Brc80 (4 byte) eller Brc (8 byte).
pub fn brc(b: &[u8]) -> Option<Border> {
    let (width, kind, color) = if b.len() >= 8 {
        (b[4], b[5], colorref(&b[0..4]))
    } else if b.len() >= 4 {
        (b[0], b[1], ico(b[2]))
    } else {
        return None;
    };
    if kind == 0 || kind == 0xFF {
        return None;
    }
    Some(Border { width: u16::from(width.max(2)), color, double: kind == 3 })
}

// ------------------------------------------------------------------ tecken- och styckeformat

/// Teckenformat under läsning: modellens format och det som bara läsaren behöver.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chp {
    pub rp: RunProps,
    /// Specialtecken (bild, fotnotsreferens, fältmarkering …).
    pub spec: bool,
    /// Bildens plats i `Data`-strömmen (sprmCPicLocation).
    pub pic: Option<u32>,
    /// Symboltecken (teckensnitt, tecken) från sprmCSymbol.
    pub symbol: Option<(u16, u16)>,
    /// Borttagen text i spårade ändringar.
    pub deleted: bool,
    /// OLE-objekt.
    pub ole: bool,
    /// Teckensnittets index (för teckenuppsättningen i Word 6-text).
    pub ftc: u16,
}

/// Styckeformat under läsning.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pap {
    pub pp: ParaProps,
    pub istd: u16,
    pub in_table: bool,
    pub ttp: bool,
    pub itap: i32,
    pub inner_cell: bool,
    pub inner_ttp: bool,
    pub ilfo: u16,
    pub ilvl: u8,
    pub outline: Option<u8>,
}

/// Det läsaren behöver för att tolka sprm (teckensnitt, Data-strömmen för sprmPHugePapx).
pub struct Ctx<'a> {
    pub ver: Ver,
    pub fonts: &'a [String],
    pub data: &'a [u8],
}

fn toggle(v: u8, base: bool) -> bool {
    match v {
        0 => false,
        1 => true,
        0x81 => !base,
        _ => base,
    }
}

impl Ctx<'_> {
    /// Tillämpar teckensprm på `c`; `base` är värdet från formatmallen (för 0x80/0x81).
    pub fn apply_chp(&self, c: &mut Chp, base: &Chp, g: &[u8]) {
        for s in sprms(g, self.ver) {
            self.chp_sprm(c, base, s);
        }
    }

    pub fn chp_sprm(&self, c: &mut Chp, base: &Chp, s: Sprm<'_>) {
        let a = s.arg;
        let b0 = u8_at(a, 0);
        match s.op {
            0x0800 => c.deleted = b0 != 0,
            0x6A03 => c.pic = Some(u32_at(a, 0)),
            W6_PICLOCATION => c.pic = Some(u32_at(a, 1)),
            0x6A09 => c.symbol = Some((u16_at(a, 0), u16_at(a, 2))),
            0x080A => c.ole = b0 != 0,
            0x2A0C => c.rp.highlight = ico(b0),
            0x2A33 => {
                let keep = (c.spec, c.pic);
                *c = base.clone();
                (c.spec, c.pic) = keep;
            }
            0x0835 => c.rp.bold = toggle(b0, base.rp.bold),
            0x0836 => c.rp.italic = toggle(b0, base.rp.italic),
            0x0837 => c.rp.strike = toggle(b0, base.rp.strike),
            0x2A53 => c.rp.strike = toggle(b0, base.rp.strike) || c.rp.strike,
            0x083A => c.rp.small_caps = toggle(b0, base.rp.small_caps),
            0x083B => c.rp.caps = toggle(b0, base.rp.caps),
            0x083C => c.rp.hidden = toggle(b0, base.rp.hidden),
            0x0855 => c.spec = b0 != 0,
            0x2A3E => {
                c.rp.underline = b0 != 0 && b0 != 3;
                c.rp.double_underline = b0 == 3;
            }
            0x2A42 => c.rp.color = ico(b0),
            0x6870 => c.rp.color = colorref(a),
            0x4A43 => c.rp.size = Some(u16_at(a, 0).clamp(2, 3276)),
            0x2A48 => {
                c.rp.superscript = b0 == 1;
                c.rp.subscript = b0 == 2;
            }
            0x4A4F => {
                c.ftc = u16_at(a, 0);
                c.rp.font = self.fonts.get(c.ftc as usize).cloned().or(c.rp.font.take());
            }
            0x4866 => c.rp.highlight = shd80(u16_at(a, 0)).or(c.rp.highlight),
            0xCA71 => c.rp.highlight = shd(slice(a, 1, 10)).or(c.rp.highlight),
            _ => {}
        }
    }

    /// Tillämpar styckesprm (och teckensprm i samma grpprl går till `chp` om den ges).
    pub fn apply_pap(&self, p: &mut Pap, g: &[u8], depth: u8) {
        for s in sprms(g, self.ver) {
            self.pap_sprm(p, s, depth);
        }
    }

    pub fn pap_sprm(&self, p: &mut Pap, s: Sprm<'_>, depth: u8) {
        let a = s.arg;
        let b0 = u8_at(a, 0);
        let pp = &mut p.pp;
        match s.op {
            0x4600 => p.istd = u16_at(a, 0),
            0x2403 | 0x2461 => {
                pp.align = match b0 {
                    1 => Align::Center,
                    2 => Align::Right,
                    3 | 4 | 5 | 7..=9 => Align::Justify,
                    _ => Align::Left,
                }
            }
            0x2405 => pp.keep_lines = b0 != 0,
            0x2406 => pp.keep_next = b0 != 0,
            0x2407 => pp.page_break_before = b0 != 0,
            0x260A => p.ilvl = b0.min(8),
            0x460B => p.ilfo = u16_at(a, 0),
            0x840E | 0x845D => pp.indent_right = i32::from(i16_at(a, 0)),
            0x840F | 0x845E => pp.indent_left = i32::from(i16_at(a, 0)),
            0x4610 | 0x465F => pp.indent_left = (pp.indent_left + i32::from(i16_at(a, 0))).max(0),
            0x8411 | 0x8460 => pp.first_line = i32::from(i16_at(a, 0)),
            0x6412 => {
                let (dya, mult) = (i16_at(a, 0), i16_at(a, 2));
                pp.line = Some(if mult == 1 {
                    LineSpacing::Auto(u32::from(dya.max(1) as u16).min(2400))
                } else if dya >= 0 {
                    LineSpacing::AtLeast(dya as u32)
                } else {
                    LineSpacing::Exact(u32::from(dya.unsigned_abs()))
                });
            }
            0xA413 => pp.space_before = Some(u32::from(u16_at(a, 0)).min(31680)),
            0xA414 => pp.space_after = Some(u32::from(u16_at(a, 0)).min(31680)),
            0xC60D | 0xC615 => change_tabs(&mut pp.tabs, a, s.op == 0xC615),
            0x2416 => p.in_table = b0 != 0,
            0x2417 => p.ttp = b0 != 0,
            0x6649 => p.itap = i32_at(a, 0).clamp(0, 64),
            0x664A => p.itap = p.itap.saturating_add(i32_at(a, 0)).clamp(0, 64),
            0x244B => p.inner_cell = b0 != 0,
            0x244C => p.inner_ttp = b0 != 0,
            0x2640 => p.outline = (b0 < 9).then_some(b0),
            0x442D => pp.shading = shd80(u16_at(a, 0)),
            0xC64D => pp.shading = shd(slice(a, 1, 10)),
            0x6424..=0x6427 | 0xC64E..=0xC651 => {
                let b = if s.op >= 0xC64E { brc(slice(a, 1, 8)) } else { brc(a) };
                if b.is_some() {
                    pp.border = b;
                }
            }
            0x6646 if depth == 0 => {
                // sprmPHugePapx: grpprl i Data-strömmen.
                let at = u32_at(a, 0) as usize;
                let cb = u16_at(self.data, at) as usize;
                let g = slice(self.data, at + 2, cb);
                self.apply_pap(p, g, depth + 1);
            }
            _ => {}
        }
    }
}

/// sprmPChgTabsPapx/sprmPChgTabs: tar bort och lägger till tabbstopp.
fn change_tabs(tabs: &mut Vec<TabStop>, a: &[u8], with_close: bool) {
    let mut o = 1usize;
    let del = u8_at(a, o) as usize;
    o += 1;
    let dels: Vec<i32> = (0..del).map(|k| i32::from(i16_at(a, o + 2 * k))).collect();
    o += 2 * del;
    if with_close {
        o += 2 * del;
    }
    tabs.retain(|t| !dels.contains(&t.pos));
    let add = u8_at(a, o) as usize;
    o += 1;
    for k in 0..add {
        let pos = i32::from(i16_at(a, o + 2 * k));
        let tbd = u8_at(a, o + 2 * add + k);
        let kind = match tbd & 7 {
            1 => TabKind::Center,
            2 => TabKind::Right,
            3 => TabKind::Decimal,
            4 => continue,
            _ => TabKind::Left,
        };
        let leader = match (tbd >> 3) & 7 {
            1 | 5 => TabLeader::Dot,
            2 => TabLeader::Hyphen,
            3 | 4 => TabLeader::Underscore,
            _ => TabLeader::None,
        };
        tabs.retain(|t| t.pos != pos);
        if tabs.len() < 64 {
            tabs.push(TabStop { pos, kind, leader });
        }
    }
    tabs.sort_by_key(|t| t.pos);
}

// ------------------------------------------------------------------ teckensnitt

/// Teckensnittens namn och teckenuppsättning (`chs`, index = ftc).
pub fn fonts(tbl: &[u8], ver: Ver) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let (count, mut o) = match ver {
        Ver::W97 => {
            let mut c = u16_at(tbl, 0) as usize;
            let mut o = 4;
            if c == 0xFFFF {
                c = u16_at(tbl, 2) as usize;
                o = 6;
            }
            (c, o)
        }
        Ver::W6 => (usize::MAX, 2),
    };
    let end = match ver {
        Ver::W6 => (u16_at(tbl, 0) as usize).min(tbl.len()),
        Ver::W97 => tbl.len(),
    };
    while out.len() < count.min(4096) && o < end {
        let len = u8_at(tbl, o) as usize + 1;
        let ffn = slice(tbl, o, len);
        let name = match ver {
            Ver::W97 => {
                let units: Vec<u16> = slice(ffn, 40, len).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&u| u != 0).collect();
                String::from_utf16_lossy(&units)
            }
            Ver::W6 => slice(ffn, 6, len).iter().take_while(|&&b| b != 0).map(|&b| cp1252(b)).collect(),
        };
        let chs = u8_at(ffn, 4);
        out.push((name, chs));
        o += len;
    }
    out
}

/// Ett tecken i Windows-1252 (som komprimerad text i Word 97 och 8-bitarstext i Word 6).
pub fn cp1252(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153,
        0x9D, 0x017E, 0x0178,
    ];
    if (0x80..0xA0).contains(&b) { char::from_u32(u32::from(HIGH[(b - 0x80) as usize])).unwrap_or('?') } else { char::from(b) }
}

// ------------------------------------------------------------------ formatmallar

/// En formatmall efter arv.
#[derive(Debug, Clone, Default)]
pub struct Style {
    pub kind: u8,
    pub sti: u16,
    pub base: u16,
    pub name: String,
    pub papx: Vec<u8>,
    pub chpx: Vec<u8>,
    /// Upplöst styckeformat (styckemallar) och teckenformat.
    pub pap: Pap,
    pub chp: Chp,
    pub heading: Option<u8>,
    resolved: bool,
}

pub struct Styles {
    pub list: Vec<Style>,
    /// Standardformatet (utan formatmall).
    pub default_chp: Chp,
}

/// Läser STSH och löser arvet.
pub fn styles(stsh: &[u8], ctx: &Ctx<'_>) -> Styles {
    let cb_stshi = u16_at(stsh, 0) as usize;
    let stshi = slice(stsh, 2, cb_stshi);
    let cstd = (u16_at(stshi, 0) as usize).min(4096);
    let base_len = u16_at(stshi, 2) as usize;
    let ftc = u16_at(stshi, 12);
    let mut default_chp = Chp::default();
    default_chp.rp.size = Some(20);
    default_chp.rp.font = ctx.fonts.get(ftc as usize).cloned();
    default_chp.ftc = ftc;

    let mut list = Vec::with_capacity(cstd);
    let mut o = 2 + cb_stshi;
    for _ in 0..cstd {
        if o + 2 > stsh.len() {
            break;
        }
        let cb = u16_at(stsh, o) as usize;
        let std = slice(stsh, o + 2, cb);
        o += 2 + cb;
        list.push(parse_std(std, base_len, ctx.ver));
    }
    let mut st = Styles { list, default_chp };
    for i in 0..st.list.len() {
        resolve(&mut st, i, ctx, 0);
    }
    st
}

fn parse_std(std: &[u8], base_len: usize, ver: Ver) -> Style {
    let mut s = Style::default();
    if std.len() < 4 || base_len == 0 {
        s.resolved = false;
        s.kind = 0;
        return s;
    }
    s.sti = u16_at(std, 0) & 0x0FFF;
    s.kind = (u16_at(std, 2) & 0xF) as u8;
    s.base = u16_at(std, 2) >> 4;
    let cupx = (u16_at(std, 4) & 0xF) as usize;
    let mut o = base_len;
    match ver {
        Ver::W97 => {
            let cch = u16_at(std, o) as usize;
            let units: Vec<u16> = slice(std, o + 2, cch * 2).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            s.name = String::from_utf16_lossy(&units);
            o += 2 + cch * 2 + 2;
        }
        Ver::W6 => {
            let cch = u8_at(std, o) as usize;
            s.name = slice(std, o + 1, cch).iter().map(|&b| cp1252(b)).collect();
            o += 1 + cch + 1;
        }
    }
    let mut upx = Vec::new();
    for _ in 0..cupx.min(3) {
        if o % 2 == 1 {
            o += 1;
        }
        let cb = u16_at(std, o) as usize;
        upx.push(slice(std, o + 2, cb).to_vec());
        o += 2 + cb;
    }
    match (s.kind, upx.len()) {
        (1, n) if n >= 1 => {
            // UpxPapx: istd och grpprl.
            s.papx = upx[0].get(2..).map(<[u8]>::to_vec).unwrap_or_default();
            if n >= 2 {
                s.chpx = upx[1].clone();
            }
        }
        (2, n) if n >= 1 => s.chpx = upx[0].clone(),
        _ => {}
    }
    s
}

fn heading_from_name(name: &str) -> Option<u8> {
    let low = name.to_lowercase();
    for p in ["heading ", "rubrik ", "überschrift ", "titre ", "titolo ", "kop ", "otsikko ", "overskrift "] {
        if let Some(rest) = low.strip_prefix(p)
            && let Ok(n) = rest.trim().parse::<u8>()
            && (1..=9).contains(&n)
        {
            return Some(n);
        }
    }
    None
}

fn resolve(st: &mut Styles, i: usize, ctx: &Ctx<'_>, depth: u8) {
    if st.list[i].resolved || depth > 12 {
        return;
    }
    st.list[i].resolved = true;
    let base = st.list[i].base as usize;
    let (mut pap, mut chp) = (Pap::default(), st.default_chp.clone());
    let mut heading = None;
    if base != 0xFFF && base < st.list.len() && base != i {
        resolve(st, base, ctx, depth + 1);
        let b = &st.list[base];
        if b.kind == st.list[i].kind || st.list[i].kind == 2 {
            pap = b.pap.clone();
            chp = b.chp.clone();
            heading = b.heading;
        }
    }
    let s = &st.list[i];
    let papx = s.papx.clone();
    let chpx = s.chpx.clone();
    let mut h = if (1..=9).contains(&s.sti) { Some(s.sti as u8) } else { heading_from_name(&s.name) };
    ctx.apply_pap(&mut pap, &papx, 0);
    let base_chp = chp.clone();
    ctx.apply_chp(&mut chp, &base_chp, &chpx);
    pap.istd = i as u16;
    if h.is_none() && s.kind == 1 {
        h = heading;
        if s.sti == 0 || s.sti >= 10 {
            // Egna rubrikmallar med dispositionsnivå (men inte ärvd till brödtext med nivå 9).
            if let Some(o) = pap.outline {
                h = Some(o + 1);
            }
        }
    }
    let s = &mut st.list[i];
    s.pap = pap;
    s.chp = chp;
    s.heading = h;
}

impl Styles {
    /// Styckemallen `istd` (eller Normal).
    pub fn para(&self, istd: u16) -> Option<&Style> {
        self.list.get(istd as usize).filter(|s| s.kind == 1).or_else(|| self.list.first())
    }
}

// ------------------------------------------------------------------ FKP

/// En formatkörning: `[start, end)` i filpositioner (FC) med sin grpprl (och istd för stycken).
#[derive(Debug, Clone)]
pub struct Run {
    pub start: u32,
    pub end: u32,
    pub istd: u16,
    pub grpprl: Vec<u8>,
}

/// Läser PlcBteChpx/PlcBtePapx och FKP-sidorna i `WordDocument`.
pub fn fkp_runs(word: &[u8], plc: &[u8], ver: Ver, para: bool, max_pn: usize) -> Vec<Run> {
    let pn_size = if ver == Ver::W97 { 4 } else { 2 };
    let n = plc.len().saturating_sub(4) / (4 + pn_size);
    let mut pns: Vec<usize> = (0..n)
        .map(|k| {
            let at = 4 * (n + 1) + k * pn_size;
            if pn_size == 4 { (u32_at(plc, at) & 0x3F_FFFF) as usize } else { u16_at(plc, at) as usize }
        })
        .collect();
    // Word 6 utan snabbsparning kan ha fler FKP-sidor än PLC:n listar; de följer i ordning.
    if let Some(&last) = pns.last() {
        let mut p = last + 1;
        while pns.len() < max_pn && (p + 1) * 512 <= word.len() {
            pns.push(p);
            p += 1;
        }
    }
    let mut out: Vec<Run> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for pn in pns {
        if !seen.insert(pn) {
            continue;
        }
        let Some(fkp) = word.get(pn * 512..pn * 512 + 512) else { continue };
        let crun = fkp[511] as usize;
        if crun == 0 || 4 * (crun + 1) > 511 {
            continue;
        }
        for i in 0..crun {
            let (start, end) = (u32_at(fkp, 4 * i), u32_at(fkp, 4 * (i + 1)));
            if end <= start {
                continue;
            }
            let (istd, grpprl) = if para {
                let bx = if ver == Ver::W97 { 13 } else { 7 };
                let b = u8_at(fkp, 4 * (crun + 1) + i * bx) as usize * 2;
                if b == 0 {
                    (0, Vec::new())
                } else {
                    let (start, len) = match ver {
                        Ver::W97 => {
                            let cb = u8_at(fkp, b) as usize;
                            if cb == 0 { (b + 2, 2 * u8_at(fkp, b + 1) as usize) } else { (b + 1, (2 * cb).saturating_sub(1)) }
                        }
                        Ver::W6 => (b + 1, 2 * u8_at(fkp, b) as usize),
                    };
                    let d = slice(fkp, start, len);
                    (u16_at(d, 0), d.get(2..).map(<[u8]>::to_vec).unwrap_or_default())
                }
            } else {
                let b = u8_at(fkp, 4 * (crun + 1) + i) as usize * 2;
                if b == 0 { (0, Vec::new()) } else { (0, slice(fkp, b + 1, u8_at(fkp, b) as usize).to_vec()) }
            };
            out.push(Run { start, end, istd, grpprl });
        }
    }
    out.sort_by_key(|r| r.start);
    out
}

/// Körningen som innehåller filpositionen `fc`.
pub fn find_run(runs: &[Run], fc: u32) -> Option<&Run> {
    let i = runs.partition_point(|r| r.start <= fc);
    let r = runs.get(i.checked_sub(1)?)?;
    (fc < r.end).then_some(r)
}

// ------------------------------------------------------------------ listor

/// Listorna: definitionerna och listnummer (ilfo, 1-baserat) → index i definitionerna.
pub struct Lists {
    pub defs: Vec<ListDef>,
    pub lfo: Vec<Option<usize>>,
}

pub fn lists(table: &[u8], plf_lst: (u32, u32), plf_lfo: (u32, u32)) -> Lists {
    // Nivåerna (LVL) följer direkt efter PlfLst och räknas inte in i lcbPlfLst.
    let lst = if plf_lst.1 == 0 { &[][..] } else { table.get(plf_lst.0 as usize..).unwrap_or(&[]) };
    let n = (u16_at(lst, 0) as usize).min(plf_lst.1 as usize / 28);
    let mut ids = Vec::new();
    let mut simple = Vec::new();
    for k in 0..n {
        let o = 2 + k * 28;
        ids.push(i32_at(lst, o));
        simple.push(u8_at(lst, o + 26) & 1 != 0);
    }
    let mut defs = Vec::new();
    let mut o = 2 + n * 28;
    'outer: for &simple in &simple {
        let mut def = ListDef::default();
        for _ in 0..if simple { 1 } else { 9 } {
            let Some(lvl) = lst.get(o..o + 28) else { break 'outer };
            let start = i32_at(lvl, 0).max(0) as u32;
            let nfc = lvl[4];
            let (cb_chpx, cb_papx) = (lvl[24] as usize, lvl[25] as usize);
            let papx = slice(lst, o + 28, cb_papx);
            let (mut indent, mut first) = (0i32, 0i32);
            for s in sprms(papx, Ver::W97) {
                match s.op {
                    0x840F | 0x845E => indent = i32::from(i16_at(s.arg, 0)),
                    0x8411 | 0x8460 => first = i32::from(i16_at(s.arg, 0)),
                    _ => {}
                }
            }
            o += 28 + cb_papx + cb_chpx;
            let cch = (u16_at(lst, o) as usize).min(64);
            let units: Vec<u16> = slice(lst, o + 2, cch * 2).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            o += 2 + cch * 2;
            let kind = match nfc {
                1 => NumKind::UpperRoman,
                2 => NumKind::LowerRoman,
                3 => NumKind::UpperLetter,
                4 => NumKind::LowerLetter,
                23 => NumKind::Bullet,
                _ => NumKind::Decimal,
            };
            let mut text = String::new();
            for u in units {
                if u < 9 {
                    text.push_str(&format!("%{}", u + 1));
                } else if let Some(c) = char::from_u32(u32::from(u)) {
                    text.push(c);
                }
            }
            if kind == NumKind::Bullet {
                // Symbol-/Wingdings-punkter ligger i privata området; visa en vanlig punkt.
                if text.chars().all(|c| ('\u{F000}'..='\u{F0FF}').contains(&c) || c == '\u{B7}') || text.is_empty() {
                    text = "•".into();
                }
            }
            if nfc == 255 {
                text = text.replace(|c: char| c == '%' || c.is_ascii_digit(), "");
            }
            def.levels.push(ListLevel { kind, text, start, indent, hanging: (-first).max(0) });
        }
        defs.push(def);
    }
    let lfo_d = slice(table, plf_lfo.0 as usize, plf_lfo.1 as usize);
    let m = (u32_at(lfo_d, 0) as usize).min(lfo_d.len() / 16);
    let lfo = (0..m)
        .map(|k| {
            let lsid = i32_at(lfo_d, 4 + k * 16);
            ids.iter().position(|&id| id == lsid)
        })
        .collect();
    Lists { defs, lfo }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprm_storlekar() {
        // sprmCFBold 1, sprmCHps 24, sprmPDyaLine, sprmTDefTable (två byte längd).
        let g = [0x35, 0x08, 0x01, 0x43, 0x4A, 24, 0, 0x12, 0x64, 0xF0, 0, 1, 0, 0x08, 0xD6, 3, 0, 1, 0, 0x35, 0x08, 0];
        let s = sprms(&g, Ver::W97);
        let ops: Vec<u16> = s.iter().map(|s| s.op).collect();
        assert_eq!(ops, [0x0835, 0x4A43, 0x6412, 0xD608, 0x0835]);
        assert_eq!(s[3].arg.len(), 4);
    }

    #[test]
    fn vaxlande_format_och_mall() {
        let ctx = Ctx { ver: Ver::W97, fonts: &["Arial".into()], data: &[] };
        let base = Chp { rp: RunProps { bold: true, ..Default::default() }, ..Default::default() };
        let mut c = base.clone();
        ctx.apply_chp(&mut c, &base, &[0x35, 0x08, 0x81, 0x4F, 0x4A, 0, 0]);
        assert!(!c.rp.bold);
        assert_eq!(c.rp.font.as_deref(), Some("Arial"));
    }

    #[test]
    fn tabbar_laggs_till_och_tas_bort() {
        let mut t = vec![TabStop { pos: 100, kind: TabKind::Left, leader: TabLeader::None }];
        // cb, 1 borttagen (100), 1 tillagd (2000, höger med punkter).
        change_tabs(&mut t, &[6, 1, 100, 0, 1, 0xD0, 0x07, 0x0A], false);
        assert_eq!(t, vec![TabStop { pos: 2000, kind: TabKind::Right, leader: TabLeader::Dot }]);
    }
}
