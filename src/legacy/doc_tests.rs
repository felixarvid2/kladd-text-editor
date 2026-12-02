//! Prov för .doc-läsaren: egna minimala Word 97-filer byggda här (FIB, text, CLX, FKP-sidor och
//! formatmallar), slumpprov och en mätning mot LibreOffice på provmaterialet (`#[ignore]`).

use super::*;
use crate::legacy::cfb::tests::build as build_cfb;

/// Ett stycke i provfilen: text (utan slutmarkering), slutmarkering, istd och styckesprm.
pub(crate) struct P<'a> {
    pub text: &'a str,
    pub mark: u16,
    pub istd: u16,
    pub papx: Vec<u8>,
    /// Teckenformat för hela stycket (utom markeringen).
    pub chpx: Vec<u8>,
}

pub(crate) fn p(text: &str) -> P<'_> {
    P { text, mark: 0x0D, istd: 0, papx: Vec::new(), chpx: Vec::new() }
}

const TEXT_FC: u32 = 0x800;

fn fkp_chpx(runs: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    let mut fkp = vec![0u8; 512];
    let crun = runs.len();
    let mut free = 511usize;
    for (i, (s, e, g)) in runs.iter().enumerate() {
        fkp[4 * i..4 * i + 4].copy_from_slice(&s.to_le_bytes());
        fkp[4 * (i + 1)..4 * (i + 1) + 4].copy_from_slice(&e.to_le_bytes());
        if !g.is_empty() {
            free -= g.len() + 1;
            free &= !1;
            fkp[free] = g.len() as u8;
            fkp[free + 1..free + 1 + g.len()].copy_from_slice(g);
            fkp[4 * (crun + 1) + i] = (free / 2) as u8;
        }
    }
    fkp[511] = crun as u8;
    fkp
}

fn fkp_papx(runs: &[(u32, u32, u16, Vec<u8>)]) -> Vec<u8> {
    let mut fkp = vec![0u8; 512];
    let crun = runs.len();
    let mut free = 511usize;
    for (i, (s, e, istd, g)) in runs.iter().enumerate() {
        fkp[4 * i..4 * i + 4].copy_from_slice(&s.to_le_bytes());
        fkp[4 * (i + 1)..4 * (i + 1) + 4].copy_from_slice(&e.to_le_bytes());
        // cb = 0, sedan antal ord, sedan istd + grpprl.
        let mut body = istd.to_le_bytes().to_vec();
        body.extend_from_slice(g);
        if body.len() % 2 == 1 {
            body.push(0);
        }
        free -= body.len() + 2;
        free &= !1;
        fkp[free] = 0;
        fkp[free + 1] = (body.len() / 2) as u8;
        fkp[free + 2..free + 2 + body.len()].copy_from_slice(&body);
        fkp[4 * (crun + 1) + 13 * i] = (free / 2) as u8;
    }
    fkp[511] = crun as u8;
    fkp
}

/// En formatmall för provfilen: (sti, slag 1/2, bas, namn, papx, chpx).
pub(crate) type StyleDef<'a> = (u16, u8, u16, &'a str, Vec<u8>, Vec<u8>);

fn stsh(styles: &[StyleDef<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut stshi = vec![0u8; 18];
    stshi[0..2].copy_from_slice(&(styles.len() as u16).to_le_bytes());
    stshi[2..4].copy_from_slice(&10u16.to_le_bytes());
    out.extend_from_slice(&18u16.to_le_bytes());
    out.extend(stshi);
    for (sti, kind, base, name, papx, chpx) in styles {
        let mut std = Vec::new();
        std.extend_from_slice(&sti.to_le_bytes());
        let cupx: u16 = if *kind == 1 { 2 } else { 1 };
        std.extend_from_slice(&(u16::from(*kind) | (base << 4)).to_le_bytes());
        std.extend_from_slice(&(cupx | (0 << 4)).to_le_bytes());
        std.extend_from_slice(&[0, 0, 0, 0]);
        let units: Vec<u16> = name.encode_utf16().collect();
        std.extend_from_slice(&(units.len() as u16).to_le_bytes());
        for u in units {
            std.extend_from_slice(&u.to_le_bytes());
        }
        std.extend_from_slice(&[0, 0]);
        let upx = |std: &mut Vec<u8>, b: Vec<u8>| {
            if std.len() % 2 == 1 {
                std.push(0);
            }
            std.extend_from_slice(&(b.len() as u16).to_le_bytes());
            std.extend_from_slice(&b);
        };
        if *kind == 1 {
            let mut b = vec![0u8, 0];
            b.extend_from_slice(papx);
            upx(&mut std, b);
        }
        upx(&mut std, chpx.clone());
        if std.len() % 2 == 1 {
            std.push(0);
        }
        out.extend_from_slice(&(std.len() as u16).to_le_bytes());
        out.extend(std);
    }
    out
}

/// Bygger en Word 97-fil med styckena (UTF-16-text i en bit) och formatmallarna.
pub(crate) fn build_doc(paras: &[P<'_>], styles: &[StyleDef<'_>], encrypted: bool) -> Vec<u8> {
    let mut text: Vec<u16> = Vec::new();
    let mut chpx_runs = Vec::new();
    let mut papx_runs = Vec::new();
    for p in paras {
        let start = TEXT_FC + 2 * text.len() as u32;
        text.extend(p.text.encode_utf16());
        let mark_fc = TEXT_FC + 2 * text.len() as u32;
        text.push(p.mark);
        let end = TEXT_FC + 2 * text.len() as u32;
        if mark_fc > start {
            chpx_runs.push((start, mark_fc, p.chpx.clone()));
        }
        chpx_runs.push((mark_fc, end, Vec::new()));
        papx_runs.push((start, end, p.istd, p.papx.clone()));
    }
    text.push(0x0D);
    let ccp_text = text.len() as u32 - 1;

    let mut word = vec![0u8; TEXT_FC as usize];
    for u in &text {
        word.extend_from_slice(&u.to_le_bytes());
    }
    word.resize(word.len().div_ceil(512) * 512, 0);
    let chpx_pn = (word.len() / 512) as u32;
    word.extend(fkp_chpx(&chpx_runs));
    let papx_pn = (word.len() / 512) as u32;
    word.extend(fkp_papx(&papx_runs));

    // FIB.
    word[0..2].copy_from_slice(&0xA5ECu16.to_le_bytes());
    word[2..4].copy_from_slice(&0xC1u16.to_le_bytes());
    let mut flags: u16 = 0x0200 | 0x0004;
    if encrypted {
        flags |= 0x0100;
    }
    word[10..12].copy_from_slice(&flags.to_le_bytes());
    word[32..34].copy_from_slice(&14u16.to_le_bytes());
    word[62..64].copy_from_slice(&22u16.to_le_bytes());
    word[76..80].copy_from_slice(&ccp_text.to_le_bytes());
    word[152..154].copy_from_slice(&93u16.to_le_bytes());

    // Tabellströmmen: CLX, PlcBteChpx, PlcBtePapx, STSH.
    let mut table = Vec::new();
    let set = |word: &mut Vec<u8>, i: usize, fc: usize, lcb: usize| {
        let o = 154 + 8 * i;
        word[o..o + 4].copy_from_slice(&(fc as u32).to_le_bytes());
        word[o + 4..o + 8].copy_from_slice(&(lcb as u32).to_le_bytes());
    };
    let mut plc = Vec::new();
    plc.extend_from_slice(&0u32.to_le_bytes());
    plc.extend_from_slice(&(text.len() as u32).to_le_bytes());
    plc.extend_from_slice(&[0, 0]);
    plc.extend_from_slice(&TEXT_FC.to_le_bytes());
    plc.extend_from_slice(&[0, 0]);
    let mut clx = vec![2u8];
    clx.extend_from_slice(&(plc.len() as u32).to_le_bytes());
    clx.extend(plc);
    set(&mut word, 33, table.len(), clx.len());
    table.extend(clx);
    for (i, pn) in [(12usize, chpx_pn), (13, papx_pn)] {
        let mut b = Vec::new();
        b.extend_from_slice(&TEXT_FC.to_le_bytes());
        b.extend_from_slice(&(TEXT_FC + 2 * text.len() as u32).to_le_bytes());
        b.extend_from_slice(&pn.to_le_bytes());
        set(&mut word, i, table.len(), b.len());
        table.extend(b);
    }
    if !styles.is_empty() {
        let s = stsh(styles);
        set(&mut word, 1, table.len(), s.len());
        table.extend(s);
    }
    build_cfb(&[("WordDocument", &word), ("1Table", &table)])
}

fn bold() -> Vec<u8> {
    vec![0x35, 0x08, 1]
}

#[test]
fn text_stycken_och_fetstil() {
    let mut b = p("Fet text");
    b.chpx = bold();
    let f = build_doc(&[p("Hej världen"), b, p("Åäö € – slut")], &[], false);
    let d = read(&f).unwrap();
    assert_eq!(d.plain(), "Hej världen\nFet text\nÅäö € – slut\n");
    let Block::Para(para) = &d.body[1] else { panic!() };
    let Inline::Text(_, rp) = &para.content[0] else { panic!() };
    assert!(rp.bold);
}

#[test]
fn krypterad_fil_ger_losenordsfel() {
    let f = build_doc(&[p("hemligt")], &[], true);
    let e = read(&f).unwrap_err();
    assert!(e.starts_with("lösenord:"), "{e}");
}

#[test]
fn rubrik_via_formatmall_och_justering() {
    let styles: Vec<StyleDef<'_>> = vec![(0, 1, 0xFFF, "Normal", vec![], vec![]), (1, 1, 0, "heading 1", vec![], vec![0x35, 0x08, 1, 0x43, 0x4A, 32, 0])];
    let mut h = p("Rubriken");
    h.istd = 1;
    let mut c = p("Centrerad");
    c.papx = vec![0x61, 0x24, 1];
    let d = read(&build_doc(&[h, c], &styles, false)).unwrap();
    let Block::Para(h) = &d.body[0] else { panic!() };
    assert_eq!(h.props.heading, Some(1));
    let Inline::Text(_, rp) = &h.content[0] else { panic!() };
    assert!(rp.bold && rp.size == Some(32));
    let Block::Para(c) = &d.body[1] else { panic!() };
    assert_eq!(c.props.align, Align::Center);
}

/// TDefTable för en rad med kolumngränserna `centers`.
fn tdef(centers: &[i16]) -> Vec<u8> {
    let n = centers.len() - 1;
    let mut a = vec![n as u8];
    for c in centers {
        a.extend_from_slice(&c.to_le_bytes());
    }
    for _ in 0..n {
        let mut tc = vec![0u8; 20];
        // Enkel ram överallt.
        for o in [4, 8, 12, 16] {
            tc[o] = 4;
            tc[o + 1] = 1;
        }
        a.extend(tc);
    }
    let mut g = vec![0x08, 0xD6];
    g.extend_from_slice(&((a.len() + 1) as u16).to_le_bytes());
    g.extend(a);
    g
}

#[test]
fn tabell_med_tva_kolumner() {
    let in_table = vec![0x16, 0x24, 1];
    let cell = |t| P { text: t, mark: 7, istd: 0, papx: in_table.clone(), chpx: vec![] };
    let mut row_end_g = in_table.clone();
    row_end_g.extend([0x17, 0x24, 1]);
    row_end_g.extend(tdef(&[0, 2000, 5000]));
    let row_end = || P { text: "", mark: 7, istd: 0, papx: row_end_g.clone(), chpx: vec![] };
    let paras = vec![p("Före"), cell("A1"), cell("B1"), row_end(), cell("A2"), cell("B2"), row_end(), p("Efter")];
    let d = read(&build_doc(&paras, &[], false)).unwrap();
    assert_eq!(d.plain(), "Före\nA1\tB1\nA2\tB2\nEfter\n");
    let Block::Table(t) = &d.body[1] else { panic!("{:?}", d.body) };
    assert_eq!(t.grid, vec![2000, 3000]);
    assert!(t.borders);
    assert_eq!(t.rows.len(), 2);
}

#[test]
fn falt_blir_lank_och_sidnummer() {
    let f = build_doc(&[p("Se \u{13}HYPERLINK \"https://example.com\"\u{14}länken\u{15} sid \u{13} PAGE \u{14}3\u{15}.")], &[], false);
    let d = read(&f).unwrap();
    let Block::Para(para) = &d.body[0] else { panic!() };
    assert!(para.content.iter().any(|i| matches!(i, Inline::Link { target, .. } if target == "https://example.com")), "{:?}", para.content);
    assert!(para.content.iter().any(|i| matches!(i, Inline::Field(FieldKind::Page, t, _) if t == "3")), "{:?}", para.content);
    assert_eq!(d.plain(), "Se länken sid 3.\n");
}

#[test]
fn hyperlankens_mal() {
    assert_eq!(hyperlink_target(r#"HYPERLINK "http://a.se/x" \o "tips""#), "http://a.se/x");
    assert_eq!(hyperlink_target(r#"HYPERLINK \l "_Toc1""#), "#_Toc1");
    assert_eq!(hyperlink_target("HYPERLINK http://b.se"), "http://b.se");
}

#[test]
fn konverteras_till_docx_som_kladd_laser() {
    let mut b = p("Fet");
    b.chpx = bold();
    let f = build_doc(&[p("Ett"), b], &[], false);
    let docx = crate::legacy::native::convert(&f).unwrap();
    let md = crate::docx::read(&docx).unwrap().markdown;
    assert!(md.contains("Ett") && md.contains("**Fet**"), "{md}");
}

/// Slumpprov: tusentals muterade filer, ingen panik och ingen hängning.
#[test]
fn trasiga_filer_ger_fel_inte_panik() {
    let in_table = vec![0x16, 0x24, 1];
    let mut row_end_g = in_table.clone();
    row_end_g.extend([0x17, 0x24, 1]);
    row_end_g.extend(tdef(&[0, 2000, 5000]));
    let styles: Vec<StyleDef<'_>> = vec![(0, 1, 0xFFF, "Normal", vec![], vec![]), (1, 1, 0, "heading 1", vec![0x40, 0x26, 0], bold())];
    let mut h = p("Rubrik");
    h.istd = 1;
    let paras = vec![
        h,
        p("Text \u{13}HYPERLINK \"x\"\u{14}l\u{15}"),
        P { text: "A", mark: 7, istd: 0, papx: in_table.clone(), chpx: bold() },
        P { text: "B", mark: 7, istd: 0, papx: in_table.clone(), chpx: vec![] },
        P { text: "", mark: 7, istd: 0, papx: row_end_g, chpx: vec![] },
        p("Slut"),
    ];
    let file = build_doc(&paras, &styles, false);
    assert!(read(&file).is_ok());
    let mut seed = 0x9E37_79B9u32;
    let t0 = std::time::Instant::now();
    for round in 0..4000 {
        let mut f = file.clone();
        for _ in 0..(round % 12 + 1) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // Ändringar mest i strömmarna (efter OLE2-huvudet), där läsaren tolkar.
            let i = 512 + seed as usize % (f.len() - 512);
            f[i] = (seed >> 8) as u8;
        }
        if round % 7 == 0 {
            f.truncate(512 + seed as usize % (f.len() - 512));
        }
        let _ = read(&f).map(|d| crate::legacy::ooxml::write(&d));
    }
    assert!(t0.elapsed().as_secs() < 120, "för långsamt: {:?}", t0.elapsed());
}

/// Mätning mot LibreOffice: `KLADD_DOC_SAMPLES=katalog[:katalog…]` (och gärna `KLADD_LEGACY_CACHE`).
/// Skriver en tabell med recall/precision och strukturräkning per fil.
#[test]
#[ignore]
fn matning_mot_libreoffice() {
    let Some(dirs) = std::env::var_os("KLADD_DOC_SAMPLES") else { return };
    let mut rows = Vec::new();
    let (mut rsum, mut psum, mut n) = (0.0, 0.0, 0);
    for dir in std::env::split_paths(&dirs) {
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "doc" || e == "wps")).collect();
        files.sort();
        for f in files {
            let t0 = std::time::Instant::now();
            let path = f.clone();
            let res = std::panic::catch_unwind(|| crate::legacy::oracle::compare(&path));
            let ms = t0.elapsed().as_millis();
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            match res {
                Err(_) => rows.push(format!("| {name} | PANIK | | | {ms} |")),
                Ok(c) => {
                    let count = |md: &str| (md.lines().filter(|l| l.starts_with('#')).count(), md.lines().filter(|l| l.starts_with('|')).count(), md.matches("![").count());
                    let (nat, lo) = (c.native.as_ref().map(|s| count(s)), c.libreoffice.as_deref().map(count));
                    let status = match &c.native {
                        Ok(_) => String::new(),
                        Err(e) => format!("fel: {e}"),
                    };
                    if c.native.is_ok() && c.libreoffice.is_some() {
                        rsum += c.recall;
                        psum += c.precision;
                        n += 1;
                    }
                    rows.push(format!("| {name} | {:.2} | {:.2} | {status} {:?}/{:?} (rubr, tabellrader, bilder: Kladd/LO) | {ms} |", c.recall, c.precision, nat.ok(), lo));
                }
            }
        }
    }
    println!("| fil | recall | precision | anm. | ms |\n|---|---|---|---|---|");
    for r in &rows {
        println!("{r}");
    }
    if n > 0 {
        println!("\nMedel över {n} filer: recall {:.3}, precision {:.3}", rsum / n as f64, psum / n as f64);
    }
}

/// Felsökning: `KLADD_DOC_FILE=fil.doc` skriver båda läsningarnas Markdown.
#[test]
#[ignore]
fn visa_markdown() {
    let Some(f) = std::env::var_os("KLADD_DOC_FILE") else { return };
    let c = crate::legacy::oracle::compare(std::path::Path::new(&f));
    println!("===== KLADD\n{}\n===== LIBREOFFICE\n{}\n===== recall {:.2} precision {:.2}", c.native.unwrap_or_else(|e| format!("FEL: {e}")), c.libreoffice.unwrap_or_default(), c.recall, c.precision);
    if let Some(out) = std::env::var_os("KLADD_DOC_OUT") {
        std::fs::write(out, crate::legacy::native::convert(&std::fs::read(&f).unwrap()).unwrap()).unwrap();
    }
    if let Ok(d) = read(&std::fs::read(&f).unwrap()) {
        if std::env::var_os("KLADD_DOC_DEBUG").is_some() {
            println!("{d:#?}");
        }
    }
}

/// Felsökning: FIB:ens fc/lcb-par för `KLADD_DOC_FILE`.
#[test]
#[ignore]
fn visa_fib() {
    let Some(f) = std::env::var_os("KLADD_DOC_FILE") else { return };
    let bytes = std::fs::read(&f).unwrap();
    let cfb = match Cfb::open(&bytes) {
        Ok(c) => c,
        Err(e) => return println!("cfb: {e}"),
    };
    for e in cfb.entries() {
        println!("post {:?} slag {} storlek {}", e.name, e.kind, e.size);
    }
    let word = cfb.stream("WordDocument").unwrap();
    println!("huvud {:02X?}", &word[..word.len().min(32)]);
    let fib = match Fib::parse(&word) {
        Ok(f) => f,
        Err(e) => return println!("fib: {e}"),
    };
    println!("ver {:?} flags {:04X} ccp {:?}", fib.ver, fib.flags, fib.ccp);
    for (i, (fc, lcb)) in fib.pairs.iter().enumerate() {
        if *lcb > 0 {
            println!("{i}: fc {fc} lcb {lcb}");
        }
    }
}

/// Felsökning: tid för den inbyggda läsningen av varje fil i `KLADD_DOC_SAMPLES` (utan LibreOffice).
#[test]
#[ignore]
fn tid_per_fil() {
    let Some(dirs) = std::env::var_os("KLADD_DOC_SAMPLES") else { return };
    for dir in std::env::split_paths(&dirs) {
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).collect();
        files.sort();
        for f in files {
            let bytes = std::fs::read(&f).unwrap();
            let t0 = std::time::Instant::now();
            let r = crate::legacy::native::convert(&bytes);
            let ms = t0.elapsed().as_millis();
            if ms > 300 {
                println!("{} {ms} ms {}", f.display(), r.map(|b| b.len().to_string()).unwrap_or_else(|e| e));
            }
        }
    }
}

/// Slumpprov på riktiga filer: `KLADD_DOC_SAMPLES=katalog` (och `KLADD_DOC_ROUNDS`, standard 40 per fil).
/// Muterar byte i strömmarna och kontrollerar att läsningen varken panikerar eller hänger.
#[test]
#[ignore]
fn slumpprov_pa_provfiler() {
    let Some(dirs) = std::env::var_os("KLADD_DOC_SAMPLES") else { return };
    let rounds: usize = std::env::var("KLADD_DOC_ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
    let mut seed = 0x2545_F491u32;
    let (mut total, mut slow) = (0usize, Vec::new());
    for dir in std::env::split_paths(&dirs) {
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).collect();
        files.sort();
        for f in files {
            let file = std::fs::read(&f).unwrap();
            if file.len() < 1024 || read(&file).is_err() {
                continue;
            }
            for round in 0..rounds {
                let mut m = file.clone();
                for _ in 0..(round % 16 + 1) {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    let i = 512 + seed as usize % (m.len() - 512);
                    m[i] = (seed >> 8) as u8;
                }
                let t0 = std::time::Instant::now();
                let r = std::panic::catch_unwind(|| read(&m).map(|d| crate::legacy::ooxml::write(&d)));
                assert!(r.is_ok(), "panik: {} omgång {round}", f.display());
                if t0.elapsed().as_secs() >= 2 {
                    slow.push(format!("{} omgång {round}: {:?}", f.display(), t0.elapsed()));
                }
                total += 1;
            }
        }
    }
    println!("{total} muterade filer, långsamma: {slow:#?}");
    assert!(slow.is_empty());
}
