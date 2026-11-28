//! EMF+-objekt (MS-EMFPLUS 2.2.1): penslar, pennor, banor, regioner, typsnitt, bilder och
//! strängformat. Varje tolkare ger `None` när objektet är trasigt eller använder något som inte
//! stöds; uppspelaren räknar det som ofullständigt så att en dubbel fil faller tillbaka på EMF-delen.
//!
//! All läsning går genom `Rd` (gränskontrollerad, utanför datat läses 0) och alla antal begränsas av
//! hur många byte som finns kvar, så en trasig fil kan inte ge stora allokeringar.

use std::sync::Arc;

use super::super::color::Rgba;
use super::super::scene::{Affine, Cap, ImageData, Join, Path, Stop};
use super::records::Rd;

/// Högsta tillåtna storlek för ett (hopsatt) objekt.
pub const MAX_OBJECT: usize = 48 << 20;
/// Högsta antal bildpunkter i en bitmapp.
const MAX_PIXELS: u64 = 40_000_000;
/// Högsta antal punkter i en bana.
const MAX_POINTS: usize = 200_000;

/// `ARGB` (0xAARRGGBB) som färg.
pub fn argb(v: u32) -> Rgba {
    let c = |s: u32| ((v >> s) & 0xFF) as f32 / 255.0;
    Rgba { r: c(16), g: c(8), b: c(0), a: c(24) }
}

/// Matris på 6 flyttal (m11 m12 m21 m22 dx dy) som `Affine`.
pub fn matrix(r: &Rd<'_>, o: usize) -> Affine {
    Affine { a: r.f32(o), b: r.f32(o + 4), c: r.f32(o + 8), d: r.f32(o + 12), e: r.f32(o + 16), f: r.f32(o + 20) }
}

/// Hur en bild upprepas i en strukturpensel.
#[derive(Clone, Debug)]
pub enum PBrush {
    Solid(Rgba),
    Hatch { style: u32, fore: Rgba, back: Rgba },
    Texture { image: Arc<ImageData>, t: Affine, tile: bool },
    /// Linjär övertoning från (x, y) till (x + w, y) i penselns rum.
    Linear { rect: (f32, f32, f32, f32), t: Affine, stops: Vec<Stop> },
    /// Banövertoning: ellipsen som omsluter gränsen, med mittpunkten i `center`.
    Path { center: (f32, f32), bounds: (f32, f32, f32, f32), t: Affine, stops: Vec<Stop> },
}

#[derive(Clone, Debug)]
pub struct PPen {
    /// Bredd i `unit` (`UnitType`).
    pub width: f32,
    pub unit: u32,
    pub cap: Cap,
    pub join: Join,
    /// Streckmönster i pennbredder (tomt = heldragen).
    pub dash: Vec<f32>,
    pub brush: PBrush,
}

#[derive(Clone, Debug)]
pub struct PFont {
    pub em: f32,
    pub unit: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub family: String,
}

#[derive(Clone, Debug, Default)]
pub struct PFormat {
    pub flags: u32,
    /// 0 början, 1 mitten, 2 slut.
    pub align: u32,
    pub line_align: u32,
}

/// Bildobjekt: en avkodad bitmapp eller en inbäddad metafil (EMF/WMF).
#[derive(Clone)]
pub enum PImage {
    Bitmap(Arc<ImageData>),
    Meta(Arc<Vec<u8>>),
}

#[derive(Clone, Debug)]
pub enum Region {
    Infinite,
    Empty,
    Rect(f32, f32, f32, f32),
    Path(Path),
    /// Sammansatt region: `op` är nodtypen (1 och, 2 eller, 3 xor, 4 exkludera, 5 komplement).
    Op(u32, Box<Region>, Box<Region>),
}

#[derive(Clone)]
pub enum PObj {
    Brush(PBrush),
    Pen(PPen),
    Path(Arc<Path>),
    Region(Arc<Region>),
    Font(PFont),
    Format(PFormat),
    Image(PImage),
    /// Bildattribut, anpassade linjeändar m.m.: tar bara en plats.
    Other,
}

impl std::fmt::Debug for PObj {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PObj::Brush(b) => write!(f, "Brush({b:?})"),
            PObj::Pen(p) => write!(f, "Pen({p:?})"),
            PObj::Path(_) => write!(f, "Path"),
            PObj::Region(_) => write!(f, "Region"),
            PObj::Font(x) => write!(f, "Font({x:?})"),
            PObj::Format(x) => write!(f, "Format({x:?})"),
            PObj::Image(_) => write!(f, "Image"),
            PObj::Other => write!(f, "Other"),
        }
    }
}

/// Tolkar ett objekt av typen `kind` (1 pensel, 2 penna, 3 bana, 4 region, 5 bild, 6 typsnitt,
/// 7 strängformat, 8 bildattribut, 9 linjeände).
pub fn parse(kind: u32, d: &[u8]) -> Option<PObj> {
    let r = Rd { b: d };
    Some(match kind {
        1 => PObj::Brush(brush(&r, 0)?.0),
        2 => PObj::Pen(pen(&r)?),
        3 => PObj::Path(Arc::new(path(&r, 0)?.0)),
        4 => PObj::Region(Arc::new(region(&r)?)),
        5 => PObj::Image(image_obj(&r)?),
        6 => PObj::Font(font(&r)?),
        7 => PObj::Format(format(&r)),
        8 | 9 => PObj::Other,
        _ => return None,
    })
}

/// En pensel vid `o` (börjar med version och typ). Ger penseln och antalet byte den tog.
pub fn brush(r: &Rd<'_>, o: usize) -> Option<(PBrush, usize)> {
    if r.b.len() < o + 12 {
        return None;
    }
    let kind = r.u32(o + 4);
    let d = o + 8;
    match kind {
        0 => Some((PBrush::Solid(argb(r.u32(d))), 12)),
        1 => Some((PBrush::Hatch { style: r.u32(d), fore: argb(r.u32(d + 4)), back: argb(r.u32(d + 8)) }, 20)),
        2 => {
            // Struktur: flaggor, upprepning, [matris], bild.
            let flags = r.u32(d);
            let wrap = r.u32(d + 4);
            let mut p = d + 8;
            let t = if flags & 2 != 0 {
                let m = matrix(r, p);
                p += 24;
                m
            } else {
                Affine::IDENTITY
            };
            let img = r.b.get(p..)?;
            let Some(PImage::Bitmap(image)) = image_obj(&Rd { b: img }) else { return None };
            // Upprepningsläge 4 (clamp) ritas inte som mönster.
            Some((PBrush::Texture { image, t, tile: wrap != 4 }, r.b.len() - o))
        }
        3 => path_gradient(r, d).map(|b| (b, r.b.len() - o)),
        4 => linear(r, d).map(|b| (b, 8 + 48)),
        _ => None,
    }
}

/// Utökningar efter en övertoningspensels fasta del: matris, mjuk övergång, förinställda färger.
/// Ger (matris, extra stopp) och hur långt de nådde.
struct Tail {
    t: Affine,
    stops: Option<Vec<(f32, Rgba)>>,
    factors: Option<Vec<(f32, f32)>>,
    end: usize,
}

fn tail(r: &Rd<'_>, mut p: usize, flags: u32) -> Option<Tail> {
    let mut t = Affine::IDENTITY;
    if flags & 0x2 != 0 {
        t = matrix(r, p);
        p += 24;
    }
    let mut stops = None;
    let mut factors = None;
    if flags & 0x4 != 0 {
        let n = r.u32(p) as usize;
        p += 4;
        if n > r.b.len().saturating_sub(p) / 8 {
            return None;
        }
        stops = Some((0..n).map(|i| (r.f32(p + 4 * i), argb(r.u32(p + 4 * n + 4 * i)))).collect());
        p += 8 * n;
    } else if flags & 0x8 != 0 {
        let n = r.u32(p) as usize;
        p += 4;
        if n > r.b.len().saturating_sub(p) / 8 {
            return None;
        }
        factors = Some((0..n).map(|i| (r.f32(p + 4 * i), r.f32(p + 4 * n + 4 * i))).collect());
        p += 8 * n;
    }
    Some(Tail { t, stops, factors, end: p })
}

fn lerp(a: Rgba, b: Rgba, k: f32) -> Rgba {
    let k = k.clamp(0.0, 1.0);
    Rgba { r: a.r + (b.r - a.r) * k, g: a.g + (b.g - a.g) * k, b: a.b + (b.b - a.b) * k, a: a.a + (b.a - a.a) * k }
}

/// Stopp ur två ändfärger och en eventuell mjuk övergång eller förinställda färger.
fn make_stops(start: Rgba, end: Rgba, tl: &Tail) -> Vec<Stop> {
    if let Some(s) = &tl.stops {
        let mut v: Vec<Stop> = s.iter().map(|&(pos, color)| Stop { pos: pos.clamp(0.0, 1.0), color }).collect();
        v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        if !v.is_empty() {
            return v;
        }
    }
    if let Some(f) = &tl.factors {
        let mut v: Vec<Stop> = f.iter().map(|&(pos, k)| Stop { pos: pos.clamp(0.0, 1.0), color: lerp(start, end, k) }).collect();
        v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        if !v.is_empty() {
            return v;
        }
    }
    vec![Stop { pos: 0.0, color: start }, Stop { pos: 1.0, color: end }]
}

fn linear(r: &Rd<'_>, d: usize) -> Option<PBrush> {
    let flags = r.u32(d);
    // Rektangel, start- och slutfärg, två reserverade ord.
    let rect = (r.f32(d + 8), r.f32(d + 12), r.f32(d + 16), r.f32(d + 20));
    let (c0, c1) = (argb(r.u32(d + 24)), argb(r.u32(d + 28)));
    let tl = tail(r, d + 40, flags)?;
    let _ = tl.end;
    Some(PBrush::Linear { rect, t: tl.t, stops: make_stops(c0, c1, &tl) })
}

fn path_gradient(r: &Rd<'_>, d: usize) -> Option<PBrush> {
    let flags = r.u32(d);
    let center_color = argb(r.u32(d + 8));
    let center = (r.f32(d + 12), r.f32(d + 16));
    let n = r.u32(d + 20) as usize;
    if n > r.b.len().saturating_sub(d + 24) / 4 {
        return None;
    }
    let surround = if n > 0 { argb(r.u32(d + 24)) } else { center_color };
    let mut p = d + 24 + 4 * n;
    // Gränsen: en bana (flagga 1) eller en punktlista.
    let (bpath, used) = if flags & 1 != 0 {
        let size = r.u32(p) as usize;
        let (pth, _) = path(r, p + 4)?;
        (pth, 4 + size)
    } else {
        let cnt = r.u32(p) as usize;
        if cnt > r.b.len().saturating_sub(p + 4) / 8 {
            return None;
        }
        let mut pth = Path::default();
        for i in 0..cnt {
            let (x, y) = (r.f32(p + 4 + 8 * i), r.f32(p + 8 + 8 * i));
            if i == 0 {
                pth.move_to(x, y)
            } else {
                pth.line_to(x, y)
            }
        }
        (pth, 4 + 8 * cnt)
    };
    p += used;
    let tl = tail(r, p, flags)?;
    let bounds = bpath.bounds().unwrap_or((center.0 - 1.0, center.1 - 1.0, center.0 + 1.0, center.1 + 1.0));
    // Radiella stopp har 0 i mitten; GDI+:s förinställda färger och faktorer har 0 vid gränsen.
    let mut stops = if tl.stops.is_some() || tl.factors.is_some() {
        let v = make_stops(surround, center_color, &tl);
        let mut v: Vec<Stop> = v.into_iter().rev().map(|s| Stop { pos: 1.0 - s.pos, color: s.color }).collect();
        v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        v
    } else {
        vec![Stop { pos: 0.0, color: center_color }, Stop { pos: 1.0, color: surround }]
    };
    if stops.is_empty() {
        stops = vec![Stop { pos: 0.0, color: center_color }, Stop { pos: 1.0, color: surround }];
    }
    Some(PBrush::Path { center, bounds, t: tl.t, stops })
}

fn pen(r: &Rd<'_>) -> Option<PPen> {
    // Version, typ, sedan flaggor, enhet, bredd och de valfria fälten i fast ordning.
    let flags = r.u32(8);
    let unit = r.u32(12);
    let width = r.f32(16);
    let mut p = 20;
    let mut cap = Cap::Butt;
    let mut join = Join::Miter;
    let mut style = 0u32;
    let mut dash_cap = None;
    let mut dash: Vec<f32> = Vec::new();
    if flags & 0x1 != 0 {
        p += 24;
    }
    if flags & 0x2 != 0 {
        cap = line_cap(r.u32(p));
        p += 4;
    }
    if flags & 0x4 != 0 {
        p += 4;
    }
    if flags & 0x8 != 0 {
        join = match r.u32(p) {
            1 => Join::Bevel,
            2 => Join::Round,
            _ => Join::Miter,
        };
        p += 4;
    }
    if flags & 0x10 != 0 {
        p += 4;
    }
    if flags & 0x20 != 0 {
        style = r.u32(p);
        p += 4;
    }
    if flags & 0x40 != 0 {
        dash_cap = Some(line_cap(r.u32(p)));
        p += 4;
    }
    if flags & 0x80 != 0 {
        p += 4;
    }
    let mut custom = Vec::new();
    if flags & 0x100 != 0 {
        let n = r.u32(p) as usize;
        p += 4;
        if n > r.b.len().saturating_sub(p) / 4 || n > 64 {
            return None;
        }
        custom = (0..n).map(|i| r.f32(p + 4 * i).max(0.0)).collect();
        p += 4 * n;
    }
    if flags & 0x200 != 0 {
        p += 4;
    }
    if flags & 0x400 != 0 {
        let n = r.u32(p) as usize;
        p += 4;
        if n > r.b.len().saturating_sub(p) / 4 {
            return None;
        }
        p += 4 * n;
    }
    // Egna linjeändar: storlek + data.
    for bit in [0x800u32, 0x1000] {
        if flags & bit != 0 {
            let n = r.u32(p) as usize;
            p = p.checked_add(4)?.checked_add(n)?;
        }
    }
    if flags & 0x20 != 0 || flags & 0x100 != 0 {
        dash = match style {
            1 => vec![3.0, 1.0],
            2 => vec![1.0, 1.0],
            3 => vec![3.0, 1.0, 1.0, 1.0],
            4 => vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            5 => custom,
            _ => Vec::new(),
        };
        if let Some(c) = dash_cap.filter(|_| !dash.is_empty()) {
            cap = c;
        }
    }
    let (b, _) = brush(r, p)?;
    Some(PPen { width, unit, cap, join, dash, brush: b })
}

fn line_cap(v: u32) -> Cap {
    match v {
        1 => Cap::Square,
        2 | 3 => Cap::Round,
        _ => Cap::Butt,
    }
}

/// En bana (`EmfPlusPath`) vid `o`: version, antal, flaggor, punkter, typer. Ger banan och längden.
pub fn path(r: &Rd<'_>, o: usize) -> Option<(Path, usize)> {
    let n = r.u32(o + 4) as usize;
    let flags = r.u32(o + 8);
    // Relativa punkter (`P`) har variabel längd och stöds inte.
    if flags & 0x0800 != 0 {
        return None;
    }
    let small = flags & 0x4000 != 0;
    let psize = if small { 4 } else { 8 };
    if n > MAX_POINTS || n.saturating_mul(psize + 1) > r.b.len().saturating_sub(o + 12) {
        return None;
    }
    let pts_off = o + 12;
    let pt = |i: usize| -> (f32, f32) {
        if small {
            (r.i16(pts_off + 4 * i) as f32, r.i16(pts_off + 4 * i + 2) as f32)
        } else {
            (r.f32(pts_off + 8 * i), r.f32(pts_off + 8 * i + 4))
        }
    };
    let types_off = pts_off + n * psize;
    // Typerna: en byte per punkt, eller längdkodade par (`R`, 0x1000).
    let mut types: Vec<u8> = Vec::with_capacity(n);
    let mut used = n;
    if flags & 0x1000 != 0 {
        let mut q = types_off;
        while types.len() < n {
            let b0 = r.u8(q);
            let t = r.u8(q + 1);
            if q + 2 > r.b.len() {
                return None;
            }
            let run = (b0 & 0x3F) as usize + 1;
            let bez = b0 & 0x80 != 0;
            for _ in 0..run.min(n - types.len()) {
                types.push(if bez { (t & 0xF0) | 3 } else { t });
            }
            q += 2;
        }
        used = q - types_off;
    } else {
        if types_off + n > r.b.len() {
            return None;
        }
        types.extend_from_slice(r.slice(types_off, n));
    }
    let mut out = Path::default();
    let mut i = 0;
    while i < n {
        let t = types[i] & 0x0F;
        let (x, y) = pt(i);
        match t {
            0 => out.move_to(x, y),
            1 => out.line_to(x, y),
            3 => {
                // Tre punkter per kurva; saknas några avbryts banan.
                if i + 2 >= n {
                    break;
                }
                let (x2, y2) = pt(i + 1);
                let (x3, y3) = pt(i + 2);
                out.cubic_to(x, y, x2, y2, x3, y3);
                if types[i + 2] & 0x80 != 0 {
                    out.close();
                }
                i += 3;
                continue;
            }
            _ => return None,
        }
        if types[i] & 0x80 != 0 {
            out.close();
        }
        i += 1;
    }
    Some((out, 12 + n * psize + used))
}

fn region(r: &Rd<'_>) -> Option<Region> {
    let count = r.u32(4) as usize;
    if count > 4096 {
        return None;
    }
    let mut off = 8;
    let mut budget = count.max(1);
    node(r, &mut off, 0, &mut budget)
}

fn node(r: &Rd<'_>, off: &mut usize, depth: u32, budget: &mut usize) -> Option<Region> {
    if depth > 32 || *budget == 0 || *off + 4 > r.b.len() {
        return None;
    }
    *budget -= 1;
    let t = r.u32(*off);
    *off += 4;
    match t {
        1..=5 => {
            let a = node(r, off, depth + 1, budget)?;
            let b = node(r, off, depth + 1, budget)?;
            Some(Region::Op(t, Box::new(a), Box::new(b)))
        }
        0x1000_0000 => {
            let v = Region::Rect(r.f32(*off), r.f32(*off + 4), r.f32(*off + 8), r.f32(*off + 12));
            if *off + 16 > r.b.len() {
                return None;
            }
            *off += 16;
            Some(v)
        }
        0x1000_0001 => {
            let size = r.u32(*off) as usize;
            let (p, _) = path(r, *off + 4)?;
            *off = off.checked_add(4)?.checked_add(size)?;
            Some(Region::Path(p))
        }
        0x1000_0002 => Some(Region::Empty),
        0x1000_0003 => Some(Region::Infinite),
        _ => None,
    }
}

fn font(r: &Rd<'_>) -> Option<PFont> {
    // Version, em-storlek, enhet, stil, reserverat, antal tecken, namn.
    let em = r.f32(4);
    let unit = r.u32(8);
    let style = r.u32(12);
    let len = r.u32(20) as usize;
    if len > 256 || 24 + 2 * len > r.b.len() {
        return None;
    }
    let family = r.utf16(24, len);
    Some(PFont { em, unit, bold: style & 1 != 0, italic: style & 2 != 0, underline: style & 4 != 0, strike: style & 8 != 0, family })
}

fn format(r: &Rd<'_>) -> PFormat {
    PFormat { flags: r.u32(4), align: r.u32(12), line_align: r.u32(16) }
}

/// Bildobjekt: bitmapp (rå eller komprimerad) eller metafil.
fn image_obj(r: &Rd<'_>) -> Option<PImage> {
    match r.u32(4) {
        1 => {
            let (w, h, stride) = (r.i32(8), r.i32(12), r.i32(16));
            let fmt = r.u32(20);
            let comp = r.u32(24);
            let data = r.b.get(28..)?;
            if comp == 1 {
                let img = image::load_from_memory(data).ok()?.to_rgba8();
                let (iw, ih) = img.dimensions();
                if iw == 0 || ih == 0 || iw as u64 * ih as u64 > MAX_PIXELS {
                    return None;
                }
                return Some(PImage::Bitmap(Arc::new(ImageData::new(iw, ih, img.into_raw(), None))));
            }
            raw_bitmap(w, h, stride, fmt, data).map(|i| PImage::Bitmap(Arc::new(i)))
        }
        2 => {
            let size = r.u32(12) as usize;
            let data = r.b.get(16..)?;
            let data = data.get(..size.min(data.len()))?;
            Some(PImage::Meta(Arc::new(data.to_vec())))
        }
        _ => None,
    }
}

/// Råa bildpunkter: de vanliga formaten (32, 24, 16 och indexerade 8 bitar).
fn raw_bitmap(w: i32, h: i32, stride: i32, fmt: u32, data: &[u8]) -> Option<ImageData> {
    if w <= 0 || h <= 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let stride = stride.unsigned_abs() as usize;
    let bpp = ((fmt >> 8) & 0xFF) as usize;
    let (pal, pix) = if fmt & 0x0000_0040 != 0 || (fmt & 0x0002_0000 != 0 && bpp <= 8) {
        // Indexerad: paletten (flaggor, antal, ARGB) kommer först.
        let n = u32::from_le_bytes([*data.get(4)?, *data.get(5)?, *data.get(6)?, *data.get(7)?]) as usize;
        if n > 256 || 8 + 4 * n > data.len() {
            return None;
        }
        let pal: Vec<u32> = (0..n).map(|i| u32::from_le_bytes([data[8 + 4 * i], data[9 + 4 * i], data[10 + 4 * i], data[11 + 4 * i]])).collect();
        (pal, &data[8 + 4 * n..])
    } else {
        (Vec::new(), data)
    };
    let row_bytes = (w * bpp).div_ceil(8);
    if stride < row_bytes || stride.checked_mul(h)? > pix.len() {
        return None;
    }
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let row = &pix[y * stride..y * stride + row_bytes];
        for x in 0..w {
            let o = (y * w + x) * 4;
            let (r, g, b, a) = match bpp {
                32 => {
                    let (b, g, r, a) = (row[4 * x], row[4 * x + 1], row[4 * x + 2], row[4 * x + 3]);
                    match fmt {
                        // 32bppRGB: alfakanalen används inte.
                        0x0002_2009 => (r, g, b, 255),
                        // Förmultiplicerad: räkna tillbaka.
                        0x000E_200B => {
                            if a == 0 {
                                (0, 0, 0, 0)
                            } else {
                                let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                                (un(r), un(g), un(b), a)
                            }
                        }
                        _ => (r, g, b, a),
                    }
                }
                24 => (row[3 * x + 2], row[3 * x + 1], row[3 * x], 255),
                16 => {
                    let v = u16::from_le_bytes([row[2 * x], row[2 * x + 1]]);
                    if fmt == 0x0002_1006 {
                        let e = |s: u16, n: u16| {
                            let c = (v >> s) & ((1 << n) - 1);
                            ((c as u32 * 255) / ((1 << n) - 1) as u32) as u8
                        };
                        (e(11, 5), e(5, 6), e(0, 5), 255)
                    } else {
                        let e = |s: u16| (((v >> s) & 31) as u32 * 255 / 31) as u8;
                        (e(10), e(5), e(0), if fmt == 0x0006_1007 && v & 0x8000 == 0 { 0 } else { 255 })
                    }
                }
                8 => {
                    let c = pal.get(row[x] as usize).copied().unwrap_or(0xFF00_0000);
                    ((c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8)
                }
                _ => return None,
            };
            out[o..o + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
    Some(ImageData::new(w as u32, h as u32, out, None))
}
