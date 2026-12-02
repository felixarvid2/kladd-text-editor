//! Bilder ur äldre format: Windows-metafiler (WMF/EMF) och DIB-bitmappar görs om till PNG, så att
//! docx-skrivaren och Kladds docx-läsare bara behöver PNG/JPEG. Delas av RTF- och .doc-läsarna.

use std::io::Cursor;

use crate::pptx::fonts::FontBook;
use crate::pptx::scene::{Affine, Scene};

/// Längsta sida (bildpunkter) när en metafil rastreras.
const MAX_SIDE: f32 = 2000.0;

/// Ritar en WMF (med eller utan `Placeable`-huvud) eller EMF som PNG. `w`/`h` är den visade storleken
/// i twips; bilden ritas i 192 dpi (dubbel skärmupplösning), högst `MAX_SIDE` bildpunkter på längsta
/// sidan. `None` om filen inte går att läsa eller inte ritar något.
pub fn metafile_to_png(bytes: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let (w, h) = (w.clamp(15, 31680) as f32, h.clamp(15, 31680) as f32);
    let (pt_w, pt_h) = (w / 20.0, h / 20.0);
    // 192 dpi: 1 punkt = 192/72 bildpunkter.
    let mut scale = 192.0 / 72.0;
    let longest = pt_w.max(pt_h) * scale;
    if longest > MAX_SIDE {
        scale *= MAX_SIDE / longest;
    }
    let (px_w, px_h) = ((pt_w * scale).round().max(1.0) as u32, (pt_h * scale).round().max(1.0) as u32);
    let fonts = FontBook::default();
    let mut scene = Scene::new(pt_w, pt_h);
    match crate::pptx::emf::render(bytes, Affine::IDENTITY, pt_w, pt_h, &fonts) {
        Some(items) => scene.items = items,
        None => {
            // En EMF som bara bär en bitmapp (eller bara EMF+): rita bitmappen.
            let img = crate::pptx::media::emf_bitmap(bytes)?;
            return rgba_to_png(img.width, img.height, img.rgba);
        }
    }
    let pm = crate::pptx::raster::render(&scene, px_w, px_h)?;
    pm.encode_png().ok()
}

fn rgba_to_png(w: u32, h: u32, rgba: Vec<u8>) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// En DIB (`BITMAPINFOHEADER` + färgtabell + bildpunkter, utan filhuvud) som PNG.
pub fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let u32le = |o: usize| dib.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let u16le = |o: usize| dib.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let hsize = u32le(0)? as usize;
    if !(12..=124).contains(&hsize) || dib.len() <= hsize {
        return None;
    }
    // Färgtabellens storlek: BITMAPCOREHEADER har 3 byte per färg, övriga 4.
    let (bits, used, compression) = if hsize == 12 { (u16le(10)?, 0, 0) } else { (u16le(14)?, u32le(32)?, u32le(16)?) };
    let entry = if hsize == 12 { 3 } else { 4 };
    let colors = if used > 0 { used.min(256) as usize } else if bits <= 8 { 1usize << bits } else { 0 };
    let masks = if hsize == 40 && (compression == 3 || compression == 6) { if compression == 6 { 16 } else { 12 } } else { 0 };
    let off = 14 + hsize + masks + colors * entry;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&(off as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    let img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).ok()?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Storleken i bildpunkter för en PNG/JPEG/GIF/BMP.
pub fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    imagesize::blob_size(bytes).ok().map(|s| (s.width as u32, s.height as u32))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// En liten WMF utan `Placeable`-huvud: fönster 0..100 och en fylld rektangel.
    pub(crate) fn tiny_wmf() -> Vec<u8> {
        fn rec(func: u16, params: &[i16]) -> Vec<u8> {
            let words = 3 + params.len() as u32;
            let mut v = words.to_le_bytes().to_vec();
            v.extend_from_slice(&func.to_le_bytes());
            for p in params {
                v.extend_from_slice(&p.to_le_bytes());
            }
            v
        }
        let mut body = Vec::new();
        body.extend(rec(0x020B, &[0, 0])); // SetWindowOrg
        body.extend(rec(0x020C, &[100, 100])); // SetWindowExt
        body.extend(rec(0x041B, &[90, 90, 10, 10])); // Rectangle (botten, höger, topp, vänster)
        body.extend(rec(0, &[])); // EOF
        let mut v = Vec::new();
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&9u16.to_le_bytes());
        v.extend_from_slice(&0x0300u16.to_le_bytes());
        v.extend_from_slice(&((9 + body.len() / 2) as u32).to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&6u32.to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend(body);
        v
    }

    #[test]
    fn wmf_blir_png() {
        let png = metafile_to_png(&tiny_wmf(), 1440, 1440).expect("WMF ska ritas");
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(pixel_size(&png), Some((192, 192)));
        assert!(metafile_to_png(b"skrap", 1440, 1440).is_none());
    }

    #[test]
    fn dib_blir_png() {
        // 2×1 bildpunkter, 24 bitar.
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&2i32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        let png = dib_to_png(&dib).expect("DIB ska avkodas");
        assert_eq!(pixel_size(&png), Some((2, 1)));
        assert!(dib_to_png(&[1, 2, 3]).is_none());
    }
}
