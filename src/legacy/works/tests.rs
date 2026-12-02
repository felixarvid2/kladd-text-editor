//! Prov för Works-läsaren med egna minimala filer.

use super::*;
use crate::legacy::cfb::tests::build;
use crate::legacy::wpd::tests::fuzz;

fn put32(f: &mut [u8], o: usize, v: u32) {
    f[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn put16(f: &mut [u8], o: usize, v: u16) {
    f[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

/// Works 2–4-ström: `text` på 0x100, "fet" (tecknen 4–6) i fetstil, alla stycken centrerade.
fn wps4_stream(version: u8, text: &[u8]) -> Vec<u8> {
    let end = 0x100 + text.len();
    let chp = end.div_ceil(0x80) * 0x80;
    let pap = chp + 0x80;
    let plc = pap + 0x80;
    let font = plc + 20;
    let fonts = b"\x00\x00\x05Arial";
    let total = font + fonts.len();
    let mut f = vec![0u8; total];
    f[0] = version;
    f[1] = 0xFE;
    put32(&mut f, 0x1A, u32::MAX);
    put32(&mut f, 0x1E, u32::MAX);
    put32(&mut f, 0x22, 0x100);
    put32(&mut f, 0x26, end as u32);
    put32(&mut f, 0x2A, total as u32);
    // BTEC, BTEP och FONT i posttabellen.
    put32(&mut f, 0x2E, plc as u32);
    put16(&mut f, 0x32, 10);
    put32(&mut f, 0x34, (plc + 10) as u32);
    put16(&mut f, 0x38, 10);
    put32(&mut f, 0x2E + 48, font as u32);
    put16(&mut f, 0x2E + 52, fonts.len() as u16);
    f[0x100..end].copy_from_slice(text);
    // Teckenformat: [0x100, 0x104) standard, [0x104, 0x107) fet (och Arial), resten standard.
    for (j, v) in [0x100, 0x104, 0x107, end].iter().enumerate() {
        put32(&mut f, chp + 4 * j, *v as u32);
    }
    f[chp + 16 + 1] = 100;
    f[chp + 100] = 3;
    f[chp + 101..chp + 104].copy_from_slice(&[1, 0, 0]);
    f[chp + 127] = 3;
    // Styckeformat: allt centrerat.
    put32(&mut f, pap, 0x100);
    put32(&mut f, pap + 4, end as u32);
    f[pap + 8] = 100;
    f[pap + 100] = 5;
    f[pap + 101..pap + 106].copy_from_slice(&[0, 0, 0, 0x05, 0x01]);
    f[pap + 127] = 1;
    for (k, page) in [(0, chp), (10, pap)] {
        put32(&mut f, plc + k, 0x100);
        put32(&mut f, plc + k + 4, end as u32);
        put16(&mut f, plc + k + 8, (page / 0x80) as u16);
    }
    f[font..].copy_from_slice(fonts);
    f
}

/// Works 5–8-ström `CONTENTS` med texten `text` (UTF-16), "fet" (tecknen 4–6) fet, allt centrerat.
fn wps8_contents(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let tb = 0x200usize;
    let tlen = units.len() * 2;
    let fdpc = 0x400usize;
    let fdpp = 0x600usize;
    let mut f = vec![0u8; 0x800];
    f[..8].copy_from_slice(b"CHNKWKS ");
    put16(&mut f, 0x08, 4);
    put16(&mut f, 0x0A, 8);
    put16(&mut f, 0x0C, 3);
    put16(&mut f, 0x18, 0x1F8);
    put16(&mut f, 0x1A, 3);
    put32(&mut f, 0x1C, u32::MAX);
    for (k, (name, b, l)) in [(b"TEXT", tb, tlen), (b"FDPC", fdpc, 0x200), (b"FDPP", fdpp, 0x200)].iter().enumerate() {
        let o = 0x20 + 0x18 * k;
        put16(&mut f, o, 0x18);
        f[o + 2..o + 6].copy_from_slice(*name);
        put16(&mut f, o + 8, 1);
        f[o + 12..o + 16].copy_from_slice(*name);
        put32(&mut f, o + 16, *b as u32);
        put32(&mut f, o + 20, *l as u32);
    }
    for (i, u) in units.iter().enumerate() {
        put16(&mut f, tb + 2 * i, *u);
    }
    // FDPC: två körningar, den andra ("fet") fet.
    put16(&mut f, fdpc, 2);
    put16(&mut f, fdpc + 2, 1);
    put32(&mut f, fdpc + 4, tb as u32);
    put32(&mut f, fdpc + 8, (tb + 8) as u32);
    put32(&mut f, fdpc + 12, (tb + 14) as u32);
    put16(&mut f, fdpc + 16, 0);
    put16(&mut f, fdpc + 18, 0x1F0);
    f[fdpc + 0x1F0..fdpc + 0x1F6].copy_from_slice(&[6, 0, 0, 0, 0x02, 0x0A]);
    // FDPP: en körning, centrerad (id 4, typ 0x22, värde 2).
    put16(&mut f, fdpp, 1);
    put16(&mut f, fdpp + 2, 1);
    put32(&mut f, fdpp + 4, tb as u32);
    put32(&mut f, fdpp + 8, (tb + tlen) as u32);
    put16(&mut f, fdpp + 12, 0x1F0);
    f[fdpp + 0x1F0..fdpp + 0x1FA].copy_from_slice(&[10, 0, 0, 0, 0x04, 0x22, 2, 0, 0, 0]);
    f
}

fn check_bold_and_centered(d: &Doc) {
    let Block::Para(p) = &d.body[0] else { panic!() };
    let bold: Vec<&str> = p.content.iter().filter_map(|i| if let Inline::Text(t, rp) = i { rp.bold.then_some(t.as_str()) } else { None }).collect();
    assert_eq!(bold, ["fet"], "{:?}", p.content);
    assert_eq!(p.props.align, Align::Center);
}

#[test]
fn works_3_och_4_text_och_format() {
    let f = build(&[("MN0", &wps4_stream(4, b"Hej fet\r\nRad tv\xE5\r\n"))]);
    let c = Cfb::open(&f).unwrap();
    assert!(sniff_cfb(&c));
    assert_eq!(crate::legacy::native::sniff(&f), Some(crate::legacy::native::Kind::Works));
    let d = read(&f).unwrap();
    assert_eq!(d.plain(), "Hej fet\nRad två\n");
    check_bold_and_centered(&d);
    let Block::Para(p) = &d.body[0] else { panic!() };
    let Some(Inline::Text(_, rp)) = p.content.get(1) else { panic!() };
    assert_eq!(rp.font.as_deref(), Some("Arial"));
}

#[test]
fn works_dos_text() {
    let f = wps4_stream(1, b"Hej fet \x86\x94\r\n");
    assert!(sniff(&f));
    let d = read(&f).unwrap();
    assert_eq!(d.plain(), "Hej fet åö\n");
}

#[test]
fn works_5_till_8_text_och_format() {
    let f = build(&[("CONTENTS", &wps8_contents("Hej fet\rTvå\r"))]);
    assert!(sniff_cfb(&Cfb::open(&f).unwrap()));
    let d = read(&f).unwrap();
    assert_eq!(d.plain(), "Hej fet\nTvå\n");
    check_bold_and_centered(&d);
}

#[test]
fn igenkanning_ar_strikt() {
    // Fel versionsbyte, för kort, OLE2 utan Works-strömmar, CONTENTS utan TEXT.
    let mut bad = wps4_stream(1, b"x\r\n");
    bad[0] = 2;
    assert!(!sniff(&bad));
    assert!(!sniff(&wps4_stream(1, b"x")[..0x80]));
    assert!(!sniff(&wps4_stream(4, b"x\r\n")), "Windows-versionen finns bara i OLE2");
    assert!(!sniff_cfb(&Cfb::open(&build(&[("MN0", b"\x04\xFEkort")])).unwrap()));
    let mut no_text = wps8_contents("x\r");
    no_text[0x22..0x26].copy_from_slice(b"TXET");
    assert!(!sniff_cfb(&Cfb::open(&build(&[("CONTENTS", &no_text)])).unwrap()));
    assert!(!sniff_cfb(&Cfb::open(&build(&[("CONTENTS", b"Annat innehall")])).unwrap()));
    // Word för DOS och Write börjar med 0x31BE / 0x32BE.
    let mut word = wps4_stream(1, b"x\r\n");
    word[..2].copy_from_slice(&[0x31, 0xBE]);
    assert!(!sniff(&word));
}

#[test]
fn tomt_dokument_ger_ett_tomt_stycke() {
    let f = build(&[("MN0", &wps4_stream(4, b""))]);
    // Inga gränser alls (allt -1) ska fortfarande ge ett (tomt) dokument eller ett tydligt fel, aldrig panik.
    let _ = read(&f);
    let d = read(&build(&[("CONTENTS", &wps8_contents(""))])).unwrap();
    assert_eq!(d.body.len(), 1);
}

#[test]
fn slumpprov_ger_ingen_panik() {
    let files = vec![
        build(&[("MN0", &wps4_stream(4, b"Hej fet\r\nRad tv\xE5\r\n"))]),
        wps4_stream(1, b"Hej fet \x86\x94\r\n\x0C\x09sida\r\n"),
        build(&[("CONTENTS", &wps8_contents("Hej fet\rTvå\t\u{C}\r"))]),
    ];
    fuzz(&files, 2000, 0x0dd_ba11);
    // Mutationer direkt på strömmarna (OLE2-behållaren skyddar annars det mesta).
    let mut rng = crate::legacy::wpd::tests::Rng(77);
    for src in [wps4_stream(4, b"Hej fet\r\nRad\r\n"), wps8_contents("Hej fet\rTvå\r")] {
        for _ in 0..3000 {
            let m = crate::legacy::wpd::tests::mutate(&mut rng, &src);
            if wps4_header(&m, false).is_some() {
                let _ = wps4(&m, false);
            }
            if let Some(ix) = wps8_index(&m) {
                let _ = wps8(&m, &ix);
            }
        }
    }
}
