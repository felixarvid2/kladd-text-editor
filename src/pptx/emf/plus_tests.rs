//! Prov för EMF+: handbyggda poster → förväntade element, dubbla filer och trasig indata.

use super::tests_support::{emf, le};
use super::*;
use crate::pptx::scene::{Cmd, Paint};

fn fonts() -> FontBook {
    FontBook::default()
}

fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// En EMF+-post: typ (utan 0x4000), flaggor, data (fylls ut till 4 byte).
fn rec(ty: u16, flags: u16, mut data: Vec<u8>) -> Vec<u8> {
    while data.len() % 4 != 0 {
        data.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&(0x4000 + ty).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&((data.len() + 12) as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

/// En `EMR_COMMENT` med EMF+-poster.
fn comment(recs: &[Vec<u8>]) -> (u32, Vec<u8>) {
    let all: Vec<u8> = recs.concat();
    let mut b = ((all.len() + 4) as u32).to_le_bytes().to_vec();
    b.extend_from_slice(b"EMF+");
    b.extend(all);
    (70, b)
}

fn header(dual: bool) -> Vec<u8> {
    rec(1, dual as u16, [u32s(&[0xDBC0_1002, 1, 96, 96])].concat())
}

/// Sidtransform: bildpunkter, skala 1.
fn pixel_page() -> Vec<u8> {
    rec(0x30, 2, f32s(&[1.0]))
}

fn solid_brush_obj(id: u16, argb: u32) -> Vec<u8> {
    rec(8, 0x0100 | id, u32s(&[0xDBC0_1002, 0, argb]))
}

fn render_plus(recs: &[Vec<u8>], extra_emf: &[(u32, Vec<u8>)]) -> Option<Vec<Item>> {
    let mut all = vec![comment(recs)];
    all.extend(extra_emf.iter().cloned());
    render(&emf(&all), Affine::IDENTITY, 100.0, 100.0, &fonts())
}

fn fills(items: &[Item]) -> Vec<(&Path, &Paint)> {
    items.iter().filter_map(|i| if let Item::Fill { path, paint, .. } = i { Some((path, paint)) } else { None }).collect()
}

use crate::pptx::scene::Path;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn fillrects_med_farg_och_sidtransform() {
    // S-flaggan (0x8000): penselns id är en ARGB-färg. Halv alfa röd.
    let recs = [header(false), pixel_page(), rec(0x0A, 0x8000, [u32s(&[0x80FF_0000, 1]), f32s(&[0.0, 0.0, 500.0, 500.0])].concat())];
    let items = render_plus(&recs, &[]).expect("ritar");
    let f = fills(&items);
    assert_eq!(f.len(), 1);
    let Paint::Solid(c) = f[0].1 else { panic!() };
    assert!(near(c.r, 1.0) && near(c.g, 0.0) && (c.a - 0.502).abs() < 0.01, "{c:?}");
    let b = f[0].0.bounds().unwrap();
    assert!(near(b.0, 0.0) && near(b.2, 50.0) && near(b.3, 50.0), "{b:?}");
}

#[test]
fn komprimerade_rektanglar_och_penselobjekt() {
    let recs = [
        header(false),
        pixel_page(),
        solid_brush_obj(3, 0xFF00_FF00),
        // C-flaggan (0x4000): 16-bitars heltal. Penselns id 3 i datat.
        rec(0x0A, 0x4000, [u32s(&[3, 1]), [100i16, 200, 300, 400].iter().flat_map(|v| v.to_le_bytes()).collect()].concat()),
    ];
    let items = render_plus(&recs, &[]).expect("ritar");
    let f = fills(&items);
    assert_eq!(f.len(), 1);
    assert!(matches!(f[0].1, Paint::Solid(c) if near(c.g, 1.0)));
    let b = f[0].0.bounds().unwrap();
    assert!(near(b.0, 10.0) && near(b.1, 20.0) && near(b.2, 40.0) && near(b.3, 60.0), "{b:?}");
}

#[test]
fn varldstransform_och_save_restore() {
    let fill = || rec(0x0A, 0x8000, [u32s(&[0xFF00_00FF, 1]), f32s(&[0.0, 0.0, 100.0, 100.0])].concat());
    let recs = [
        header(false),
        pixel_page(),
        rec(0x25, 0, u32s(&[7])),
        // Skala 2 efter (prepend), sedan förflytta 100 (prepend: translate först).
        rec(0x2E, 0, f32s(&[2.0, 2.0])),
        fill(),
        rec(0x26, 0, u32s(&[7])),
        fill(),
    ];
    let items = render_plus(&recs, &[]).expect("ritar");
    let f = fills(&items);
    assert_eq!(f.len(), 2);
    let (a, b) = (f[0].0.bounds().unwrap(), f[1].0.bounds().unwrap());
    assert!(near(a.2, 20.0) && near(b.2, 10.0), "{a:?} {b:?}");
}

#[test]
fn penna_och_bana_ritas_som_linje() {
    // Penna: flaggor 0x2 (startände) + 0x20 (linjestil), enhet 2 (bildpunkt), bredd 40 → 4 pt.
    let mut pen = u32s(&[0xDBC0_1002, 0, 0x22, 2]);
    pen.extend(f32s(&[40.0]));
    pen.extend(u32s(&[2, 1]));
    pen.extend(u32s(&[0xDBC0_1002, 0, 0xFF11_2233]));
    // Bana med tre punkter: start, linje, linje + stäng.
    let mut path = u32s(&[0xDBC0_1002, 3, 0]);
    path.extend(f32s(&[0.0, 0.0, 500.0, 0.0, 500.0, 500.0]));
    path.extend([0u8, 1, 0x81]);
    let recs = [header(false), pixel_page(), rec(8, 0x0200, pen), rec(8, 0x0301, path), rec(0x15, 1, u32s(&[0]))];
    let items = render_plus(&recs, &[]).expect("ritar");
    let Some(Item::Stroke { path, stroke }) = items.iter().find(|i| matches!(i, Item::Stroke { .. })) else { panic!("{items:?}") };
    assert!(near(stroke.width, 4.0), "{}", stroke.width);
    assert_eq!(stroke.cap, crate::pptx::scene::Cap::Round);
    assert_eq!(stroke.dash.len(), 2, "streckad linje");
    assert!(matches!(&stroke.paint, Paint::Solid(c) if near(c.b, 0x33 as f32 / 255.0)));
    assert!(path.cmds.contains(&Cmd::Close));
}

#[test]
fn linjar_overtoning_och_bezier() {
    // Linjär pensel (typ 4): rektangel 0..1000 i x, svart till vit.
    let mut b = u32s(&[0xDBC0_1002, 4, 0, 0]);
    b.extend(f32s(&[0.0, 0.0, 1000.0, 10.0]));
    b.extend(u32s(&[0xFF00_0000, 0xFFFF_FFFF, 0, 0]));
    // Bana: kurva (start + tre punkter).
    let mut path = u32s(&[0xDBC0_1002, 4, 0]);
    path.extend(f32s(&[0.0, 0.0, 100.0, 0.0, 200.0, 100.0, 300.0, 100.0]));
    path.extend([0u8, 3, 3, 3]);
    let recs = [header(false), pixel_page(), rec(8, 0x0100, b), rec(8, 0x0301, path), rec(0x14, 1, u32s(&[0]))];
    let items = render_plus(&recs, &[]).expect("ritar");
    let f = fills(&items);
    // Typen 3 på tredje punkten avslutar kurvan; fjärde punkten saknar par och hoppas över, men banan ritas.
    assert_eq!(f.len(), 1, "{items:?}");
    let Paint::Linear { x0, x1, stops, .. } = f[0].1 else { panic!("{:?}", f[0].1) };
    assert!(near(*x0, 0.0) && near(*x1, 100.0) && stops.len() == 2);
    assert!(f[0].0.cmds.iter().any(|c| matches!(c, Cmd::Cubic(..))));
}

#[test]
fn objekt_i_flera_bitar_sattes_ihop() {
    let obj = u32s(&[0xDBC0_1002, 0, 0xFF00_00FF]);
    let (a, b) = obj.split_at(8);
    let part = |d: &[u8]| rec(8, 0x8100 | 2, [u32s(&[12]), d.to_vec()].concat());
    let recs = [
        header(false),
        pixel_page(),
        part(a),
        part(b),
        rec(0x0A, 0, [u32s(&[2, 1]), f32s(&[0.0, 0.0, 100.0, 100.0])].concat()),
    ];
    let items = render_plus(&recs, &[]).expect("ritar");
    assert!(matches!(fills(&items)[0].1, Paint::Solid(c) if near(c.b, 1.0)));
}

#[test]
fn klipp_rektangel_och_aterstalls() {
    let fill = || rec(0x0A, 0x8000, [u32s(&[0xFF00_0000, 1]), f32s(&[0.0, 0.0, 1000.0, 1000.0])].concat());
    let recs = [header(false), pixel_page(), rec(0x32, 0, f32s(&[0.0, 0.0, 200.0, 200.0])), fill(), rec(0x31, 0, vec![]), fill()];
    let items = render_plus(&recs, &[]).expect("ritar");
    let push = items.iter().filter(|i| matches!(i, Item::PushClip { .. })).count();
    let pop = items.iter().filter(|i| matches!(i, Item::PopClip)).count();
    assert_eq!((push, pop), (1, 1));
    // Andra fyllningen ligger efter PopClip.
    let last_fill = items.iter().rposition(|i| matches!(i, Item::Fill { .. })).unwrap();
    assert!(items.iter().rposition(|i| matches!(i, Item::PopClip)).unwrap() < last_fill);
}

#[test]
fn dubbel_fil_hoppar_over_emf_utom_efter_getdc() {
    let gdi_rect = |r: i32| {
        // Röd pensel som objekt 1 (EMR_CREATEBRUSHINDIRECT), vald, sedan Rectangle (NULL_PEN).
        [(39u32, le(&[1, 0, 0x0000FF, 0])), (37, le(&[1])), (37, vec![8, 0, 0, 0x80]), (43, le(&[0, 0, r, r]))]
    };
    let plus = |id: u16| rec(0x0A, 0x8000, [u32s(&[0xFF00_FF00, 1]), f32s(&[0.0, 0.0, 100.0, 100.0])].concat()).into_iter().chain(id.to_le_bytes()).collect::<Vec<u8>>();
    let _ = plus;
    let mut all = vec![comment(&[header(true), pixel_page(), rec(0x0A, 0x8000, [u32s(&[0xFF00_FF00, 1]), f32s(&[0.0, 0.0, 100.0, 100.0])].concat())])];
    // EMF-reserv (hoppas över).
    all.extend(gdi_rect(300));
    // GetDC: därefter får GDI rita.
    all.push(comment(&[rec(4, 0, vec![])]));
    all.extend(gdi_rect(500));
    let items = render(&emf(&all), Affine::IDENTITY, 100.0, 100.0, &fonts()).expect("ritar");
    let f = fills(&items);
    assert_eq!(f.len(), 2, "{items:?}");
    assert!(matches!(f[0].1, Paint::Solid(c) if near(c.g, 1.0)));
    assert!(matches!(f[1].1, Paint::Solid(c) if near(c.r, 1.0)));
    let b = f[1].0.bounds().unwrap();
    assert!(near(b.2, 50.0), "{b:?}");
}

#[test]
fn okand_post_i_dubbel_fil_ger_emf_reserven() {
    let gdi = [(39u32, le(&[1, 0, 0x0000FF, 0])), (37, le(&[1])), (37, vec![8, 0, 0, 0x80]), (43, le(&[0, 0, 500, 500]))];
    let mut all = vec![comment(&[header(true), pixel_page(), rec(0x7F, 0, vec![0; 8]), rec(0x0A, 0x8000, [u32s(&[0xFF00_FF00, 1]), f32s(&[0.0, 0.0, 100.0, 100.0])].concat())])];
    all.extend(gdi);
    let items = render(&emf(&all), Affine::IDENTITY, 100.0, 100.0, &fonts()).expect("ritar");
    let f = fills(&items);
    assert_eq!(f.len(), 1);
    assert!(matches!(f[0].1, Paint::Solid(c) if near(c.r, 1.0)), "reserven används");
    // Samma post i en fil med bara EMF+ ritas ändå.
    let only = [comment(&[header(false), pixel_page(), rec(0x7F, 0, vec![0; 8]), rec(0x0A, 0x8000, [u32s(&[0xFF00_FF00, 1]), f32s(&[0.0, 0.0, 100.0, 100.0])].concat())])];
    let items = render(&emf(&only), Affine::IDENTITY, 100.0, 100.0, &fonts()).expect("ritar");
    assert!(matches!(fills(&items)[0].1, Paint::Solid(c) if near(c.g, 1.0)));
}

#[test]
fn bitmapp_ritas_som_bild() {
    // 2×2 32bppARGB (0x26200A), stride 8.
    let mut img = u32s(&[0xDBC0_1002, 1, 2, 2, 8, 0x0026_200A, 0]);
    img.extend(u32s(&[0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF, 0x80FF_FFFF]));
    let mut draw = u32s(&[0, 2]);
    draw.extend(f32s(&[0.0, 0.0, 2.0, 2.0, 100.0, 100.0, 400.0, 200.0]));
    let recs = [header(false), pixel_page(), rec(8, 0x0500, img), rec(0x1A, 0, draw)];
    let items = render_plus(&recs, &[]).expect("ritar");
    let Some(Item::Image { image, t, crop, .. }) = items.iter().find(|i| matches!(i, Item::Image { .. })) else { panic!("{items:?}") };
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(&image.rgba[0..4], &[255, 0, 0, 255]);
    assert!(near(t.a, 40.0) && near(t.d, 20.0) && near(t.e, 10.0) && near(t.f, 10.0), "{t:?}");
    assert_eq!(*crop, [0.0; 4]);
}

#[test]
fn text_med_typsnitt_ger_glyfer() {
    // Typsnitt: em 100 bildpunkter, "Arial".
    let mut font = u32s(&[0xDBC0_1002]);
    font.extend(f32s(&[100.0]));
    font.extend(u32s(&[2, 0, 0, 5]));
    for c in "Arial".encode_utf16() {
        font.extend_from_slice(&c.to_le_bytes());
    }
    let mut s = u32s(&[0xFF00_0000, 0xFFFF_FFFF, 2]);
    s.extend(f32s(&[100.0, 100.0, 0.0, 0.0]));
    for c in "Hi".encode_utf16() {
        s.extend_from_slice(&c.to_le_bytes());
    }
    let recs = [header(false), pixel_page(), rec(8, 0x0600, font), rec(0x1C, 0x8000, s)];
    let items = render_plus(&recs, &[]).expect("ritar");
    let Some(Item::Glyphs(g)) = items.iter().find(|i| matches!(i, Item::Glyphs(_))) else { panic!("{items:?}") };
    assert_eq!(g.glyphs.len(), 2);
    assert!(near(g.size, 100.0) || g.size > 0.0);
    let (_, y) = g.t.apply(g.glyphs[0].x, g.glyphs[0].y);
    assert!(y > 5.0, "baslinjen ligger under rutans överkant: {y}");
}

#[test]
fn trasiga_poster_panikar_inte() {
    let good = [
        header(true),
        pixel_page(),
        solid_brush_obj(1, 0xFF123456),
        rec(0x0A, 0, [u32s(&[1, 2]), f32s(&[0.0, 0.0, 100.0, 100.0, 5.0, 5.0, 50.0, 50.0])].concat()),
        rec(0x14, 1, u32s(&[0])),
        rec(0x34, 1, vec![]),
        rec(0x1B, 0x4000, vec![0; 40]),
    ];
    let base = emf(&[comment(&good), (43, le(&[0, 0, 5, 5]))]);
    let mut seed = 0x9E37_79B9u32;
    for _ in 0..400 {
        let mut b = base.clone();
        for _ in 0..10 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let i = 108 + (seed as usize % (b.len() - 108));
            b[i] = (seed >> 8) as u8;
        }
        let _ = render(&b, Affine::IDENTITY, 10.0, 10.0, &fonts());
        let cut = 108 + seed as usize % (b.len() - 108);
        let _ = render(&b[..cut], Affine::IDENTITY, 10.0, 10.0, &fonts());
    }
    // Jättelika antal ger inga stora allokeringar.
    let huge = [header(false), rec(0x0A, 0x8000, u32s(&[0xFF000000, u32::MAX])), rec(0x0D, 0x4000, u32s(&[0x7FFF_FFFF, 0])), rec(8, 0x8200, u32s(&[u32::MAX, 0]))];
    let _ = render_plus(&huge, &[]);
}
