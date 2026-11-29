//! EMF+ (MS-EMFPLUS): GDI+-poster i `EMR_COMMENT` med signaturen `EMF+`.
//!
//! Uppspelningen går genom samma `Player` som EMF/WMF, så EMF+-ritning och GDI-ritning hamnar i en
//! och samma visningslista i postordning och delar klippbokföringen. EMF+ har eget tillstånd
//! (världs- och sidtransform, klipp, objekt, sparade tillstånd); GDI-tillståndet i `Player::dc` rörs
//! bara av de EMF-poster som får spelas.
//!
//! I en dubbel fil (`EmfPlusDual`) följer varje EMF+-post EMF-poster med samma innehåll; de hoppas över.
//! Undantaget är posterna efter `GetDC` fram till nästa EMF+-post: där ritar GDI vidare (text, bilder
//! och annat GDI+ lämnar till GDI). I en fil med bara EMF+ spelas EMF-posterna som vanligt.
//!
//! `Outcome::unsupported` räknar det som inte kunde ritas riktigt (okänd post, trasigt eller
//! saknat objekt, approximerad region). Anroparen väljer då EMF-reserven i dubbla filer.

use std::collections::HashMap;
use std::sync::Arc;

use super::super::color::Rgba;
use super::super::scene::{Affine, GlyphRun, Item, Paint, Path, PlacedGlyph, Stroke};
use super::plus_obj::{self as obj, PBrush, PFont, PFormat, PImage, PObj, PPen, Region};
use super::player::{Clip, Player};
use super::records::{self, Rd};

/// Utfall av en EMF+-uppspelning.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outcome {
    /// Filen är en dubbel fil (har en EMF-reserv).
    pub dual: bool,
    /// Antal poster som inte kunde ritas riktigt.
    pub unsupported: u32,
}

/// Högsta antal sparade tillstånd, objekt och poster som tolkas.
const MAX_STACK: usize = 1024;
const MAX_RECORDS: usize = 4_000_000;
/// Högsta antal punkter, rektanglar och glyfer i en post.
const MAX_ITEMS: usize = 100_000;

/// Finns det en EMF+-rubrik (`EmfPlusHeader`) i de första EMF-posterna?
pub fn has_plus(bytes: &[u8]) -> bool {
    let mut off = 0usize;
    for _ in 0..32 {
        let r = Rd { b: bytes.get(off..).unwrap_or(&[]) };
        let (typ, size) = (r.u32(0) as usize, r.u32(4) as usize);
        if size < 8 || off + size > bytes.len() {
            return false;
        }
        if typ == 70 && r.slice(12, 4) == b"EMF+" && r.u16(16) == 0x4001 {
            return true;
        }
        off += size;
    }
    false
}

/// Tillståndet som `Save`/`BeginContainer` sparar.
#[derive(Clone)]
struct State {
    world: Affine,
    /// Behållarens grundtransform (världen i föräldern).
    base: Affine,
    unit: u32,
    scale: f32,
    clips: Vec<Clip>,
}

struct Pl<'a, 'f> {
    p: &'a mut Player<'f>,
    st: State,
    stack: HashMap<u32, State>,
    objs: HashMap<u8, PObj>,
    /// Objekt som tas emot i bitar: (typ, totalstorlek, data hittills).
    pending: HashMap<u8, (u32, usize, Vec<u8>)>,
    dpi: (f32, f32),
    video: bool,
    dual: bool,
    in_dc: bool,
    /// Har GDI-klippet satts från EMF+-klippet sedan senaste EMF+-posten?
    synced: bool,
    out: Outcome,
}

/// Spelar upp alla poster i en EMF som har EMF+-rubrik.
pub fn play(bytes: &[u8], p: &mut Player<'_>) -> Outcome {
    let mut pl = Pl {
        p,
        st: State { world: Affine::IDENTITY, base: Affine::IDENTITY, unit: 1, scale: 1.0, clips: Vec::new() },
        stack: HashMap::new(),
        objs: HashMap::new(),
        pending: HashMap::new(),
        dpi: (96.0, 96.0),
        video: true,
        dual: false,
        in_dc: false,
        synced: false,
        out: Outcome::default(),
    };
    let mut off = 0usize;
    let mut guard = 0usize;
    while off + 8 <= bytes.len() && guard < MAX_RECORDS {
        guard += 1;
        let r0 = Rd { b: &bytes[off..] };
        let (typ, size) = (r0.u32(0), r0.u32(4) as usize);
        if size < 8 || off + size > bytes.len() {
            break;
        }
        let r = Rd { b: &bytes[off..off + size] };
        if typ == 14 {
            break;
        }
        if typ == 70 {
            if r.slice(12, 4) == b"EMF+" {
                let len = (r.u32(8) as usize).min(size.saturating_sub(12));
                pl.comment(r.slice(16, len.saturating_sub(4)));
            }
        } else if pl.in_dc || !pl.dual {
            // GDI-posterna efter `GetDC` ritar med EMF+-klippet; sedan sköter GDI klippningen själv.
            if !pl.synced {
                let clips = pl.st.clips.clone();
                pl.p.set_clips(clips);
                pl.synced = true;
            }
            records::record(typ, &r, pl.p);
        }
        off += size;
    }
    pl.out
}

/// En punkt eller rektangel ur en post: 16-bitars heltal om `small`, annars flyttal.
fn read_pts(r: &Rd<'_>, o: usize, n: usize, small: bool) -> Option<Vec<(f32, f32)>> {
    let sz = if small { 4 } else { 8 };
    if n > MAX_ITEMS || n.checked_mul(sz)? > r.b.len().saturating_sub(o) {
        return None;
    }
    Some(
        (0..n)
            .map(|i| if small { (r.i16(o + 4 * i) as f32, r.i16(o + 4 * i + 2) as f32) } else { (r.f32(o + 8 * i), r.f32(o + 8 * i + 4)) })
            .collect(),
    )
}

fn read_rects(r: &Rd<'_>, o: usize, n: usize, small: bool) -> Option<Vec<(f32, f32, f32, f32)>> {
    let sz = if small { 8 } else { 16 };
    if n > MAX_ITEMS || n.checked_mul(sz)? > r.b.len().saturating_sub(o) {
        return None;
    }
    Some(
        (0..n)
            .map(|i| {
                if small {
                    let b = o + 8 * i;
                    (r.i16(b) as f32, r.i16(b + 2) as f32, r.i16(b + 4) as f32, r.i16(b + 6) as f32)
                } else {
                    let b = o + 16 * i;
                    (r.f32(b), r.f32(b + 4), r.f32(b + 8), r.f32(b + 12))
                }
            })
            .collect(),
    )
}

fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Path {
    let mut p = Path::default();
    p.move_to(x, y);
    p.line_to(x + w, y);
    p.line_to(x + w, y + h);
    p.line_to(x, y + h);
    p.close();
    p
}

/// En ellipsbåge (parametervinklar i grader, medurs när y pekar nedåt) som kubiska kurvor.
fn arc_path(x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32, pie: bool, move_to_start: bool) -> Path {
    let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
    let sweep = sweep.clamp(-360.0, 360.0);
    let n = ((sweep.abs() / 90.0).ceil() as usize).max(1);
    let step = (sweep / n as f32).to_radians();
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let mut a = start.to_radians();
    let pt = |a: f32| (cx + rx * a.cos(), cy + ry * a.sin());
    let d = |a: f32| (-rx * a.sin(), ry * a.cos());
    let mut p = Path::default();
    let (sx, sy) = pt(a);
    if pie {
        p.move_to(cx, cy);
        p.line_to(sx, sy);
    } else if move_to_start {
        p.move_to(sx, sy);
    }
    for _ in 0..n {
        let b = a + step;
        let (p0, p1) = (pt(a), pt(b));
        let (d0, d1) = (d(a), d(b));
        p.cubic_to(p0.0 + k * d0.0, p0.1 + k * d0.1, p1.0 - k * d1.0, p1.1 - k * d1.1, p1.0, p1.1);
        a = b;
    }
    if pie {
        p.close();
    }
    p
}

fn ellipse_path(x: f32, y: f32, w: f32, h: f32) -> Path {
    let mut p = arc_path(x, y, w, h, 0.0, 360.0, false, true);
    p.close();
    p
}

/// Kardinal spline genom punkterna som kubiska kurvor (GDI+:s `DrawCurve`/`DrawClosedCurve`).
fn curve_path(pts: &[(f32, f32)], tension: f32, closed: bool) -> Path {
    let mut p = Path::default();
    let n = pts.len();
    if n == 0 {
        return p;
    }
    p.move_to(pts[0].0, pts[0].1);
    if n == 1 {
        return p;
    }
    let at = |i: isize| -> (f32, f32) {
        if closed {
            pts[i.rem_euclid(n as isize) as usize]
        } else {
            pts[i.clamp(0, n as isize - 1) as usize]
        }
    };
    let segs = if closed { n } else { n - 1 };
    let k = tension / 3.0;
    for i in 0..segs as isize {
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        p.cubic_to(p1.0 + k * (p2.0 - p0.0), p1.1 + k * (p2.1 - p0.1), p2.0 - k * (p3.0 - p1.0), p2.1 - k * (p3.1 - p1.1), p2.0, p2.1);
    }
    if closed {
        p.close();
    }
    p
}

fn mix(a: Rgba, b: Rgba, k: f32) -> Rgba {
    Rgba { r: a.r + (b.r - a.r) * k, g: a.g + (b.g - a.g) * k, b: a.b + (b.b - a.b) * k, a: a.a + (b.a - a.a) * k }
}

/// Täckningsgrad för ett streckmönster (ungefär; mönstret ritas inte).
fn hatch_coverage(style: u32) -> f32 {
    match style {
        0..=5 => 0.25,
        6 => 0.05,
        7 => 0.1,
        8 => 0.2,
        9 => 0.25,
        10 => 0.3,
        11 => 0.4,
        12 => 0.5,
        13 => 0.6,
        14 => 0.7,
        15 => 0.75,
        16 => 0.8,
        17 => 0.9,
        _ => 0.4,
    }
}

impl Pl<'_, '_> {
    fn bad(&mut self) {
        self.out.unsupported += 1;
    }

    fn unit_px(&self, unit: u32, axis_y: bool) -> f32 {
        let dpi = if axis_y { self.dpi.1 } else { self.dpi.0 };
        match unit {
            1 if self.video => 1.0,
            1 => dpi / 100.0,
            3 => dpi / 72.0,
            4 => dpi,
            5 => dpi / 300.0,
            6 => dpi / 25.4,
            _ => 1.0,
        }
    }

    /// Värld → bild: världstransform, behållare, sidtransform (enhet och skala), enhet → ram.
    fn xf(&self) -> Affine {
        let s = self.st.scale;
        let page = Affine::scale(self.unit_px(self.st.unit, false) * s, self.unit_px(self.st.unit, true) * s);
        self.st.world.then(&self.st.base).then(&page).then(&self.p.device())
    }

    fn comment(&mut self, data: &[u8]) {
        self.synced = false;
        let mut off = 0usize;
        let mut n = 0usize;
        while off + 12 <= data.len() && n < MAX_RECORDS {
            n += 1;
            let r = Rd { b: &data[off..] };
            let (ty, flags, size, dsize) = (r.u16(0), r.u16(2), r.u32(4) as usize, r.u32(8) as usize);
            if size < 12 || off + size > data.len() || dsize > size - 12 {
                self.bad();
                return;
            }
            let d = &data[off + 12..off + 12 + dsize];
            if ty != 0x4004 {
                self.in_dc = false;
            }
            self.record(ty, flags, d);
            off += size;
        }
    }

    fn record(&mut self, ty: u16, flags: u16, d: &[u8]) {
        let r = Rd { b: d };
        let small = flags & 0x4000 != 0;
        match ty {
            0x4001 => {
                self.dual = flags & 1 != 0;
                self.out.dual = self.dual;
                self.video = r.u32(8) & 1 != 0;
                let (dx, dy) = (r.f32(12), r.f32(16));
                if dx > 1.0 && dy > 1.0 {
                    self.dpi = (dx, dy);
                }
                // Utan tydlig sidtransform är enheten bildpunkter på en skärm, annars hundradels tum.
            }
            0x4002 => {}
            0x4004 => self.in_dc = true,
            0x4008 => self.object(flags, d),
            0x4009 => {
                let c = obj::argb(r.u32(0));
                if c.a > 0.0 {
                    let path = self.p.full_frame_path();
                    self.p.set_clips(Vec::new());
                    self.p.emit_fill(path, Paint::Solid(c), false);
                }
            }
            0x400A => self.fill_rects(flags, &r),
            0x400B => {
                let n = r.u32(0) as usize;
                let (Some(pen), Some(rs)) = (self.pen(flags), read_rects(&r, 4, n, small)) else { return self.bad() };
                for (x, y, w, h) in rs {
                    self.stroke_w(&rect_path(x, y, w, h), &pen);
                }
            }
            0x400C => {
                let n = r.u32(4) as usize;
                let (Some(b), Some(pts)) = (self.brush_arg(flags, r.u32(0)), read_pts(&r, 8, n, small)) else { return self.bad() };
                if flags & 0x0800 != 0 {
                    return self.bad();
                }
                let mut p = poly(&pts);
                p.close();
                self.fill_w(&p, &b, flags & 0x2000 == 0);
            }
            0x400D => {
                let n = r.u32(0) as usize;
                if flags & 0x0800 != 0 {
                    return self.bad();
                }
                let (Some(pen), Some(pts)) = (self.pen(flags), read_pts(&r, 4, n, small)) else { return self.bad() };
                let mut p = poly(&pts);
                if flags & 0x2000 != 0 {
                    p.close();
                }
                self.stroke_w(&p, &pen);
            }
            0x400E => {
                let (Some(b), Some(rs)) = (self.brush_arg(flags, r.u32(0)), read_rects(&r, 4, 1, small)) else { return self.bad() };
                let (x, y, w, h) = rs[0];
                self.fill_w(&ellipse_path(x, y, w, h), &b, true);
            }
            0x400F => {
                let (Some(pen), Some(rs)) = (self.pen(flags), read_rects(&r, 0, 1, small)) else { return self.bad() };
                let (x, y, w, h) = rs[0];
                self.stroke_w(&ellipse_path(x, y, w, h), &pen);
            }
            0x4010 => {
                let (Some(b), Some(rs)) = (self.brush_arg(flags, r.u32(0)), read_rects(&r, 12, 1, small)) else { return self.bad() };
                let (x, y, w, h) = rs[0];
                self.fill_w(&arc_path(x, y, w, h, r.f32(4), r.f32(8), true, true), &b, true);
            }
            0x4011 | 0x4012 => {
                let (Some(pen), Some(rs)) = (self.pen(flags), read_rects(&r, 8, 1, small)) else { return self.bad() };
                let (x, y, w, h) = rs[0];
                self.stroke_w(&arc_path(x, y, w, h, r.f32(0), r.f32(4), ty == 0x4011, true), &pen);
            }
            0x4013 => {
                let (Some(PObj::Region(reg)), Some(b)) = (self.objs.get(&(flags as u8)).cloned(), self.brush_arg(flags, r.u32(0))) else { return self.bad() };
                let (paths, lossy) = self.eval_region(&reg, true);
                if lossy || paths.len() != 1 {
                    return self.bad();
                }
                // Regionen är redan i bildkoordinater.
                self.fill_img(paths[0].clone(), &b, true);
            }
            0x4014 => {
                let (Some(PObj::Path(path)), Some(b)) = (self.objs.get(&(flags as u8)).cloned(), self.brush_arg(flags, r.u32(0))) else { return self.bad() };
                self.fill_w(&path, &b, true);
            }
            0x4015 => {
                let (Some(PObj::Path(path)), Some(pen)) = (self.objs.get(&(flags as u8)).cloned(), self.pen_id(r.u32(0))) else { return self.bad() };
                self.stroke_w(&path, &pen);
            }
            0x4016 | 0x4017 => {
                let fill = ty == 0x4016;
                let (o, n) = if fill { (8, r.u32(8) as usize) } else { (4, r.u32(4) as usize) };
                let tension = r.f32(if fill { 4 } else { 0 });
                if flags & 0x0800 != 0 {
                    return self.bad();
                }
                let Some(pts) = read_pts(&r, o + 4, n, small) else { return self.bad() };
                let path = curve_path(&pts, tension, true);
                if fill {
                    let Some(b) = self.brush_arg(flags, r.u32(0)) else { return self.bad() };
                    self.fill_w(&path, &b, flags & 0x2000 == 0);
                } else {
                    let Some(pen) = self.pen(flags) else { return self.bad() };
                    self.stroke_w(&path, &pen);
                }
            }
            0x4018 => {
                // Tension, första segmentet, antal segment, punkter.
                let n = r.u32(12) as usize;
                let Some(pen) = self.pen(flags) else { return self.bad() };
                let Some(pts) = read_pts(&r, 16, n, small) else { return self.bad() };
                let (offset, segs) = (r.u32(4) as usize, r.u32(8) as usize);
                let end = (offset + segs + 1).min(pts.len());
                let sub = if offset < end { &pts[offset..end] } else { &pts[..] };
                self.stroke_w(&curve_path(sub, r.f32(0), false), &pen);
            }
            0x4019 => {
                let n = r.u32(0) as usize;
                if flags & 0x0800 != 0 {
                    return self.bad();
                }
                let (Some(pen), Some(pts)) = (self.pen(flags), read_pts(&r, 4, n, small)) else { return self.bad() };
                let mut p = Path::default();
                if let Some(&(x, y)) = pts.first() {
                    p.move_to(x, y);
                }
                for c in pts[pts.len().min(1)..].chunks_exact(3) {
                    p.cubic_to(c[0].0, c[0].1, c[1].0, c[1].1, c[2].0, c[2].1);
                }
                self.stroke_w(&p, &pen);
            }
            0x401A | 0x401B => self.draw_image(ty == 0x401B, flags, &r),
            0x401C => self.draw_string(flags, &r),
            // Inställningar utan betydelse för ritningen här: ursprung, kantutjämning, textläge, kontrast,
            // interpolation, bildpunktsförskjutning, sammansättning.
            0x401D..=0x4024 => {}
            0x4025 => self.save(r.u32(0)),
            0x4026 | 0x4029 => self.restore(r.u32(0)),
            0x4027 => {
                let (dest, src) = ((r.f32(0), r.f32(4), r.f32(8), r.f32(12)), (r.f32(16), r.f32(20), r.f32(24), r.f32(28)));
                self.begin_container(r.u32(32), Some((dest, src)));
            }
            0x4028 => self.begin_container(r.u32(0), None),
            0x402A => self.st.world = obj::matrix(&r, 0),
            0x402B => self.st.world = Affine::IDENTITY,
            0x402C..=0x402F => {
                let m = match ty {
                    0x402C => obj::matrix(&r, 0),
                    0x402D => Affine::translate(r.f32(0), r.f32(4)),
                    0x402E => Affine::scale(r.f32(0), r.f32(4)),
                    _ => Affine::rotate(r.f32(0)),
                };
                // `A` (0x2000): efter den befintliga transformen; annars före (matrisen tillämpas först).
                self.st.world = if flags & 0x2000 != 0 { self.st.world.then(&m) } else { m.then(&self.st.world) };
            }
            0x4030 => {
                self.st.unit = (flags & 0xFF) as u32;
                let s = r.f32(0);
                self.st.scale = if s > 0.0 { s } else { 1.0 };
            }
            0x4031 => self.st.clips.clear(),
            0x4032 => {
                let reg = Region::Rect(r.f32(0), r.f32(4), r.f32(8), r.f32(12));
                self.set_clip(((flags >> 8) & 0xF) as u32, &reg);
            }
            0x4033 => match self.objs.get(&(flags as u8)) {
                Some(PObj::Path(p)) => {
                    let reg = Region::Path((**p).clone());
                    self.set_clip(((flags >> 8) & 0xF) as u32, &reg);
                }
                _ => self.bad(),
            },
            0x4034 => match self.objs.get(&(flags as u8)) {
                Some(PObj::Region(g)) => {
                    let g = g.clone();
                    self.set_clip(((flags >> 8) & 0xF) as u32, &g);
                }
                _ => self.bad(),
            },
            0x4036 => self.draw_driver_string(flags, &r),
            // Kommentar, flerformat, serialiserbara objekt (effekter): ingen betydelse här.
            0x4003 | 0x4005..=0x4007 | 0x4038 => {}
            _ => self.bad(),
        }
    }

    // ---- Objekt ----

    fn object(&mut self, flags: u16, d: &[u8]) {
        let id = flags as u8;
        let kind = ((flags >> 8) & 0x7F) as u32;
        let data: Vec<u8> = if flags & 0x8000 != 0 {
            // Fortsättning: varje bit börjar med objektets totalstorlek.
            let total = Rd { b: d }.u32(0) as usize;
            if total > obj::MAX_OBJECT || d.len() < 4 {
                return self.bad();
            }
            let ent = self.pending.entry(id).or_insert_with(|| (kind, total, Vec::new()));
            if ent.0 != kind || ent.1 != total {
                *ent = (kind, total, Vec::new());
            }
            let room = total.saturating_sub(ent.2.len());
            ent.2.extend_from_slice(&d[4..d.len().min(4 + room)]);
            if ent.2.len() < total {
                return;
            }
            match self.pending.remove(&id) {
                Some((_, _, v)) => v,
                None => return,
            }
        } else {
            d.to_vec()
        };
        if self.objs.len() >= 256 && !self.objs.contains_key(&id) {
            return self.bad();
        }
        match obj::parse(kind, &data) {
            Some(o) => {
                self.objs.insert(id, o);
            }
            None => {
                // Ett trasigt objekt tas bort så att senare ritning inte använder ett gammalt.
                self.objs.remove(&id);
                self.bad();
            }
        }
    }

    fn brush_arg(&mut self, flags: u16, v: u32) -> Option<PBrush> {
        if flags & 0x8000 != 0 {
            return Some(PBrush::Solid(obj::argb(v)));
        }
        match self.objs.get(&(v as u8)) {
            Some(PObj::Brush(b)) => Some(b.clone()),
            _ => None,
        }
    }

    fn pen(&self, flags: u16) -> Option<PPen> {
        self.pen_id(flags as u32 & 0xFF)
    }

    fn pen_id(&self, id: u32) -> Option<PPen> {
        match self.objs.get(&(id as u8)) {
            Some(PObj::Pen(p)) => Some(p.clone()),
            _ => None,
        }
    }

    // ---- Tillstånd ----

    fn save(&mut self, idx: u32) {
        if self.stack.len() < MAX_STACK {
            let mut s = self.st.clone();
            s.clips = self.st.clips.clone();
            self.stack.insert(idx, s);
        }
    }

    fn restore(&mut self, idx: u32) {
        if let Some(s) = self.stack.remove(&idx) {
            self.st = s;
        }
    }

    /// `BeginContainer`: nytt tillstånd med identitet som värld; med rektanglar avbildas källan på målet.
    fn begin_container(&mut self, idx: u32, rects: Option<((f32, f32, f32, f32), (f32, f32, f32, f32))>) {
        self.save(idx);
        let parent = self.st.world.then(&self.st.base);
        self.st.base = match rects {
            Some(((dx, dy, dw, dh), (sx, sy, sw, sh))) if sw.abs() > 1e-9 && sh.abs() > 1e-9 => {
                Affine::translate(-sx, -sy).then(&Affine::scale(dw / sw, dh / sh)).then(&Affine::translate(dx, dy)).then(&parent)
            }
            _ => parent,
        };
        self.st.world = Affine::IDENTITY;
    }

    // ---- Klippning ----

    /// En region som snitt av banor i bildkoordinater (tom lista = obegränsad) och om något approximerades.
    /// `done`: regionen är redan i bildkoordinater (en sparad `FillRegion`-bana ligger i världen, se anroparen).
    fn eval_region(&mut self, reg: &Region, _done: bool) -> (Vec<Path>, bool) {
        let xf = self.xf();
        let mut lossy = false;
        let v = self.eval(reg, &xf, &mut lossy, 0);
        (v, lossy)
    }

    fn eval(&mut self, reg: &Region, xf: &Affine, lossy: &mut bool, depth: u32) -> Vec<Path> {
        if depth > 40 {
            *lossy = true;
            return Vec::new();
        }
        match reg {
            Region::Infinite => Vec::new(),
            Region::Empty => vec![rect_path(0.0, 0.0, 0.0, 0.0)],
            Region::Rect(x, y, w, h) => vec![rect_path(*x, *y, *w, *h).transformed(xf)],
            Region::Path(p) => vec![p.transformed(xf)],
            Region::Op(op, a, b) => {
                let (va, vb) = (self.eval(a, xf, lossy, depth + 1), self.eval(b, xf, lossy, depth + 1));
                match op {
                    1 => va.into_iter().chain(vb).collect(),
                    2 | 3 => {
                        if *op == 3 {
                            *lossy = true;
                        }
                        if va.is_empty() || vb.is_empty() {
                            // Förening med allt är allt.
                            if *op == 2 {
                                return Vec::new();
                            }
                        }
                        if va.len() == 1 && vb.len() == 1 {
                            let mut m = va[0].clone();
                            m.cmds.extend(vb[0].cmds.iter().copied());
                            vec![m]
                        } else {
                            *lossy = true;
                            va
                        }
                    }
                    4 => {
                        *lossy = true;
                        va
                    }
                    _ => {
                        *lossy = true;
                        vb
                    }
                }
            }
        }
    }

    /// Kombinerar klippet med en region (`CombineMode`: 0 ersätt, 1 snitt, 2 förening, 3 xor, 4 exkludera, 5 komplement).
    fn set_clip(&mut self, mode: u32, reg: &Region) {
        let (paths, lossy) = self.eval_region(reg, false);
        if lossy || mode >= 3 {
            self.bad();
        }
        let new: Vec<Clip> = paths.into_iter().map(|p| self.p.make_clip(p)).collect();
        match mode {
            0 => self.st.clips = new,
            1 => self.st.clips.extend(new),
            2 | 3 => {
                if self.st.clips.is_empty() {
                    // Förening med obegränsat klipp är obegränsat.
                } else if new.is_empty() {
                    self.st.clips.clear();
                } else if self.st.clips.len() == 1 && new.len() == 1 {
                    let mut m = self.st.clips[0].path().clone();
                    m.cmds.extend(new[0].path().cmds.iter().copied());
                    let c = self.p.make_clip(m);
                    self.st.clips = vec![c];
                } else {
                    self.st.clips = new;
                }
            }
            4 => {}
            _ => self.st.clips = new,
        }
        if self.st.clips.len() > 64 {
            self.st.clips.truncate(64);
        }
    }

    // ---- Ritning ----

    /// Färg- eller övertoningsfyllning för en pensel (i nuvarande världstransform).
    fn paint(&self, b: &PBrush) -> Paint {
        let xf = self.xf();
        match b {
            PBrush::Solid(c) => Paint::Solid(*c),
            PBrush::Hatch { style, fore, back } => {
                let k = hatch_coverage(*style);
                if back.a <= 0.0 {
                    Paint::Solid(Rgba { a: fore.a * k, ..*fore })
                } else {
                    Paint::Solid(mix(*back, *fore, k))
                }
            }
            PBrush::Texture { image, t, tile } => {
                let m = Affine::scale(image.width as f32, image.height as f32).then(t).then(&xf);
                Paint::Image { image: image.clone(), t: m, tile: *tile, alpha: 1.0 }
            }
            PBrush::Linear { rect: (x, y, w, _), t, stops } => {
                let m = t.then(&xf);
                let (x0, y0) = m.apply(*x, *y);
                let (x1, y1) = m.apply(*x + *w, *y);
                if (x1 - x0).abs() + (y1 - y0).abs() < 1e-4 {
                    return Paint::Solid(Paint::Linear { x0, y0, x1, y1, stops: stops.clone() }.average());
                }
                Paint::Linear { x0, y0, x1, y1, stops: stops.clone() }
            }
            PBrush::Path { center, bounds, t, stops } => {
                let (cx, cy) = *center;
                let rx = (cx - bounds.0).abs().max((bounds.2 - cx).abs());
                let ry = (cy - bounds.1).abs().max((bounds.3 - cy).abs());
                if rx < 1e-6 || ry < 1e-6 {
                    return Paint::Solid(stops.first().map_or(Rgba::BLACK, |s| s.color));
                }
                let m = Affine::scale(rx, ry).then(&Affine::translate(cx, cy)).then(t).then(&xf);
                Paint::Radial { cx: 0.0, cy: 0.0, r: 1.0, stops: stops.clone(), t: m }
            }
        }
    }

    fn fill_w(&mut self, path: &Path, b: &PBrush, even_odd: bool) {
        let ip = path.transformed(&self.xf());
        self.fill_img(ip, b, even_odd);
    }

    fn fill_img(&mut self, ip: Path, b: &PBrush, even_odd: bool) {
        let paint = self.paint(b);
        if matches!(&paint, Paint::Solid(c) if c.a <= 0.0) {
            return;
        }
        self.p.set_clips(self.st.clips.clone());
        self.p.emit_fill(ip, paint, even_odd);
    }

    fn fill_rects(&mut self, flags: u16, r: &Rd<'_>) {
        let n = r.u32(4) as usize;
        let (Some(b), Some(rs)) = (self.brush_arg(flags, r.u32(0)), read_rects(r, 8, n, flags & 0x4000 != 0)) else { return self.bad() };
        // Alla rektanglar fylls som en bana (jämn/udda ger hål där de överlappar, så en per rektangel).
        for (x, y, w, h) in rs {
            self.fill_w(&rect_path(x, y, w, h), &b, false);
        }
    }

    fn stroke_w(&mut self, path: &Path, pen: &PPen) {
        let xf = self.xf();
        let ip = path.transformed(&xf);
        // Bredd i bilden: världsenheter följer transformen, andra enheter räknas via enheten.
        let w = if pen.unit == 0 {
            pen.width * xf.scale_factor()
        } else {
            let px = pen.width * self.unit_px(pen.unit, false);
            px * self.p.device().scale_factor()
        };
        let width = if w <= 0.0 { 0.75 } else { w.max(0.25) };
        let dash: Vec<f32> = pen.dash.iter().map(|v| (v * width).max(0.1)).collect();
        let paint = self.paint(&pen.brush);
        if matches!(&paint, Paint::Solid(c) if c.a <= 0.0) {
            return;
        }
        self.p.set_clips(self.st.clips.clone());
        self.p.emit_stroke(ip, Stroke { paint, width, dash, cap: pen.cap, join: pen.join });
    }

    // ---- Bilder ----

    fn draw_image(&mut self, points: bool, flags: u16, r: &Rd<'_>) {
        let small = flags & 0x4000 != 0;
        let Some(PObj::Image(img)) = self.objs.get(&(flags as u8)).cloned() else { return self.bad() };
        let src = (r.f32(8), r.f32(12), r.f32(16), r.f32(20));
        // Övre vänstra, övre högra och nedre vänstra hörnet i världen.
        let (p0, p1, p2) = if points {
            if r.u32(24) != 3 || flags & 0x0800 != 0 {
                return self.bad();
            }
            let Some(v) = read_pts(r, 28, 3, small) else { return self.bad() };
            (v[0], v[1], v[2])
        } else {
            let Some(v) = read_rects(r, 24, 1, small) else { return self.bad() };
            let (x, y, w, h) = v[0];
            ((x, y), (x + w, y), (x, y + h))
        };
        let xf = self.xf();
        let (a, b, c) = (xf.apply(p0.0, p0.1), xf.apply(p1.0, p1.1), xf.apply(p2.0, p2.1));
        let t = Affine { a: b.0 - a.0, b: b.1 - a.1, c: c.0 - a.0, d: c.1 - a.1, e: a.0, f: a.1 };
        match img {
            PImage::Bitmap(image) => {
                let (iw, ih) = (image.width as f32, image.height as f32);
                let mut crop = [0.0f32; 4];
                // Källrektangeln i bildpunkter (enhet 2); andra enheter ritar hela bilden.
                if r.u32(4) == 2 && src.2 > 0.0 && src.3 > 0.0 {
                    crop = [src.0 / iw, src.1 / ih, 1.0 - (src.0 + src.2) / iw, 1.0 - (src.1 + src.3) / ih];
                    // GDI+:s halva bildpunkt av förskjutning ger ett skevt klipp på en tusendel: runda bort det.
                    for v in &mut crop {
                        if v.abs() < 0.002 {
                            *v = 0.0;
                        }
                    }
                }
                self.p.set_clips(self.st.clips.clone());
                self.p.emit_items(vec![Item::Image { image, t, crop, alpha: 1.0 }]);
            }
            PImage::Meta(bytes) => {
                let items = super::render_nested(&bytes, t, 1.0, 1.0, self.p.fonts());
                match items {
                    Some(items) => {
                        self.p.set_clips(self.st.clips.clone());
                        self.p.emit_items(items);
                    }
                    None => self.bad(),
                }
            }
        }
    }

    // ---- Text ----

    /// Teckensnittets em-storlek i världsenheter.
    fn font_em(&self, f: &PFont) -> f32 {
        if f.unit == 0 {
            return f.em;
        }
        let px = f.em * self.unit_px(f.unit, true);
        let page = self.unit_px(self.st.unit, true) * self.st.scale;
        px / page.max(1e-6)
    }

    fn draw_string(&mut self, flags: u16, r: &Rd<'_>) {
        let Some(PObj::Font(font)) = self.objs.get(&(flags as u8)).cloned() else { return self.bad() };
        let Some(brush) = self.brush_arg(flags, r.u32(0)) else { return self.bad() };
        let fmt = match self.objs.get(&(r.u32(4) as u8)) {
            Some(PObj::Format(f)) => f.clone(),
            _ => PFormat::default(),
        };
        let len = (r.u32(8) as usize).min(r.b.len().saturating_sub(28) / 2).min(MAX_ITEMS);
        let (x, y, w, h) = (r.f32(12), r.f32(16), r.f32(20), r.f32(24));
        let text = r.utf16(28, len);
        let em = self.font_em(&font);
        if em <= 0.0 || text.trim().is_empty() {
            return;
        }
        let fonts = self.p.fonts();
        let res = fonts.resolve(&font.family, font.bold, font.italic);
        let face = res.face.clone();
        let line_h = (face.win_ascent + face.win_descent) * em;
        // Mät varje tecken; radbryt vid blanksteg om rutan har bredd och NoWrap saknas.
        let measure = |c: char| -> f32 {
            face.face()
                .and_then(|f| f.glyph_index(c).map(|g| f.glyph_hor_advance(g).unwrap_or(0) as f32 / f.units_per_em() as f32))
                .unwrap_or(0.5)
                * em
                * res.x_scale
        };
        let wrap = w > 0.0 && fmt.flags & 0x1000 == 0;
        let mut lines: Vec<String> = Vec::new();
        for para in text.split('\n') {
            let para = para.trim_end_matches('\r');
            let mut cur = String::new();
            let mut cur_w = 0.0;
            for word in para.split_inclusive(' ') {
                let ww: f32 = word.chars().map(measure).sum();
                if wrap && !cur.is_empty() && cur_w + ww - measure(' ') > w {
                    lines.push(std::mem::take(&mut cur).trim_end().to_owned());
                    cur_w = 0.0;
                }
                cur.push_str(word);
                cur_w += ww;
            }
            lines.push(cur.trim_end().to_owned());
            if lines.len() > 500 {
                break;
            }
        }
        let total_h = line_h * lines.len() as f32;
        let top = match fmt.line_align {
            1 if h > 0.0 => y + (h - total_h) / 2.0,
            2 if h > 0.0 => y + h - total_h,
            _ => y,
        };
        let color = self.paint(&brush);
        let xf = self.xf();
        let mut items = Vec::new();
        for (li, line) in lines.iter().enumerate() {
            let adv: Vec<f32> = line.chars().map(measure).collect();
            let lw: f32 = adv.iter().sum();
            let x0 = match fmt.align {
                1 if w > 0.0 => x + (w - lw) / 2.0,
                2 if w > 0.0 => x + w - lw,
                _ => x,
            };
            let base = top + li as f32 * line_h + face.win_ascent * em;
            self.line_run(&mut items, line, &adv, (x0, base), em, &font, &res, &color, &xf);
        }
        self.p.set_clips(self.st.clips.clone());
        self.p.emit_items(items);
    }

    /// En textrad som körningar (en per typsnitt) med understrykning och genomstrykning.
    #[allow(clippy::too_many_arguments)]
    fn line_run(&self, items: &mut Vec<Item>, line: &str, adv: &[f32], at: (f32, f32), em: f32, font: &PFont, res: &super::super::fonts::Resolved, paint: &Paint, xf: &Affine) {
        let fonts = self.p.fonts();
        let face = res.face.clone();
        let mut x = at.0;
        let mut glyphs: Vec<(Arc<super::super::fonts::FontFace>, u16, f32, f32, f32)> = Vec::new();
        for (c, a) in line.chars().zip(adv) {
            if !c.is_whitespace() && !c.is_control() {
                let (gf, xs) = match face.face().and_then(|f| f.glyph_index(c)) {
                    Some(_) => (face.clone(), res.x_scale),
                    None => match fonts.fallback(c, &face) {
                        Some(f) => (f, 1.0),
                        None => (face.clone(), res.x_scale),
                    },
                };
                let id = gf.face().and_then(|f| f.glyph_index(c)).map_or(0, |g| g.0);
                glyphs.push((gf, id, x, *a, xs));
            }
            x += a;
        }
        let mut i = 0;
        while i < glyphs.len() {
            let f0 = glyphs[i].0.id;
            let xs = glyphs[i].4;
            let mut placed = Vec::new();
            while i < glyphs.len() && glyphs[i].0.id == f0 {
                let g = &glyphs[i];
                placed.push(PlacedGlyph { id: g.1, x: g.2, y: at.1, advance: g.3, ch: super::super::scene::NO_CHAR, word: super::super::scene::NO_CHAR });
                i += 1;
            }
            let text = if f0 == face.id { line.trim().to_owned() } else { String::new() };
            items.push(Item::Glyphs(GlyphRun {
                font: glyphs[i - 1].0.clone(),
                size: em,
                t: *xf,
                glyphs: placed,
                paint: paint.clone(),
                outline: None,
                text,
                fake_bold: res.fake_bold,
                fake_italic: res.fake_italic,
                x_scale: xs,
            }));
        }
        for (on, off) in [(font.underline, em * 0.12), (font.strike, -em * 0.28)] {
            if on {
                let th = (em * 0.06).max(0.01);
                items.push(Item::Fill { path: rect_path(at.0, at.1 + off, x - at.0, th).transformed(xf), paint: paint.clone(), even_odd: false });
            }
        }
    }

    fn draw_driver_string(&mut self, flags: u16, r: &Rd<'_>) {
        let Some(PObj::Font(font)) = self.objs.get(&(flags as u8)).cloned() else { return self.bad() };
        let Some(brush) = self.brush_arg(flags, r.u32(0)) else { return self.bad() };
        let (opts, has_matrix) = (r.u32(4), r.u32(8) != 0);
        let n = r.u32(12) as usize;
        // Glyferna är teckenkoder bara med CmapLookup (1); glyfnummer hör till originaltypsnittet.
        if opts & 1 == 0 || opts & 2 != 0 || has_matrix || n > MAX_ITEMS || 16 + 2 * n > r.b.len() {
            return self.bad();
        }
        let pos_off = 16 + (2 * n).div_ceil(4) * 4;
        let Some(pos) = read_pts(r, pos_off, n, false) else { return self.bad() };
        let em = self.font_em(&font);
        if em <= 0.0 {
            return;
        }
        let res = self.p.fonts().resolve(&font.family, font.bold, font.italic);
        let paint = self.paint(&brush);
        let xf = self.xf();
        let mut items = Vec::new();
        for (i, &(px, py)) in pos.iter().enumerate() {
            let Some(c) = char::from_u32(r.u16(16 + 2 * i) as u32) else { continue };
            let s = c.to_string();
            let adv = res.face.face().and_then(|f| f.glyph_index(c).map(|g| f.glyph_hor_advance(g).unwrap_or(0) as f32 / f.units_per_em() as f32)).unwrap_or(0.5) * em;
            self.line_run(&mut items, &s, &[adv], (px, py), em, &PFont { underline: false, strike: false, ..font.clone() }, &res, &paint, &xf);
        }
        self.p.set_clips(self.st.clips.clone());
        self.p.emit_items(items);
    }
}

fn poly(pts: &[(f32, f32)]) -> Path {
    let mut p = Path::default();
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            p.move_to(x, y)
        } else {
            p.line_to(x, y)
        }
    }
    p
}
