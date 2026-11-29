//! Bildspelets vy: bilderna i helskärm med övergångar och animeringar, och föredragsvyn.
//!
//! Varje bild renderas i bakgrunden som lager (`anim_layers.rs`): fasta lager och ett lager per
//! animerat mål. En bildruta ritas genom att lagren läggs ut som egui-nät med tillståndet ur
//! tidslinjen (`anim.rs`: synlighet, opacitet, förskjutning, skala, vridning, avslöjningsform), och
//! övergångar (`transition.rs`) klipper och flyttar hela bilder på samma sätt. Inget renderas om medan
//! något rör sig; GPU:n blandar texturerna.
//!
//! Föredragsvyn (`Alt+F5`) visar aktuell bild, nästa klick-steg, anteckningar, klocka och förfluten tid.
//! Den öppnas i ett eget fönster när miljön har flera fönster (egui-viewport), annars växlar `Alt+F5`
//! mellan publikens vy och talarens vy i samma fönster.
//!
//! Tiden och stegningen är rena och provas i `slideshow.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::emath::GuiRounding;
use egui::{Align2, Color32, CursorIcon, FontFamily, FontId, Key, Modifiers, Painter, PointerButton, Pos2, Rect, RichText, Sense, Ui, pos2, vec2};

use super::anim::{MediaCmd, MediaShape, State, Target, Timeline};
use super::anim_layers::{self, LayerKind};
use super::media_model::Crop;
use super::media_play::{MediaHub, VideoDraw};
use super::scene::Affine;
use super::edit_ops::{self, ShapeInfo};
use super::morph;
use super::show_links::{self, Action, SlideLinks};
use super::show_screens::{self, Screen as DeskScreen};
use super::slideshow::{Blank, Frame, Playback, Screen, Show, SlideState, SlideTiming, Timer, TriggerTiming, clock_text};
use super::transition::{self, Kind, Layer, Transition};
use super::Deck;
use crate::i18n::t;
use crate::tf;

/// Högst så många bilder renderas samtidigt.
const MAX_JOBS: usize = 2;
/// Pekaren göms när musen stått still så här länge.
const HIDE_POINTER: Duration = Duration::from_secs(2);

/// Så länge en påbörjad bildnummerinmatning väntar på Enter.
const DIGITS_TIMEOUT: Duration = Duration::from_secs(4);

const DIGIT_KEYS: [(Key, char); 10] = [
    (Key::Num0, '0'),
    (Key::Num1, '1'),
    (Key::Num2, '2'),
    (Key::Num3, '3'),
    (Key::Num4, '4'),
    (Key::Num5, '5'),
    (Key::Num6, '6'),
    (Key::Num7, '7'),
    (Key::Num8, '8'),
    (Key::Num9, '9'),
];

/// Ett renderat lager som textur.
struct Tex {
    kind: LayerKind,
    tex: egui::TextureHandle,
    /// Bildpunktsrektangeln i hela bildens raster.
    px: (u32, u32, u32, u32),
    geom: super::anim::Geom,
}

/// En bild som lager, renderad i bredden `width` (höjden `height`).
struct Prepared {
    width: u32,
    height: u32,
    layers: Vec<Tex>,
}

type Done = (usize, u32, u32, Option<Vec<anim_layers::Rendered>>);

/// Två bilder renderade för morph (lager per toppnivåform) och hur formerna rör sig mellan dem.
struct MorphReady {
    width: u32,
    plan: morph::Plan,
    old: Prepared,
    new: Prepared,
}

type MorphDone = ((usize, usize), u32, u32, Option<(morph::Plan, Vec<anim_layers::Rendered>, Vec<anim_layers::Rendered>)>);

/// Allt `draw_layer` behöver om ytan lagren ritas på.
struct Canvas {
    painter: Painter,
    rect: Rect,
    /// Bildpunkter i rastret → punkter på bilden.
    kx: f32,
    ky: f32,
    /// Punkter på bilden → punkter på målet (övergångens flyttning).
    to_dst: Affine,
    clip: Option<Vec<[f32; 2]>>,
    /// Skärmpunkter per bildpunkt.
    scr: f32,
}

/// Pågående bildspel.
pub struct ShowView {
    deck: Arc<Deck>,
    play: Playback,
    timelines: Vec<Arc<Timeline>>,
    /// Ljud- och videoformerna per bild (alltid, även utan animeringar).
    media: Vec<Vec<MediaShape>>,
    /// Formerna på bilderna som klickats eller hålls över (träffprov för utlösare).
    trigger_hits: HashMap<usize, Vec<ShapeInfo>>,
    origin: Instant,
    prepared: HashMap<usize, Prepared>,
    pending: HashSet<usize>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// Morph: renderade par av bilder (gamla, nya) och pågående jobb.
    morphs: HashMap<(usize, usize), MorphReady>,
    morph_pending: HashSet<(usize, usize)>,
    morph_tx: Sender<MorphDone>,
    morph_rx: Receiver<MorphDone>,
    /// Bilder vars egen övergång är morph.
    morph_in: Vec<bool>,
    /// Bredd i bildpunkter som bilderna renderas i (den största ytan de ritas på).
    width: u32,
    /// Största ytan bilden ritats på i den här bildrutan (publikens vy och föredragsvyn).
    frame_px: u32,
    /// Föredragsvyn är på.
    presenter: bool,
    timer: Timer,
    notes: HashMap<usize, String>,
    notes_size: f32,
    pointer_moved: Instant,
    wheel: f32,
    /// Tid (s) som uppspelningen stått still i väntan på att aktuell bild ska renderas, så att en
    /// övergång eller självstartande animering inte hinner gå medan bilden är svart.
    stalled: f64,
    last_real: f64,
    /// Ljud och video (`media_play.rs`).
    hub: MediaHub,
    /// Skärmarna (tom = okänt), skärmen Kladd-fönstret låg på när bildspelet startade, valet i *Visa*-menyn och
    /// skärmen som *Byt skärm* valt (`show_screens.rs`).
    screens: Vec<DeskScreen>,
    home: usize,
    pref: Option<usize>,
    swap: Option<usize>,
    /// Skärmen föredragsvyns fönster senast placerades på.
    presenter_at: Option<usize>,
    /// Länkar och åtgärdsknappar per bild (byggs första gången bilden klickas eller hålls över).
    links: HashMap<usize, Arc<SlideLinks>>,
    /// Länkområdet som pekaren är över (bild, område), så att `hlinkHover` bara utförs när pekaren kommer in.
    hover_link: Option<(usize, usize)>,
    /// En `hlinkHover`-åtgärd har just utförts: ingen ny förrän pekaren rört sig (annars kan två bilder med
    /// knappar på samma plats skicka fram och tillbaka).
    hover_hold: bool,
    /// Siffror som skrivits för att hoppa till en bild (Enter hoppar) och när den senaste skrevs.
    digits: String,
    digits_at: Instant,
}

impl ShowView {
    /// `animate` = falskt: inga övergångar eller animeringar (bilderna visas i sitt vanliga utseende).
    pub fn new(deck: Arc<Deck>, show: Show, animate: bool) -> ShowView {
        let timelines: Vec<Arc<Timeline>> = deck
            .slides
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut tl = if animate { Timeline::of_slide(&s.root) } else { Timeline::default() };
                if !tl.triggers.is_empty() {
                    // En utlösare vars form inte går att träffa (i grupp, på layouten, saknas, utan yta)
                    // tas bort: dess mål visas som vanligt.
                    let ok: HashSet<u32> = edit_ops::shapes(&deck, i).iter().filter(|h| !h.empty_ph && h.xf.cx > 0 && h.xf.cy > 0).map(|h| h.id).collect();
                    tl.retain_triggers(|id| ok.contains(&id));
                }
                Arc::new(tl)
            })
            .collect();
        let media = deck.slides.iter().map(|s| super::anim::media_shapes(&s.root)).collect();
        let timing = timings(&deck, &timelines, animate);
        let origin = Instant::now();
        let (tx, rx) = channel();
        let (morph_tx, morph_rx) = channel();
        let morph_in = deck.slides.iter().map(|s| animate && matches!(Transition::of_slide(&s.root).kind, Kind::Morph(_))).collect();
        ShowView {
            hub: MediaHub::new(deck.clone(), animate),
            play: Playback::new(show, timing, 0.0),
            deck,
            timelines,
            media,
            trigger_hits: HashMap::new(),
            origin,
            prepared: HashMap::new(),
            pending: HashSet::new(),
            tx,
            rx,
            morphs: HashMap::new(),
            morph_pending: HashSet::new(),
            morph_tx,
            morph_rx,
            morph_in,
            width: 0,
            frame_px: 0,
            presenter: false,
            timer: Timer::new(0.0),
            notes: HashMap::new(),
            notes_size: 18.0,
            pointer_moved: Instant::now(),
            wheel: 0.0,
            stalled: 0.0,
            last_real: 0.0,
            screens: show_screens::list(),
            home: 0,
            pref: None,
            swap: None,
            presenter_at: None,
            links: HashMap::new(),
            hover_link: None,
            hover_hold: false,
            digits: String::new(),
            digits_at: Instant::now(),
        }
    }

    /// Startar med föredragsvyn (Alt+F5 i vyn, som i PowerPoint).
    pub fn with_presenter(mut self, on: bool) -> ShowView {
        self.presenter = on;
        self
    }

    /// Valet av publikens skärm i *Visa*-menyn (`None` = automatiskt).
    pub fn with_audience_pref(mut self, pref: Option<usize>) -> ShowView {
        self.pref = pref;
        self
    }

    /// Kladd-fönstret ligger vid `pos` (skrivbordets bildpunkter) när bildspelet startar: där hamnar föredragsvyn.
    pub fn set_home_at(&mut self, pos: Pos2) {
        self.home = show_screens::index_at(&self.screens, pos.x, pos.y).unwrap_or(0);
    }

    /// Skärmen publikens helskärm ska ligga på (`None` = där fönstret är).
    pub fn audience_screen(&self) -> Option<usize> {
        show_screens::audience(self.screens.len(), self.home, self.pref, self.swap, self.presenter)
    }

    /// *Byt skärm*: publiken flyttas till nästa skärm och föredragsvyn till skärmen publiken lämnade.
    pub fn swap_screens(&mut self) {
        let n = self.screens.len();
        if n >= 2 {
            self.swap = Some((self.audience_screen().unwrap_or(self.home) + 1) % n);
        }
    }

    /// Presentationens katalog: länkade mediafiler med relativ sökväg läses därifrån.
    pub fn with_media_dir(mut self, dir: Option<std::path::PathBuf>) -> ShowView {
        let hub = std::mem::replace(&mut self.hub, MediaHub::new(self.deck.clone(), false));
        self.hub = hub.with_base_dir(dir);
        self
    }

    /// Uppspelningens klocka (står still medan aktuell bild renderas).
    fn now(&self) -> f64 {
        self.real() - self.stalled
    }

    /// Väggklockan sedan bildspelet startade (föredragsvyns förflutna tid).
    fn real(&self) -> f64 {
        self.origin.elapsed().as_secs_f64()
    }

    /// Bilden som visas eller senast visades.
    pub fn slide(&self) -> usize {
        self.play.show.slide()
    }

    /// Mediakommandona (`p:cmd`) som kommit sedan sist, i ordning, för aktuell bild; se
    /// `Playback::take_media`. Läses av ljud- och videouppspelningen.
    pub fn take_media(&mut self) -> Vec<MediaCmd> {
        self.play.take_media()
    }

    #[cfg(test)]
    pub(super) fn slide_screen(&self) -> Screen {
        self.play.show.screen()
    }

    #[cfg(test)]
    pub(super) fn timelines(&self) -> &[Arc<Timeline>] {
        &self.timelines
    }

    /// Ljud- och videoformerna på bild `slide` (id = `p:cNvPr/@id`, det som `MediaCmd::shape_id` pekar på).
    #[allow(dead_code)]
    pub fn media_shapes(&self, slide: usize) -> &[MediaShape] {
        self.media.get(slide).map_or(&[], |v| v.as_slice())
    }

    /// Utlösaren under `pos` (skärmläge) när bilden ritas i `rect`: formens id. Den översta formen vinner.
    pub(super) fn trigger_at(&mut self, rect: Rect, pos: Pos2) -> Option<u32> {
        let Screen::Slide(slide) = self.play.show.screen() else { return None };
        let shapes = self.play.trigger_shapes();
        if shapes.is_empty() || rect.width() <= 0.0 || !rect.contains(pos) {
            return None;
        }
        let k = self.deck.size_pt().0 / rect.width();
        let (px, py) = ((pos.x - rect.left()) * k, (pos.y - rect.top()) * k);
        let deck = &self.deck;
        let hits = self.trigger_hits.entry(slide).or_insert_with(|| edit_ops::shapes(deck, slide));
        hits.iter().filter(|h| shapes.contains(&h.id) && h.hit(px, py, 0.0)).max_by_key(|h| h.index).map(|h| h.id)
    }

    /// Klick på bilden i `rect` vid `pos`: en utlösare spelas, annars nästa steg. Falskt = avsluta.
    #[cfg(test)]
    pub(super) fn click_slide(&mut self, rect: Rect, pos: Option<Pos2>, now: f64) -> bool {
        self.click_slide_in(None, rect, pos, now)
    }

    /// Som `click_slide`; med `ctx` får också mediaformer utan utlösare klicket.
    fn click_slide_in(&mut self, ctx: Option<&egui::Context>, rect: Rect, pos: Option<Pos2>, now: f64) -> bool {
        if let Some(id) = pos.and_then(|p| self.trigger_at(rect, p)) {
            if self.play.click_shape(id, now) {
                return true;
            }
        }
        // En mediaform utan utlösare spelas/pausas av klicket (en med utlösare har redan fått sitt kommando).
        if ctx.is_some_and(|c| self.media_click(c, rect, pos)) {
            return true;
        }
        // En länk eller åtgärdsknapp (utlösare och media går före).
        if let Some(a) = pos.and_then(|p| self.link_at(rect, p)).and_then(|(_, l)| l.click) {
            return self.run_action(a, now);
        }
        self.play.next(now, true)
    }

    /// Länkarna på bild `slide`.
    fn links_of(&mut self, slide: usize) -> Arc<SlideLinks> {
        let deck = self.deck.clone();
        self.links.entry(slide).or_insert_with(|| Arc::new(show_links::of_slide(&deck, slide))).clone()
    }

    /// Länken under `pos` (skärmläge) när bilden ritas i `rect`: (bild, område) och dess åtgärder. En form som
    /// en animering döljer går inte att klicka på.
    fn link_at(&mut self, rect: Rect, pos: Pos2) -> Option<((usize, usize), show_links::Link)> {
        let frame = self.play.frame(self.now());
        let (slide, cur) = (self.media_slide(&frame)?, frame.cur.as_ref()?);
        if rect.width() <= 0.0 || !rect.contains(pos) {
            return None;
        }
        let links = self.links_of(slide);
        let k = self.deck.size_pt().0 / rect.width();
        let (px, py) = ((pos.x - rect.left()) * k, (pos.y - rect.top()) * k);
        let tls = &self.timelines;
        let (n, area) = links.at(px, py, &|id| Self::media_opacity(tls, cur, id) > 0.0)?;
        Some(((slide, n), area.link.clone()))
    }

    #[cfg(test)]
    pub(super) fn run_action_for_test(&mut self, a: Action, now: f64) -> bool {
        self.run_action(a, now)
    }

    /// Utför en länkåtgärd. Falskt = avsluta bildspelet.
    fn run_action(&mut self, a: Action, now: f64) -> bool {
        match a {
            Action::Next => return self.play.next(now, false),
            Action::Prev => self.play.prev(now),
            Action::First => self.play.jump(now, Show::first),
            Action::Last => self.play.jump(now, Show::last),
            Action::LastViewed => {
                if let Some(s) = self.play.last_viewed() {
                    self.play.goto(now, s);
                }
            }
            Action::End => return false,
            Action::Slide(i) => self.play.goto(now, i),
            Action::Url(u) => {
                if let Err(e) = crate::platform::open(std::path::Path::new(&u)) {
                    eprintln!("Kladd: kunde inte öppna länken {u}: {e}");
                }
            }
        }
        true
    }

    /// Handen över en utlösare eller länk; en länk med `hlinkHover` utförs när pekaren kommer in. Falskt = avsluta.
    fn hover_trigger(&mut self, ctx: &egui::Context, rect: Rect, pos: Option<Pos2>) -> bool {
        let mut keep = true;
        if pos.and_then(|p| self.trigger_at(rect, p)).is_some() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let over = pos.and_then(|p| self.link_at(rect, p));
        if over.is_some() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let key = over.as_ref().map(|(k, _)| *k);
        if ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
            self.hover_hold = false;
        }
        if key != self.hover_link {
            self.hover_link = key;
            if let Some(a) = over.and_then(|(_, l)| l.hover).filter(|_| !self.hover_hold) {
                self.hover_hold = true;
                keep = self.run_action(a, self.now());
            }
        }
        if let Some(s) = self.media_slide(&self.play.frame(self.now())) {
            self.hub.hover(ctx, s, rect, self.deck.size_pt().0, pos);
        }
        keep
    }

    /// Tangenterna (från publikens fönster och föredragsvyns). Falskt = avsluta.
    pub fn keys(&mut self, ctx: &egui::Context) -> bool {
        let key = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let now = self.now();
        if key(Modifiers::NONE, Key::Escape) {
            return false;
        }
        if key(Modifiers::ALT, Key::F5) {
            self.presenter = !self.presenter;
        }
        if key(Modifiers::ALT, Key::S) {
            self.swap_screens();
        }
        // Siffror + Enter hoppar till bildnumret (som PowerPoint); en gammal inmatning glöms efter några sekunder.
        if !self.digits.is_empty() && self.digits_at.elapsed() > DIGITS_TIMEOUT {
            self.digits.clear();
        }
        for (k, d) in DIGIT_KEYS {
            if key(Modifiers::NONE, k) {
                if self.digits.len() < 5 {
                    self.digits.push(d);
                }
                self.digits_at = Instant::now();
            }
        }
        if !self.digits.is_empty() {
            if key(Modifiers::NONE, Key::Enter) {
                let n: usize = std::mem::take(&mut self.digits).parse().unwrap_or(0);
                if n >= 1 && n <= self.deck.slides.len() {
                    self.play.goto(now, n - 1);
                }
                return true;
            }
            if key(Modifiers::NONE, Key::Backspace) {
                self.digits.pop();
                return true;
            }
            // Annan navigering avbryter inmatningen.
            let nav = [Key::ArrowRight, Key::ArrowDown, Key::ArrowLeft, Key::ArrowUp, Key::PageDown, Key::PageUp, Key::Space, Key::Home, Key::End, Key::N, Key::P];
            if nav.iter().any(|k| ctx.input(|i| i.key_pressed(*k))) {
                self.digits.clear();
            }
        }
        // Skift-varianterna först: `consume_key` bryr sig inte om extra Skift.
        let prev = key(Modifiers::SHIFT, Key::Space)
            | key(Modifiers::NONE, Key::ArrowLeft)
            | key(Modifiers::NONE, Key::ArrowUp)
            | key(Modifiers::NONE, Key::PageUp)
            | key(Modifiers::NONE, Key::Backspace)
            | key(Modifiers::NONE, Key::P);
        let next = key(Modifiers::NONE, Key::ArrowRight)
            | key(Modifiers::NONE, Key::ArrowDown)
            | key(Modifiers::NONE, Key::PageDown)
            | key(Modifiers::NONE, Key::Space)
            | key(Modifiers::NONE, Key::Enter)
            | key(Modifiers::NONE, Key::N);
        if prev {
            self.play.prev(now);
        }
        if next && !self.play.next(now, false) {
            return false;
        }
        if key(Modifiers::NONE, Key::Home) {
            self.play.jump(now, Show::first);
        }
        if key(Modifiers::NONE, Key::End) {
            self.play.jump(now, Show::last);
        }
        if key(Modifiers::NONE, Key::B) || key(Modifiers::NONE, Key::Period) {
            self.play.jump(now, |s| s.toggle_blank(Blank::Black));
        }
        if key(Modifiers::NONE, Key::W) || key(Modifiers::NONE, Key::Comma) {
            self.play.jump(now, |s| s.toggle_blank(Blank::White));
        }
        true
    }

    /// Ritar bildspelet i `ui` (hela fönstret) och föredragsvyn. Falskt = avsluta.
    pub fn ui(&mut self, ui: &mut Ui) -> bool {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        let real = self.real();
        if let Screen::Slide(i) = self.play.show.screen() {
            if !self.prepared.contains_key(&i) {
                self.stalled += real - self.last_real;
            }
        }
        self.last_real = real;
        let now = self.now();
        if !self.play.tick(now) {
            return false;
        }
        let at = match self.play.show.screen() {
            Screen::Slide(i) => Some((i, self.play.show.step())),
            _ => None,
        };
        self.hub.on_position(at);
        // Mediaformerna på bilder som ritas (för `showWhenStopped` och videobilden i formens lager).
        let frame = self.play.frame(now);
        for s in [frame.cur.as_ref().map(|c| c.slide), frame.transition.as_ref().and_then(|(o, _, _)| o.as_ref().map(|o| o.slide)), self.play.show.peek_next().map(|n| n.0)].into_iter().flatten() {
            self.hub.ensure(s);
        }
        let slide = self.play.show.slide();
        for c in self.take_media() {
            self.hub.apply(&ctx, slide, c);
        }
        self.hub.update(&ctx);
        let rect = ui.max_rect();
        let mut keep = true;
        let embedded = ctx.embed_viewports();
        if self.presenter && embedded {
            keep &= self.presenter_ui(ui, rect);
        } else {
            keep &= self.audience(ui, rect);
        }
        if self.presenter && !embedded {
            let id = egui::ViewportId::from_hash_of("kladd-pptx-presenter");
            let mut builder = egui::ViewportBuilder::default().with_title(t("Föredragsvy")).with_inner_size([1100.0, 720.0]);
            // Med flera skärmar: föredragsvyn på sin skärm (och flyttas med när *Byt skärm* byter).
            let place = self.audience_screen().map(|a| show_screens::presenter(self.screens.len(), self.home, a));
            let origin = |i: usize| {
                let (s, ppp) = (self.screens[i], show_screens::units_per_point(ctx.pixels_per_point()));
                pos2(s.x as f32 / ppp + 40.0, s.y as f32 / ppp + 40.0)
            };
            if let Some(i) = place {
                if self.presenter_at.is_none() {
                    builder = builder.with_position(origin(i));
                } else if self.presenter_at != place {
                    ctx.send_viewport_cmd_to(id, egui::ViewportCommand::OuterPosition(origin(i)));
                }
                self.presenter_at = place;
            }
            ctx.show_viewport_immediate(id, builder, |ui, _| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    // Att stänga talarens fönster stänger bara föredragsvyn.
                    self.presenter = false;
                    return;
                }
                let r = ui.max_rect();
                ui.painter().rect_filled(r, 0.0, Color32::from_gray(24));
                keep &= self.presenter_ui(ui, r);
                keep &= self.keys(ui.ctx());
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            });
        }
        // Omritning: varje bildruta när något rör sig, annars till nästa automatiska övergång.
        if self.play.animating() {
            ctx.request_repaint();
        } else if let Some(d) = self.play.auto_due(self.now()) {
            ctx.request_repaint_after(Duration::from_secs_f64(d.min(3600.0)));
        }
        if self.presenter {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        self.settle_width();
        self.retain_and_dispatch(&ctx);
        keep
    }

    /// Publikens vy: hela fönstret svart med bilden anpassad till skärmen.
    fn audience(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        let ctx = ui.ctx().clone();
        let resp = ui.allocate_rect(rect, Sense::click());
        let painter = ui.painter().clone();
        painter.rect_filled(rect, 0.0, Color32::BLACK);
        let slide_rect = self.fit(rect).round_to_pixels(ctx.pixels_per_point());
        self.want_width((slide_rect.width() * ctx.pixels_per_point()).round() as u32);
        let frame = self.play.frame(self.now());
        self.paint_frame(&painter, slide_rect, rect, &frame);
        // Mus: klick framåt (på en mediaform utan utlösare: spela/paus), högerklick bakåt, hjulet bläddrar.
        let now = self.now();
        let mut keep = true;
        keep &= self.hover_trigger(&ctx, slide_rect, resp.hover_pos());
        if resp.clicked_by(PointerButton::Primary) {
            keep &= self.click_slide_in(Some(&ctx), slide_rect, resp.interact_pointer_pos(), now);
        } else if resp.clicked_by(PointerButton::Secondary) {
            self.play.prev(now);
        }
        self.wheel += ui.input(|i| i.smooth_scroll_delta.y);
        if self.wheel <= -60.0 {
            self.wheel = 0.0;
            keep &= self.play.next(now, false);
        } else if self.wheel >= 60.0 {
            self.wheel = 0.0;
            self.play.prev(now);
        }
        // Inskrivet bildnummer nere till vänster (som PowerPoint).
        if !self.digits.is_empty() {
            let pos = pos2(rect.left() + 16.0, rect.bottom() - 16.0);
            let g = painter.text(pos, Align2::LEFT_BOTTOM, &self.digits, FontId::proportional(28.0), Color32::WHITE);
            painter.rect_filled(g.expand(6.0), 6.0, Color32::from_black_alpha(160));
            painter.text(pos, Align2::LEFT_BOTTOM, &self.digits, FontId::proportional(28.0), Color32::WHITE);
            ctx.request_repaint_after(DIGITS_TIMEOUT);
        }
        // Pekaren göms när musen står still.
        if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_pressed()) {
            self.pointer_moved = Instant::now();
        }
        if self.pointer_moved.elapsed() >= HIDE_POINTER {
            ctx.set_cursor_icon(CursorIcon::None);
        } else {
            ctx.request_repaint_after(HIDE_POINTER);
        }
        keep
    }

    /// Bildens rektangel anpassad i `rect`.
    fn fit(&self, rect: Rect) -> Rect {
        let (sw, sh) = self.deck.size_pt();
        let k = (rect.width() / sw.max(1.0)).min(rect.height() / sh.max(1.0)).max(0.0);
        Rect::from_center_size(rect.center(), vec2(sw * k, sh * k))
    }

    fn want_width(&mut self, px: u32) {
        self.frame_px = self.frame_px.max(px.clamp(16, 8192));
    }

    /// Bildrutans största yta blir renderingsbredden; om först när storleken ändrats märkbart.
    fn settle_width(&mut self) {
        let px = std::mem::take(&mut self.frame_px);
        if px > 0 && (self.width == 0 || (px as f32 - self.width as f32).abs() > self.width as f32 * 0.02 + 2.0) {
            self.width = px;
        }
    }

    /// Ritar en bildruta: skärmen (bild, svart/vit, slut) med pågående övergång.
    fn paint_frame(&self, painter: &Painter, slide_rect: Rect, full: Rect, frame: &Frame) {
        match frame.screen {
            Screen::Slide(_) => {
                let Some(cur) = &frame.cur else { return };
                match &frame.transition {
                    // Morph: formerna flyttas mellan bilderna när lagren är renderade, annars en toning.
                    Some((Some(o), Kind::Morph(_), p)) if self.paint_morph(painter, slide_rect, o, cur, *p) => {}
                    Some((old, kind, p)) => {
                        let (sw, sh) = self.deck.size_pt();
                        for piece in transition::pieces(*kind, *p, sw / sh.max(1.0)) {
                            match (piece.layer, old) {
                                (Layer::New, _) => self.paint_slide(painter, slide_rect, cur, Some(&piece.poly), &piece.map, piece.alpha),
                                (Layer::Old, Some(o)) => self.paint_slide(painter, slide_rect, o, Some(&piece.poly), &piece.map, piece.alpha),
                                (Layer::Old, None) | (Layer::Black, _) | (Layer::White, _) => {
                                    let pts: Vec<Pos2> = piece.poly.iter().map(|&q| unit_to_screen(slide_rect, transition::apply(&piece.map, q))).collect();
                                    let a = (piece.alpha * 255.0) as u8;
                                    let color = if piece.layer == Layer::White { Color32::from_white_alpha(a) } else { Color32::from_black_alpha(a) };
                                    painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
                                }
                            }
                        }
                    }
                    None => {
                        self.paint_slide(painter, slide_rect, cur, None, &transition::IDENTITY, 1.0);
                        let opacity = |id: u32| Self::media_opacity(&self.timelines, cur, id);
                        self.hub.paint(painter, cur.slide, slide_rect, self.deck.size_pt().0, painter.ctx().pointer_hover_pos(), &opacity);
                    }
                }
            }
            Screen::Blank(Blank::Black) => {}
            Screen::Blank(Blank::White) => {
                painter.rect_filled(full, 0.0, Color32::WHITE);
            }
            Screen::End => {
                painter.text(
                    pos2(full.center().x, full.top() + 40.0),
                    Align2::CENTER_TOP,
                    t("Slut på bildspelet. Klicka för att avsluta."),
                    FontId::new(16.0, FontFamily::Proportional),
                    Color32::from_gray(170),
                );
            }
        }
    }

    /// Lagrets tillstånd i bildens läge: huvudsekvensen och utlösarna, stycket ovanpå formen.
    fn layer_state(&self, st: &SlideState, kind: LayerKind, geom: super::anim::Geom) -> State {
        let (tg, unit) = match kind {
            LayerKind::Static => return State::SHOWN,
            LayerKind::Target(t) => (t, None),
            LayerKind::Piece { scope, unit } => (scope, Some(unit)),
            // Resten (punkt, understrykning) följer första delen.
            LayerKind::Rest(scope) => (scope, Some(0)),
        };
        let Some(tl) = self.timelines.get(st.slide) else { return State::SHOWN };
        tl.layer_state(tg, unit, geom, st.chain.clone(), st.t, &st.trig)
    }

    /// Ritar bilden i läget `st` i `rect`, klippt till `clip` (bildens enhetskoordinater) och flyttad med
    /// `map` (enhet → enhet), med genomskinligheten `alpha`. Inget ritas förrän lagren finns (så att
    /// former med in-effekter aldrig syns för tidigt).
    fn paint_slide(&self, painter: &Painter, rect: Rect, st: &SlideState, clip: Option<&[[f32; 2]]>, map: &transition::Map, alpha: f32) {
        let Some(prep) = self.prepared.get(&st.slide) else { return };
        let cv = self.canvas(painter, rect, prep, clip, map);
        let kinds: Vec<LayerKind> = prep.layers.iter().map(|l| l.kind).collect();
        let plan = anim_layers::plan(&kinds, &|i| self.layer_state(st, prep.layers[i].kind, prep.layers[i].geom));
        for (l, state) in prep.layers.iter().zip(plan) {
            let Some(state) = state else { continue };
            self.draw_layer(&cv, st.slide, l, &state, &Affine::IDENTITY, alpha);
        }
    }

    /// Ytan en bild ritas på: klippt till `clip` (bildens enhetskoordinater) och flyttad med `map`.
    fn canvas(&self, painter: &Painter, rect: Rect, prep: &Prepared, clip: Option<&[[f32; 2]]>, map: &transition::Map) -> Canvas {
        let (sw, sh) = self.deck.size_pt();
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let s = Affine::scale(sw, sh);
        let m = Affine { a: map[0], b: map[1], c: map[2], d: map[3], e: map[4], f: map[5] };
        Canvas {
            painter,
            rect,
            kx: sw / prep.width.max(1) as f32,
            ky: sh / prep.height.max(1) as f32,
            to_dst: s.invert().unwrap_or(Affine::IDENTITY).then(&m).then(&s),
            clip: clip.map(|c| c.iter().map(|q| [q[0] * sw, q[1] * sh]).collect()),
            scr: rect.width() / sw.max(1.0),
        }
    }

    /// Ritar ett lager i tillståndet `state`; `extra` (punkter på bilden) flyttar det ytterligare (morph).
    fn draw_layer(&self, cv: &Canvas, slide: usize, l: &Tex, state: &State, extra: &Affine, alpha: f32) {
        if !state.drawn() {
            return;
        }
        // En videoform med `showWhenStopped="0"` syns bara medan videon spelas.
        let video_id = match l.kind {
            LayerKind::Target(Target { shape, para: None }) => Some(shape),
            _ => None,
        };
        if video_id.is_some_and(|id| self.hub.hidden_when_stopped(slide, id)) {
            return;
        }
        let (kx, ky, rect, scr) = (cv.kx, cv.ky, cv.rect, cv.scr);
        let (sw, sh) = self.deck.size_pt();
        let (x0, y0, w, h) = (l.px.0 as f32 * kx, l.px.1 as f32 * ky, l.px.2 as f32 * kx, l.px.3 as f32 * ky);
        let (cx, cy) = (x0 + w / 2.0, y0 + h / 2.0);
        let base = Affine::scale(w, h).then(&Affine::translate(x0, y0));
        let anim = Affine::translate(-cx, -cy)
            .then(&Affine::scale(state.sx, state.sy))
            .then(&Affine::rotate(state.rot))
            .then(&Affine::translate(cx + state.dx * sw, cy + state.dy * sh));
        let a = base.then(&anim).then(extra);
        let Some(inv) = a.invert() else { return };
        let polys = match state.reveal {
            Some((r, p)) => transition::reveal(r, p, w / h.max(0.01)),
            None => vec![vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]],
        };
        let color = Color32::from_white_alpha((state.opacity * alpha * 255.0).round().clamp(0.0, 255.0) as u8);
        let mut mesh = egui::Mesh::with_texture(l.tex.id());
        for poly in polys {
            let mut pts: Vec<[f32; 2]> = poly.iter().map(|q| { let (x, y) = a.apply(q[0], q[1]); [x, y] }).collect();
            if let Some(c) = &cv.clip {
                pts = clip_convex(&pts, c);
            }
            if pts.len() < 3 {
                continue;
            }
            let first = mesh.vertices.len() as u32;
            for p in &pts {
                let (u, v) = inv.apply(p[0], p[1]);
                let (dx, dy) = cv.to_dst.apply(p[0], p[1]);
                mesh.vertices.push(egui::epaint::Vertex { pos: pos2(rect.left() + dx * scr, rect.top() + dy * scr), uv: pos2(u, v), color });
            }
            for k in 1..pts.len() as u32 - 1 {
                mesh.add_triangle(first, first + k, first + k + 1);
            }
        }
        if !mesh.is_empty() {
            cv.painter.add(egui::Shape::mesh(mesh));
        }
        // Videons bildruta ovanpå stillbilden: samma lager, så den följer formens animering, övergångens
        // flyttning och klippning, morph och vridning, och ligger under formerna ovanför.
        if let Some(v) = video_id.and_then(|id| self.hub.video_draw(slide, id)) {
            self.draw_video(cv, &v, state, &anim, extra, alpha);
        }
    }

    /// Ritar videobilden `v` som formens rektangel (vriden och speglad som formen, beskuren som dess geometri).
    fn draw_video(&self, cv: &Canvas, v: &VideoDraw, state: &State, anim: &Affine, extra: &Affine, alpha: f32) {
        let [x, y, w, h] = v.rect;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let base = Affine::scale(w, h).then(&Affine::rotate_at(v.rot_deg, w / 2.0, h / 2.0)).then(&Affine::translate(x, y));
        let a = base.then(anim).then(extra);
        let Some(inv) = a.invert() else { return };
        let square = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let reveal = match state.reveal {
            Some((r, p)) => transition::reveal(r, p, w / h.max(0.01)),
            None => vec![square],
        };
        let crop = crop_polygon(v.crop, w, h);
        let color = Color32::from_white_alpha((state.opacity * alpha * 255.0).round().clamp(0.0, 255.0) as u8);
        let mut mesh = egui::Mesh::with_texture(v.tex);
        for poly in reveal {
            let poly = match &crop {
                Some(c) => clip_convex(&poly, c),
                None => poly,
            };
            let mut pts: Vec<[f32; 2]> = poly.iter().map(|q| { let (px, py) = a.apply(q[0], q[1]); [px, py] }).collect();
            if let Some(c) = &cv.clip {
                pts = clip_convex(&pts, c);
            }
            if pts.len() < 3 {
                continue;
            }
            let first = mesh.vertices.len() as u32;
            for p in &pts {
                let (mut u, mut vv) = inv.apply(p[0], p[1]);
                if v.flip_h {
                    u = 1.0 - u;
                }
                if v.flip_v {
                    vv = 1.0 - vv;
                }
                let (dx, dy) = cv.to_dst.apply(p[0], p[1]);
                mesh.vertices.push(egui::epaint::Vertex { pos: pos2(cv.rect.left() + dx * cv.scr, cv.rect.top() + dy * cv.scr), uv: pos2(u, vv), color });
            }
            for k in 1..pts.len() as u32 - 1 {
                mesh.add_triangle(first, first + k, first + k + 1);
            }
        }
        if !mesh.is_empty() {
            cv.painter.add(egui::Shape::mesh(mesh));
        }
    }

    /// Ritar en morph-bildruta (förloppet `p`): `false` om lagren inte är renderade än.
    fn paint_morph(&self, painter: &Painter, rect: Rect, old: &SlideState, cur: &SlideState, p: f32) -> bool {
        let Some(m) = self.morphs.get(&(old.slide, cur.slide)) else { return false };
        if m.width != self.width || m.width == 0 {
            return false;
        }
        let cv = self.canvas(painter, rect, &m.old, None, &transition::IDENTITY);
        for op in m.plan.ops(p) {
            let (prep, st) = if op.which == morph::Which::Old { (&m.old, old) } else { (&m.new, cur) };
            for l in prep.layers.iter().filter(|l| morph::belongs(l.kind, op.shape, op.part)) {
                let state = self.layer_state(st, l.kind, l.geom);
                self.draw_layer(&cv, st.slide, l, &state, &op.map, op.alpha);
            }
        }
        true
    }

    // ------------------------------------------------------------ föredragsvyn

    fn notes_of(&mut self, i: usize) -> String {
        let deck = self.deck.clone();
        self.notes.entry(i).or_insert_with(|| super::notes::notes_text(&deck, i)).clone()
    }

    /// Talarens vy i `rect`. Falskt = avsluta.
    fn presenter_ui(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        let ctx = ui.ctx().clone();
        let now = self.now();
        let painter = ui.painter().clone();
        painter.rect_filled(rect, 0.0, Color32::from_gray(24));
        let pad = 16.0;
        let text = Color32::from_gray(225);
        let dim = Color32::from_gray(150);
        let mut keep = true;
        // Överst: förfluten tid med paus/nollställ, klockan till höger.
        let top = Rect::from_min_size(rect.min + vec2(pad, pad / 2.0), vec2(rect.width() - 2.0 * pad, 40.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(top), |ui| {
            ui.horizontal_centered(|ui| {
                let real = self.real();
                let el = clock_text(self.timer.elapsed(real));
                ui.label(RichText::new(el).size(26.0).color(if self.timer.paused() { dim } else { text }).monospace());
                let pause = if self.timer.paused() { t("Fortsätt") } else { t("Pausa") };
                if ui.button(pause).clicked() {
                    self.timer.toggle_pause(real);
                }
                if ui.button(t("Nollställ")).clicked() {
                    self.timer.reset(real);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    use chrono::Timelike;
                    let n = chrono::Local::now();
                    ui.label(RichText::new(crate::i18n::clock(n.hour(), n.minute())).size(22.0).color(text));
                });
            });
        });
        // Nederst: bildnummer och knappar.
        let bottom = Rect::from_min_size(pos2(rect.left() + pad, rect.bottom() - 48.0), vec2(rect.width() - 2.0 * pad, 40.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(bottom), |ui| {
            ui.horizontal_centered(|ui| {
                let (pos, total) = self.play.show.position();
                let label = match self.play.show.screen() {
                    Screen::End => t("Slut på bildspelet").to_owned(),
                    _ => tf!("Bild {n} av {total}", n = pos + 1, total = total),
                };
                ui.label(RichText::new(label).size(16.0).color(text));
                ui.add_space(12.0);
                if ui.button(t("◀ Föregående")).clicked() {
                    self.play.prev(now);
                }
                if ui.button(t("Nästa ▶")).clicked() {
                    keep &= self.play.next(now, false);
                }
                let black = matches!(self.play.show.screen(), Screen::Blank(Blank::Black));
                if ui.selectable_label(black, t("Svart skärm")).clicked() {
                    self.play.jump(now, |s| s.toggle_blank(Blank::Black));
                }
                if self.screens.len() >= 2 && ui.button(t("Byt skärm")).on_hover_text(t("Flyttar publikens bild till nästa skärm (Alt+S)")).clicked() {
                    self.swap_screens();
                }
                if ui.button(t("Avsluta bildspelet")).clicked() {
                    keep = false;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("A+").on_hover_text(t("Större text i anteckningarna")).clicked() {
                        self.notes_size = (self.notes_size + 2.0).min(48.0);
                    }
                    if ui.button("A−").on_hover_text(t("Mindre text i anteckningarna")).clicked() {
                        self.notes_size = (self.notes_size - 2.0).max(10.0);
                    }
                    if !ctx.embed_viewports() {
                        ui.label(RichText::new(t("Alt+F5 stänger föredragsvyn")).color(dim));
                    } else {
                        ui.label(RichText::new(t("Alt+F5 visar publikens vy")).color(dim));
                    }
                });
            });
        });
        // Mitten: aktuell bild till vänster, nästa och anteckningarna till höger.
        let body = Rect::from_min_max(pos2(rect.left() + pad, top.bottom() + pad / 2.0), pos2(rect.right() - pad, bottom.top() - pad / 2.0));
        if body.width() < 50.0 || body.height() < 50.0 {
            return keep;
        }
        let left = Rect::from_min_max(body.min, pos2(body.left() + body.width() * 0.6, body.bottom()));
        let right = Rect::from_min_max(pos2(left.right() + pad, body.top()), body.max);
        let cur_rect = self.fit(Rect::from_min_max(left.min + vec2(0.0, 22.0), left.max)).round_to_pixels(ctx.pixels_per_point());
        painter.text(left.min, Align2::LEFT_TOP, t("Aktuell bild"), FontId::proportional(14.0), dim);
        painter.rect_filled(cur_rect, 0.0, Color32::BLACK);
        self.want_width((cur_rect.width() * ctx.pixels_per_point()).round() as u32);
        let frame = self.play.frame(now);
        self.paint_frame(&painter, cur_rect, cur_rect, &frame);
        let next_area = Rect::from_min_size(right.min + vec2(0.0, 22.0), vec2(right.width(), (right.height() * 0.45).max(40.0)));
        painter.text(right.min, Align2::LEFT_TOP, t("Nästa"), FontId::proportional(14.0), dim);
        let next_rect = self.fit(next_area);
        let next_rect = Rect::from_min_size(next_area.min, next_rect.size()).round_to_pixels(ctx.pixels_per_point());
        match self.play.show.peek_next() {
            Some((s, step)) => {
                painter.rect_filled(next_rect, 0.0, Color32::BLACK);
                let end = self.play_chain_end(s, step);
                let st = SlideState { slide: s, step, chain: end..end, t: f32::INFINITY, trig: Vec::new() };
                self.paint_slide(&painter, next_rect, &st, None, &transition::IDENTITY, 1.0);
            }
            None => {
                painter.rect_filled(next_rect, 0.0, Color32::BLACK);
                painter.text(next_rect.center(), Align2::CENTER_CENTER, t("Slut på bildspelet"), FontId::proportional(14.0), dim);
            }
        }
        let notes_rect = Rect::from_min_max(pos2(right.left(), next_rect.bottom() + pad), right.max);
        if notes_rect.height() > 30.0 {
            let notes = match self.play.show.screen() {
                Screen::Slide(i) => self.notes_of(i),
                _ => String::new(),
            };
            let size = self.notes_size;
            ui.scope_builder(egui::UiBuilder::new().max_rect(notes_rect), |ui| {
                ui.label(RichText::new(t("Anteckningar")).size(14.0).color(dim));
                egui::ScrollArea::vertical().id_salt("kladd-pptx-presenter-notes").auto_shrink([false, false]).show(ui, |ui| {
                    if notes.is_empty() {
                        ui.label(RichText::new(t("Inga anteckningar")).size(size).color(dim));
                    } else {
                        ui.label(RichText::new(notes).size(size).color(text));
                    }
                });
            });
        }
        // Klick på aktuell bild går framåt.
        let resp = ui.interact(cur_rect, ui.scope_id().with("kladd-pptx-presenter-cur"), Sense::click());
        keep &= self.hover_trigger(&ctx, cur_rect, resp.hover_pos());
        if resp.clicked() {
            keep &= self.click_slide_in(Some(&ctx), cur_rect, resp.interact_pointer_pos(), now);
        }
        keep
    }

    /// Bilden vars media får ritas och klickas på: aktuell bild när ingen övergång pågår.
    fn media_slide(&self, frame: &Frame) -> Option<usize> {
        match (&frame.screen, &frame.transition) {
            (Screen::Slide(i), None) => Some(*i),
            _ => None,
        }
    }

    /// Formens genomskinlighet ur animeringarna (0 = dold före sin in-effekt eller efter sin ut-effekt).
    fn media_opacity(timelines: &[Arc<Timeline>], st: &SlideState, shape: u32) -> f32 {
        let Some(tl) = timelines.get(st.slide) else { return 1.0 };
        let tg = Target { shape, para: None };
        if !tl.targets().contains(&tg) {
            return 1.0;
        }
        let s = tl.layer_state(tg, None, super::anim::Geom { cx: 0.5, cy: 0.5, w: 1.0, h: 1.0 }, st.chain.clone(), st.t, &st.trig);
        if s.drawn() { s.opacity } else { 0.0 }
    }

    /// Klick på en mediaform (spela/paus, tidslinje). Sant = klicket är förbrukat.
    fn media_click(&mut self, ctx: &egui::Context, rect: Rect, pos: Option<Pos2>) -> bool {
        let frame = self.play.frame(self.now());
        let (Some(s), Some(p), Some(cur)) = (self.media_slide(&frame), pos, frame.cur.as_ref()) else { return false };
        let sw = self.deck.size_pt().0;
        let tls = &self.timelines;
        let opacity = |id: u32| Self::media_opacity(tls, cur, id);
        let hub = &mut self.hub;
        hub.click(ctx, s, rect, sw, p, &opacity)
    }

    /// Antal klara animeringsgrupper efter `step` klick på bild `slide`.
    fn play_chain_end(&self, slide: usize, step: usize) -> usize {
        self.timelines.get(slide).map_or(0, |t| t.groups_at_step(step))
    }

    // ------------------------------------------------------------ rendering

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok((slide, width, height, layers)) = self.rx.try_recv() {
            self.pending.remove(&slide);
            let layers = layers.unwrap_or_else(|| {
                // En trasig bild får inte fälla appen: vit bild.
                vec![anim_layers::Rendered { kind: LayerKind::Static, px: (0, 0, 1, 1), rgba: vec![255; 4], geom: super::anim::Geom { cx: 0.5, cy: 0.5, w: 1.0, h: 1.0 } }]
            });
            let (w, h) = if layers.len() == 1 && layers[0].px == (0, 0, 1, 1) { (1, 1) } else { (width, height) };
            let layers = layers
                .into_iter()
                .enumerate()
                .map(|(n, r)| {
                    let image = egui::ColorImage::from_rgba_premultiplied([r.px.2 as usize, r.px.3 as usize], &r.rgba);
                    let tex = ctx.load_texture(format!("pptx-show-{slide}-{n}"), image, egui::TextureOptions::LINEAR);
                    Tex { kind: r.kind, tex, px: r.px, geom: r.geom }
                })
                .collect();
            self.prepared.insert(slide, Prepared { width: w, height: h, layers });
        }
        while let Ok((key, width, height, ready)) = self.morph_rx.try_recv() {
            self.morph_pending.remove(&key);
            // Ett misslyckat jobb ger ingen morph (toningen ritas).
            let Some((plan, old, new)) = ready else { continue };
            let load = |tag: &str, layers: Vec<anim_layers::Rendered>| Prepared {
                width,
                height,
                layers: layers
                    .into_iter()
                    .enumerate()
                    .map(|(n, r)| {
                        let image = egui::ColorImage::from_rgba_premultiplied([r.px.2 as usize, r.px.3 as usize], &r.rgba);
                        let tex = ctx.load_texture(format!("pptx-morph-{}-{}-{tag}-{n}", key.0, key.1), image, egui::TextureOptions::LINEAR);
                        Tex { kind: r.kind, tex, px: r.px, geom: r.geom }
                    })
                    .collect(),
            };
            self.morphs.insert(key, MorphReady { width, plan, old: load("a", old), new: load("b", new) });
        }
    }

    /// Lagermålen för bild `i`: de animerade och videoformerna (som får eget lager så att videobilden hamnar i
    /// formens ritordning och följer dess animering).
    fn layer_targets(&self, i: usize) -> Vec<Target> {
        let mut v = self.timelines.get(i).map(|t| t.targets()).unwrap_or_default();
        v.extend(self.media.get(i).into_iter().flatten().filter(|m| m.video).map(|m| Target { shape: m.id, para: None }));
        v.sort();
        v.dedup();
        v
    }

    /// Släpper bilder som inte behövs och startar renderingar av de som saknas (aktuell bild först).
    fn retain_and_dispatch(&mut self, ctx: &egui::Context) {
        let frame = self.play.frame(self.now());
        let mut need: Vec<usize> = Vec::new();
        if let Screen::Slide(i) = frame.screen {
            need.push(i);
        }
        if let Some((Some(o), _, _)) = &frame.transition {
            need.push(o.slide);
        }
        if let Some((n, _)) = self.play.show.peek_next() {
            need.push(n);
        }
        need.push(self.play.show.slide());
        self.prepared.retain(|k, _| need.contains(k));
        // Morph: paret pågående övergång, och paret till nästa bild om den morphar.
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        if let (Some((Some(o), Kind::Morph(_), _)), Some(c)) = (&frame.transition, &frame.cur) {
            pairs.push((o.slide, c.slide));
        }
        if let Some((n, _)) = self.play.show.peek_next() {
            if self.morph_in.get(n).copied().unwrap_or(false) {
                pairs.push((self.play.show.slide(), n));
            }
        }
        self.morphs.retain(|k, _| pairs.contains(k));
        if self.width == 0 {
            return;
        }
        for key in pairs {
            let fresh = self.morphs.get(&key).is_some_and(|m| m.width == self.width);
            if fresh || self.morph_pending.len() >= 1 || self.morph_pending.contains(&key) {
                continue;
            }
            self.morph_pending.insert(key);
            let deck = self.deck.clone();
            let (to, tn) = (self.layer_targets(key.0), self.layer_targets(key.1));
            let by = match deck.slides.get(key.1).map(|s| Transition::of_slide(&s.root).kind) {
                Some(Kind::Morph(by)) => by,
                _ => transition::MorphBy::Object,
            };
            let tx = self.morph_tx.clone();
            let ctx = ctx.clone();
            let (sw, sh) = deck.size_pt();
            let width = self.width;
            let height = ((width as f32) * sh / sw.max(1.0)).round().clamp(1.0, 8192.0) as u32;
            let _ = std::thread::Builder::new().name("pptx-morph".into()).stack_size(8 << 20).spawn(move || {
                let ready = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    morph::build_pair(&deck, (key.0, &to), (key.1, &tn), by, width, height)
                }))
                .ok();
                let _ = tx.send((key, width, height, ready));
                ctx.request_repaint();
            });
        }
        for i in need {
            if self.pending.len() >= MAX_JOBS {
                break;
            }
            let fresh = self.prepared.get(&i).is_some_and(|p| p.width == self.width || p.width == 1);
            if fresh || self.pending.contains(&i) {
                continue;
            }
            self.pending.insert(i);
            let deck = self.deck.clone();
            let tl = self.timelines.get(i).cloned().unwrap_or_default();
            let targets = self.layer_targets(i);
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            let (sw, sh) = deck.size_pt();
            let width = self.width;
            let height = ((width as f32) * sh / sw.max(1.0)).round().clamp(1.0, 8192.0) as u32;
            let _ = std::thread::Builder::new().name("pptx-bildspel".into()).stack_size(8 << 20).spawn(move || {
                let layers = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let scene = super::render::slide_scene(&deck, i);
                    let split = anim_layers::split_units(&scene, &targets, &tl.unit_scopes());
                    anim_layers::render(&scene, &split, width, height)
                }))
                .ok();
                let _ = tx.send((i, width, height, layers));
                ctx.request_repaint();
            });
        }
    }
}

/// Uppspelningens tider per bild ur tidslinjerna och övergångarna. Utan animeringar (`animate` falskt)
/// byts bilderna direkt, men automatisk övergång efter tid gäller ändå (som PowerPoints "visa utan
/// animering").
pub fn timings(deck: &Deck, timelines: &[Arc<Timeline>], animate: bool) -> Vec<SlideTiming> {
    deck.slides
        .iter()
        .zip(timelines)
        .map(|(s, tl)| {
            let parsed = Transition::of_slide(&s.root);
            let transition = if animate { parsed } else { Transition { adv_after: parsed.adv_after, ..Transition::default() } };
            let chains = (0..=tl.clicks()).map(|k| (tl.chain(k), tl.chain_dur(k))).collect();
            let cmds = (0..=tl.clicks()).map(|k| tl.chain_cmds(k)).collect();
            let triggers = tl.triggers.iter().map(|t| TriggerTiming { shape: t.shape, dur: t.dur(), cmds: t.cmds() }).collect();
            SlideTiming { chains, transition, cmds, triggers }
        })
        .collect()
}

/// Formens kontur som konvex månghörning i enhetskvadraten (för att beskära videon som formen); `None` = hela
/// rektangeln. `w` och `h` är formens mått i punkter (rundade hörn är cirklar, inte ellipser).
fn crop_polygon(crop: Crop, w: f32, h: f32) -> Option<Vec<[f32; 2]>> {
    const N: usize = 10;
    match crop {
        Crop::Rect => None,
        Crop::Ellipse => Some((0..64).map(|i| { let t = i as f32 / 64.0 * std::f32::consts::TAU; [0.5 + 0.5 * t.cos(), 0.5 + 0.5 * t.sin()] }).collect()),
        Crop::RoundRect(adj) => {
            let r = adj * w.min(h);
            let (rx, ry) = ((r / w).clamp(0.0, 0.5), (r / h).clamp(0.0, 0.5));
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            // Hörnens medelpunkter medurs från övre vänstra.
            let corners = [([rx, ry], 180.0f32), ([1.0 - rx, ry], 270.0), ([1.0 - rx, 1.0 - ry], 0.0), ([rx, 1.0 - ry], 90.0)];
            let mut out = Vec::new();
            for (c, start) in corners {
                for i in 0..=N {
                    let t = (start + 90.0 * i as f32 / N as f32).to_radians();
                    out.push([c[0] + rx * t.cos(), c[1] + ry * t.sin()]);
                }
            }
            Some(out)
        }
    }
}

fn unit_to_screen(rect: Rect, q: [f32; 2]) -> Pos2 {
    pos2(rect.left() + q[0] * rect.width(), rect.top() + q[1] * rect.height())
}

/// Klipper den konvexa polygonen `subject` med den konvexa polygonen `clip` (Sutherland–Hodgman).
pub fn clip_convex(subject: &[[f32; 2]], clip: &[[f32; 2]]) -> Vec<[f32; 2]> {
    if clip.len() < 3 {
        return Vec::new();
    }
    // Orientering: positiv yta = medurs i y nedåt.
    let area: f32 = (0..clip.len()).map(|i| { let (a, b) = (clip[i], clip[(i + 1) % clip.len()]); a[0] * b[1] - b[0] * a[1] }).sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut out = subject.to_vec();
    for i in 0..clip.len() {
        if out.is_empty() {
            break;
        }
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        let side = |p: &[f32; 2]| sign * ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]));
        let input = std::mem::take(&mut out);
        for k in 0..input.len() {
            let cur = input[k];
            let prev = input[(k + input.len() - 1) % input.len()];
            let (sc, sp) = (side(&cur), side(&prev));
            if (sc >= 0.0) != (sp >= 0.0) {
                let t = sp / (sp - sc);
                out.push([prev[0] + (cur[0] - prev[0]) * t, prev[1] + (cur[1] - prev[1]) * t]);
            }
            if sc >= 0.0 {
                out.push(cur);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn konvex_klippning_åt_båda_hållen() {
        let sq = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        let tri = vec![[1.0, -1.0], [3.0, 1.0], [1.0, 3.0]];
        let a = |p: &[[f32; 2]]| (0..p.len()).map(|i| { let (x, y) = (p[i], p[(i + 1) % p.len()]); x[0] * y[1] - y[0] * x[1] }).sum::<f32>().abs() / 2.0;
        let c1 = clip_convex(&sq, &tri);
        let rev: Vec<[f32; 2]> = tri.iter().rev().copied().collect();
        let c2 = clip_convex(&sq, &rev);
        assert!((a(&c1) - a(&c2)).abs() < 1e-5);
        assert!((a(&c1) - 2.0).abs() < 1e-5, "{}", a(&c1));
        assert!(clip_convex(&sq, &[[5.0, 5.0], [6.0, 5.0], [6.0, 6.0]]).is_empty());
    }
}
