//! Bilder i Word-binära filer: infogade bilder (tecken 0x01 → PICF i `Data`-strömmen) och flytande
//! bilder (tecken 0x08 → FSPA i PlcSpaMom → OfficeArt-formen → BLIP i bildförrådet).
//!
//! PNG och JPEG används som de är. EMF/WMF (ofta zlib-komprimerade i filen) ritas till PNG med
//! presentationsdelens metafilsritare (`pptx::emf`), och DIB görs om till PNG. PICT och TIFF hoppas
//! över.

use std::collections::HashMap;
use std::io::Read as _;

use super::fmt::*;
use crate::legacy::model::Image;

/// Största okomprimerade metafil (skydd mot zlib-bomber).
const MAX_META: u64 = 32 << 20;
/// Längsta sida i bildpunkter när en metafil ritas.
const MAX_SIDE: f32 = 2000.0;

/// Den infogade bilden vars PICF börjar på `at` i `Data`-strömmen.
pub fn inline(data: &[u8], at: u32) -> Option<Image> {
    let at = at as usize;
    let lcb = u32_at(data, at) as usize;
    let cb_header = u16_at(data, at + 4) as usize;
    if cb_header < 0x44 || lcb < cb_header {
        return None;
    }
    let picf = slice(data, at, lcb);
    let mm = i16_at(picf, 6);
    let goal = (i32::from(i16_at(picf, 28)), i32::from(i16_at(picf, 30)));
    let scale = (i32::from(u16_at(picf, 32)), i32::from(u16_at(picf, 34)));
    let crop = [i16_at(picf, 36), i16_at(picf, 38), i16_at(picf, 40), i16_at(picf, 42)].map(i32::from);
    let mut o = cb_header;
    if mm == 0x66 {
        o += 1 + u8_at(picf, o) as usize;
    }
    let (bytes, kind) = find_blip(picf.get(o..)?, &[], 0)?;
    let sx = if scale.0 > 0 { scale.0 } else { 1000 };
    let sy = if scale.1 > 0 { scale.1 } else { 1000 };
    let w = (i64::from((goal.0 - crop[0] - crop[2]).max(0)) * i64::from(sx) / 1000).clamp(0, 31680);
    let h = (i64::from((goal.1 - crop[1] - crop[3]).max(0)) * i64::from(sy) / 1000).clamp(0, 31680);
    finish(bytes, kind, w as u32, h as u32)
}

/// Gör om bilddatan till PNG/JPEG och sätter storleken (twips; 0 = bildens egen storlek).
fn finish(bytes: Vec<u8>, kind: &'static str, w: u32, h: u32) -> Option<Image> {
    let (data, ext) = match kind {
        "png" | "jpeg" => (bytes, kind),
        "dib" => (dib_png(&bytes)?, "png"),
        "emf" | "wmf" => (metafile_png(&bytes, w, h)?, "png"),
        _ => return None,
    };
    if crate::docx::image_ext(&data).is_none() {
        return None;
    }
    let (mut w, mut h) = (w, h);
    if (w == 0 || h == 0)
        && let Ok(s) = imagesize::blob_size(&data)
    {
        // 96 punkter per tum: 15 twips per bildpunkt.
        w = (s.width as u32).saturating_mul(15);
        h = (s.height as u32).saturating_mul(15);
    }
    if w == 0 || h == 0 {
        return None;
    }
    Some(Image { data, ext, width: w.min(31680), height: h.min(31680), alt: None })
}

/// Letar upp första BLIP:en bland OfficeArt-posterna (direkt, i en BSE eller i en behållare).
fn find_blip(recs: &[u8], word: &[u8], depth: u8) -> Option<(Vec<u8>, &'static str)> {
    let mut o = 0usize;
    let mut n = 0;
    while o + 8 <= recs.len() && n < 256 {
        n += 1;
        let vi = u16_at(recs, o);
        let typ = u16_at(recs, o + 2);
        let len = u32_at(recs, o + 4) as usize;
        let body = slice(recs, o + 8, len);
        let found = match typ {
            0xF007 => bse_blip(body, word),
            0xF018..=0xF117 => blip(typ, vi >> 4, body),
            _ if vi & 0xF == 0xF && depth < 6 => find_blip(body, word, depth + 1),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        o = o.saturating_add(8).saturating_add(len);
    }
    None
}

/// BLIP:en i en BSE (inbäddad, eller i `WordDocument` på `foDelay`).
fn bse_blip(bse: &[u8], word: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    let size = u32_at(bse, 20) as usize;
    let fo_delay = u32_at(bse, 28) as usize;
    let cb_name = u8_at(bse, 33) as usize;
    let rest = bse.get(36 + cb_name..).unwrap_or(&[]);
    if rest.len() >= 8 {
        return find_blip(rest, &[], 6);
    }
    if size > 0 && fo_delay < word.len() {
        return find_blip(slice(word, fo_delay, size), &[], 6);
    }
    None
}

/// Bilddatan i en BLIP-post och dess slag ("png", "jpeg", "dib", "emf", "wmf").
fn blip(typ: u16, inst: u16, body: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    // Udda instans = två UID (16 byte var) före datan.
    let uids = if inst & 1 == 1 { 32 } else { 16 };
    match typ {
        0xF01A | 0xF01B => {
            let h = slice(body, uids, 34);
            let size = u64::from(u32_at(h, 0)).min(MAX_META);
            let saved = u32_at(h, 28) as usize;
            let compressed = u8_at(h, 32) == 0;
            let data = slice(body, uids + 34, saved);
            let bytes = if compressed {
                let mut out = Vec::new();
                flate2::read::ZlibDecoder::new(data).take(size.max(1)).read_to_end(&mut out).ok()?;
                out
            } else {
                data.to_vec()
            };
            Some((bytes, if typ == 0xF01A { "emf" } else { "wmf" }))
        }
        0xF01D | 0xF02A => Some((body.get(uids + 1..)?.to_vec(), "jpeg")),
        0xF01E => Some((body.get(uids + 1..)?.to_vec(), "png")),
        0xF01F => Some((body.get(uids + 1..)?.to_vec(), "dib")),
        _ => None,
    }
}

fn dib_png(dib: &[u8]) -> Option<Vec<u8>> {
    let img = crate::pptx::emf::dib::decode(dib, &[])?;
    rgba_png(img.width, img.height, img.rgba)
}

fn rgba_png(w: u32, h: u32, rgba: Vec<u8>) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Ritar en EMF/WMF som PNG i storleken `w`×`h` twips (0 = metafilens egen storlek).
fn metafile_png(bytes: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    use crate::pptx::scene::{Affine, Scene};
    let (mut wp, mut hp) = (w as f32 / 20.0, h as f32 / 20.0);
    if wp < 1.0 || hp < 1.0 {
        (wp, hp) = natural_size(bytes).unwrap_or((200.0, 150.0));
    }
    let fonts = crate::pptx::fonts::FontBook::default();
    let items = crate::pptx::emf::render(bytes, Affine::scale(1.0, 1.0), wp, hp, &fonts)?;
    let scene = Scene { width: wp, height: hp, items };
    let s = (2.0f32).min(MAX_SIDE / wp.max(hp));
    let (pw, ph) = ((wp * s).round().max(1.0) as u32, (hp * s).round().max(1.0) as u32);
    let pm = crate::pptx::raster::render(&scene, pw, ph)?;
    pm.encode_png().ok()
}

/// Metafilens storlek i punkter: EMF-ramen (0,01 mm) eller WMF:ens Placeable-huvud.
fn natural_size(b: &[u8]) -> Option<(f32, f32)> {
    if u32_at(b, 0) == 1 && b.get(40..44) == Some(b" EMF") {
        let (l, t, r, bo) = (i32_at(b, 24), i32_at(b, 28), i32_at(b, 32), i32_at(b, 36));
        let (w, h) = ((r as f32 - l as f32) / 2540.0 * 72.0, (bo as f32 - t as f32) / 2540.0 * 72.0);
        return (w >= 1.0 && h >= 1.0 && w < 20000.0 && h < 20000.0).then_some((w, h));
    }
    if u32_at(b, 0) == 0x9AC6_CDD7 {
        let (l, t, r, bo) = (i16_at(b, 6), i16_at(b, 8), i16_at(b, 10), i16_at(b, 12));
        let inch = f32::from(u16_at(b, 14).max(1));
        let (w, h) = ((f32::from(r) - f32::from(l)) / inch * 72.0, (f32::from(bo) - f32::from(t)) / inch * 72.0);
        return (w >= 1.0 && h >= 1.0 && w < 20000.0 && h < 20000.0).then_some((w, h));
    }
    None
}

// ------------------------------------------------------------------ flytande bilder

/// Flytande bilder i brödtexten: CP för ankartecknet (0x08) → bilden.
pub fn floating(dgg: &[u8], plcspa: &[u8], word: &[u8]) -> HashMap<u32, Image> {
    let mut out = HashMap::new();
    let n = plcspa.len().saturating_sub(4) / 30;
    if n == 0 || dgg.len() < 8 {
        return out;
    }
    // Bildförrådet (BSE-posterna) i OfficeArtDggContainer.
    let mut bses: Vec<&[u8]> = Vec::new();
    let dgg_len = u32_at(dgg, 4) as usize;
    let dgg_body = slice(dgg, 8, dgg_len);
    each_record(dgg_body, |typ, _, body| {
        if typ == 0xF001 {
            each_record(body, |t, _, b| {
                if t == 0xF007 && bses.len() < 4096 {
                    bses.push(b);
                }
            });
        }
    });
    // Ritningarna: dgglbl (0 = brödtext) följt av OfficeArtDgContainer.
    let mut shapes: HashMap<u32, u32> = HashMap::new();
    let mut o = 8usize.saturating_add(dgg_len);
    let mut guard = 0;
    while o + 9 <= dgg.len() && guard < 8 {
        guard += 1;
        let label = dgg[o];
        let len = u32_at(dgg, o + 5) as usize;
        if label == 0 {
            collect_shapes(slice(dgg, o + 9, len), &mut shapes, 0);
        }
        o = o.saturating_add(9).saturating_add(len);
    }
    for k in 0..n.min(4096) {
        let cp = u32_at(plcspa, 4 * k);
        let fspa = slice(plcspa, 4 * (n + 1) + 26 * k, 26);
        let spid = u32_at(fspa, 0);
        let span = |a: usize, b: usize| (i64::from(i32_at(fspa, b)) - i64::from(i32_at(fspa, a))).clamp(0, 31680) as u32;
        let (w, h) = (span(4, 12), span(8, 16));
        let Some(&pib) = shapes.get(&spid) else { continue };
        let Some(bse) = (pib as usize).checked_sub(1).and_then(|i| bses.get(i)) else { continue };
        if let Some((bytes, kind)) = bse_blip(bse, word)
            && let Some(img) = finish(bytes, kind, w, h)
        {
            out.insert(cp, img);
        }
    }
    out
}

fn each_record<'a>(recs: &'a [u8], mut f: impl FnMut(u16, u16, &'a [u8])) {
    let mut o = 0usize;
    let mut n = 0;
    while o + 8 <= recs.len() && n < 100_000 {
        n += 1;
        let vi = u16_at(recs, o);
        let typ = u16_at(recs, o + 2);
        let len = u32_at(recs, o + 4) as usize;
        f(typ, vi, slice(recs, o + 8, len));
        o = o.saturating_add(8).saturating_add(len);
    }
}

/// Formerna i en ritning: spid → bildindex (egenskapen `pib`).
fn collect_shapes(recs: &[u8], out: &mut HashMap<u32, u32>, depth: u8) {
    if depth > 8 {
        return;
    }
    each_record(recs, |typ, vi, body| match typ {
        0xF004 => {
            let (mut spid, mut pib) = (None, None);
            each_record(body, |t, v, b| match t {
                0xF00A => spid = Some(u32_at(b, 0)),
                0xF00B | 0xF122 => {
                    for k in 0..(v >> 4) as usize {
                        let id = u16_at(b, 6 * k);
                        if id & 0x3FFF == 0x0104 {
                            pib = Some(u32_at(b, 6 * k + 2));
                        }
                    }
                }
                _ => {}
            });
            if let (Some(s), Some(p)) = (spid, pib)
                && out.len() < 100_000
            {
                out.insert(s, p);
            }
        }
        _ if vi & 0xF == 0xF => collect_shapes(body, out, depth + 1),
        _ => {}
    });
}

/// Grupperna i brödtextens ritning: gruppens spid → spid för alla former i gruppen.
pub fn groups(dgg: &[u8]) -> HashMap<u32, Vec<u32>> {
    let mut out = HashMap::new();
    if dgg.len() < 8 {
        return out;
    }
    let dgg_len = u32_at(dgg, 4) as usize;
    let mut o = 8usize.saturating_add(dgg_len);
    let mut guard = 0;
    while o + 9 <= dgg.len() && guard < 8 {
        guard += 1;
        let len = u32_at(dgg, o + 5) as usize;
        if dgg[o] == 0 {
            collect_groups(slice(dgg, o + 9, len), &mut out, 0);
        }
        o = o.saturating_add(9).saturating_add(len);
    }
    out
}

fn collect_groups(recs: &[u8], out: &mut HashMap<u32, Vec<u32>>, depth: u8) {
    if depth > 8 {
        return;
    }
    each_record(recs, |typ, vi, body| match typ {
        0xF003 => {
            // Första formen i en SpgrContainer är gruppen själv.
            let mut ids = Vec::new();
            all_spids(body, &mut ids, 0);
            if let Some((&first, rest)) = ids.split_first()
                && out.len() < 100_000
            {
                out.insert(first, rest.to_vec());
            }
            collect_groups(body, out, depth + 1);
        }
        _ if vi & 0xF == 0xF && typ != 0xF004 => collect_groups(body, out, depth + 1),
        _ => {}
    });
}

fn all_spids(recs: &[u8], ids: &mut Vec<u32>, depth: u8) {
    if depth > 8 || ids.len() > 10_000 {
        return;
    }
    each_record(recs, |typ, vi, body| match typ {
        0xF00A => ids.push(u32_at(body, 0)),
        _ if vi & 0xF == 0xF => all_spids(body, ids, depth + 1),
        _ => {}
    });
}
