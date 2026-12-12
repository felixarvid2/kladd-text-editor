//! WordPerfect 6 och senare (filversion 2.x).
//!
//! Efter huvudet följer ett index över "prefixpaket" (teckensnitt, sidhuvudens text, fotnoternas
//! text …) och sedan dokumenttexten. I texten är 0x01–0x20 bokstäver med accent, 0x21–0x7F ASCII,
//! 0x80–0xCF enbytekoder (mellanslag, styckeslut, sidbrytning, tabellceller), 0xD0–0xEF grupper med
//! variabel längd (storlek först och sist, så att de kan kontrolleras) och 0xF0–0xFE grupper med fast
//! längd (specialtecken, format på/av).

use super::build::{Builder, Cur, u16_at, u32_at};
use super::{chars, clean_font_name, wpu_to_twips};
use crate::legacy::model::*;

/// Storlek (inklusive koden) för grupperna 0xF0–0xFE.
const FIXED_SIZE: [usize; 15] = [4, 5, 3, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 8, 8];
/// Hur djupt sidhuvuden/fotnoter får nästlas (de är egna textströmmar).
const MAX_DEPTH: u8 = 3;

/// Ett prefixpaket ur indexet.
#[derive(Clone, Copy)]
struct Packet {
    kind: u8,
    offset: usize,
    size: usize,
}

struct Ctx<'a> {
    data: &'a [u8],
    /// Prefixpaketen; prefix-id n är `packets[n - 1]`.
    packets: Vec<Packet>,
    /// Hur många byte sidhuvuden och fotnoter får läsas sammanlagt (många koder som pekar på samma
    /// stora paket ska inte ge kvadratisk tid).
    budget: std::cell::Cell<usize>,
}

impl Ctx<'_> {
    fn packet(&self, id: u16) -> Option<(Packet, &[u8])> {
        let p = *self.packets.get(usize::from(id).checked_sub(1)?)?;
        let d = self.data.get(p.offset..p.offset.checked_add(p.size)?)?;
        Some((p, d))
    }

    /// Teckensnittsnamnet i ett teckensnittspaket (typ 0x55).
    fn font_name(&self, id: u16) -> Option<String> {
        let (p, d) = self.packet(id)?;
        if p.kind != 0x55 {
            return None;
        }
        // 22 byte mått och egenskaper, sedan namnets längd i byte och namnet som (tecken, uppsättning).
        let len = usize::from(u16_at(d, 22)?);
        let raw = d.get(24..24usize.checked_add(len)?.min(d.len()))?;
        let mut s = String::new();
        for w in raw.chunks_exact(2) {
            if w == [0, 0] {
                break;
            }
            if let Some(c) = chars::wp6(w[1], w[0]) {
                s.push(c);
            }
        }
        clean_font_name(&s)
    }

    /// Texten i ett textpaket (typ 0x08): sidhuvud, sidfot, fotnot.
    fn text_packet(&self, id: u16) -> Option<Vec<u8>> {
        let (p, d) = self.packet(id)?;
        if p.kind != 0x08 {
            return None;
        }
        let mut c = Cur::new(d, 0);
        let n = c.u16()?;
        c.skip(4)?;
        let mut sizes = Vec::new();
        for _ in 0..n.min(256) {
            sizes.push(c.u32()? as usize);
        }
        let mut out = Vec::new();
        for s in sizes {
            let end = c.pos.checked_add(s)?;
            out.extend_from_slice(d.get(c.pos..end)?);
            c.pos = end;
        }
        Some(out)
    }
}

/// Läser prefixindexet. Fel i indexet ger bara ett tomt index (texten går ändå att läsa).
fn packets(b: &[u8]) -> Vec<Packet> {
    let mut out = Vec::new();
    let Some(ix) = u16_at(b, 14).map(usize::from) else { return out };
    let Some(n) = u16_at(b, ix + 2) else { return out };
    // Indexhuvudet räknas med i antalet; posterna (14 byte) följer direkt efter det.
    for k in 1..usize::from(n).min(4096) {
        let o = ix + 14 * k;
        let (Some(&kind), Some(size), Some(offset)) = (b.get(o + 1), u32_at(b, o + 6), u32_at(b, o + 10)) else { break };
        out.push(Packet { kind, offset: offset as usize, size: size as usize });
    }
    out
}

struct State<'a, 'c> {
    ctx: &'c Ctx<'a>,
    b: Builder,
    /// Text som WordPerfect markerat som ogiltig (ångra-information) hoppas över.
    undo: bool,
    /// Inne i en fotnotsreferens: texten fram till "fotnot av" är bara numret.
    in_note: bool,
    depth: u8,
}

/// Läser dokumentet.
pub fn read(data: &[u8], doc_ptr: usize) -> Result<Doc, String> {
    let ctx = Ctx { data, packets: packets(data), budget: std::cell::Cell::new(data.len().saturating_mul(4).saturating_add(1 << 20)) };
    let mut st = State { ctx: &ctx, b: Builder::new(), undo: false, in_note: false, depth: 0 };
    // Grundteckensnitt (paket 0x25): antal prefix-id, teckensnittspaketet, storlek i 1/50 punkt.
    if let Some(p) = ctx.packets.iter().find(|p| p.kind == 0x25)
        && let Some(d) = data.get(p.offset..p.offset.saturating_add(p.size))
    {
        if let Some(pid) = u16_at(d, 2) {
            st.b.doc.default_font = ctx.font_name(pid);
        }
        if let Some(sz) = u16_at(d, 4).filter(|&s| (100..=50 * 400).contains(&s)) {
            st.b.doc.default_size = Some(sz / 25);
        }
    }
    // Utan grundteckensnitt i filen: samma som LibreOffice (libwpd), Times New Roman 12.
    if st.b.doc.default_font.is_none() {
        st.b.doc.default_font = Some("Times New Roman".into());
    }
    if st.b.doc.default_size.is_none() {
        st.b.doc.default_size = Some(24);
    }
    let text = data.get(doc_ptr..).ok_or("trasigt WordPerfect-huvud")?;
    parse(&mut st, text);
    Ok(st.b.finish())
}

/// Läser en egen textström (sidhuvud, fotnot) till stycken.
fn sub_document(st: &State<'_, '_>, id: u16) -> Option<Vec<Block>> {
    if st.depth >= MAX_DEPTH {
        return None;
    }
    let bytes = st.ctx.text_packet(id)?;
    st.ctx.budget.set(st.ctx.budget.get().checked_sub(bytes.len())?);
    let mut sub = State { ctx: st.ctx, b: Builder::new(), undo: false, in_note: false, depth: st.depth + 1 };
    parse(&mut sub, &bytes);
    let blocks = sub.b.finish_blocks();
    // Bara tomma stycken = inget innehåll.
    let any = blocks.iter().any(|bl| !matches!(bl, Block::Para(p) if p.content.is_empty()));
    any.then_some(blocks)
}

pub(super) fn attr(b: &mut Builder, a: u8, on: bool) {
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

fn parse(st: &mut State<'_, '_>, d: &[u8]) {
    let mut i = 0usize;
    while i < d.len() {
        let c = d[i];
        match c {
            0x00 => i += 1,
            0x01..=0x7F => {
                if !st.undo && !st.in_note {
                    let ch = if c <= 0x20 { chars::wp6_low(c) } else { Some(char::from(c)) };
                    if let Some(ch) = ch {
                        st.b.ch(ch);
                    }
                }
                i += 1;
            }
            0x80..=0xCF => {
                // En hård radbrytning avslutar alltid en fotnotsreferens (om "fotnot av" saknas).
                if st.in_note && matches!(c, 0x87 | 0xB4..=0xB9 | 0xC7..=0xCC) {
                    st.in_note = false;
                }
                if !st.undo && !st.in_note {
                    single(st, c);
                }
                i += 1;
            }
            0xD0..=0xEF => i += variable(st, d, i),
            0xF0..=0xFE => i += fixed(st, d, i),
            0xFF => i += 1,
        }
    }
}

fn single(st: &mut State<'_, '_>, c: u8) {
    let b = &mut st.b;
    match c {
        0x80 | 0xBA..=0xBC | 0xCD..=0xCF => b.ch(' '),
        0x81 => b.ch('\u{A0}'),
        0x84 => b.ch('-'),
        0x87 | 0xB5..=0xB9 | 0xC8..=0xCC => b.end_para(),
        0xB4 | 0xC7 => b.page_break(),
        0xBD..=0xBF => b.table_off(),
        0xC0..=0xC5 => b.table_row(),
        0xC6 => b.table_cell(),
        _ => {}
    }
}

/// Grupp med fast längd. Ger antal byte att hoppa fram.
fn fixed(st: &mut State<'_, '_>, d: &[u8], i: usize) -> usize {
    let code = d[i];
    let size = FIXED_SIZE[usize::from(code - 0xF0)];
    // Gruppen slutar med samma kod; annars är det ingen grupp.
    if d.get(i + size - 1) != Some(&code) {
        return 1;
    }
    let (a, b1) = (d[i + 1], d.get(i + 2).copied().unwrap_or(0));
    match code {
        0xF1 => match a {
            0 => st.undo = true,
            1 => st.undo = false,
            _ => {}
        },
        _ if st.undo || st.in_note => {}
        0xF0 => {
            if let Some(ch) = chars::wp6(b1, a) {
                st.b.ch(ch);
            }
        }
        0xF2 => attr(&mut st.b, a, true),
        0xF3 => attr(&mut st.b, a, false),
        _ => {}
    }
    size
}

/// Grupp med variabel längd. Ger antal byte att hoppa fram (1 om gruppen inte stämmer).
fn variable(st: &mut State<'_, '_>, d: &[u8], i: usize) -> usize {
    let code = d[i];
    let Some(size) = u16_at(d, i + 2).map(usize::from) else { return 1 };
    if size < 7 || u16_at(d, i + size - 3) != Some(size as u16) || d.get(i + size - 1) != Some(&code) {
        return 1;
    }
    let sub = d[i + 1];
    let g = &d[i..i + size];
    let mut c = Cur::new(g, 4);
    let Some(flags) = c.u8() else { return size };
    let mut prefix = Vec::new();
    if flags & 0x80 != 0 {
        let n = c.u8().unwrap_or(0);
        for _ in 0..n {
            match c.u16() {
                Some(v) => prefix.push(v),
                None => return size,
            }
        }
    }
    let Some(_nondel) = c.u16() else { return size };
    let body = g.get(c.pos..g.len() - 3).unwrap_or(&[]);
    if st.undo {
        return size;
    }
    if st.in_note {
        // Fotnotens nummer visas med koder fram till "fotnot av"; en hård radbrytning avslutar också.
        if code == 0xD7 && (sub == 1 || sub == 3) {
            st.in_note = false;
            return size;
        }
        if !(code == 0xD0 && matches!(sub, 0x04..=0x09 | 0x17..=0x1C)) {
            return size;
        }
        st.in_note = false;
    }
    match code {
        0xD0 => eol_group(st, sub),
        0xD3 => paragraph_group(st, sub, body),
        0xD4 => character_group(st, sub, body, &prefix),
        0xD6 => header_footer(st, sub, &prefix),
        0xD7 => note_group(st, sub, &prefix),
        0xE0 => {
            // Flagga 0x40 = koden är avstängd.
            if flags & 0x40 == 0 {
                tab_group(st, sub);
            }
        }
        _ => {}
    }
    size
}

fn eol_group(st: &mut State<'_, '_>, sub: u8) {
    let b = &mut st.b;
    match sub {
        0x01..=0x03 | 0x14..=0x16 => b.ch(' '),
        0x04..=0x08 | 0x17..=0x1B => b.end_para(),
        0x09 | 0x1C => b.page_break(),
        0x0A => b.table_cell(),
        0x0B..=0x10 => b.table_row(),
        0x11..=0x13 => b.table_off(),
        _ => {}
    }
}

fn paragraph_group(st: &mut State<'_, '_>, sub: u8, body: &[u8]) {
    let pp = &mut st.b.pp;
    let i16_at = |o: usize| u16_at(body, o).map(|v| i32::from(v as i16));
    match sub {
        // Radavstånd som fast tal 16.16 (1.0 = enkelt).
        0x01 => {
            if let Some(v) = u32_at(body, 0) {
                let lines = f64::from(v) / 65536.0;
                if (0.5..=5.0).contains(&lines) {
                    pp.line = if (lines - 1.0).abs() < 0.01 { None } else { Some(LineSpacing::Auto((lines * 240.0).round() as u32)) };
                }
            }
        }
        0x05 => {
            if let Some(&j) = body.first() {
                pp.align = match j {
                    1 | 4 => Align::Justify,
                    2 => Align::Center,
                    3 => Align::Right,
                    _ => Align::Left,
                };
            }
        }
        0x0B => {
            if let Some(v) = i16_at(0) {
                pp.first_line = wpu_to_twips(v);
            }
        }
        0x0C => {
            if let Some(v) = i16_at(0) {
                pp.indent_left = wpu_to_twips(v);
            }
        }
        0x0D => {
            if let Some(v) = i16_at(0) {
                pp.indent_right = wpu_to_twips(v);
            }
        }
        _ => {}
    }
}

fn character_group(st: &mut State<'_, '_>, sub: u8, body: &[u8], prefix: &[u16]) {
    match sub {
        // Teckensnitt: gammal storlek, hash, index, storlek (1/50 punkt); namnet via prefix-id.
        0x1A => {
            if let Some(&pid) = prefix.first()
                && let Some(name) = st.ctx.font_name(pid)
            {
                st.b.rp.font = Some(name);
            }
            if let Some(sz) = u16_at(body, 6).filter(|&s| (100..=50 * 400).contains(&s)) {
                st.b.set_size(Some(sz / 25));
            }
        }
        0x1B => {
            if let Some(sz) = u16_at(body, 0).filter(|&s| (100..=50 * 400).contains(&s)) {
                st.b.set_size(Some(sz / 25));
            }
        }
        0x18 => {
            if let [r, g, b, ..] = *body {
                st.b.rp.color = if (r, g, b) == (0, 0, 0) { None } else { Some(Rgb(r, g, b)) };
            }
        }
        _ => {}
    }
}

fn header_footer(st: &mut State<'_, '_>, sub: u8, prefix: &[u16]) {
    let Some(&pid) = prefix.first() else { return };
    if sub > 3 {
        return;
    }
    let Some(blocks) = sub_document(st, pid) else { return };
    let s = &mut st.b.doc.last_section;
    // A och B: vi har bara ett sidhuvud och en sidfot; det första som finns används.
    let target = if sub < 2 { &mut s.header } else { &mut s.footer };
    if target.is_empty() {
        *target = blocks;
    }
}

fn note_group(st: &mut State<'_, '_>, sub: u8, prefix: &[u16]) {
    if sub != 0 && sub != 2 {
        return;
    }
    let Some(&pid) = prefix.first() else { return };
    // Numret fram till "fotnot av" hoppas över även i sidhuvuden, men noter i dem tas inte med.
    st.in_note = true;
    if st.depth > 0 {
        return;
    }
    let blocks = sub_document(st, pid).unwrap_or_else(|| vec![Block::Para(Para::default())]);
    let idx = st.b.doc.notes.len();
    st.b.doc.notes.push(Note { endnote: sub == 2, blocks });
    let rp = st.b.rp.clone();
    st.b.note_ref(idx, rp);
}

fn tab_group(st: &mut State<'_, '_>, sub: u8) {
    let b = &mut st.b;
    let kind = sub >> 3;
    if b.para_empty() {
        // I början av stycket blir koderna indrag och justering (som i LibreOffice).
        match kind {
            0x08 | 0x09 => b.temp_align = Some(Align::Center),
            0x10 => b.temp_align = Some(Align::Right),
            0x02 => b.temp_first = b.temp_first.saturating_add(720),
            0x06 | 0x07 => b.temp_indent = b.temp_indent.saturating_add(720),
            0x00 => b.temp_first = b.temp_first.saturating_sub(720),
            _ => b.tab(),
        }
    } else if kind != 0x00 {
        b.tab();
    }
}
