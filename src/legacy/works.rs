//! Inbyggd läsare av Microsoft Works ordbehandlingsdokument (.wps).
//!
//! - Works 3 och 4 för Windows: OLE2 med strömmen `MN0`. Strömmen börjar med versionsbyte (4 eller 6)
//!   och 0xFE; texten (en byte per tecken, Windows-1252) börjar på 0x100. Formatet ligger i
//!   128-byte-sidor (FDP) som pekas ut av två tabeller (BTEC för tecken, BTEP för stycken), som i
//!   Microsoft Write.
//! - Works 2 för DOS: samma uppbyggnad men utan OLE2 (filen börjar med 0x01 0xFE), teckentabell 437.
//! - Works 5–8 (och Works 2000): OLE2 med strömmen `CONTENTS` som börjar med `CHNKWKS ` eller
//!   `CHNKINK ` och ett index över delar ("TEXT", "FDPC", "FDPP", "STRS", "FONT" …). Texten är UTF-16
//!   och formatet ligger i 512-byte-sidor med egenskaper i en taggad struktur.
//!
//! Okända eller trasiga formatdelar ger text utan format; bara texten måste gå att hitta.

use super::cfb::{Cfb, is_cfb};
use super::model::*;
use super::wpd::build::{Builder, Cur, u16_at, u32_at};

/// Läser filen till dokumentmodellen.
pub fn read(bytes: &[u8]) -> Result<Doc, String> {
    if is_cfb(bytes) {
        let c = Cfb::open(bytes)?;
        if let Some(s) = c.stream("MN0")
            && wps4_header(&s, false).is_some()
        {
            return wps4(&s, false);
        }
        if let Some(s) = c.stream("CONTENTS")
            && let Some(ix) = wps8_index(&s)
        {
            return wps8(&s, &ix);
        }
        return Err("inte ett Works-dokument".into());
    }
    if wps4_header(bytes, true).is_some() {
        return wps4(bytes, true);
    }
    Err("inte ett Works-dokument".into())
}

/// Är OLE2-behållaren en Works-fil?
pub fn sniff_cfb(c: &Cfb<'_>) -> bool {
    if c.find("MN0").is_some() {
        return c.stream("MN0").is_some_and(|s| wps4_header(&s, false).is_some());
    }
    c.stream("CONTENTS").is_some_and(|s| wps8_index(&s).is_some())
}

/// Är filen (utan OLE2) en Works-fil (DOS-versionerna)?
pub fn sniff(bytes: &[u8]) -> bool {
    wps4_header(bytes, true).is_some()
}

// ------------------------------------------------------------------ Works 2–4

/// Textens delar i en Works 2–4-fil.
struct Wps4Header {
    /// (början, slut) för sidhuvud, sidfot och brödtext; tomma = saknas.
    zones: [(usize, usize); 3],
    /// Formatsidornas tabeller och teckensnittstabellen: (början, längd).
    btec: (usize, usize),
    btep: (usize, usize),
    font: (usize, usize),
}

/// Läser och kontrollerar huvudet. `dos`: fil utan OLE2 (versionsbyte 1), annars `MN0` (4 eller 6).
fn wps4_header(d: &[u8], dos: bool) -> Option<Wps4Header> {
    if d.len() < 0x100 || d[1] != 0xFE {
        return None;
    }
    match (dos, d[0]) {
        (true, 1) | (false, 4 | 6) => {}
        _ => return None,
    }
    let lim: Vec<i64> = (0..4).map(|i| u32_at(d, 0x1A + 4 * i).map(|v| i64::from(v as i32))).collect::<Option<_>>()?;
    let eof = u32_at(d, 0x2A)? as usize;
    if eof > d.len() || eof < 0x100 {
        return None;
    }
    // Gränserna för sidhuvud, sidfot och brödtext; -1 eller 0x100 = delen saknas.
    let mut zones = [(0usize, 0usize); 3];
    let mut last = lim[0].max(0x100);
    let mut ok = true;
    for i in 0..3 {
        let new = lim[i + 1];
        let begin = last;
        if new > begin {
            if new > eof as i64 {
                return None;
            }
            zones[i] = (begin as usize, new as usize);
            last = new;
        } else if new != begin && new != 0x100 && new != -1 {
            ok = false;
        }
    }
    if !ok {
        let end = lim.iter().copied().filter(|&v| v > 0x100 && v <= eof as i64).max()?;
        zones = [(0, 0), (0, 0), (0x100, end as usize)];
    }
    let entry = |n: usize| -> Option<(usize, usize)> {
        let o = 0x2E + 6 * n;
        Some((u32_at(d, o)? as usize, usize::from(u16_at(d, o + 4)?)))
    };
    Some(Wps4Header { zones, btec: entry(0)?, btep: entry(1)?, font: entry(8)? })
}

/// En formatsträcka: tecken före `end` (filposition) har formatet.
struct Run<T> {
    end: usize,
    props: Option<T>,
}

/// Läser formatsidorna som en BTE-tabell pekar ut. `parse` tolkar en egenskapspost.
fn wps4_fods<T>(d: &[u8], bte: (usize, usize), parse: &dyn Fn(&[u8]) -> Option<T>) -> Vec<Run<T>> {
    let mut out = Vec::new();
    let (b, len) = bte;
    if len < 10 || (len - 4) % 6 != 0 {
        return out;
    }
    let n = (len - 4) / 6;
    for k in 0..n {
        let Some(page) = u16_at(d, b + 4 * (n + 1) + 2 * k).map(|v| usize::from(v) * 0x80) else { break };
        let Some(pg) = d.get(page..page + 0x80) else { break };
        let cfod = usize::from(pg[127]);
        if 4 + 5 * cfod > 127 {
            break;
        }
        for j in 0..cfod {
            let Some(end) = u32_at(pg, 4 * (j + 1)) else { break };
            let bf = usize::from(pg[4 * (cfod + 1) + j]);
            let props = if bf == 0 {
                None
            } else {
                pg.get(bf).and_then(|&s| pg.get(bf + 1..(bf + 1 + usize::from(s)).min(127))).and_then(parse)
            };
            out.push(Run { end: end as usize, props });
        }
    }
    out.sort_by_key(|r| r.end);
    out
}

fn fod_at<T>(runs: &[Run<T>], pos: usize) -> Option<&T> {
    let i = runs.partition_point(|r| r.end <= pos);
    runs.get(i).and_then(|r| r.props.as_ref())
}

/// Teckensnittstabellen: (nummer, namn).
fn wps4_fonts(d: &[u8], (b, len): (usize, usize)) -> Vec<(u8, String)> {
    let mut out = Vec::new();
    let Some(t) = d.get(b..b.saturating_add(len)) else { return out };
    let mut c = Cur::new(t, 0);
    while !c.eof() && out.len() < 256 {
        let (Some(id), Some(_), Some(n)) = (c.u8(), c.u8(), c.u8()) else { break };
        let Some(name) = t.get(c.pos..c.pos + usize::from(n)) else { break };
        c.pos += usize::from(n);
        let s: String = name.iter().filter(|b| (b' '..=b'z').contains(b)).map(|&b| char::from(b)).collect();
        out.push((id, s));
    }
    out
}

fn wps4_char_props(p: &[u8], fonts: &[(u8, String)], dos: bool) -> RunProps {
    let mut rp = RunProps::default();
    let g = |i: usize| p.get(i).copied().unwrap_or(0);
    let fl = g(0);
    rp.bold = fl & 1 != 0;
    rp.italic = fl & 2 != 0;
    rp.strike = fl & 4 != 0;
    if p.len() > 2 && !dos {
        rp.font = fonts.iter().find(|f| f.0 == g(2)).map(|f| f.1.clone()).filter(|s| !s.is_empty());
    }
    rp.underline = g(3) != 0;
    if g(4) >= 8 {
        rp.size = Some(u16::from(g(4)));
    }
    match g(5) as i8 {
        0 => {}
        v if v > 0 => rp.superscript = true,
        _ => rp.subscript = true,
    }
    rp
}

fn wps4_para_props(p: &[u8]) -> Option<ParaProps> {
    let mut pp = ParaProps::default();
    let mut c = Cur::new(p, 3);
    while let Some(tag) = c.u8() {
        match tag {
            0x02 | 0x09..=0x0E | 0x10 | 0x18 | 0x1A | 0x1B => {
                c.u8()?;
            }
            0x05 => {
                pp.align = match c.u8()? {
                    1 => Align::Center,
                    2 => Align::Right,
                    3 => Align::Justify,
                    _ => Align::Left,
                };
            }
            0x07 => pp.keep_lines = c.u8()? == 1,
            0x08 => pp.keep_next = c.u8()? == 1,
            0x0F => {
                let n = c.u8()? as i8;
                let start = c.pos;
                let _flag = c.u8()?;
                let items = usize::from(c.u8()?);
                if n < 2 || usize::from(n as u8) != 2 + 3 * items {
                    break;
                }
                let mut tabs = Vec::new();
                for i in 0..items {
                    let pos = i32::from(u16_at(p, start + 2 + 2 * i)? as i16);
                    let t = *p.get(start + 2 + 2 * items + i)?;
                    let kind = match t & 3 {
                        1 => TabKind::Center,
                        2 => TabKind::Right,
                        3 => TabKind::Decimal,
                        _ => TabKind::Left,
                    };
                    let leader = match t >> 3 {
                        1 => TabLeader::Dot,
                        2 => TabLeader::Hyphen,
                        3 => TabLeader::Underscore,
                        _ => TabLeader::None,
                    };
                    if pos >= 0 {
                        tabs.push(TabStop { pos, kind, leader });
                    }
                }
                pp.tabs = tabs;
                c.pos = start + usize::from(n as u8);
            }
            0x11..=0x17 => {
                let v = i32::from(c.u16()? as i16);
                match tag {
                    0x11 => pp.indent_right = v,
                    0x12 | 0x13 => pp.indent_left = v,
                    0x14 => pp.first_line = v,
                    0x15 => {
                        if (250..=480).contains(&v) {
                            pp.line = Some(LineSpacing::Auto(v as u32));
                        }
                    }
                    0x16 => pp.space_before = (v > 0).then_some(v as u32),
                    0x17 => pp.space_after = (v > 0).then_some(v as u32),
                    _ => {}
                }
            }
            // Okänd tagg: resten av posten går inte att tolka.
            _ => break,
        }
    }
    // Negativt sammanlagt indrag (hängande indrag före marginalen) går inte att visa.
    if pp.indent_left.saturating_add(pp.first_line) < 0 {
        pp.first_line = -pp.indent_left;
    }
    Some(pp)
}

/// Teckentabell 437 (IBM PC) för 0x80–0xFF.
const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}";

fn byte_table(dos: bool) -> Vec<char> {
    if dos {
        (0u8..0x80).map(char::from).chain(CP437_HIGH.chars()).collect()
    } else {
        (0u8..=255)
            .map(|b| encoding_rs::WINDOWS_1252.decode_without_bom_handling(&[b]).0.chars().next().unwrap_or('\u{FFFD}'))
            .collect()
    }
}

fn wps4(d: &[u8], dos: bool) -> Result<Doc, String> {
    let h = wps4_header(d, dos).ok_or("trasigt Works-huvud")?;
    let fonts = wps4_fonts(d, h.font);
    let chp = wps4_fods(d, h.btec, &|p| Some(wps4_char_props(p, &fonts, dos)));
    let pap = wps4_fods(d, h.btep, &wps4_para_props);
    let table = byte_table(dos);
    let zone = |z: (usize, usize)| -> Option<Vec<Block>> {
        if z.1 <= z.0 {
            return None;
        }
        let mut b = Builder::new();
        wps4_text(&mut b, d, z, &chp, &pap, &table);
        let blocks = b.finish_blocks();
        blocks.iter().any(|bl| !matches!(bl, Block::Para(p) if p.plain().trim().is_empty())).then_some(blocks)
    };
    let mut b = Builder::new();
    if h.zones[2].1 > h.zones[2].0 {
        wps4_text(&mut b, d, h.zones[2], &chp, &pap, &table);
    }
    let mut doc = b.finish();
    if let Some(hd) = zone(h.zones[0]) {
        doc.last_section.header = hd;
    }
    if let Some(ft) = zone(h.zones[1]) {
        doc.last_section.footer = ft;
    }
    Ok(doc)
}

fn wps4_text(b: &mut Builder, d: &[u8], (start, end): (usize, usize), chp: &[Run<RunProps>], pap: &[Run<ParaProps>], table: &[char]) {
    let end = end.min(d.len());
    for pos in start..end {
        let c = d[pos];
        b.rp = fod_at(chp, pos).cloned().unwrap_or_default();
        match c {
            0x02 => {
                let rp = b.rp.clone();
                b.field(FieldKind::Page, "1", rp);
            }
            0x09 => b.tab(),
            0x0A => {
                b.pp = fod_at(pap, pos).cloned().unwrap_or_default();
                b.end_para();
            }
            0x0B => b.line_break(),
            0x0C => b.page_break(),
            0x11 => b.ch('\u{2011}'),
            0x12 => b.ch('\u{A0}'),
            0x00..=0x1F => {}
            _ => b.ch(table[usize::from(c)]),
        }
    }
    if !b.para_empty() {
        b.pp = fod_at(pap, end.saturating_sub(1)).cloned().unwrap_or_default();
    }
}

// ------------------------------------------------------------------ Works 5–8

/// En del i indexet i `CONTENTS`.
#[derive(Clone)]
struct Entry {
    name: [u8; 4],
    kind: [u8; 4],
    begin: usize,
    len: usize,
}

/// Läser indexet; `None` om strömmen inte är ett Works 5–8-ordbehandlingsdokument.
fn wps8_index(d: &[u8]) -> Option<Vec<Entry>> {
    if !(d.starts_with(b"CHNKWKS ") || d.starts_with(b"CHNKINK ")) {
        return None;
    }
    let mut total = usize::from(u16_at(d, 0x0C)?);
    let mut out = Vec::new();
    let mut pos = 0x18usize;
    let mut blocks = 0;
    while total > 0 && blocks < 64 {
        blocks += 1;
        let n_local = usize::from(u16_at(d, pos + 2)?);
        let next = u32_at(d, pos + 4)?;
        if n_local > 0x20 {
            break;
        }
        let mut p = pos + 8;
        for _ in 0..n_local {
            if total == 0 {
                break;
            }
            let cch = usize::from(u16_at(d, p)?);
            if cch < 10 || p + cch > d.len() {
                break;
            }
            if cch >= 0x18 {
                let name: [u8; 4] = d[p + 2..p + 6].try_into().ok()?;
                let kind: [u8; 4] = d[p + 12..p + 16].try_into().ok()?;
                let begin = u32_at(d, p + 16)? as usize;
                let len = u32_at(d, p + 20)? as usize;
                if begin.checked_add(len).is_some_and(|e| e <= d.len()) {
                    out.push(Entry { name, kind, begin, len });
                }
            }
            p += cch;
            total -= 1;
        }
        if next == 0xFFFF_FFFF || (next as usize) <= pos {
            break;
        }
        pos = next as usize;
    }
    out.iter().any(|e| &e.name == b"TEXT" && &e.kind == b"TEXT").then_some(out)
}

/// Ett värde i Works 5–8:s taggade egenskapsstruktur.
struct Item {
    id: u8,
    kind: u8,
    value: i64,
    /// Innehållet för sammansatta värden (typ 0x8_).
    block: Option<(usize, usize)>,
}

/// Läser en egenskapsstruktur: ett u16-värde, sedan poster (typ, id) med värde.
fn wps8_items(d: &[u8], start: usize, end: usize) -> Vec<Item> {
    let mut out = Vec::new();
    let mut c = Cur::new(&d[..end.min(d.len())], start);
    if c.u16().is_none() {
        return out;
    }
    while !c.eof() && out.len() < 256 {
        let Some(tag) = c.u16() else { break };
        let (kind, id) = ((tag >> 8) as u8, tag as u8);
        if kind & 5 != 0 {
            break;
        }
        let item = match kind >> 4 {
            0 => Item { id, kind, value: 0, block: None },
            1 => {
                let v = c.u16();
                let Some(v) = v else { break };
                let v = if kind == 0x12 { i64::from(v & 0xFF) } else { i64::from(v) };
                Item { id, kind, value: v, block: None }
            }
            2 => {
                if kind == 0x2A && c.skip(4).is_none() {
                    break;
                }
                let Some(v) = c.u32() else { break };
                Item { id, kind, value: i64::from(v as i32), block: None }
            }
            8 => {
                let at = c.pos - 2;
                let Some(sz) = c.u16().map(usize::from) else { break };
                let e = at + 2 + sz;
                if sz % 2 != 0 || e > end {
                    break;
                }
                c.pos = e;
                Item { id, kind, value: 0, block: Some((at + 4, e)) }
            }
            _ => break,
        };
        out.push(item);
    }
    out
}

/// Läser 512-byte-formatsidorna (FDPC eller FDPP).
fn wps8_fods<T>(d: &[u8], ix: &[Entry], name: &[u8; 4], parse: &dyn Fn(&[u8], usize, usize) -> Option<T>) -> Vec<Run<T>> {
    let mut pages: Vec<&Entry> = ix.iter().filter(|e| &e.name == name && &e.kind == name).collect();
    pages.sort_by_key(|e| e.begin);
    let mut out = Vec::new();
    for e in pages {
        let pg = &d[e.begin..e.begin + e.len];
        let Some(cfod) = u16_at(pg, 0).map(usize::from) else { continue };
        if 8 + 6 * cfod > pg.len() {
            continue;
        }
        for j in 0..cfod {
            let Some(end) = u32_at(pg, 4 + 4 * (j + 1)) else { break };
            let Some(bf) = u16_at(pg, 4 + 4 * (cfod + 1) + 2 * j).map(usize::from) else { break };
            let props = if bf == 0 {
                None
            } else {
                u16_at(pg, bf).and_then(|sz| {
                    let s = bf + 2;
                    let e = (bf + usize::from(sz)).min(pg.len());
                    (e > s).then(|| parse(pg, s, e)).flatten()
                })
            };
            out.push(Run { end: end as usize, props });
        }
    }
    out.sort_by_key(|r| r.end);
    out
}

fn wps8_font_names(d: &[u8], ix: &[Entry]) -> Vec<String> {
    let mut out = Vec::new();
    let Some(e) = ix.iter().find(|e| &e.name == b"FONT" && &e.kind == b"FONT") else { return out };
    let t = &d[e.begin..e.begin + e.len];
    let Some(n) = u32_at(t, 4).map(|v| v as usize) else { return out };
    if n > t.len() / 4 {
        return out;
    }
    let mut c = Cur::new(t, 20 + 4 * n);
    while out.len() < n {
        let Some(len) = c.u16().map(usize::from) else { break };
        let Some(raw) = t.get(c.pos..c.pos + 2 * len) else { break };
        c.pos += 2 * len;
        if c.skip(4).is_none() {
            break;
        }
        let units: Vec<u16> = raw.chunks_exact(2).map(|w| u16::from_le_bytes([w[0], w[1]])).collect();
        out.push(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string());
    }
    out
}

/// Teckenformat. Andra fältet: tecknet är en specialkod (fotnot, fält) och ska inte visas.
fn wps8_char_props(d: &[u8], s: usize, e: usize, fonts: &[String]) -> (RunProps, bool) {
    let mut rp = RunProps::default();
    let mut special = false;
    for it in wps8_items(d, s, e) {
        let on = it.kind == 0x0A;
        match it.id {
            0x00 => special = it.value != 0,
            0x02 => rp.bold = on,
            0x03 => rp.italic = on,
            0x0C => {
                let half = it.value / 6350;
                if (8..=800).contains(&half) {
                    rp.size = Some(half as u16);
                }
            }
            0x0F => match it.value {
                1 => rp.superscript = true,
                2 => rp.subscript = true,
                _ => {}
            },
            0x10 => rp.strike = on,
            0x13 => rp.small_caps = on,
            0x14 => rp.caps = on,
            0x1E => match it.value {
                0 => {}
                3 | 23 => rp.double_underline = true,
                _ => rp.underline = true,
            },
            0x24 => {
                if let Some((bs, be)) = it.block
                    && let Some(first) = wps8_items(d, bs, be).first()
                    && first.kind == 0x18
                {
                    rp.font = fonts.get(first.value as usize).filter(|s| !s.is_empty()).cloned();
                }
            }
            _ => {}
        }
    }
    (rp, special)
}

fn wps8_para_props(d: &[u8], s: usize, e: usize) -> ParaProps {
    let mut pp = ParaProps::default();
    let twips = |v: i64| (v / 635).clamp(-31680, 31680) as i32;
    for it in wps8_items(d, s, e) {
        match it.id {
            0x04 => {
                pp.align = match it.value {
                    1 => Align::Right,
                    2 => Align::Center,
                    3 => Align::Justify,
                    _ => Align::Left,
                }
            }
            0x0C => pp.first_line = twips(it.value),
            0x0D => pp.indent_left = twips(it.value),
            0x0E => pp.indent_right = twips(it.value),
            0x12 => pp.space_before = Some(twips(it.value).max(0) as u32),
            0x13 => pp.space_after = Some(twips(it.value).max(0) as u32),
            _ => {}
        }
    }
    if pp.indent_left.saturating_add(pp.first_line) < 0 {
        pp.first_line = -pp.indent_left;
    }
    pp
}

/// Textdelarna i TEXT: (början, slut, slag) där slag 1 = brödtext, 6 = sidhuvud, 7 = sidfot.
fn wps8_zones(d: &[u8], ix: &[Entry], text: &Entry) -> Vec<(usize, usize, i64)> {
    let whole = vec![(text.begin, text.begin + text.len, 1)];
    let Some(e) = ix.iter().find(|e| &e.name == b"STRS" && &e.kind == b"PLC ") else { return whole };
    let t = &d[e.begin..e.begin + e.len];
    let Some(n) = u32_at(t, 0).map(|v| v as usize).filter(|&n| n > 0 && n < 4096) else { return whole };
    let mut out = Vec::new();
    let mut pos = text.begin;
    let mut data = 12 + 4 * (n + 1);
    for k in 0..n {
        let Some(chars) = u32_at(t, 12 + 4 * k).map(|v| v as usize) else { return whole };
        let Some(end) = chars.checked_mul(2).and_then(|b| pos.checked_add(b)).filter(|&e| e <= text.begin + text.len) else { return whole };
        // Postens data: längd (u16, inklusive längden) och en struktur där id 0 är delens slag.
        let Some(len) = u16_at(t, data).map(usize::from).filter(|&l| l >= 2) else { return whole };
        let kind = wps8_items(t, data + 2, (data + len).min(t.len())).iter().find(|i| i.id == 0 && i.kind == 0x22).map_or(-1, |i| i.value);
        data += len;
        out.push((pos, end, kind));
        pos = end;
    }
    if out.iter().any(|z| z.2 == 1) { out } else { whole }
}

fn wps8(d: &[u8], ix: &[Entry]) -> Result<Doc, String> {
    let text = ix.iter().find(|e| &e.name == b"TEXT" && &e.kind == b"TEXT").ok_or("Works-dokumentet saknar text")?;
    let fonts = wps8_font_names(d, ix);
    let chp = wps8_fods(d, ix, b"FDPC", &|pg, s, e| Some(wps8_char_props(pg, s, e, &fonts)));
    let pap = wps8_fods(d, ix, b"FDPP", &|pg, s, e| Some(wps8_para_props(pg, s, e)));
    let zones = wps8_zones(d, ix, text);
    let mut b = Builder::new();
    for &(s, e, kind) in &zones {
        if kind == 1 {
            wps8_text(&mut b, d, s, e, &chp, &pap);
        }
    }
    let mut doc = b.finish();
    // Works 5–8:s standardformat (formatmallen läses inte): Times New Roman 10 punkter, som i LibreOffice.
    doc.default_font = Some("Times New Roman".into());
    doc.default_size = Some(20);
    for &(s, e, kind) in &zones {
        if kind == 6 || kind == 7 {
            let mut hb = Builder::new();
            wps8_text(&mut hb, d, s, e, &chp, &pap);
            let blocks = hb.finish_blocks();
            if blocks.iter().any(|bl| !matches!(bl, Block::Para(p) if p.plain().trim().is_empty())) {
                let t = if kind == 6 { &mut doc.last_section.header } else { &mut doc.last_section.footer };
                if t.is_empty() {
                    *t = blocks;
                }
            }
        }
    }
    Ok(doc)
}

fn wps8_text(b: &mut Builder, d: &[u8], start: usize, end: usize, chp: &[Run<(RunProps, bool)>], pap: &[Run<ParaProps>]) {
    let end = end.min(d.len());
    let mut pos = start;
    while pos + 1 < end {
        let at = pos;
        let u = u16::from_le_bytes([d[pos], d[pos + 1]]);
        pos += 2;
        let (rp, special) = fod_at(chp, at).cloned().unwrap_or_default();
        b.rp = rp;
        match u {
            0x09 => b.tab(),
            0x0A => b.line_break(),
            0x0C => b.page_break(),
            0x0D | 0x0E => {
                b.pp = fod_at(pap, at).cloned().unwrap_or_default();
                b.end_para();
            }
            0x1E => b.ch('\u{2011}'),
            0x1F => b.ch('\u{A0}'),
            0x23 if special => {}
            0xFFFC => {}
            0x00..=0x1F => {}
            0xD800..=0xDBFF => {
                if pos + 1 < end {
                    let lo = u16::from_le_bytes([d[pos], d[pos + 1]]);
                    if let Some(Ok(c)) = char::decode_utf16([u, lo]).next() {
                        b.ch(c);
                        pos += 2;
                    }
                }
            }
            _ => {
                if let Some(c) = char::from_u32(u32::from(u)) {
                    b.ch(c);
                }
            }
        }
    }
    if !b.para_empty() {
        b.pp = fod_at(pap, end.saturating_sub(2)).cloned().unwrap_or_default();
    }
}

#[cfg(test)]
mod tests;
