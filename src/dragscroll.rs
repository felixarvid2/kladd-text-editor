//! Rullning när man markerar text genom att dra mot kanten av rutan (som i andra redigerare):
//! nära kanten rullar det långsamt, och ju längre utanför kanten pekaren är, desto fortare.

use egui::{PointerButton, Response, Ui, vec2};

/// Avstånd från kanten (punkter) där rullningen börjar.
const EDGE: f32 = 24.0;
/// Fart i punkter per sekund precis vid kanten.
const BASE: f32 = 250.0;
/// Extra fart per punkt pekaren är förbi kanten.
const PER_PX: f32 = 25.0;
const MAX: f32 = 6000.0;

/// Hur fort det ska rulla längs en axel (negativt = mot början). `lo`/`hi` är rutans kanter.
pub fn speed(p: f32, lo: f32, hi: f32) -> f32 {
    // En ruta som är för smal för två kantzoner rullar bara utanför kanterna.
    let edge = EDGE.min((hi - lo) / 4.0).max(0.0);
    let v = |d: f32| (BASE + d * PER_PX).min(MAX);
    if p < lo + edge {
        -v(lo + edge - p)
    } else if p > hi - edge {
        v(p - (hi - edge))
    } else {
        0.0
    }
}

/// Anropas efter textrutan med dess svar, i den `Ui` som ligger i rullningsytan. Rullar så länge
/// man drar en markering med vänster knapp och pekaren är nära eller utanför kanten.
pub fn autoscroll(ui: &Ui, resp: &Response) {
    if !resp.dragged_by(PointerButton::Primary) {
        return;
    }
    let Some(pos) = ui.ctx().pointer_latest_pos() else { return };
    let clip = ui.clip_rect();
    let (vx, vy) = (speed(pos.x, clip.left(), clip.right()), speed(pos.y, clip.top(), clip.bottom()));
    if vx == 0.0 && vy == 0.0 {
        return;
    }
    let dt = ui.input(|i| i.stable_dt).clamp(1.0 / 240.0, 0.05);
    // `scroll_with_delta` flyttar innehållet: positivt värde visar det som ligger ovanför.
    ui.scroll_with_delta(vec2(-vx * dt, -vy * dt));
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rullar_bara_nara_eller_utanfor_kanten() {
        assert_eq!(speed(300.0, 0.0, 600.0), 0.0);
        assert!(speed(590.0, 0.0, 600.0) > 0.0);
        assert!(speed(5.0, 0.0, 600.0) < 0.0);
        // Längre ut går fortare, men aldrig över taket.
        assert!(speed(700.0, 0.0, 600.0) > speed(610.0, 0.0, 600.0));
        assert_eq!(speed(10_000.0, 0.0, 600.0), MAX);
        assert_eq!(speed(-10_000.0, 0.0, 600.0), -MAX);
    }

    #[test]
    fn smal_ruta_rullar_inte_i_mitten() {
        assert_eq!(speed(20.0, 0.0, 40.0), 0.0);
        assert!(speed(41.0, 0.0, 40.0) > 0.0);
    }
}
