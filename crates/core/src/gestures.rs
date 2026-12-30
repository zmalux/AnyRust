//! Interpreta toques de um celular que controla outro aparelho.
//!
//! Três modos:
//! - [`Mode::Trackpad`]: a tela vira um trackpad e o cursor anda junto com o
//!   dedo. É o melhor para acertar alvos pequenos de um PC.
//! - [`Mode::Touch`]: o clique sai onde o dedo toca.
//! - [`Mode::Phone`]: do outro lado também há um celular, então o toque passa
//!   direto, com toque longo e tudo.
//!
//! Nos três, dois dedos em pinça ampliam a imagem só do lado de cá.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use crate::protocol::Button;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn v2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl std::ops::Add for Vec2 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        v2(self.x + o.x, self.y + o.y)
    }
}
impl std::ops::Sub for Vec2 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        v2(self.x - o.x, self.y - o.y)
    }
}
impl std::ops::Mul<f32> for Vec2 {
    type Output = Self;
    fn mul(self, k: f32) -> Self {
        v2(self.x * k, self.y * k)
    }
}
impl Vec2 {
    pub fn len(self) -> f32 {
        self.x.hypot(self.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Trackpad,
    Touch,
    Phone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Move,
    End,
    Cancel,
}

/// Posições de 0 a 1 na tela remota.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Move(Vec2),
    Button(Button, bool, Vec2),
    Scroll { dx: f32, dy: f32 },
}

/// Quanto o dedo pode tremer e ainda contar como parado, em pontos.
const SLOP: f32 = 9.0;
const TAP_MAX: Duration = Duration::from_millis(250);
const HOLD: Duration = Duration::from_millis(380);
/// Espera curta para ver se vem um segundo dedo antes de tocar no celular
/// remoto. Sem isso, uma pinça viraria um toque do outro lado.
const PHONE_WAIT: Duration = Duration::from_millis(60);
const MAX_ZOOM: f32 = 8.0;

struct Finger {
    start: Vec2,
    pos: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Idle,
    /// Um dedo na tela, ainda sem saber o que ele quer.
    Undecided,
    /// Um dedo movendo o cursor.
    Moving,
    /// Botão esquerdo pressionado; o dedo arrasta.
    Dragging,
    /// Vários dedos, ainda sem decidir entre rolar, ampliar ou tocar.
    Multi,
    Scrolling,
    Zooming,
    /// Espera todos os dedos saírem.
    Spent,
}

pub struct Gestures {
    pub mode: Mode,
    pub cursor: Vec2,
    pub zoom: f32,
    /// Ponto da imagem (0 a 1) no centro da área visível.
    center: Vec2,
    viewport: Vec2,
    image: Vec2,
    fingers: BTreeMap<u64, Finger>,
    state: State,
    since: Instant,
    last_move: Instant,
    max_fingers: usize,
    pinch: Option<(f32, Vec2)>,
}

impl Gestures {
    pub fn new(mode: Mode, now: Instant) -> Self {
        Self {
            mode,
            cursor: v2(0.5, 0.5),
            zoom: 1.0,
            center: v2(0.5, 0.5),
            viewport: v2(1.0, 1.0),
            image: v2(1.0, 1.0),
            fingers: BTreeMap::new(),
            state: State::Idle,
            since: now,
            last_move: now,
            max_fingers: 0,
            pinch: None,
        }
    }

    /// Tamanho da área na tela (pontos) e da imagem remota (pixels).
    pub fn set_layout(&mut self, viewport: Vec2, image: Vec2) {
        self.viewport = v2(viewport.x.max(1.0), viewport.y.max(1.0));
        self.image = v2(image.x.max(1.0), image.y.max(1.0));
        self.clamp_center();
    }

    pub fn reset_zoom(&mut self) {
        self.zoom = 1.0;
        self.clamp_center();
    }

    /// Tamanho da imagem na tela, em pontos.
    fn shown(&self) -> Vec2 {
        let fit = (self.viewport.x / self.image.x).min(self.viewport.y / self.image.y);
        self.image * (fit * self.zoom)
    }

    /// Canto superior esquerdo e tamanho da imagem, em pontos.
    pub fn image_rect(&self) -> (Vec2, Vec2) {
        let s = self.shown();
        let origin = self.viewport * 0.5 - v2(self.center.x * s.x, self.center.y * s.y);
        (origin, s)
    }

    pub fn to_remote(&self, p: Vec2) -> Vec2 {
        let (o, s) = self.image_rect();
        v2(
            ((p.x - o.x) / s.x).clamp(0.0, 1.0),
            ((p.y - o.y) / s.y).clamp(0.0, 1.0),
        )
    }

    pub fn to_local(&self, r: Vec2) -> Vec2 {
        let (o, s) = self.image_rect();
        v2(o.x + r.x * s.x, o.y + r.y * s.y)
    }

    fn clamp_center(&mut self) {
        let s = self.shown();
        let axis = |c: f32, shown: f32, view: f32| {
            let half = view / 2.0 / shown;
            if half >= 0.5 {
                0.5
            } else {
                c.clamp(half, 1.0 - half)
            }
        };
        self.center = v2(
            axis(self.center.x, s.x, self.viewport.x),
            axis(self.center.y, s.y, self.viewport.y),
        );
    }

    /// Com a imagem ampliada, a vista acompanha o cursor.
    fn follow_cursor(&mut self) {
        let s = self.shown();
        let axis = |c: f32, cur: f32, shown: f32, view: f32| {
            let reach = view * 0.32 / shown;
            c.clamp(cur - reach, cur + reach)
        };
        self.center = v2(
            axis(self.center.x, self.cursor.x, s.x, self.viewport.x),
            axis(self.center.y, self.cursor.y, s.y, self.viewport.y),
        );
        self.clamp_center();
    }

    fn centroid(&self) -> Vec2 {
        let n = self.fingers.len().max(1) as f32;
        self.fingers
            .values()
            .fold(Vec2::default(), |a, f| a + f.pos)
            * (1.0 / n)
    }

    fn spread(&self) -> f32 {
        let c = self.centroid();
        self.fingers
            .values()
            .map(|f| (f.pos - c).len())
            .sum::<f32>()
            / self.fingers.len().max(1) as f32
            * 2.0
    }

    pub fn touch(&mut self, id: u64, phase: Phase, pos: Vec2, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        match phase {
            Phase::Start => self.start(id, pos, now, &mut out),
            Phase::Move => self.moved(id, pos, now, &mut out),
            Phase::End => self.end(id, pos, now, &mut out),
            Phase::Cancel => {
                self.release(&mut out);
                self.fingers.clear();
                self.state = State::Idle;
            }
        }
        out
    }

    fn release(&mut self, out: &mut Vec<Action>) {
        if self.state == State::Dragging {
            out.push(Action::Button(Button::Left, false, self.cursor));
        }
    }

    fn start(&mut self, id: u64, pos: Vec2, now: Instant, out: &mut Vec<Action>) {
        self.fingers.insert(id, Finger { start: pos, pos });
        self.max_fingers = self.max_fingers.max(self.fingers.len());
        match (self.fingers.len(), self.state) {
            (1, _) => {
                self.state = State::Undecided;
                self.since = now;
                self.last_move = now;
                self.max_fingers = 1;
                if self.mode != Mode::Trackpad {
                    self.cursor = self.to_remote(pos);
                }
            }
            (_, State::Spent) => {}
            _ => {
                self.release(out);
                self.state = State::Multi;
                self.pinch = Some((self.spread(), self.centroid()));
                for f in self.fingers.values_mut() {
                    f.start = f.pos;
                }
            }
        }
    }

    fn press(&mut self, out: &mut Vec<Action>) {
        out.push(Action::Button(Button::Left, true, self.cursor));
        self.state = State::Dragging;
    }

    fn moved(&mut self, id: u64, pos: Vec2, now: Instant, out: &mut Vec<Action>) {
        let Some(f) = self.fingers.get_mut(&id) else {
            return;
        };
        let delta = pos - f.pos;
        f.pos = pos;
        let far = (pos - f.start).len() > SLOP;
        if self.state == State::Undecided && far {
            if self.mode == Mode::Trackpad {
                self.state = State::Moving;
            } else {
                // Toque direto: arrastar o dedo arrasta de verdade.
                self.press(out);
            }
        }
        match self.state {
            State::Moving | State::Dragging => {
                if self.mode == Mode::Trackpad {
                    let dt = now.duration_since(self.last_move).as_secs_f32().max(0.004);
                    // Devagar é preciso; rápido atravessa a tela.
                    let speed = delta.len() / dt;
                    let gain = 1.0 + (speed / 700.0).min(2.0);
                    let s = self.shown();
                    self.cursor = v2(
                        (self.cursor.x + delta.x * gain / s.x).clamp(0.0, 1.0),
                        (self.cursor.y + delta.y * gain / s.y).clamp(0.0, 1.0),
                    );
                    self.follow_cursor();
                } else {
                    self.cursor = self.to_remote(pos);
                }
                out.push(Action::Move(self.cursor));
            }
            State::Multi | State::Scrolling | State::Zooming => self.multi(out),
            _ => {}
        }
        self.last_move = now;
    }

    fn multi(&mut self, out: &mut Vec<Action>) {
        let (spread, c) = (self.spread(), self.centroid());
        let Some((spread0, c0)) = self.pinch else {
            return;
        };
        if self.state == State::Multi {
            let (opened, travelled) = ((spread - spread0).abs(), (c - c0).len());
            if opened > SLOP * 1.5 && opened > travelled {
                self.state = State::Zooming;
            } else if travelled > SLOP {
                // Ampliado num toque direto, dois dedos passeiam pela imagem.
                self.state = if self.mode != Mode::Trackpad && self.zoom > 1.01 {
                    State::Zooming
                } else {
                    State::Scrolling
                };
            } else {
                return;
            }
        }
        if self.state == State::Zooming {
            let anchor = {
                let (o, s) = self.image_rect();
                v2((c0.x - o.x) / s.x, (c0.y - o.y) / s.y)
            };
            if spread0 > 1.0 {
                self.zoom = (self.zoom * spread / spread0).clamp(1.0, MAX_ZOOM);
            }
            // O ponto entre os dedos continua entre os dedos.
            let s = self.shown();
            self.center = v2(
                anchor.x + (self.viewport.x * 0.5 - c.x) / s.x,
                anchor.y + (self.viewport.y * 0.5 - c.y) / s.y,
            );
            self.clamp_center();
        } else {
            let d = c - c0;
            out.push(Action::Scroll { dx: d.x, dy: d.y });
        }
        self.pinch = Some((spread, c));
    }

    fn end(&mut self, id: u64, pos: Vec2, now: Instant, out: &mut Vec<Action>) {
        if self.fingers.remove(&id).is_none() {
            return;
        }
        let quick = now.duration_since(self.since) < TAP_MAX;
        match self.state {
            State::Dragging => {
                if self.mode != Mode::Trackpad {
                    self.cursor = self.to_remote(pos);
                }
                self.release(out);
                self.state = State::Spent;
            }
            State::Undecided => {
                self.click(Button::Left, out);
                self.state = State::Spent;
            }
            State::Multi if self.fingers.is_empty() || quick => {
                if quick && self.mode != Mode::Phone {
                    let b = if self.max_fingers >= 3 {
                        Button::Middle
                    } else {
                        Button::Right
                    };
                    self.click(b, out);
                }
                self.state = State::Spent;
            }
            // Tirar um dedo no fim de uma pinça não pode mover o cursor.
            State::Multi | State::Scrolling | State::Zooming => self.state = State::Spent,
            _ => {}
        }
        if self.fingers.is_empty() {
            self.state = State::Idle;
        }
    }

    fn click(&self, b: Button, out: &mut Vec<Action>) {
        out.push(Action::Button(b, true, self.cursor));
        out.push(Action::Button(b, false, self.cursor));
    }

    /// Trata o que depende só do tempo. Chame enquanto houver dedo na tela.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if self.state != State::Undecided {
            return out;
        }
        let held = now.duration_since(self.since);
        match self.mode {
            // Segurar e arrastar: seleciona texto, move janelas.
            Mode::Trackpad if held >= HOLD => self.press(&mut out),
            Mode::Touch if held >= HOLD => {
                self.click(Button::Right, &mut out);
                self.state = State::Spent;
            }
            Mode::Phone if held >= PHONE_WAIT => self.press(&mut out),
            _ => {}
        }
        out
    }

    pub fn is_active(&self) -> bool {
        !self.fingers.is_empty()
    }

    pub fn is_dragging(&self) -> bool {
        self.state == State::Dragging
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        g: Gestures,
        now: Instant,
    }

    impl T {
        fn new(mode: Mode) -> Self {
            let now = Instant::now();
            let mut g = Gestures::new(mode, now);
            g.set_layout(v2(400.0, 800.0), v2(1920.0, 1080.0));
            Self { g, now }
        }
        fn at(&mut self, ms: u64) -> &mut Self {
            self.now += Duration::from_millis(ms);
            self
        }
        fn down(&mut self, id: u64, x: f32, y: f32) -> Vec<Action> {
            self.g.touch(id, Phase::Start, v2(x, y), self.now)
        }
        fn mv(&mut self, id: u64, x: f32, y: f32) -> Vec<Action> {
            self.g.touch(id, Phase::Move, v2(x, y), self.now)
        }
        fn up(&mut self, id: u64, x: f32, y: f32) -> Vec<Action> {
            self.g.touch(id, Phase::End, v2(x, y), self.now)
        }
        fn tick(&mut self) -> Vec<Action> {
            self.g.tick(self.now)
        }
    }

    fn click(b: Button, p: Vec2) -> Vec<Action> {
        vec![Action::Button(b, true, p), Action::Button(b, false, p)]
    }

    #[test]
    fn trackpad_tap_clicks_at_the_cursor_not_at_the_finger() {
        let mut t = T::new(Mode::Trackpad);
        assert!(t.down(1, 10.0, 10.0).is_empty());
        assert_eq!(
            t.at(80).up(1, 12.0, 11.0),
            click(Button::Left, v2(0.5, 0.5))
        );
    }

    #[test]
    fn trackpad_moves_relative_and_faster_when_flicked() {
        let run = |ms| {
            let mut t = T::new(Mode::Trackpad);
            t.down(1, 100.0, 100.0);
            for i in 1..=10 {
                t.at(ms).mv(1, 100.0 + i as f32 * 10.0, 100.0);
            }
            assert!(t.at(5).up(1, 200.0, 100.0).is_empty(), "mover não clica");
            t.g.cursor.x
        };
        let (slow, fast) = (run(100), run(8));
        assert!(slow > 0.6 && fast > slow + 0.1, "{slow} {fast}");
    }

    #[test]
    fn trackpad_hold_then_move_drags() {
        let mut t = T::new(Mode::Trackpad);
        t.down(1, 100.0, 100.0);
        assert!(t.at(100).tick().is_empty());
        assert_eq!(
            t.at(300).tick(),
            [Action::Button(Button::Left, true, v2(0.5, 0.5))]
        );
        assert!(matches!(t.at(20).mv(1, 150.0, 100.0)[..], [Action::Move(p)] if p.x > 0.5));
        assert!(matches!(
            t.at(20).up(1, 150.0, 100.0)[..],
            [Action::Button(Button::Left, false, p)] if p.x > 0.5
        ));
    }

    #[test]
    fn two_finger_tap_is_right_click_and_three_is_middle() {
        let mut t = T::new(Mode::Trackpad);
        t.down(1, 100.0, 100.0);
        t.at(10).down(2, 160.0, 100.0);
        let c = v2(0.5, 0.5);
        assert_eq!(t.at(60).up(1, 100.0, 100.0), click(Button::Right, c));
        assert!(t.at(5).up(2, 160.0, 100.0).is_empty());

        t.at(500).down(1, 100.0, 100.0);
        t.down(2, 160.0, 100.0);
        t.down(3, 220.0, 100.0);
        assert_eq!(t.at(60).up(2, 160.0, 100.0), click(Button::Middle, c));
        t.up(1, 0.0, 0.0);
        t.up(3, 0.0, 0.0);
        assert!(!t.g.is_active());
    }

    #[test]
    fn two_fingers_scroll_without_zooming_or_clicking() {
        let mut t = T::new(Mode::Trackpad);
        t.down(1, 100.0, 300.0);
        t.down(2, 160.0, 300.0);
        let mut total = 0.0;
        for i in 1..=10 {
            let y = 300.0 - i as f32 * 8.0;
            for id in [1, 2] {
                let x = 40.0 + 60.0 * id as f32;
                for a in t.at(8).mv(id, x, y) {
                    let Action::Scroll { dy, .. } = a else {
                        panic!("{a:?}")
                    };
                    total += dy;
                }
            }
        }
        assert!(total < -60.0, "{total}");
        assert_eq!(t.g.zoom, 1.0);
        assert!(t.at(300).up(1, 0.0, 0.0).is_empty());
        assert!(t.mv(2, 300.0, 300.0).is_empty(), "dedo que sobrou não age");
        assert!(t.up(2, 0.0, 0.0).is_empty());
    }

    #[test]
    fn pinch_zooms_around_the_fingers_and_sends_nothing() {
        let mut t = T::new(Mode::Touch);
        t.down(1, 180.0, 400.0);
        t.down(2, 220.0, 400.0);
        let before = t.g.to_remote(v2(200.0, 400.0));
        for i in 1..=10 {
            let d = i as f32 * 8.0;
            assert!(t.at(8).mv(1, 180.0 - d, 400.0).is_empty());
            assert!(t.mv(2, 220.0 + d, 400.0).is_empty());
        }
        assert!(t.g.zoom > 3.0, "{}", t.g.zoom);
        let after = t.g.to_remote(v2(200.0, 400.0));
        assert!((before - after).len() < 0.02, "{before:?} {after:?}");
    }

    #[test]
    fn zoomed_view_follows_the_cursor_and_stays_inside() {
        let mut t = T::new(Mode::Trackpad);
        t.g.zoom = 4.0;
        t.down(1, 100.0, 100.0);
        for i in 1..=60 {
            t.at(8).mv(1, 100.0 + i as f32 * 20.0, 100.0);
        }
        assert_eq!(t.g.cursor.x, 1.0);
        let local = t.g.to_local(t.g.cursor);
        assert!(local.x <= 400.5 && local.x > 200.0, "{local:?}");
    }

    #[test]
    fn direct_touch_clicks_where_the_finger_is_and_holds_for_right_click() {
        let mut t = T::new(Mode::Touch);
        let p = t.g.to_remote(v2(100.0, 400.0));
        t.down(1, 100.0, 400.0);
        assert_eq!(t.at(50).up(1, 100.0, 400.0), click(Button::Left, p));
        t.at(500).down(1, 100.0, 400.0);
        assert_eq!(t.at(400).tick(), click(Button::Right, p));
        assert!(t.at(50).up(1, 100.0, 400.0).is_empty());
    }

    #[test]
    fn phone_mode_passes_long_press_and_swipes_through() {
        let mut t = T::new(Mode::Phone);
        t.down(1, 100.0, 400.0);
        assert!(matches!(
            t.at(70).tick()[..],
            [Action::Button(Button::Left, true, _)]
        ));
        assert!(t.at(900).tick().is_empty(), "continua pressionado");
        assert!(matches!(t.mv(1, 100.0, 300.0)[..], [Action::Move(_)]));
        assert!(matches!(
            t.up(1, 100.0, 300.0)[..],
            [Action::Button(Button::Left, false, _)]
        ));
    }

    #[test]
    fn a_second_finger_or_a_cancel_releases_the_drag() {
        let released = |a: Vec<Action>| matches!(a[..], [Action::Button(Button::Left, false, _)]);
        let mut t = T::new(Mode::Trackpad);
        t.down(1, 100.0, 100.0);
        t.at(400).tick();
        assert!(released(t.down(2, 200.0, 100.0)));
        let mut t = T::new(Mode::Touch);
        t.down(1, 100.0, 400.0);
        t.at(10).mv(1, 150.0, 400.0);
        assert!(released(t.g.touch(1, Phase::Cancel, v2(0.0, 0.0), t.now)));
    }
}
