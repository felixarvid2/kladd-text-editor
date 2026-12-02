//! Inbyggd läsare för Word-binära dokument ([MS-DOC]): Word 97–2003 (.doc), Word 6/95 och
//! Kingsoft WPS (.wps med strömmen `WordDocument`).
//!
//! Vägen genom filen: FIB (filens huvud) → styckestabellen (CLX/PlcPcd) ger texten i
//! teckenpositioner (CP) → FKP-sidorna ger tecken- och styckeformat per filposition (FC) →
//! formatmallarna (STSH) ger arvet. Texten delas i berättelser (brödtext, fotnoter, sidhuvuden,
//! slutnoter) som var och en blir stycken; tabeller byggs av styckenas tabellmarkeringar.
//! Allt är begränsat och kontrollerat: en trasig fil ger `Err` eller mindre text, aldrig panik.

#[path = "doc_fmt.rs"]
mod fmt;
#[path = "doc_pic.rs"]
mod pic;

use std::collections::{BTreeSet, HashMap};

use super::cfb::Cfb;
use super::model::*;
use fmt::*;

/// Flest tecken vi läser (skydd mot påhittade längder).
const MAX_CHARS: u32 = 16 << 20;
/// Djupaste nästling av tabeller och fält.
const MAX_DEPTH: i32 = 16;

/// Läser filen till dokumentmodellen.
pub fn read(bytes: &[u8]) -> Result<Doc, String> {
    let cfb = Cfb::open(bytes)?;
    let word = cfb.stream("WordDocument").ok_or("strömmen WordDocument saknas")?;
    let fib = Fib::parse(&word)?;
    let table = match fib.ver {
        Ver::W6 => word.clone(),
        Ver::W97 => {
            let name = if fib.flags & 0x0200 != 0 { "1Table" } else { "0Table" };
            cfb.stream(name).ok_or_else(|| format!("strömmen {name} saknas"))?
        }
    };
    let data = cfb.stream("Data").unwrap_or_default();
    let mut r = Reader::new(fib, &word, &table, &data)?;
    let mut doc = r.doc();
    if let Some(si) = cfb.stream("\u{5}SummaryInformation") {
        let props = summary(&si);
        doc.title = props.iter().find(|p| p.0 == 2).map(|p| p.1.clone());
        doc.author = props.iter().find(|p| p.0 == 4).map(|p| p.1.clone());
    }
    Ok(doc)
}

/// Textegenskaperna i en egenskapsmängd ([MS-OLEPS]): (pid, text). Titel = 2, författare = 4.
fn summary(d: &[u8]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    if u16_at(d, 0) != 0xFFFE || u32_at(d, 24) == 0 {
        return out;
    }
    let sec = u32_at(d, 44) as usize;
    let n = (u32_at(d, sec + 4) as usize).min(256);
    let mut codepage = encoding_rs::WINDOWS_1252;
    let mut raw = Vec::new();
    for k in 0..n {
        let pid = u32_at(d, sec + 8 + 8 * k);
        let at = sec + u32_at(d, sec + 12 + 8 * k) as usize;
        match u32_at(d, at) {
            // VT_I2: teckentabellen (pid 1).
            2 if pid == 1 => {
                if let Some(e) = encoding_rs::Encoding::for_label(format!("windows-{}", u16_at(d, at + 4)).as_bytes()) {
                    codepage = e;
                }
                if u16_at(d, at + 4) == 65001 {
                    codepage = encoding_rs::UTF_8;
                }
            }
            0x1E => raw.push((pid, slice(d, at + 8, (u32_at(d, at + 4) as usize).min(4096)).to_vec(), false)),
            0x1F => raw.push((pid, slice(d, at + 8, (u32_at(d, at + 4) as usize).min(4096) * 2).to_vec(), true)),
            _ => {}
        }
    }
    for (pid, b, wide) in raw {
        let s = if wide {
            String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
        } else {
            codepage.decode_without_bom_handling(&b).0.into_owned()
        };
        let s = s.trim_end_matches('\0').trim().to_owned();
        if !s.is_empty() && s.chars().all(|c| !c.is_control()) {
            out.push((pid, s));
        }
    }
    out
}

// ------------------------------------------------------------------ FIB

struct Fib {
    ver: Ver,
    flags: u16,
    lid: u16,
    fc_min: u32,
    /// ccpText, ccpFtn, ccpHdd, ccpMcr, ccpAtn, ccpEdn, ccpTxbx, ccpHdrTxbx.
    ccp: [u32; 8],
    pairs: Vec<(u32, u32)>,
}

impl Fib {
    fn parse(w: &[u8]) -> Result<Fib, String> {
        if w.len() < 0x60 {
            return Err("för kort WordDocument".into());
        }
        let ident = u16_at(w, 0);
        // Word 97+ (A5EC), Word 6/95 (A5DC, A5DB och A697–A699 för östasiatiska utgåvor).
        if !matches!(ident, 0xA5EC | 0xA5DC | 0xA5DB | 0xA697..=0xA699) {
            return Err("inte ett Word-dokument".into());
        }
        let nfib = u16_at(w, 2);
        let flags = u16_at(w, 10);
        // fEncrypted (fObfuscated gäller bara tillsammans med den).
        if flags & 0x0100 != 0 {
            return Err("lösenord: dokumentet är lösenordsskyddat".into());
        }
        if nfib < 101 {
            return Err("Word 2 och äldre stöds inte".into());
        }
        let lid = u16_at(w, 6);
        let fc_min = u32_at(w, 24);
        let mut ccp = [0u32; 8];
        let mut pairs = Vec::new();
        let ver = if nfib <= 105 { Ver::W6 } else { Ver::W97 };
        match ver {
            Ver::W6 => {
                for (k, c) in ccp.iter_mut().enumerate() {
                    *c = u32_at(w, 0x34 + 4 * k);
                }
                for k in 0..34 {
                    pairs.push((u32_at(w, 0x58 + 8 * k), u32_at(w, 0x5C + 8 * k)));
                }
            }
            Ver::W97 => {
                let csw = u16_at(w, 32) as usize;
                let o = 34 + csw * 2;
                let cslw = u16_at(w, o) as usize;
                let lw = o + 2;
                for (k, c) in ccp.iter_mut().enumerate() {
                    *c = u32_at(w, lw + 4 * (3 + k));
                }
                let o2 = lw + cslw * 4;
                let n = (u16_at(w, o2) as usize).min(256);
                for k in 0..n {
                    pairs.push((u32_at(w, o2 + 2 + 8 * k), u32_at(w, o2 + 6 + 8 * k)));
                }
            }
        }
        for c in &mut ccp {
            *c = (*c).min(MAX_CHARS);
        }
        Ok(Fib { ver, flags, lid, fc_min, ccp, pairs })
    }

    fn pair(&self, i: usize) -> (u32, u32) {
        self.pairs.get(i).copied().unwrap_or((0, 0))
    }
}

/// Indexen i FibRgFcLcb97 som läsaren använder.
mod ix {
    pub const STSHF: usize = 1;
    pub const PLCFFNDREF: usize = 2;
    pub const PLCFFNDTXT: usize = 3;
    pub const PLCFSED: usize = 6;
    pub const PLCFHDD: usize = 11;
    pub const STTBFBKMK: usize = 21;
    pub const PLCFBKF: usize = 22;
    pub const PLCFBTECHPX: usize = 12;
    pub const PLCFBTEPAPX: usize = 13;
    pub const STTBFFFN: usize = 15;
    pub const CLX: usize = 33;
    pub const PLCSPAMOM: usize = 40;
    pub const PLCFENDREF: usize = 46;
    pub const PLCFENDTXT: usize = 47;
    pub const PLCFTXBXTXT: usize = 56;
    pub const DGGINFO: usize = 50;
    pub const PLFLST: usize = 73;
    pub const PLFLFO: usize = 74;
}

// ------------------------------------------------------------------ läsaren

#[derive(Debug, Clone, Copy)]
struct Piece {
    cp: u32,
    cp_end: u32,
    fc: u32,
    /// En byte per tecken (Windows-1252 eller Word 6:s teckentabell).
    narrow: bool,
    prm: u16,
}

/// Ett stycke innan tabellerna byggs.
struct Flat {
    para: Para,
    pap: Pap,
    /// Styckets slutmarkering (0x0D, 0x07 eller 0x0C).
    mark: u16,
    /// Radens tabellformat (för radslut).
    tap: Vec<u8>,
}

enum Item {
    Para(Box<Flat>),
    Section(usize),
}

/// Ett öppet fält.
struct Field {
    instr: String,
    in_result: bool,
    /// (styckets löpnummer, index i styckets innehåll) där resultatet börjar.
    start: Option<(u64, usize)>,
}

struct Reader<'a> {
    fib: Fib,
    word: &'a [u8],
    table: &'a [u8],
    data: &'a [u8],
    fonts: Vec<String>,
    /// Teckensnittens teckenuppsättning (Windows `charset`).
    font_chs: Vec<u8>,
    styles: Styles,
    lists: Lists,
    text: Vec<u16>,
    pieces: Vec<Piece>,
    /// Grpprl i CLX (för PRM med fComplex).
    prcs: Vec<Vec<u8>>,
    chpx: Vec<Run>,
    papx: Vec<Run>,
    /// Teckenkörningar i CP: (start, slut, index i `chpx`, prm).
    chp_cp: Vec<(u32, u32, Option<usize>, u16)>,
    chp_cache: HashMap<(Option<usize>, u16, u16), Chp>,
    /// Avsnitten: start-CP och SEPX-grpprl.
    seds: Vec<(u32, Vec<u8>)>,
    /// Fotnots- och slutnotsreferenser i brödtexten: CP → index i `notes`.
    note_refs: HashMap<u32, usize>,
    notes: Vec<Note>,
    /// Flytande bilder i brödtexten: CP → bild.
    floating: HashMap<u32, Image>,
    /// Textrutor: ankartecknets CP → textrutans berättelse (start, slut).
    boxes: HashMap<u32, (u32, u32)>,
    /// Textrutor att lägga in före stycket som just läses.
    pending_boxes: Vec<(u32, u32)>,
    /// Djup för berättelser i berättelser (textrutor).
    story_depth: u8,
    /// Antal lästa tecken i alla berättelser (se budgeten i `story`).
    work: u64,
    /// Bokmärken i brödtexten: start-CP → namn.
    bookmarks: HashMap<u32, Vec<String>>,
    fields: Vec<Field>,
    para_serial: u64,
    /// Teckentabell för 8-bitarstext.
    narrow: [char; 256],
    narrow_enc: &'static encoding_rs::Encoding,
    default_font: Option<String>,
    default_size: Option<u16>,
}

impl<'a> Reader<'a> {
    fn new(fib: Fib, word: &'a [u8], table: &'a [u8], data: &'a [u8]) -> Result<Self, String> {
        let ver = fib.ver;
        let pair = |i: usize| {
            let (fc, lcb) = fib.pair(i);
            slice(table, fc as usize, lcb as usize)
        };
        let font_tbl = fmt::fonts(pair(ix::STTBFFFN), ver);
        let font_chs: Vec<u8> = font_tbl.iter().map(|f| f.1).collect();
        let fonts: Vec<String> = font_tbl.into_iter().map(|f| f.0).collect();
        let styles = {
            let ctx = Ctx { ver, fonts: &fonts, data };
            fmt::styles(pair(ix::STSHF), &ctx)
        };
        let lists = if ver == Ver::W97 { fmt::lists(table, fib.pair(ix::PLFLST), fib.pair(ix::PLFLFO)) } else { Lists { defs: Vec::new(), lfo: Vec::new() } };
        let chpx = fkp_runs(word, pair(ix::PLCFBTECHPX), ver, false, 0);
        let papx = fkp_runs(word, pair(ix::PLCFBTEPAPX), ver, true, 0);

        let mut narrow = ['\0'; 256];
        let enc = if ver == Ver::W6 { codepage(fib.lid) } else { encoding_rs::WINDOWS_1252 };
        for (b, slot) in narrow.iter_mut().enumerate() {
            *slot = if enc == encoding_rs::WINDOWS_1252 {
                cp1252(b as u8)
            } else {
                enc.decode_without_bom_handling(&[b as u8]).0.chars().next().unwrap_or('?')
            };
        }

        let mut r = Reader {
            word,
            table,
            data,
            fonts,
            font_chs,
            styles,
            lists,
            text: Vec::new(),
            pieces: Vec::new(),
            prcs: Vec::new(),
            chpx,
            papx,
            chp_cp: Vec::new(),
            chp_cache: HashMap::new(),
            seds: Vec::new(),
            note_refs: HashMap::new(),
            notes: Vec::new(),
            floating: HashMap::new(),
            boxes: HashMap::new(),
            pending_boxes: Vec::new(),
            story_depth: 0,
            work: 0,
            bookmarks: HashMap::new(),
            fields: Vec::new(),
            para_serial: 0,
            narrow,
            narrow_enc: enc,
            default_font: None,
            default_size: None,
            fib,
        };
        r.read_pieces()?;
        r.read_text();
        r.map_chp_runs();
        let normal = r.styles.para(0).map(|s| s.chp.rp.clone()).unwrap_or_default();
        r.default_font = normal.font.or_else(|| r.styles.default_chp.rp.font.clone());
        r.default_size = normal.size.or(Some(20));
        Ok(r)
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx { ver: self.fib.ver, fonts: &self.fonts, data: self.data }
    }

    fn total_cp(&self) -> u32 {
        let c = &self.fib.ccp;
        let sum: u64 = c.iter().map(|&v| u64::from(v)).sum::<u64>() + 1;
        sum.min(u64::from(MAX_CHARS)) as u32
    }

    fn read_pieces(&mut self) -> Result<(), String> {
        let (fc, lcb) = self.fib.pair(ix::CLX);
        let clx = slice(self.table, fc as usize, lcb as usize);
        let mut i = 0usize;
        let mut plc: &[u8] = &[];
        let mut guard = 0;
        while i < clx.len() && guard < 65536 {
            guard += 1;
            match clx[i] {
                1 => {
                    let cb = u16_at(clx, i + 1) as usize;
                    self.prcs.push(slice(clx, i + 3, cb).to_vec());
                    i += 3 + cb;
                }
                2 => {
                    let lcb = u32_at(clx, i + 1) as usize;
                    plc = slice(clx, i + 5, lcb);
                    break;
                }
                _ => break,
            }
        }
        let n = plc.len().saturating_sub(4) / 12;
        if n == 0 {
            // Utan styckestabell (Word 6 utan snabbsparning): texten ligger i ett stycke från fcMin.
            if self.fib.ver == Ver::W97 {
                return Err("styckestabellen saknas".into());
            }
            let total = self.total_cp();
            self.pieces.push(Piece { cp: 0, cp_end: total, fc: self.fib.fc_min, narrow: self.fib.flags & 0x1000 == 0, prm: 0 });
            return Ok(());
        }
        let mut last_end = 0u32;
        for k in 0..n {
            let (cp, cp_end) = (u32_at(plc, 4 * k), u32_at(plc, 4 * (k + 1)));
            if cp_end <= cp || cp < last_end || cp_end > MAX_CHARS {
                continue;
            }
            last_end = cp_end;
            let pcd = slice(plc, 4 * (n + 1) + 8 * k, 8);
            let raw = u32_at(pcd, 2);
            let (fc, narrow) = match self.fib.ver {
                Ver::W97 if raw & 0x4000_0000 != 0 => ((raw & 0x3FFF_FFFF) / 2, true),
                Ver::W97 => (raw & 0x3FFF_FFFF, false),
                // fExtChar: östasiatisk Word 6 med 16-bitarstecken.
                Ver::W6 => (raw, self.fib.flags & 0x1000 == 0),
            };
            self.pieces.push(Piece { cp, cp_end, fc, narrow, prm: u16_at(pcd, 6) });
        }
        if self.pieces.is_empty() {
            return Err("tom styckestabell".into());
        }
        Ok(())
    }

    fn read_text(&mut self) {
        let end = self.pieces.iter().map(|p| p.cp_end).max().unwrap_or(0).min(MAX_CHARS);
        let end = end.min(self.total_cp().max(self.fib.ccp[0] + 1));
        // Varje tecken tar minst en byte i strömmen; fler CP än så kommer från en trasig styckestabell.
        let end = end.min(u32::try_from(self.word.len()).unwrap_or(u32::MAX).saturating_add(1));
        let mut text = vec![0u16; end as usize];
        let mut filled = 0usize;
        for p in &self.pieces {
            let n = p.cp_end.min(end).saturating_sub(p.cp) as usize;
            let at = p.fc as usize;
            for k in 0..n {
                let u = if p.narrow {
                    match self.word.get(at + k) {
                        // Word 6: byten sparas och avkodas efter teckensnittets teckenuppsättning.
                        Some(&b) if self.fib.ver == Ver::W6 => u16::from(b),
                        Some(&b) => self.narrow[b as usize] as u32 as u16,
                        None => break,
                    }
                } else {
                    match self.word.get(at + 2 * k..at + 2 * k + 2) {
                        Some(b) => u16::from_le_bytes([b[0], b[1]]),
                        None => break,
                    }
                };
                text[p.cp as usize + k] = u;
                filled = filled.max(p.cp as usize + k + 1);
            }
        }
        // Längder i FIB som pekar förbi den text som finns (trasiga filer) kortas av.
        text.truncate(filled.max(self.fib.ccp[0].min(end) as usize));
        self.text = text;
    }

    /// Filpositionen och styckets index för `cp`.
    fn fc_of(&self, cp: u32) -> Option<(u32, usize)> {
        let i = self.pieces.partition_point(|p| p.cp <= cp).checked_sub(1)?;
        let p = self.pieces[i];
        if cp >= p.cp_end {
            return None;
        }
        let off = cp - p.cp;
        Some((p.fc.saturating_add(if p.narrow { off } else { off.saturating_mul(2) }), i))
    }

    fn map_chp_runs(&mut self) {
        let mut out = Vec::new();
        for p in &self.pieces {
            let bpc = if p.narrow { 1 } else { 2 };
            let fc0 = p.fc;
            let fc1 = p.fc.saturating_add((p.cp_end - p.cp).saturating_mul(bpc));
            let mut k = self.chpx.partition_point(|r| r.end <= fc0);
            let mut cur = fc0;
            while cur < fc1 && out.len() < (1 << 22) {
                let (s, e, idx) = match self.chpx.get(k) {
                    Some(r) if r.start <= cur => (cur, r.end.min(fc1), Some(k)),
                    Some(r) if r.start < fc1 => (cur, r.start, None),
                    _ => (cur, fc1, None),
                };
                if e <= s {
                    k += 1;
                    continue;
                }
                let cs = p.cp + (s - fc0) / bpc;
                let ce = p.cp + (e - fc0).div_ceil(bpc);
                if ce > cs {
                    out.push((cs, ce.min(p.cp_end), idx, p.prm));
                }
                cur = e;
                if idx.is_some() {
                    k += 1;
                }
            }
        }
        out.sort_by_key(|r| r.0);
        self.chp_cp = out;
    }

    /// PRM:ens grpprl (bara fComplex-varianten; den korta formen hoppas över).
    fn prm_grpprl(&self, prm: u16) -> &[u8] {
        if prm & 1 == 1 { self.prcs.get((prm >> 1) as usize).map_or(&[], Vec::as_slice) } else { &[] }
    }

    fn chp_at(&mut self, cp: u32, istd: u16) -> Chp {
        let i = self.chp_cp.partition_point(|r| r.0 <= cp);
        let (idx, prm) = match i.checked_sub(1).and_then(|i| self.chp_cp.get(i)) {
            Some(&(_, e, idx, prm)) if cp < e => (idx, prm),
            _ => (None, 0),
        };
        let key = (idx, prm, istd);
        if let Some(c) = self.chp_cache.get(&key) {
            return c.clone();
        }
        let ctx = self.ctx();
        let base = self.styles.para(istd).map(|s| s.chp.clone()).unwrap_or_else(|| self.styles.default_chp.clone());
        let mut c = base.clone();
        let grpprl: &[u8] = idx.and_then(|k| self.chpx.get(k)).map_or(&[], |r| r.grpprl.as_slice());
        // Teckenmallen först, sedan direktformatet ovanpå.
        let mut style_base = base.clone();
        for s in sprms(grpprl, ctx.ver) {
            if s.op == 0x4A30 {
                let mut chain = Vec::new();
                let mut k = u16_at(s.arg, 0) as usize;
                while let Some(st) = self.styles.list.get(k) {
                    if st.kind != 2 || chain.len() > 10 {
                        break;
                    }
                    chain.push(st.chpx.as_slice());
                    k = st.base as usize;
                }
                for g in chain.iter().rev() {
                    ctx.apply_chp(&mut c, &base, g);
                }
                style_base = c.clone();
            }
        }
        for s in sprms(grpprl, ctx.ver) {
            if s.op != 0x4A30 {
                ctx.chp_sprm(&mut c, &style_base, s);
            }
        }
        let prm_g = self.prm_grpprl(prm).to_vec();
        ctx.apply_chp(&mut c, &style_base, &prm_g);
        if self.chp_cache.len() > 100_000 {
            self.chp_cache.clear();
        }
        self.chp_cache.insert(key, c.clone());
        c
    }

    /// Styckeformatet för stycket som slutar med markeringen på `cp`, och radens tabellformat.
    fn pap_at(&self, cp: u32) -> (Pap, Vec<u8>) {
        let Some((fc, pi)) = self.fc_of(cp) else {
            return (self.styles.para(0).map(|s| s.pap.clone()).unwrap_or_default(), Vec::new());
        };
        let run = find_run(&self.papx, fc);
        let istd = run.map_or(0, |r| r.istd);
        let style = self.styles.para(istd);
        let mut pap = style.map(|s| s.pap.clone()).unwrap_or_default();
        pap.istd = style.map_or(0, |_| istd);
        if self.styles.list.get(istd as usize).is_none_or(|s| s.kind != 1) {
            pap.istd = 0;
        }
        let ctx = self.ctx();
        let mut g: Vec<u8> = run.map(|r| r.grpprl.clone()).unwrap_or_default();
        ctx.apply_pap(&mut pap, &g, 0);
        let prm_g = self.prm_grpprl(self.pieces[pi].prm);
        ctx.apply_pap(&mut pap, prm_g, 0);
        g.extend_from_slice(prm_g);
        pap.pp.heading = self.styles.list.get(pap.istd as usize).and_then(|s| s.heading);
        (pap, g)
    }

    fn norm(&self, rp: &RunProps) -> RunProps {
        let mut rp = rp.clone();
        if rp.font.is_some() && rp.font == self.default_font {
            rp.font = None;
        }
        if rp.size.is_some() && rp.size == self.default_size {
            rp.size = None;
        }
        if rp.font.as_deref() == Some("") {
            rp.font = None;
        }
        rp
    }

    // -------------------------------------------------------------- berättelser

    /// Texten i `[start, end)` som stycken (och avsnittsbrytningar i brödtexten).
    fn story(&mut self, start: u32, end: u32, body: bool) -> Vec<Item> {
        self.fields.clear();
        let end = end.min(self.text.len() as u32);
        let mut items = Vec::new();
        let mut cur: Vec<(u32, u16)> = Vec::new();
        let sec_starts: Vec<u32> = if body { self.seds.iter().map(|s| s.0).collect() } else { Vec::new() };
        let mut sec = 0usize;
        let mut cp = start;
        // Arbetsbudget: trasiga filer kan låta berättelser överlappa; ingen fil får ta orimligt lång tid.
        let budget = 8 * self.text.len() as u64 + 1_000_000;
        while cp < end {
            self.work += 1;
            if self.work > budget {
                break;
            }
            let u = self.text[cp as usize];
            let sec_end = body && u == 0x0C && sec + 1 < sec_starts.len() && sec_starts[sec + 1] == cp + 1;
            if u == 0x0D || u == 0x07 || sec_end {
                let chars = std::mem::take(&mut cur);
                let f = self.finish_para(&chars, cp, u);
                self.insert_boxes(&mut items, &f.pap);
                items.push(Item::Para(Box::new(f)));
                while body && sec + 1 < sec_starts.len() && sec_starts[sec + 1] <= cp + 1 {
                    items.push(Item::Section(sec));
                    sec += 1;
                }
            } else {
                cur.push((cp, u));
            }
            cp += 1;
        }
        if !cur.is_empty() {
            let last = cur.last().map_or(start, |c| c.0);
            let chars = std::mem::take(&mut cur);
            let f = self.finish_para(&chars, last, 0x0D);
            items.push(Item::Para(Box::new(f)));
        }
        self.fields.clear();
        items
    }

    /// Lägger textrutornas stycken (i samma tabellcell som ankaret) före ankarets stycke.
    fn insert_boxes(&mut self, items: &mut Vec<Item>, anchor: &Pap) {
        let boxes = std::mem::take(&mut self.pending_boxes);
        if self.story_depth > 2 {
            return;
        }
        for (a, b) in boxes {
            let saved = std::mem::take(&mut self.fields);
            self.story_depth += 1;
            let sub = self.story(a, b, false);
            self.story_depth -= 1;
            self.fields = saved;
            for it in sub {
                if let Item::Para(mut f) = it {
                    if f.para.content.is_empty() {
                        continue;
                    }
                    f.pap.in_table = anchor.in_table;
                    f.pap.itap = depth(anchor);
                    f.pap.ttp = false;
                    f.pap.inner_ttp = false;
                    f.pap.inner_cell = false;
                    f.mark = 0x0D;
                    f.tap.clear();
                    items.push(Item::Para(f));
                }
            }
        }
    }

    fn finish_para(&mut self, chars: &[(u32, u16)], mark_cp: u32, mark: u16) -> Flat {
        self.para_serial += 1;
        let (pap, g) = self.pap_at(mark_cp);
        let istd = pap.istd;
        let mut content: Vec<Inline> = Vec::new();
        let mut pending_high: Option<u16> = None;
        // Text slås inte ihop över en fältgräns (resultatets början måste vara ett eget element).
        let mut barrier = false;
        let mut i = 0usize;
        while i < chars.len() {
            let (cp, mut u) = chars[i];
            i += 1;
            if let Some(names) = self.bookmarks.remove(&cp) {
                content.extend(names.into_iter().map(Inline::Bookmark));
            }
            if let Some(&idx) = self.note_refs.get(&cp) {
                let c = self.chp_at(cp, istd);
                if self.visible() {
                    content.push(Inline::NoteRef(idx, self.norm(&RunProps { superscript: false, ..c.rp })));
                }
                continue;
            }
            match u {
                0x13 => {
                    if self.fields.len() < MAX_DEPTH as usize * 4 {
                        self.fields.push(Field { instr: String::new(), in_result: false, start: None });
                    }
                    continue;
                }
                0x14 => {
                    barrier = true;
                    let serial = self.para_serial;
                    if let Some(f) = self.fields.last_mut() {
                        f.in_result = true;
                        f.start = Some((serial, content.len()));
                    }
                    continue;
                }
                0x15 => {
                    barrier = true;
                    if let Some(f) = self.fields.pop() {
                        self.end_field(f, &mut content);
                    }
                    continue;
                }
                _ => {}
            }
            if !self.visible() {
                if let Some(f) = self.fields.last_mut().filter(|f| !f.in_result)
                    && f.instr.len() < 4096
                {
                    f.instr.push(char::from_u32(u32::from(u)).unwrap_or(' '));
                }
                continue;
            }
            let c = self.chp_at(cp, istd);
            if c.deleted {
                continue;
            }
            if self.fib.ver == Ver::W6 && u >= 0x80 {
                let enc = charset_encoding(self.font_chs.get(c.ftc as usize).copied()).unwrap_or(self.narrow_enc);
                let lead = u as u8;
                let multi = [encoding_rs::SHIFT_JIS, encoding_rs::GBK, encoding_rs::BIG5, encoding_rs::EUC_KR].contains(&enc);
                let decoded = if u > 0xFF && u >> 8 < 0x81 {
                    // Ingen DBCS-ledbyte (t.ex. 0x1093): låg byte är ett tecken i Windows-1252.
                    Some(cp1252(u as u8))
                } else if u > 0xFF {
                    // Östasiatiska Word 6 (fExtChar): en 16-bitarsenhet med DBCS-koden. Har körningen
                    // ett västerländskt teckensnitt används dokumentets östasiatiska teckenuppsättning.
                    let enc = if multi { enc } else { self.font_chs.iter().find_map(|&c| charset_encoding(Some(c)).filter(|e| [encoding_rs::SHIFT_JIS, encoding_rs::GBK, encoding_rs::BIG5, encoding_rs::EUC_KR].contains(e))).unwrap_or(encoding_rs::SHIFT_JIS) };
                    enc.decode_without_bom_handling(&[(u >> 8) as u8, u as u8]).0.chars().next()
                } else if multi && let Some(&(_, t)) = chars.get(i).filter(|(_, t)| (0x40..0x100).contains(t)) {
                    i += 1;
                    enc.decode_without_bom_handling(&[lead, t as u8]).0.chars().next()
                } else if enc == encoding_rs::WINDOWS_1252 {
                    Some(cp1252(lead))
                } else {
                    enc.decode_without_bom_handling(&[lead]).0.chars().next()
                };
                let ch = decoded.unwrap_or('?');
                u = if (ch as u32) < 0x10000 { ch as u32 as u16 } else { 0xFFFD };
            }
            let rp = self.norm(&c.rp);
            match u {
                0x01 if c.spec => {
                    if let Some(at) = c.pic
                        && let Some(img) = pic::inline(self.data, at)
                    {
                        content.push(Inline::Image(img));
                    }
                }
                0x08 if c.spec => {
                    if let Some(img) = self.floating.get(&cp) {
                        content.push(Inline::Image(img.clone()));
                    }
                    if let Some(&b) = self.boxes.get(&cp) {
                        self.pending_boxes.push(b);
                    }
                }
                0x09 => content.push(Inline::Tab(rp)),
                0x0B => content.push(Inline::Break),
                0x0C => content.push(Inline::PageBreak),
                0x0E => content.push(Inline::ColumnBreak),
                0x1E => push_text(&mut content, &mut barrier, "-", rp),
                0x00..=0x1F => {}
                0xD800..=0xDBFF => pending_high = Some(u),
                0xDC00..=0xDFFF => {
                    if let Some(h) = pending_high.take()
                        && let Some(ch) = char::decode_utf16([h, u]).next().and_then(Result::ok)
                    {
                        push_text(&mut content, &mut barrier, ch.encode_utf8(&mut [0; 4]), rp);
                    }
                }
                _ => {
                    let mut rp = rp;
                    let ch = match c.symbol {
                        Some((ftc, sym)) if u == 0x28 || c.spec => {
                            if let Some(f) = self.fonts.get(ftc as usize) {
                                rp.font = Some(f.clone());
                            }
                            symbol_char(sym, rp.font.as_deref())
                        }
                        // Symbolteckensnitt lagrade i privata området: tecknet i teckensnittets kodning.
                        _ if (0xF020..=0xF0FF).contains(&u) => symbol_char(u, rp.font.as_deref()),
                        _ => char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}'),
                    };
                    push_text(&mut content, &mut barrier, ch.encode_utf8(&mut [0; 4]), rp);
                }
            }
        }
        let mut props = pap.pp.clone();
        if pap.ilfo > 0
            && let Some(Some(l)) = self.lists.lfo.get(pap.ilfo as usize - 1)
        {
            props.list = Some((*l, pap.ilvl));
        }
        let mark_rp = self.chp_at(mark_cp, istd).rp;
        props.mark = self.norm(&mark_rp);
        let is_row_end = pap.ttp || pap.inner_ttp;
        Flat { para: Para { props, content }, pap, mark, tap: if is_row_end { g } else { Vec::new() } }
    }

    fn visible(&self) -> bool {
        self.fields.iter().all(|f| f.in_result)
    }

    fn end_field(&mut self, f: Field, content: &mut Vec<Inline>) {
        let instr = f.instr.trim();
        let mut words = instr.split_whitespace();
        let kind = words.next().unwrap_or("").to_ascii_uppercase();
        let start = f.start.filter(|(s, i)| *s == self.para_serial && *i <= content.len()).map(|(_, i)| i);
        match kind.as_str() {
            "HYPERLINK" => {
                let Some(i) = start else { return };
                let target = hyperlink_target(instr);
                if target.is_empty() || i == content.len() {
                    return;
                }
                let inner = content.split_off(i);
                content.push(Inline::Link { target, content: inner });
            }
            "PAGE" | "NUMPAGES" | "DATE" => {
                let fk = match kind.as_str() {
                    "PAGE" => FieldKind::Page,
                    "NUMPAGES" => FieldKind::NumPages,
                    _ => FieldKind::Date,
                };
                let inner = match start {
                    Some(i) => content.split_off(i),
                    None if f.in_result || f.start.is_some() => return,
                    None => Vec::new(),
                };
                let rp = inner.iter().find_map(|x| if let Inline::Text(_, rp) = x { Some(rp.clone()) } else { None }).unwrap_or_default();
                let p = Para { props: ParaProps::default(), content: inner };
                let text = p.plain();
                content.push(Inline::Field(fk, if text.is_empty() { "1".into() } else { text }, rp));
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------- tabeller

    fn blocks(&self, items: Vec<Item>, sections: &[Section]) -> Vec<Block> {
        let mut out = Vec::new();
        let mut it = items.into_iter().peekable();
        while let Some(item) = it.peek() {
            match item {
                Item::Section(s) => {
                    if let Some(sec) = sections.get(*s) {
                        out.push(Block::Section(sec.clone()));
                    }
                    it.next();
                }
                Item::Para(p) if depth(&p.pap) == 0 => {
                    if let Some(Item::Para(p)) = it.next() {
                        out.push(Block::Para(p.para));
                    }
                }
                Item::Para(_) => out.push(Block::Table(self.table(&mut it, 1))),
            }
        }
        out
    }

    fn table(&self, it: &mut std::iter::Peekable<std::vec::IntoIter<Item>>, level: i32) -> Table {
        let mut rows: Vec<(Vec<Vec<Block>>, Option<Tap>)> = Vec::new();
        let mut cells: Vec<Vec<Block>> = Vec::new();
        let mut cur: Vec<Block> = Vec::new();
        while let Some(Item::Para(p)) = it.peek() {
            let d = depth(&p.pap);
            if d < level {
                break;
            }
            if d > level {
                let t = self.table(it, level + 1);
                cur.push(Block::Table(t));
                continue;
            }
            let Some(Item::Para(p)) = it.next() else { break };
            let row_end = if level == 1 { p.pap.ttp } else { p.pap.inner_ttp };
            if row_end {
                if !cur.is_empty() {
                    cells.push(std::mem::take(&mut cur));
                }
                let tap = parse_tap(&p.tap, self.fib.ver, self.data);
                rows.push((std::mem::take(&mut cells), Some(tap)));
                continue;
            }
            let cell_end = p.pap.inner_cell || (level == 1 && p.mark == 0x07) || (level > 1 && p.mark == 0x07);
            cur.push(Block::Para(p.para));
            if cell_end {
                cells.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            cells.push(cur);
        }
        if !cells.is_empty() {
            rows.push((cells, None));
        }
        build_table(rows)
    }

    // -------------------------------------------------------------- avsnitt, noter, sidhuvuden

    /// Bokmärkenas namn (SttbfBkmk) och startpositioner (PlcfBkf), för interna länkar.
    fn read_bookmarks(&mut self) {
        if self.fib.ver != Ver::W97 {
            return;
        }
        let (fc, lcb) = self.fib.pair(ix::STTBFBKMK);
        let st = slice(self.table, fc as usize, lcb as usize);
        if u16_at(st, 0) != 0xFFFF {
            return;
        }
        let n = (u16_at(st, 2) as usize).min(65536);
        let extra = u16_at(st, 4) as usize;
        let mut names = Vec::new();
        let mut o = 6usize;
        for _ in 0..n {
            let cch = u16_at(st, o) as usize;
            let units: Vec<u16> = slice(st, o + 2, cch * 2).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            names.push(String::from_utf16_lossy(&units));
            o += 2 + cch * 2 + extra;
            if o > st.len() {
                break;
            }
        }
        let (fc, lcb) = self.fib.pair(ix::PLCFBKF);
        let plc = slice(self.table, fc as usize, lcb as usize);
        let m = plc.len().saturating_sub(4) / 8;
        for (k, name) in names.into_iter().enumerate().take(m) {
            let cp = u32_at(plc, 4 * k);
            if cp < self.fib.ccp[0] && !name.is_empty() && !name.eq_ignore_ascii_case("_GoBack") {
                self.bookmarks.entry(cp).or_default().push(name);
            }
        }
    }

    fn read_seds(&mut self) {
        let (fc, lcb) = self.fib.pair(ix::PLCFSED);
        let plc = slice(self.table, fc as usize, lcb as usize);
        let n = plc.len().saturating_sub(4) / 16;
        for k in 0..n.min(4096) {
            let cp = u32_at(plc, 4 * k);
            let fc_sepx = u32_at(plc, 4 * (n + 1) + 12 * k + 2);
            let g = if fc_sepx == 0xFFFF_FFFF {
                Vec::new()
            } else {
                let cb = u16_at(self.word, fc_sepx as usize) as usize;
                slice(self.word, fc_sepx as usize + 2, cb).to_vec()
            };
            if self.seds.last().is_none_or(|l| l.0 < cp) {
                self.seds.push((cp, g));
            }
        }
        if self.seds.is_empty() {
            self.seds.push((0, Vec::new()));
        }
    }

    fn section_props(&self, g: &[u8]) -> (Section, bool) {
        let mut s = Section { page_width: 12240, page_height: 15840, margin_left: 1800, margin_right: 1800, margin_top: 1440, margin_bottom: 1440, ..Default::default() };
        let mut title = false;
        for sp in sprms(g, self.fib.ver) {
            let a = sp.arg;
            let v = u16_at(a, 0);
            match sp.op {
                0x3009 => s.new_page = u8_at(a, 0) != 0,
                0x300A => title = u8_at(a, 0) != 0,
                0x500B => s.columns = (v.saturating_add(1)).clamp(1, 10),
                0x900C => s.column_gap = u32::from(v).min(15840),
                0x301D => s.landscape = u8_at(a, 0) == 2,
                0xB01F => s.page_width = u32::from(v),
                0xB020 => s.page_height = u32::from(v),
                0xB021 => s.margin_left = u32::from(v),
                0xB022 => s.margin_right = u32::from(v),
                0x9023 => s.margin_top = u32::from(i16_at(a, 0).unsigned_abs()),
                0x9024 => s.margin_bottom = u32::from(i16_at(a, 0).unsigned_abs()),
                _ => {}
            }
        }
        if s.page_width < 1440 || s.page_height < 1440 {
            s.page_width = 12240;
            s.page_height = 15840;
        }
        (s, title)
    }

    fn read_notes(&mut self, ref_ix: usize, txt_ix: usize, story_start: u32, endnote: bool) {
        let (fc, lcb) = self.fib.pair(ref_ix);
        let refs = slice(self.table, fc as usize, lcb as usize);
        let n = (refs.len().saturating_sub(4) / 6).min(65536);
        let (fc, lcb) = self.fib.pair(txt_ix);
        let txt = slice(self.table, fc as usize, lcb as usize);
        let cps: Vec<u32> = (0..txt.len() / 4).map(|k| u32_at(txt, 4 * k)).collect();
        for k in 0..n {
            let cp = u32_at(refs, 4 * k);
            if cp >= self.fib.ccp[0] {
                continue;
            }
            let (Some(&a), Some(&b)) = (cps.get(k), cps.get(k + 1)) else { continue };
            let len = if endnote { self.fib.ccp[5] } else { self.fib.ccp[1] };
            let (a, b) = (a.min(len), b.min(len));
            let blocks = if b > a {
                let items = self.story(story_start.saturating_add(a), story_start.saturating_add(b), false);
                let mut bl = self.blocks(items, &[]);
                trim_trailing_empty(&mut bl);
                bl
            } else {
                Vec::new()
            };
            self.note_refs.insert(cp, self.notes.len());
            self.notes.push(Note { endnote, blocks });
        }
    }

    /// Sidhuvuden och sidfötter per avsnitt: [jämn sidhuvud, udda sidhuvud, jämn sidfot, udda sidfot,
    /// första sidhuvud, första sidfot]; tomma berättelser ärver från avsnittet före.
    fn headers(&mut self, hdd_start: u32) -> Vec<[Vec<Block>; 6]> {
        let (fc, lcb) = self.fib.pair(ix::PLCFHDD);
        let plc = slice(self.table, fc as usize, lcb as usize);
        let cps: Vec<u32> = (0..plc.len() / 4).map(|k| u32_at(plc, 4 * k)).collect();
        let mut out = Vec::new();
        let mut cur: [Vec<Block>; 6] = Default::default();
        if self.fib.ver != Ver::W97 || self.fib.ccp[2] == 0 {
            return vec![cur; self.seds.len()];
        }
        for s in 0..self.seds.len() {
            for (k, slot) in cur.iter_mut().enumerate() {
                let i = 6 + s * 6 + k;
                let (Some(&a), Some(&b)) = (cps.get(i), cps.get(i + 1)) else { continue };
                if b <= a || b > self.fib.ccp[2] + 1 {
                    continue;
                }
                let items = self.story(hdd_start + a, hdd_start + b, false);
                let mut bl = self.blocks(items, &[]);
                trim_trailing_empty(&mut bl);
                *slot = bl;
            }
            out.push(cur.clone());
        }
        out
    }

    fn doc(&mut self) -> Doc {
        let c = self.fib.ccp;
        let ftn_start = c[0];
        let hdd_start = ftn_start + c[1];
        let atn_start = hdd_start + c[2] + c[3];
        let edn_start = atn_start + c[4];
        self.read_seds();
        self.read_bookmarks();
        if self.fib.ver == Ver::W97 {
            let (fc, lcb) = self.fib.pair(ix::DGGINFO);
            let (pfc, plcb) = self.fib.pair(ix::PLCSPAMOM);
            let plcspa = slice(self.table, pfc as usize, plcb as usize);
            self.floating = pic::floating(slice(self.table, fc as usize, lcb as usize), plcspa, self.word);
            // Textrutornas berättelser (PlcftxbxTxt): FTXBXS.lid är formens spid.
            let txbx_start = edn_start + c[5];
            let (tfc, tlcb) = self.fib.pair(ix::PLCFTXBXTXT);
            let plc = slice(self.table, tfc as usize, tlcb as usize);
            let n = plc.len().saturating_sub(4) / 26;
            let mut by_spid = HashMap::new();
            for k in 0..n.min(65536) {
                let (a, b) = (u32_at(plc, 4 * k), u32_at(plc, 4 * (k + 1)));
                let lid = u32_at(plc, 4 * (n + 1) + 22 * k + 14);
                if b > a && b <= c[6] {
                    by_spid.insert(lid, (txbx_start + a, txbx_start + b));
                }
            }
            let groups = pic::groups(slice(self.table, fc as usize, lcb as usize));
            let m = plcspa.len().saturating_sub(4) / 30;
            for k in 0..m.min(65536) {
                let cp = u32_at(plcspa, 4 * k);
                let spid = u32_at(plcspa, 4 * (m + 1) + 26 * k);
                // En grupp (t.ex. textruta med bild) har textrutorna som barn.
                let members = std::iter::once(spid).chain(groups.get(&spid).into_iter().flatten().copied());
                for id in members {
                    if let Some(&r) = by_spid.get(&id) {
                        self.boxes.entry(cp).or_insert(r);
                    }
                }
            }
        }
        self.read_notes(ix::PLCFFNDREF, ix::PLCFFNDTXT, ftn_start, false);
        if self.fib.ver == Ver::W97 {
            self.read_notes(ix::PLCFENDREF, ix::PLCFENDTXT, edn_start, true);
        }
        let hdrs = self.headers(hdd_start);
        let mut sections = Vec::new();
        for (k, (_, g)) in self.seds.clone().iter().enumerate() {
            let (mut s, title) = self.section_props(g);
            if let Some(h) = hdrs.get(k) {
                s.header = h[1].clone();
                s.footer = h[3].clone();
                if title {
                    s.first_header = Some(h[4].clone());
                    s.first_footer = Some(h[5].clone());
                }
            }
            sections.push(s);
        }
        let items = self.story(0, c[0], true);
        let mut body = self.blocks(items, &sections);
        // Sista styckemarkeringen i brödtexten är bara ett avslut om den är tom.
        if body.len() > 1 && matches!(body.last(), Some(Block::Para(p)) if p.content.is_empty() && p.props.list.is_none()) {
            body.pop();
        }
        if body.last().is_some_and(|b| matches!(b, Block::Section(_))) {
            body.push(Block::Para(Para::default()));
        }
        let last_section = sections.last().cloned().unwrap_or_default();
        Doc {
            body,
            last_section,
            notes: std::mem::take(&mut self.notes),
            lists: self.lists.defs.clone(),
            default_font: self.default_font.clone(),
            default_size: self.default_size,
            title: None,
            author: None,
        }
    }
}

fn depth(p: &Pap) -> i32 {
    if p.itap > 0 {
        p.itap.min(MAX_DEPTH)
    } else if p.in_table {
        1
    } else {
        0
    }
}

fn push_text(content: &mut Vec<Inline>, barrier: &mut bool, s: &str, rp: RunProps) {
    if !std::mem::take(barrier)
        && let Some(Inline::Text(t, r)) = content.last_mut()
        && *r == rp
    {
        t.push_str(s);
        return;
    }
    content.push(Inline::Text(s.to_owned(), rp));
}

/// Symboltecken (Symbol/Wingdings lagras som U+F0xx): Symbol-teckensnittets bokstäver görs om till
/// Unicode, övriga lämnas i privata området med sitt teckensnitt.
fn symbol_char(sym: u16, font: Option<&str>) -> char {
    let low = (sym & 0xFF) as u8;
    if font.is_some_and(|f| f.eq_ignore_ascii_case("Symbol")) {
        let greek = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
        let greek_low = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
        match low {
            0x41..=0x5A => return greek.chars().nth((low - 0x41) as usize).unwrap_or('?'),
            0x61..=0x7A => return greek_low.chars().nth((low - 0x61) as usize).unwrap_or('?'),
            0xB7 => return '•',
            0x20..=0x40 => return char::from(low),
            _ => {}
        }
    }
    // Wingdings m.fl.: tecknet i teckensnittets egen kodning (som LibreOffice gör).
    if (0xF020..=0xF0FF).contains(&sym) {
        return char::from(low);
    }
    char::from_u32(u32::from(sym)).unwrap_or('?')
}

fn hyperlink_target(instr: &str) -> String {
    let rest = instr.trim_start().get(9..).unwrap_or("").trim();
    let mut url = String::new();
    let mut anchor = String::new();
    let mut tokens = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
        } else if ch == '"' {
            chars.next();
            let t: String = chars.by_ref().take_while(|&c| c != '"').collect();
            tokens.push((t, true));
        } else {
            let mut t = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                t.push(c);
                chars.next();
            }
            tokens.push((t, false));
        }
    }
    let mut i = 0;
    while i < tokens.len() {
        let (t, quoted) = &tokens[i];
        if !quoted && t.starts_with('\\') {
            if t.eq_ignore_ascii_case("\\l") {
                if let Some((a, _)) = tokens.get(i + 1) {
                    anchor = a.clone();
                    i += 1;
                }
            } else if matches!(t.to_ascii_lowercase().as_str(), "\\o" | "\\t") {
                i += 1;
            }
        } else if url.is_empty() {
            url = t.clone();
        }
        i += 1;
    }
    let url = url.replace("\\\\", "\\");
    match (url.is_empty(), anchor.is_empty()) {
        (true, false) => format!("#{anchor}"),
        (false, false) => format!("{url}#{anchor}"),
        _ => url,
    }
}

fn trim_trailing_empty(bl: &mut Vec<Block>) {
    while matches!(bl.last(), Some(Block::Para(p)) if p.content.is_empty()) {
        bl.pop();
    }
}

/// Kodningen för en Windows-teckenuppsättning (FFN.chs); `None` = ANSI/okänd (använd dokumentets).
fn charset_encoding(chs: Option<u8>) -> Option<&'static encoding_rs::Encoding> {
    Some(match chs? {
        128 => encoding_rs::SHIFT_JIS,
        129 | 130 => encoding_rs::EUC_KR,
        134 => encoding_rs::GBK,
        136 => encoding_rs::BIG5,
        161 => encoding_rs::WINDOWS_1253,
        162 => encoding_rs::WINDOWS_1254,
        163 => encoding_rs::WINDOWS_1258,
        177 => encoding_rs::WINDOWS_1255,
        178 => encoding_rs::WINDOWS_1256,
        186 => encoding_rs::WINDOWS_1257,
        204 => encoding_rs::WINDOWS_1251,
        222 => encoding_rs::WINDOWS_874,
        238 => encoding_rs::WINDOWS_1250,
        _ => return None,
    })
}

/// Teckentabellen för 8-bitarstext i Word 6 efter dokumentets språk.
fn codepage(lid: u16) -> &'static encoding_rs::Encoding {
    match lid & 0x3FF {
        0x19 | 0x22 | 0x23 | 0x02 => encoding_rs::WINDOWS_1251,
        0x05 | 0x15 | 0x0E | 0x1B | 0x24 | 0x1A | 0x1C => encoding_rs::WINDOWS_1250,
        0x08 => encoding_rs::WINDOWS_1253,
        0x1F => encoding_rs::WINDOWS_1254,
        0x0D => encoding_rs::WINDOWS_1255,
        0x01 => encoding_rs::WINDOWS_1256,
        0x25..=0x27 => encoding_rs::WINDOWS_1257,
        _ => encoding_rs::WINDOWS_1252,
    }
}

// ------------------------------------------------------------------ tabellformat

#[derive(Debug, Clone, Default)]
struct Tc {
    first_merged: bool,
    merged: bool,
    vmerge: Option<VMerge>,
    valign: VAlign,
    shading: Option<Rgb>,
}

#[derive(Debug, Clone, Default)]
struct Tap {
    centers: Vec<i32>,
    tcs: Vec<Tc>,
    borders: bool,
    header: bool,
    height: Option<u32>,
    align: Align,
    gap: i32,
}

fn parse_tap(g: &[u8], ver: Ver, data: &[u8]) -> Tap {
    let mut t = Tap::default();
    let mut list: Vec<(u16, Vec<u8>)> = sprms(g, ver).iter().map(|s| (s.op, s.arg.to_vec())).collect();
    // sprmPHugePapx: tabellformatet ligger i Data-strömmen.
    if let Some((_, a)) = list.iter().find(|(op, _)| *op == 0x6646) {
        let at = u32_at(a, 0) as usize;
        let cb = u16_at(data, at) as usize;
        let more: Vec<(u16, Vec<u8>)> = sprms(slice(data, at + 2, cb), ver).iter().map(|s| (s.op, s.arg.to_vec())).collect();
        list.extend(more);
    }
    let mut shd_by_cell: Vec<(usize, Option<Rgb>)> = Vec::new();
    for (op, a) in &list {
        match *op {
            0xD608 | W6_TDEFTABLE => {
                let n = u8_at(a, 2) as usize;
                t.centers = (0..=n).map(|k| i32::from(i16_at(a, 3 + 2 * k))).collect();
                let tc_size = if *op == W6_TDEFTABLE { 10 } else { 20 };
                let base = 3 + 2 * (n + 1);
                t.tcs = (0..n)
                    .map(|k| {
                        let tc = slice(a, base + tc_size * k, tc_size);
                        let f = u16_at(tc, 0);
                        if tc_size == 20 && (4..20).step_by(4).any(|o| brc(slice(tc, o, 4)).is_some()) {
                            t.borders = true;
                        }
                        if tc_size == 10 && (2..10).step_by(2).any(|o| u16_at(tc, o) != 0) {
                            t.borders = true;
                        }
                        Tc {
                            first_merged: f & 1 != 0,
                            merged: f & 2 != 0,
                            vmerge: if f & 0x20 != 0 { Some(if f & 0x40 != 0 { VMerge::Start } else { VMerge::Continue }) } else { None },
                            valign: match (f >> 7) & 3 {
                                1 => VAlign::Center,
                                2 => VAlign::Bottom,
                                _ => VAlign::Top,
                            },
                            shading: None,
                        }
                    })
                    .collect();
            }
            0xD605 => t.borders |= (0..6).any(|k| brc(slice(a, 1 + 4 * k, 4)).is_some()),
            0xD613 => t.borders |= (0..6).any(|k| brc(slice(a, 1 + 8 * k, 8)).is_some()),
            0x3404 => t.header = u8_at(a, 0) != 0,
            0x9407 => {
                let h = i16_at(a, 0);
                t.height = (h != 0).then(|| u32::from(h.unsigned_abs()));
            }
            0x5400 | 0x548A => {
                t.align = match u16_at(a, 0) {
                    1 => Align::Center,
                    2 => Align::Right,
                    _ => Align::Left,
                }
            }
            0x9602 => t.gap = i32::from(i16_at(a, 0)),
            0xD612 | 0xD616 | 0xD60C => {
                let first = match *op {
                    0xD616 => 22,
                    0xD60C => 44,
                    _ => 0,
                };
                let cb = u8_at(a, 0) as usize;
                for k in 0..cb / 10 {
                    shd_by_cell.push((first + k, shd(slice(a, 1 + 10 * k, 10))));
                }
            }
            0xD609 => {
                let cb = u8_at(a, 0) as usize;
                if !list.iter().any(|(o, _)| *o == 0xD612) {
                    for k in 0..cb / 2 {
                        shd_by_cell.push((k, shd80(u16_at(a, 1 + 2 * k))));
                    }
                }
            }
            0xD62B => {
                let (itc, f) = (u8_at(a, 1) as usize, u8_at(a, 2));
                if let Some(tc) = t.tcs.get_mut(itc) {
                    tc.vmerge = match f {
                        1 => Some(VMerge::Continue),
                        3 => Some(VMerge::Start),
                        _ => None,
                    };
                }
            }
            0xD62C => {
                let (first, lim, v) = (u8_at(a, 1) as usize, u8_at(a, 2) as usize, u8_at(a, 3));
                for tc in t.tcs.iter_mut().take(lim).skip(first) {
                    tc.valign = match v {
                        1 => VAlign::Center,
                        2 => VAlign::Bottom,
                        _ => VAlign::Top,
                    };
                }
            }
            _ => {}
        }
    }
    for (k, c) in shd_by_cell {
        if let Some(tc) = t.tcs.get_mut(k) {
            tc.shading = c;
        }
    }
    t
}

fn build_table(rows: Vec<(Vec<Vec<Block>>, Option<Tap>)>) -> Table {
    let mut bounds: BTreeSet<i32> = BTreeSet::new();
    for (_, tap) in &rows {
        if let Some(t) = tap {
            bounds.extend(t.centers.iter().copied().take(64));
        }
    }
    let bounds: Vec<i32> = bounds.into_iter().take(64).collect();
    let grid: Vec<u32> = bounds.windows(2).map(|w| (w[1] - w[0]).max(1) as u32).collect();
    let mut table = Table { grid, ..Default::default() };
    let first_tap = rows.iter().find_map(|(_, t)| t.as_ref());
    if let Some(t) = first_tap {
        table.align = t.align;
        let left = t.centers.first().copied().unwrap_or(0) + t.gap;
        table.indent = left.clamp(0, 15840);
    }
    let pos = |x: i32| bounds.iter().position(|&b| b == x);
    for (cells, tap) in rows {
        let mut row = Row::default();
        if let Some(t) = &tap {
            row.height = t.height;
            row.header = t.header;
            table.borders |= t.borders;
        }
        for (k, blocks) in cells.into_iter().enumerate() {
            let (tc, range) = match &tap {
                Some(t) => (t.tcs.get(k).cloned().unwrap_or_default(), t.centers.get(k).zip(t.centers.get(k + 1)).map(|(a, b)| (*a, *b))),
                None => (Tc::default(), None),
            };
            let span_of = |l: i32, r: i32| match (pos(l), pos(r)) {
                (Some(a), Some(b)) if b > a => (b - a) as u16,
                _ => 1,
            };
            if tc.merged && !tc.first_merged
                && let Some(last) = row.cells.last_mut()
            {
                if let Some((l, r)) = range
                    && r > l
                {
                    last.span = last.span.saturating_add(span_of(l, r));
                    last.width = last.width.map(|w| w + (r - l) as u32);
                }
                if blocks.iter().any(|b| matches!(b, Block::Para(p) if !p.content.is_empty()) || matches!(b, Block::Table(_))) {
                    last.blocks.extend(blocks);
                }
                continue;
            }
            let (span, width) = match range {
                Some((l, r)) if r > l => (span_of(l, r), Some((r - l) as u32)),
                _ => (1, None),
            };
            row.cells.push(Cell { blocks, span: span.max(1), vmerge: tc.vmerge, width, shading: tc.shading, valign: tc.valign });
        }
        if !row.cells.is_empty() {
            table.rows.push(row);
        }
    }
    // Rutnätet måste räcka för de bredaste raderna; annars fördelar skrivaren jämnt.
    let need = table.rows.iter().map(|r| r.cells.iter().map(|c| usize::from(c.span)).sum::<usize>()).max().unwrap_or(0);
    if table.grid.len() < need {
        table.grid.clear();
        for r in &mut table.rows {
            for c in &mut r.cells {
                c.width = None;
                c.span = 1;
            }
        }
    }
    table
}

#[cfg(test)]
#[path = "doc_tests.rs"]
mod tests;
