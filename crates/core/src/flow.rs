//! Controle de fluxo voltado a atraso, do lado de quem envia vídeo.
//!
//! Duas regras mantêm a fila curta:
//! 1. só alguns quadros podem estar a caminho; acima disso não se codifica
//!    nada novo, e o próximo quadro já sai com a imagem mais recente;
//! 2. se os quadros começam a chegar mais devagar que o normal da rede, a
//!    taxa de bits cai antes que o atraso apareça na tela.

use std::{
    collections::VecDeque,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

pub const MIN_BITRATE: u32 = 400_000;
const START_BITRATE: u32 = 6_000_000;
const BASELINE_WINDOW: Duration = Duration::from_secs(10);
const ADJUST_EVERY: Duration = Duration::from_millis(200);
/// Atraso extra tolerado antes de reduzir a qualidade.
const QUEUE_LIMIT: Duration = Duration::from_millis(30);
/// Sem confirmação por esse tempo, libera um quadro mesmo assim.
const STALL: Duration = Duration::from_millis(1500);

struct Sent {
    id: u64,
    at: Instant,
    keyframe: bool,
}

pub struct FlowState {
    in_flight: VecDeque<Sent>,
    samples: VecDeque<(Instant, Duration)>,
    bitrate: u32,
    max_bitrate: u32,
    frame_interval: Duration,
    last_adjust: Instant,
    last_decrease: Instant,
    last_ack: Instant,
    sent_bytes: u64,
    /// Teto de bits por segundo, contado em bytes de verdade.
    pace: Option<u32>,
    next_at: Instant,
    closed: bool,
}

impl FlowState {
    pub fn new(max_bitrate: u32, fps: u32, now: Instant) -> Self {
        Self {
            in_flight: VecDeque::new(),
            samples: VecDeque::new(),
            bitrate: START_BITRATE.min(max_bitrate),
            max_bitrate,
            frame_interval: Duration::from_secs(1) / fps.max(1),
            last_adjust: now,
            last_decrease: now,
            last_ack: now,
            sent_bytes: 0,
            pace: None,
            next_at: now,
            closed: false,
        }
    }

    pub fn bitrate(&self) -> u32 {
        self.bitrate
    }

    fn baseline(&self) -> Option<Duration> {
        self.samples.iter().map(|s| s.1).min()
    }

    /// Quantos quadros podem estar a caminho: o que cabe na rede, mais um.
    pub fn window(&self) -> usize {
        let base = self.baseline().unwrap_or(Duration::from_millis(40));
        let n = base.as_micros().div_ceil(self.frame_interval.as_micros()) as usize + 1;
        n.clamp(2, 16)
    }

    pub fn can_send(&self, now: Instant) -> bool {
        now >= self.next_at
            && (self.in_flight.len() < self.window() || now.duration_since(self.last_ack) > STALL)
    }

    pub fn on_sent(&mut self, id: u64, bytes: usize, keyframe: bool, now: Instant) {
        if self.in_flight.is_empty() {
            self.last_ack = now;
        }
        if self.in_flight.len() >= 64 {
            self.in_flight.pop_front();
        }
        self.in_flight.push_back(Sent {
            id,
            at: now,
            keyframe,
        });
        self.sent_bytes += bytes as u64;
        if let Some(bps) = self.pace {
            let cost = Duration::from_secs_f64(bytes as f64 * 8.0 / f64::from(bps));
            self.next_at = self.next_at.max(now) + cost;
        }
    }

    /// Limita o que sai, para redes que cortam quem passa de um total. Os quadros
    /// ficam mais espaçados em vez de formar fila no caminho.
    pub fn set_pace(&mut self, bps: Option<u32>, now: Instant) {
        self.pace = bps;
        self.next_at = now;
    }

    /// Recomeça a medição depois de trocar de caminho.
    pub fn restart(&mut self, max: u32) {
        self.max_bitrate = max;
        self.bitrate = START_BITRATE.min(max);
        self.samples.clear();
        self.sent_bytes = 0;
    }

    /// A confirmação vale para o quadro `id` e todos os anteriores.
    pub fn on_ack(&mut self, id: u64, now: Instant) {
        let mut last = None;
        while self.in_flight.front().is_some_and(|s| s.id <= id) {
            last = self.in_flight.pop_front();
        }
        let Some(sent) = last else { return };
        self.last_ack = now;
        // Um quadro completo é bem maior e demora mais por natureza.
        if sent.keyframe {
            return;
        }
        let took = now.duration_since(sent.at);
        while self
            .samples
            .front()
            .is_some_and(|s| now.duration_since(s.0) > BASELINE_WINDOW)
        {
            self.samples.pop_front();
        }
        self.samples.push_back((now, took));
        self.adjust(took, now);
    }

    fn adjust(&mut self, took: Duration, now: Instant) {
        let base = self.baseline().unwrap_or(took);
        let queue = took.saturating_sub(base);
        let elapsed = now.duration_since(self.last_adjust);
        if queue > QUEUE_LIMIT.max(base / 2) {
            // Espera o efeito da redução anterior aparecer antes de repetir.
            if now.duration_since(self.last_decrease) > ADJUST_EVERY + took {
                self.bitrate = (self.bitrate as f32 * 0.75) as u32;
                self.last_decrease = now;
                self.last_adjust = now;
                self.sent_bytes = 0;
            }
        } else if elapsed > ADJUST_EVERY && queue < QUEUE_LIMIT / 2 {
            // Só sobe se a taxa atual estiver mesmo em uso. Com a tela quase
            // parada não há prova de que a rede aguenta mais.
            let used = self.sent_bytes as f64 * 8.0 / elapsed.as_secs_f64();
            if used > self.bitrate as f64 * 0.5 {
                self.bitrate = (self.bitrate as f32 * 1.06) as u32;
            }
            self.last_adjust = now;
            self.sent_bytes = 0;
        }
        self.bitrate = self
            .bitrate
            .clamp(MIN_BITRATE.min(self.max_bitrate), self.max_bitrate);
    }

    pub fn set_max_bitrate(&mut self, max: u32) {
        self.max_bitrate = max;
        self.bitrate = self.bitrate.min(max);
    }
}

/// [`FlowState`] compartilhado entre a rede e a thread de vídeo.
pub struct Flow {
    state: Mutex<FlowState>,
    changed: Condvar,
}

impl Flow {
    pub fn new(max_bitrate: u32, fps: u32) -> Self {
        Self {
            state: Mutex::new(FlowState::new(max_bitrate, fps, Instant::now())),
            changed: Condvar::new(),
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut FlowState) -> R) -> R {
        let r = f(&mut self.state.lock().unwrap());
        self.changed.notify_all();
        r
    }

    pub fn close(&self) {
        self.with(|s| s.closed = true);
    }

    pub fn is_closed(&self) -> bool {
        self.state.lock().unwrap().closed
    }

    /// Espera haver espaço na rede. Devolve `false` se a sessão acabou.
    pub fn wait_ready(&self) -> bool {
        let mut s = self.state.lock().unwrap();
        loop {
            if s.closed {
                return false;
            }
            if s.can_send(Instant::now()) {
                return true;
            }
            let pause = s.next_at.saturating_duration_since(Instant::now());
            let pause = if pause.is_zero() {
                Duration::from_millis(50)
            } else {
                pause.min(Duration::from_millis(50))
            };
            s = self.changed.wait_timeout(s, pause).unwrap().0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Simula uma rede com atraso fixo e gargalo de banda.
    fn simulate(link_bps: f64, delay: Duration, secs: u64) -> (u32, Duration) {
        let start = Instant::now();
        let mut f = FlowState::new(16_000_000, 60, start);
        let mut link_free = start;
        let mut arrivals: VecDeque<(u64, Instant)> = VecDeque::new();
        let mut worst_late = Duration::ZERO;
        let (mut id, mut t) = (0, start);
        let end = start + Duration::from_secs(secs);
        let mut sent_at = std::collections::HashMap::new();
        while t < end {
            while arrivals.front().is_some_and(|a| a.1 <= t) {
                let (i, at) = arrivals.pop_front().unwrap();
                if t > start + Duration::from_secs(secs / 2) {
                    worst_late = worst_late.max(at - sent_at[&i]);
                }
                f.on_ack(i, at);
            }
            if f.can_send(t) {
                let bytes = f.bitrate() as f64 / 8.0 / 60.0;
                link_free = link_free.max(t) + Duration::from_secs_f64(bytes * 8.0 / link_bps);
                f.on_sent(id, bytes as usize, false, t);
                sent_at.insert(id, t);
                arrivals.push_back((id, link_free + delay));
                id += 1;
            }
            t += Duration::from_micros(16_667);
        }
        (f.bitrate(), worst_late)
    }

    #[test]
    fn grows_to_use_a_fast_link() {
        let (bitrate, _) = simulate(200e6, ms(10), 20);
        assert!(bitrate > 14_000_000, "{bitrate}");
    }

    #[test]
    fn slow_link_does_not_build_a_queue() {
        let (bitrate, worst) = simulate(2e6, ms(30), 20);
        assert!(bitrate < 3_000_000, "{bitrate}");
        assert!(worst < ms(150), "{worst:?}");
    }

    #[test]
    fn window_limits_frames_in_flight() {
        let now = Instant::now();
        let mut f = FlowState::new(1_000_000, 60, now);
        let mut n = 0;
        while f.can_send(now) {
            f.on_sent(n, 100, false, now);
            n += 1;
        }
        assert_eq!(n as usize, f.window());
        f.on_ack(0, now + ms(5));
        assert!(f.can_send(now + ms(5)) || f.window() < n as usize);
    }

    #[test]
    fn lost_acks_do_not_freeze_the_stream_forever() {
        let now = Instant::now();
        let mut f = FlowState::new(1_000_000, 60, now);
        for i in 0..20 {
            f.on_sent(i, 100, false, now);
        }
        assert!(!f.can_send(now + ms(100)));
        assert!(f.can_send(now + STALL + ms(1)));
    }

    #[test]
    fn pace_holds_the_total() {
        let start = Instant::now();
        let mut f = FlowState::new(1_500_000, 60, start);
        f.set_pace(Some(320_000), start);
        let (mut t, mut id, mut bytes) = (start, 0, 0);
        while t < start + Duration::from_secs(10) {
            if f.can_send(t) {
                f.on_sent(id, 3000, false, t);
                f.on_ack(id, t + ms(1));
                bytes += 3000;
                id += 1;
            }
            t += ms(1);
        }
        let bps = bytes * 8 / 10;
        assert!((300_000..=330_000).contains(&bps), "{bps}");
        f.set_pace(None, t);
        f.restart(16_000_000);
        assert!(f.can_send(t) && f.bitrate() == START_BITRATE);
    }
}
