//! WordPerfect 5.0/5.1/5.2 (huvud med större version 0).
//!
//! I texten är 0x0A hård radbrytning (styckeslut), 0x0D mjuk radbrytning, 0x0C hård sidbrytning,
//! 0x20–0x7E ASCII, 0x80–0xBF enbytekoder, 0xC0–0xCF koder med fast längd (specialtecken, tabb,
//! indrag, format på/av) och 0xD0–0xFF grupper med variabel längd, där längden och koden står både
//! först och sist. Sidhuvuden och fotnoter ligger inbäddade i sina grupper.

use super::build::{Builder, u16_at};
use super::chars;
use crate::legacy::model::*;

/// Storlek (inklusive koden) för koderna 0xC0–0xCF.
const FIXED_SIZE: [usize; 16] = [4, 9, 11, 3, 3, 5, 6, 7, 4, 5, 6, 6, 8, 10, 10, 12];
const MAX_DEPTH: u8 = 3;

struct State<'f> {
    b: Builder,
    depth: u8,
    /// Teckensnitten i dokumentet (nummer i teckensnittskoden → namn och storlek i halvpunkter).
    fonts: &'f [(Option<String>, Option<u16>)],
}

pub fn read(data: &[u8], doc_ptr: usize) -> Result<Doc, String> {
    let text = data.get(doc_ptr..).ok_or("trasigt WordPerfect-huvud")?;
    let fonts = fonts(data, doc_ptr);
    let mut st = State { b: Builder::new(), depth: 0, fonts: &fonts };
    // WordPerfect 5 har inget grundteckensnitt i filen; LibreOffice (libwpd) använder Times New Roman 12.
    st.b.doc.default_font = Some("Times New Roman".into());
    st.b.doc.default_size = Some(24);
    parse(&mut st, text);
    Ok(st.b.finish())
}

/// Teckensnittslistan ur prefixpaketen: "använda teckensnitt" (typ 2 i 5.0, 15 i 5.1) med
/// namnens plats i namnpoolen (typ 7).
fn fonts(d: &[u8], doc_ptr: usize) -> Vec<(Option<String>, Option<u16>)> {
    let mut packets = Vec::new();
    let mut pos = 16usize;
    for _ in 0..64 {
        // Indexblock: typ 0xFFFB, 5 index, blockstorlek 50, nästa block.
        if u16_at(d, pos) != Some(0xFFFB) || u16_at(d, pos + 2) != Some(5) || u16_at(d, pos + 4) != Some(50) {
            break;
        }
        for k in 0..4 {
            let o = pos + 10 + 10 * k;
            let (Some(t), Some(size), Some(off)) = (u16_at(d, o), super::build::u32_at(d, o + 2), super::build::u32_at(d, o + 6)) else { break };
            packets.push((t, off as usize, size as usize));
        }
        let next = super::build::u32_at(d, pos + 6).unwrap_or(0) as usize;
        if next <= pos || next >= doc_ptr {
            break;
        }
        pos = next;
    }
    let get = |t: u16| packets.iter().find(|p| p.0 == t).and_then(|&(_, o, s)| d.get(o..o.checked_add(s)?));
    let pool = get(7).unwrap_or(&[]);
    let (list, wp51) = match (get(15), get(2)) {
        (Some(l), _) => (l, true),
        (None, Some(l)) => (l, false),
        _ => return Vec::new(),
    };
    list.chunks_exact(86)
        .map(|e| {
            let name = u16_at(e, 18).and_then(|o| pool.get(usize::from(o)..)).and_then(|s| {
                let end = s.iter().position(|&b| b == 0)?;
                let raw: String = s[..end].iter().map(|&b| char::from(b)).collect();
                // "Arial  (TT)" → "Arial".
                let raw = raw.split(" (").next().unwrap_or("").to_string();
                super::clean_font_name(&raw)
            });
            let size = if wp51 { u16_at(e, 47).filter(|&s| (100..=50 * 400).contains(&s)).map(|s| s / 25) } else { None };
            (name, size)
        })
        .collect()
}

fn sub_document(st: &State<'_>, d: &[u8]) -> Option<Vec<Block>> {
    if st.depth >= MAX_DEPTH || d.is_empty() {
        return None;
    }
    let mut sub = State { b: Builder::new(), depth: st.depth + 1, fonts: st.fonts };
    parse(&mut sub, d);
    let blocks = sub.b.finish_blocks();
    let any = blocks.iter().any(|bl| !matches!(bl, Block::Para(p) if p.content.is_empty()));
    any.then_some(blocks)
}

fn attr(b: &mut Builder, a: u8, on: bool) {
    if a <= 4 {
        b.relative_size(a, on);
        return;
    }
    let rp = &mut b.rp;
    match a {
        5 => rp.superscript = on,
        6 => rp.subscript = on,
        8 => rp.italic = on,
        11 => rp.double_underline = on,
        12 => rp.bold = on,
        13 => rp.strike = on,
        14 => rp.underline = on,
        15 => rp.small_caps = on,
        _ => {}
    }
}

fn parse(st: &mut State<'_>, d: &[u8]) {
    let mut i = 0usize;
    while i < d.len() {
        let c = d[i];
        match c {
            0x0A => st.b.end_para(),
            0x0B | 0x0D => st.b.ch(' '),
            0x0C => st.b.page_break(),
            0x20..=0x7E => st.b.ch(char::from(c)),
            0x8C | 0x90 | 0x99 => st.b.end_para(),
            0x93..=0x95 => st.b.ch(' '),
            0xA0 => st.b.ch('\u{A0}'),
            0xA9..=0xAB => st.b.ch('-'),
            0xC0..=0xCF => {
                i += fixed(st, d, i);
                continue;
            }
            0xD0..=0xFE => {
                i += variable(st, d, i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

fn fixed(st: &mut State<'_>, d: &[u8], i: usize) -> usize {
    let code = d[i];
    let size = FIXED_SIZE[usize::from(code - 0xC0)];
    if d.get(i + size - 1) != Some(&code) {
        return 1;
    }
    let a = d[i + 1];
    let b = &mut st.b;
    match code {
        0xC0 => {
            if let Some(ch) = chars::wp5(d[i + 2], a) {
                b.ch(ch);
            }
        }
        0xC1 => {
            let kind = (a & 0xE8) >> 3;
            if b.para_empty() {
                match kind {
                    0x0C => b.temp_align = Some(Align::Right),
                    0x18 | 0x1C => b.temp_align = Some(Align::Center),
                    0x10 => b.temp_first = b.temp_first.saturating_sub(720),
                    0x00 => b.temp_first = b.temp_first.saturating_add(720),
                    _ => b.tab(),
                }
            } else if kind != 0x10 {
                b.tab();
            }
        }
        0xC2 => {
            if b.para_empty() {
                b.temp_indent = b.temp_indent.saturating_add(720);
            } else {
                b.tab();
            }
        }
        0xC3 => attr(b, a, true),
        0xC4 => attr(b, a, false),
        _ => {}
    }
    size
}

fn variable(st: &mut State<'_>, d: &[u8], i: usize) -> usize {
    let code = d[i];
    let Some(len) = u16_at(d, i + 2).map(usize::from) else { return 1 };
    let total = len + 4;
    let sub = d[i + 1];
    if len < 4 || u16_at(d, i + total - 4) != Some(len as u16) || d.get(i + total - 2) != Some(&sub) || d.get(i + total - 1) != Some(&code) {
        return 1;
    }
    // Gruppens data (utan kod, undergrupp, längd och avslutningen).
    let data = &d[i + 4..i + total - 4];
    match code {
        // Sidformat: radavstånd och justering.
        0xD0 => match sub {
            0x02 => {
                if let Some(v) = u16_at(data, 2) {
                    let lines = f64::from(v >> 8) + f64::from(v & 0xFF) / 255.0;
                    if (0.5..=5.0).contains(&lines) {
                        st.b.pp.line = if (lines - 1.0).abs() < 0.01 { None } else { Some(LineSpacing::Auto((lines * 240.0).round() as u32)) };
                    }
                }
            }
            0x06 => {
                if let Some(&j) = data.get(1) {
                    st.b.pp.align = match j {
                        1 | 4 => Align::Justify,
                        2 => Align::Center,
                        3 => Align::Right,
                        _ => Align::Left,
                    };
                }
            }
            _ => {}
        },
        // Teckensnitt: färg och storlek (namnen står i en separat tabell som inte läses).
        0xD1 => match sub {
            0x00 => {
                if let Some(&[r, g, b]) = data.get(3..6) {
                    st.b.rp.color = if (r, g, b) == (0, 0, 0) { None } else { Some(Rgb(r, g, b)) };
                }
            }
            0x01 => {
                // Namn och storlek kommer ur teckensnittslistan. Storleken tas bara med när listan är
                // 5.1:s (typ 15); i 5.0-filer och filer utan lista stämmer den inte med LibreOffice.
                if let Some((name, size)) = data.get(25).and_then(|&n| st.fonts.get(usize::from(n))) {
                    if name.is_some() {
                        st.b.rp.font = name.clone();
                    }
                    if size.is_some() {
                        st.b.set_size(*size);
                    }
                    if size.is_some()
                        && total >= 36
                        && let Some(sz) = u16_at(data, 28).filter(|&s| (100..=50 * 400).contains(&s))
                    {
                        st.b.set_size(Some(sz / 25));
                    }
                }
            }
            _ => {}
        },
        // Sidhuvud/sidfot: förekomst på plats 7, texten från plats 18.
        0xD5 => {
            if sub <= 3
                && data.get(7).is_some_and(|&o| o != 0)
                && let Some(blocks) = data.get(18..).and_then(|t| sub_document(st, t))
            {
                let s = &mut st.b.doc.last_section;
                let target = if sub < 2 { &mut s.header } else { &mut s.footer };
                if target.is_empty() {
                    *target = blocks;
                }
            }
        }
        // Fotnot (0) och slutnot (1): flaggor, nummer, sedan uppgifter om sidor, sedan texten.
        0xD6 => {
            let start = if sub == 0 { data.get(3).map(|&n| 4 + 2 * (usize::from(n) + 1) + 9) } else { Some(7) };
            if sub <= 1
                && st.depth == 0
                && let Some(start) = start
            {
                let blocks = data.get(start..).and_then(|t| sub_document(st, t)).unwrap_or_else(|| vec![Block::Para(Para::default())]);
                let idx = st.b.doc.notes.len();
                st.b.doc.notes.push(Note { endnote: sub == 1, blocks });
                let rp = st.b.rp.clone();
                st.b.note_ref(idx, rp);
            }
        }
        // Tabeller: ny cell, ny rad, tabellen slut.
        0xDC => match sub {
            0x00 => st.b.table_cell(),
            0x01 => st.b.table_row(),
            0x02 => st.b.table_off(),
            _ => {}
        },
        0xDD => match sub {
            0x01 | 0x03 => st.b.table_row(),
            0x02 => st.b.table_off(),
            _ => {}
        },
        _ => {}
    }
    total
}
