//! Prov för WordPerfect-läsaren med egna minimala filer, slumpprov och (ignorerat) en jämförelse
//! mot LibreOffice på en provkatalog.

use super::*;
use crate::legacy::model::*;

/// WordPerfect 6-fil med tomt prefixindex och texten `text`.
pub(crate) fn wp6_file(text: &[u8]) -> Vec<u8> {
    let mut f = b"\xFFWPC".to_vec();
    f.extend_from_slice(&30u32.to_le_bytes());
    f.extend_from_slice(&[1, 10, 2, 1, 0, 0]);
    f.extend_from_slice(&16u16.to_le_bytes());
    // Indexhuvud (14 byte): flaggor, reserv, antal index (bara huvudet självt).
    f.extend_from_slice(&[2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(f.len(), 30);
    f.extend_from_slice(text);
    f
}

/// WordPerfect 5.1-fil med texten `text`.
pub(crate) fn wp5_file(text: &[u8]) -> Vec<u8> {
    let mut f = b"\xFFWPC".to_vec();
    f.extend_from_slice(&16u32.to_le_bytes());
    f.extend_from_slice(&[1, 10, 0, 1, 0, 0, 0, 0]);
    f.extend_from_slice(text);
    f
}

/// WordPerfect 6-grupp med variabel längd utan prefix-id.
fn group6(code: u8, sub: u8, data: &[u8]) -> Vec<u8> {
    let size = (1 + 1 + 2 + 1 + 2 + data.len() + 2 + 1) as u16;
    let mut g = vec![code, sub];
    g.extend_from_slice(&size.to_le_bytes());
    g.push(0);
    g.extend_from_slice(&(data.len() as u16).to_le_bytes());
    g.extend_from_slice(data);
    g.extend_from_slice(&size.to_le_bytes());
    g.push(code);
    g
}

fn paras(d: &Doc) -> Vec<&Para> {
    d.body.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).collect()
}

fn run<'a>(p: &'a Para, text: &str) -> &'a RunProps {
    p.content.iter().find_map(|i| if let Inline::Text(t, rp) = i { (t == text).then_some(rp) } else { None }).unwrap_or_else(|| panic!("ingen körning {text:?} i {:?}", p.content))
}

#[test]
fn wp6_text_format_och_stycken() {
    let mut t = b"Hej\x80".to_vec();
    t.extend_from_slice(b"\xF2\x0C\xF2fet\xF3\x0C\xF3\x80\xF2\x08\xF2kursiv\xF3\x08\xF3\xCC");
    t.extend_from_slice(&group6(0xD3, 0x05, &[2]));
    t.extend_from_slice(b"mitt\x80\xF0\x1A\x01\xF0\x80\x05\xCC");
    t.extend_from_slice(&group6(0xD3, 0x05, &[0]));
    t.extend_from_slice(b"sida");
    t.extend_from_slice(&group6(0xD0, 0x04, &[]));
    t.extend_from_slice(&group6(0xD0, 0x09, &[]));
    t.extend_from_slice(b"ny\xC7sist");
    let d = read(&wp6_file(&t)).unwrap();
    assert_eq!(d.plain(), "Hej fet kursiv\nmitt Á ä\nsida\nny\nsist\n");
    let p = paras(&d);
    assert!(run(p[0], "fet").bold);
    assert!(!run(p[0], "fet").italic);
    assert!(run(p[0], "kursiv").italic);
    assert!(!run(p[0], "Hej ").bold);
    assert_eq!(p[1].props.align, Align::Center);
    assert_eq!(p[2].props.align, Align::Left);
    assert!(!p[2].props.page_break_before);
    assert!(p[3].props.page_break_before);
    assert!(p[4].props.page_break_before);
}

#[test]
fn wp6_tabell() {
    let mut t = b"x".to_vec();
    t.extend_from_slice(&group6(0xD0, 0x0B, &[]));
    t.extend_from_slice(b"A1");
    t.extend_from_slice(&group6(0xD0, 0x0A, &[]));
    t.extend_from_slice(b"B1");
    t.extend_from_slice(&group6(0xD0, 0x0B, &[]));
    t.extend_from_slice(b"A2");
    t.extend_from_slice(&group6(0xD0, 0x0A, &[]));
    t.extend_from_slice(b"B2");
    t.extend_from_slice(&group6(0xD0, 0x11, &[]));
    t.extend_from_slice(b"efter");
    let d = read(&wp6_file(&t)).unwrap();
    assert_eq!(d.plain(), "x\nA1\tB1\nA2\tB2\nefter\n");
}

#[test]
fn wp6_angrad_text_hoppas_over_och_trasiga_grupper_ger_text() {
    // F1 00 … F1 01: ogiltig (ångrad) text.
    let mut t = b"a\xF1\x00\x00\x00\xF1bort\xF1\x01\x00\x00\xF1b".to_vec();
    // En grupp vars avslutning inte stämmer läses som enskilda byte.
    t.extend_from_slice(b"\xD4\x7F\x50\x00c");
    let d = read(&wp6_file(&t)).unwrap();
    assert_eq!(d.plain(), "abPc\n");
}

#[test]
fn wp5_text_format_och_sidor() {
    let t = b"Hej \xC3\x0C\xC3fet\xC4\x0C\xC4 \xC3\x0E\xC3under\xC4\x0E\xC4\x0Atv\xC0\x1B\x01\xC0\x0Ctre\x0Afyra\x0Dfem";
    let d = read(&wp5_file(t)).unwrap();
    assert_eq!(d.plain(), "Hej fet under\ntvá\ntre\nfyra fem\n");
    let p = paras(&d);
    assert!(run(p[0], "fet").bold);
    assert!(run(p[0], "under").underline);
    assert!(p[2].props.page_break_before);
}

#[test]
fn igenkanning_ar_strikt() {
    assert!(sniff(&wp6_file(b"x")));
    assert!(sniff(&wp5_file(b"x")));
    // Mac-version (filtyp 0x2C), annan produkt, för kort, pekare utanför filen.
    let mut mac = wp6_file(b"x");
    mac[9] = 0x2C;
    assert!(!sniff(&mac));
    let mut other = wp6_file(b"x");
    other[8] = 2;
    assert!(!sniff(&other));
    assert!(!sniff(b"\xFFWPC"));
    let mut bad = wp6_file(b"x");
    bad[4] = 0xFF;
    assert!(!sniff(&bad));
    // WordPerfect 4.2 (inget huvud) känns inte igen.
    assert!(!sniff(b"\xCB\x0A\x01\xF6\x01\xCBtext"));
    assert!(!sniff(b"{\\rtf1 hej}"));
    let mut enc = wp6_file(b"x");
    enc[12] = 1;
    assert!(read(&enc).unwrap_err().starts_with("lösenord:"));
}

#[test]
fn konverteras_till_docx_som_kladd_kan_lasa() {
    let d = crate::legacy::native::convert(&wp6_file(b"Hej\x80v\xE4rlden\xCC")).unwrap();
    let md = crate::legacy::oracle::docx_markdown(&d).unwrap();
    assert!(md.contains("Hej"), "{md}");
}

/// WordPerfect 6-grupp med prefix-id.
fn group6p(code: u8, sub: u8, ids: &[u16], data: &[u8]) -> Vec<u8> {
    let size = (1 + 1 + 2 + 1 + 1 + 2 * ids.len() + 2 + data.len() + 2 + 1) as u16;
    let mut g = vec![code, sub];
    g.extend_from_slice(&size.to_le_bytes());
    g.push(0x80);
    g.push(ids.len() as u8);
    for id in ids {
        g.extend_from_slice(&id.to_le_bytes());
    }
    g.extend_from_slice(&(data.len() as u16).to_le_bytes());
    g.extend_from_slice(data);
    g.extend_from_slice(&size.to_le_bytes());
    g.push(code);
    g
}

/// WordPerfect 6-fil med prefixpaket (id 1, 2, … i ordning) och texten `text`.
fn wp6_file_with_packets(packets: &[(u8, Vec<u8>)], text: &[u8]) -> Vec<u8> {
    let ix = 16usize;
    let data_start = ix + 14 * (packets.len() + 1);
    let doc = data_start + packets.iter().map(|p| p.1.len()).sum::<usize>();
    let mut f = b"\xFFWPC".to_vec();
    f.extend_from_slice(&(doc as u32).to_le_bytes());
    f.extend_from_slice(&[1, 10, 2, 1, 0, 0]);
    f.extend_from_slice(&(ix as u16).to_le_bytes());
    f.extend_from_slice(&[2, 0]);
    f.extend_from_slice(&((packets.len() + 1) as u16).to_le_bytes());
    f.extend_from_slice(&[0; 10]);
    let mut off = data_start;
    for (kind, d) in packets {
        f.extend_from_slice(&[0, *kind, 1, 0, 0, 0]);
        f.extend_from_slice(&(d.len() as u32).to_le_bytes());
        f.extend_from_slice(&(off as u32).to_le_bytes());
        off += d.len();
    }
    for (_, d) in packets {
        f.extend_from_slice(d);
    }
    assert_eq!(f.len(), doc);
    f.extend_from_slice(text);
    f
}

fn wp6_text_packet(text: &[u8]) -> Vec<u8> {
    let mut p = vec![1, 0, 0, 0, 0, 0];
    p.extend_from_slice(&(text.len() as u32).to_le_bytes());
    p.extend_from_slice(text);
    p
}

fn wp6_packet_file() -> Vec<u8> {
    let mut font = vec![0u8; 22];
    let name: Vec<u8> = "Arial Regular".bytes().flat_map(|b| [b, 0]).collect();
    font.extend_from_slice(&(name.len() as u16).to_le_bytes());
    font.extend_from_slice(&name);
    let initial = vec![1, 0, 1, 0, 0x58, 0x02];
    let packets = vec![(0x55, font), (0x25, initial), (0x08, wp6_text_packet(b"Sidhuvud")), (0x08, wp6_text_packet(b"Fotnot\x80text"))];
    let mut t = group6p(0xD6, 0x00, &[3], &[1]);
    t.extend_from_slice(b"F\x1Are");
    t.extend_from_slice(&group6p(0xD7, 0x00, &[4], &[]));
    t.extend_from_slice(b"1");
    t.extend_from_slice(&group6(0xD7, 0x01, &[]));
    t.extend_from_slice(b"\x80efter\x80");
    t.extend_from_slice(&group6p(0xD4, 0x1A, &[1], &[0, 0, 0, 0, 0, 0, 0xF4, 0x01]));
    t.extend_from_slice(b"text\xCC");
    t.extend_from_slice(&group6p(0xD7, 0x00, &[4], &[]));
    t.extend_from_slice(b"2\xCCkvar\xCC");
    wp6_file_with_packets(&packets, &t)
}

#[test]
fn wp6_prefixpaket_sidhuvud_fotnot_och_teckensnitt() {
    let d = read(&wp6_packet_file()).unwrap();
    assert_eq!(d.default_font.as_deref(), Some("Arial"));
    assert_eq!(d.default_size, Some(24));
    assert_eq!(d.plain(), "Före efter text\n\nkvar\n");
    let Some(Block::Para(h)) = d.last_section.header.first() else { panic!("{:?}", d.last_section) };
    assert_eq!(h.plain(), "Sidhuvud");
    // Andra fotnoten saknar "fotnot av": radbrytningen avslutar referensen och texten efter finns kvar.
    assert_eq!(d.notes.len(), 2);
    let Some(Block::Para(n)) = d.notes[0].blocks.first() else { panic!() };
    assert_eq!(n.plain(), "Fotnot text");
    let p = paras(&d);
    assert!(p[0].content.iter().any(|i| matches!(i, Inline::NoteRef(0, _))));
    let rp = run(p[0], "text");
    assert_eq!(rp.font.as_deref(), Some("Arial"));
    assert_eq!(rp.size, Some(20));
    assert!(run(p[0], "Före").font.is_none());
}

/// WordPerfect 5-grupp med variabel längd.
fn group5(code: u8, sub: u8, data: &[u8]) -> Vec<u8> {
    let len = (data.len() + 4) as u16;
    let mut g = vec![code, sub];
    g.extend_from_slice(&len.to_le_bytes());
    g.extend_from_slice(data);
    g.extend_from_slice(&len.to_le_bytes());
    g.push(sub);
    g.push(code);
    g
}

fn wp5_group_file() -> Vec<u8> {
    let mut t = group5(0xD0, 0x06, &[0, 2]);
    t.extend_from_slice(b"mitt\x0A");
    t.extend_from_slice(&group5(0xD0, 0x06, &[2, 0]));
    let mut header = vec![0u8; 18];
    header[7] = 1;
    header.extend_from_slice(b"Sidhuvud");
    t.extend_from_slice(&group5(0xD5, 0x00, &header));
    let mut note = vec![0u8; 15];
    note.extend_from_slice(b"Fotnot");
    t.extend_from_slice(b"text");
    t.extend_from_slice(&group5(0xD6, 0x00, &note));
    t.extend_from_slice(b"\x0A");
    t.extend_from_slice(&group5(0xDC, 0x01, &[]));
    t.extend_from_slice(b"A1");
    t.extend_from_slice(&group5(0xDC, 0x00, &[]));
    t.extend_from_slice(b"B1");
    t.extend_from_slice(&group5(0xDC, 0x02, &[]));
    t.extend_from_slice(b"slut\xC3\x01\xC3stor\xC4\x01\xC4");
    wp5_file(&t)
}

#[test]
fn wp5_grupper_justering_sidhuvud_fotnot_tabell() {
    let d = read(&wp5_group_file()).unwrap();
    assert_eq!(d.plain(), "mitt\ntext\nA1\tB1\nslutstor\n");
    let p = paras(&d);
    assert_eq!(p[0].props.align, Align::Center);
    assert_eq!(p[1].props.align, Align::Left);
    assert!(p[1].content.iter().any(|i| matches!(i, Inline::NoteRef(0, _))));
    let Some(Block::Para(n)) = d.notes[0].blocks.first() else { panic!() };
    assert_eq!(n.plain(), "Fotnot");
    let Some(Block::Para(h)) = d.last_section.header.first() else { panic!() };
    assert_eq!(h.plain(), "Sidhuvud");
    // Relativ storlek "mycket stor" = 1,5 × 12 punkter.
    assert_eq!(run(p[2], "stor").size, Some(36));
    assert_eq!(run(p[2], "slut").size, None);
}

/// Enkel slumpgenerator (xorshift) så att proven går att upprepa.
pub(crate) struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Muterar en fil på några ställen (byte, block, avkortning).
pub(crate) fn mutate(rng: &mut Rng, src: &[u8]) -> Vec<u8> {
    let mut f = src.to_vec();
    for _ in 0..1 + rng.below(8) {
        if f.is_empty() {
            break;
        }
        let i = rng.below(f.len());
        match rng.below(6) {
            0 => f[i] = rng.next() as u8,
            1 => f[i] ^= 1 << rng.below(8),
            2 => f.truncate(i),
            3 => {
                let v = [0x00, 0xFF, 0x7F, 0x80, 0xD0, 0xF0, 0xFE][rng.below(7)];
                f[i] = v;
            }
            4 => {
                let n = rng.below(16).min(f.len() - i);
                for b in &mut f[i..i + n] {
                    *b = 0xFF;
                }
            }
            _ => {
                let j = rng.below(f.len());
                f.swap(i, j);
            }
        }
    }
    f
}

/// Kör `n` muterade varianter av varje fil genom `native::read` (och skrivaren); ingen panik.
pub(crate) fn fuzz(files: &[Vec<u8>], n: usize, seed: u64) {
    let mut rng = Rng(seed);
    for f in files {
        for _ in 0..n {
            let m = mutate(&mut rng, f);
            if let Ok(d) = crate::legacy::native::read(&m) {
                let _ = crate::legacy::ooxml::write(&d);
            }
        }
    }
}

#[test]
fn slumpprov_ger_ingen_panik() {
    let mut t = b"Hej\x80\xF2\x0C\xF2fet\xF3\x0C\xF3\xCC".to_vec();
    t.extend_from_slice(&group6(0xD3, 0x05, &[2]));
    t.extend_from_slice(&group6(0xD0, 0x0B, &[]));
    t.extend_from_slice(b"A\xC6B\xBF");
    let files = vec![wp6_file(&t), wp5_file(b"Hej \xC3\x0C\xC3fet\xC4\x0C\xC4\x0A\xC1\x00\x00\x00\x00\x00\x00\x00\xC1x\x0C"), wp6_packet_file(), wp5_group_file()];
    fuzz(&files, 3000, 0x5eed_1234);
}

/// Filer i katalogerna i `KLADD_LEGACY_SAMPLES` (avskilda med `:`).
pub(crate) fn sample_files() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    for dir in std::env::var("KLADD_LEGACY_SAMPLES").unwrap_or_default().split(':').filter(|s| !s.is_empty()) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().is_file() {
                v.push(e.path());
            }
        }
    }
    v.sort();
    v
}

/// Slumpprov på provmaterialet (`KLADD_LEGACY_SAMPLES=…`, antal per fil i `KLADD_LEGACY_FUZZ`).
#[test]
#[ignore = "kräver provmaterial (KLADD_LEGACY_SAMPLES)"]
fn slumpprov_pa_provmaterialet() {
    let n = std::env::var("KLADD_LEGACY_FUZZ").ok().and_then(|s| s.parse().ok()).unwrap_or(2000);
    let files: Vec<Vec<u8>> = sample_files().iter().filter_map(|p| std::fs::read(p).ok()).collect();
    let t = std::time::Instant::now();
    fuzz(&files, n, 0xfeed_f00d);
    eprintln!("{} filer × {n} mutationer på {:?}", files.len(), t.elapsed());
}

/// Markdown utan Kladds `<!-- kladd: … -->`-kommentarer och HTML-taggar (`<span style=…>`), i ord.
fn text_words(md: &str) -> Vec<String> {
    let mut s = String::new();
    let mut rest = md;
    loop {
        let Some(i) = rest.find('<') else { break };
        s.push_str(&rest[..i]);
        s.push(' ');
        let end = if rest[i..].starts_with("<!--") { rest[i..].find("-->").map(|j| i + j + 3) } else { rest[i..].find('>').map(|j| i + j + 1) };
        rest = end.map_or("", |e| &rest[e..]);
    }
    s.push_str(rest);
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

fn lcs(a: &[String], b: &[String]) -> usize {
    let (a, b) = (&a[..a.len().min(6000)], &b[..b.len().min(6000)]);
    let mut prev = vec![0u32; b.len() + 1];
    let mut cur = vec![0u32; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y { prev[j] + 1 } else { prev[j + 1].max(cur[j]) };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()] as usize
}

/// Jämför med LibreOffice för varje fil i `KLADD_LEGACY_SAMPLES` och skriver en tabell: först
/// `oracle::compare` (hela Markdown-texten), sedan samma mått på bara texten (utan Kladds
/// formatkommentar, som annars dominerar i små filer).
#[test]
#[ignore = "kräver LibreOffice och provmaterial (KLADD_LEGACY_SAMPLES)"]
fn jamfor_med_libreoffice() {
    let only = std::env::var("KLADD_LEGACY_ONLY").unwrap_or_default();
    println!("| Fil | Format | Recall | Precision | Recall (text) | Precision (text) | Ord LO/Kladd |");
    println!("|---|---|---|---|---|---|---|");
    for p in sample_files() {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if !name.contains(&only) {
            continue;
        }
        let bytes = std::fs::read(&p).unwrap_or_default();
        let kind = crate::legacy::native::sniff(&bytes).map_or("–".to_string(), |k| format!("{k:?}"));
        let c = crate::legacy::oracle::compare(&p);
        let (tr, tp, counts) = match (&c.native, &c.libreoffice) {
            (Ok(n), Some(l)) => {
                let (wn, wl) = (text_words(n), text_words(l));
                let common = lcs(&wn, &wl) as f64;
                let r = if wl.is_empty() { 1.0 } else { common / wl.len().min(6000) as f64 };
                let pr = if wn.is_empty() { if wl.is_empty() { 1.0 } else { 0.0 } } else { common / wn.len().min(6000) as f64 };
                (format!("{r:.2}"), format!("{pr:.2}"), format!("{}/{}", wl.len(), wn.len()))
            }
            (Err(e), _) => ("–".into(), "–".into(), format!("fel: {e}")),
            (_, None) => ("–".into(), "–".into(), "LO gav inget".into()),
        };
        println!("| {name} | {kind} | {:.2} | {:.2} | {tr} | {tp} | {counts} |", c.recall, c.precision);
        if std::env::var_os("KLADD_LEGACY_VERBOSE").is_some() {
            println!("--- inbyggd:\n{}\n--- LibreOffice:\n{}\n", c.native.clone().unwrap_or_default(), c.libreoffice.clone().unwrap_or_default());
        }
    }
}

/// Skriver den inbyggda konverteringen av varje fil i `KLADD_LEGACY_SAMPLES` som .docx i katalogen
/// `KLADD_LEGACY_OUT` (för att titta på resultatet i Kladd, t.ex. i Xvfb).
#[test]
#[ignore = "kräver provmaterial (KLADD_LEGACY_SAMPLES och KLADD_LEGACY_OUT)"]
fn skriv_docx_for_granskning() {
    let out = std::path::PathBuf::from(std::env::var("KLADD_LEGACY_OUT").expect("KLADD_LEGACY_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    for p in sample_files() {
        let bytes = std::fs::read(&p).unwrap_or_default();
        if let Ok(d) = crate::legacy::native::convert(&bytes) {
            let name = format!("{}.docx", p.file_name().unwrap().to_string_lossy());
            std::fs::write(out.join(name), d).unwrap();
        }
    }
}
