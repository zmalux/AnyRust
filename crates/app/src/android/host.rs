//! Compartilhar a tela do celular e receber toques.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use anyrust_core::{
    HostPlatform,
    platform::{EncodedFrame, InputSink, VideoSource},
    protocol::*,
    video::{FPS, fit},
};
use jni::objects::{GlobalRef, JIntArray, JObject, JValue};
use ndk::media::{
    media_codec::{DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection},
    media_format::MediaFormat,
};

use super::{STATE, java};

static DOWNLOADS: OnceLock<PathBuf> = OnceLock::new();

pub fn set_download_dir(p: Option<PathBuf>) {
    if let Some(p) = p {
        let _ = DOWNLOADS.set(p.join("Recebidos"));
    }
}

fn capture() -> Option<Arc<GlobalRef>> {
    STATE.lock().unwrap().capture.clone()
}

fn control() -> Option<Arc<GlobalRef>> {
    STATE.lock().unwrap().control.clone()
}

/// Largura, altura e densidade.
fn screen(c: &GlobalRef) -> Result<[i32; 3]> {
    java(|env| {
        let a: JIntArray<'_> = env.call_method(c, "size", "()[I", &[])?.l()?.into();
        let mut v = [0; 3];
        env.get_int_array_region(&a, 0, &mut v)?;
        Ok(v)
    })
}

pub struct Phone;

impl HostPlatform for Phone {
    fn info(&self) -> HostInfo {
        let displays = capture()
            .and_then(|c| screen(&c).ok())
            .map(|[w, h, _]| Display {
                name: "Tela".into(),
                width: w as u32,
                height: h as u32,
            })
            .into_iter()
            .collect();
        HostInfo {
            name: super::model(),
            platform: Platform::Android,
            displays,
            can_control: control().is_some(),
            perms: Perms::default(),
        }
    }

    fn ready(&self) -> bool {
        capture().is_some()
    }

    fn open_video(&self, _: u8, q: Quality, bitrate: u32) -> Result<Box<dyn VideoSource>> {
        Ok(Box::new(HardwareVideo::new(q, bitrate)?))
    }

    fn open_input(&self, _: u8) -> Result<Box<dyn InputSink>> {
        Ok(Box::new(Fingers::default()))
    }

    fn clipboard_set(&self, text: &str) {
        super::copy(text);
    }

    fn download_dir(&self) -> Option<PathBuf> {
        DOWNLOADS.get().cloned()
    }
}

/// Formato "superfície": o codificador lê direto da GPU.
const COLOR_FORMAT_SURFACE: i32 = 0x7F00_0789;
const FLAG_KEYFRAME: u32 = 1;
const FLAG_CONFIG: u32 = 2;
const BITRATE_CONSTANT: i32 = 2;

struct HardwareVideo {
    codec: MediaCodec,
    /// Precisa viver tanto quanto a captura que desenha nela.
    _surface: ndk::native_window::NativeWindow,
    service: Arc<GlobalRef>,
    screen: [i32; 3],
    size: (usize, usize),
    config: Vec<u8>,
    bitrate: u32,
    checked: Instant,
}

// SAFETY: o AMediaCodec pode mudar de thread; aqui ele é usado só pela de vídeo.
unsafe impl Send for HardwareVideo {}

fn format(w: usize, h: usize, bitrate: u32, constant: bool) -> MediaFormat {
    let mut f = MediaFormat::new();
    f.set_str("mime", "video/avc");
    f.set_i32("width", w as i32);
    f.set_i32("height", h as i32);
    f.set_i32("color-format", COLOR_FORMAT_SURFACE);
    f.set_i32("bitrate", bitrate as i32);
    f.set_i32("frame-rate", FPS as i32);
    // Quadros completos só quando pedidos.
    f.set_i32("i-frame-interval", 3600);
    f.set_i32("max-bframes", 0);
    f.set_i32("latency", 1);
    f.set_i32("priority", 0);
    // BT.709 limitado, igual ao que o outro lado espera.
    f.set_i32("color-standard", 1);
    f.set_i32("color-range", 2);
    f.set_i32("color-transfer", 3);
    f.set_i64("repeat-previous-frame-after", 100_000);
    if constant {
        f.set_i32("bitrate-mode", BITRATE_CONSTANT);
    }
    f
}

impl HardwareVideo {
    fn new(q: Quality, bitrate: u32) -> Result<Self> {
        let service = capture().context("a tela deixou de ser compartilhada")?;
        let screen = screen(&service)?;
        let (w, h) = fit(screen[0] as usize, screen[1] as usize, q.max_side());
        // Alguns codificadores só aceitam medidas múltiplas de 16.
        let coarse = ((w / 16).max(1) * 16, (h / 16).max(1) * 16);
        let mut last = anyhow!("este celular não tem codificador H.264");
        for (size, constant) in [
            ((w, h), true),
            ((w, h), false),
            (coarse, true),
            (coarse, false),
        ] {
            match Self::open(&service, screen, size, bitrate, constant) {
                Ok(v) => return Ok(v),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn open(
        service: &Arc<GlobalRef>,
        screen: [i32; 3],
        (w, h): (usize, usize),
        bitrate: u32,
        constant: bool,
    ) -> Result<Self> {
        let codec = MediaCodec::from_encoder_type("video/avc").context("sem codificador H.264")?;
        codec.configure(
            &format(w, h, bitrate, constant),
            None,
            MediaCodecDirection::Encoder,
        )?;
        let surface = codec.create_input_surface()?;
        codec.start()?;
        let dpi = screen[2] * w as i32 / screen[0].max(1);
        java(|env| {
            // SAFETY: `env` é válido nesta thread, e `to_surface` devolve uma
            // referência local nova.
            let s = unsafe { JObject::from_raw(surface.to_surface(env.get_raw())) };
            env.call_method(
                &**service,
                "attach",
                "(Landroid/view/Surface;III)V",
                &[
                    (&s).into(),
                    JValue::Int(w as i32),
                    JValue::Int(h as i32),
                    JValue::Int(dpi.max(80)),
                ],
            )
            .map(|_| ())
        })?;
        Ok(Self {
            codec,
            _surface: surface,
            service: service.clone(),
            screen,
            size: (w, h),
            config: Vec::new(),
            bitrate,
            checked: Instant::now(),
        })
    }
}

/// Mesmo relógio que o Android usa para carimbar os quadros.
fn monotonic_us() -> i64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` é um timespec válido.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut t) };
    t.tv_sec as i64 * 1_000_000 + t.tv_nsec as i64 / 1000
}

impl VideoSource for HardwareVideo {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<EncodedFrame>> {
        if self.checked.elapsed() > Duration::from_millis(300) {
            self.checked = Instant::now();
            if screen(&self.service)? != self.screen {
                return Err(anyhow!("a tela girou"));
            }
        }
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let buf = match self.codec.dequeue_output_buffer(left)? {
                DequeuedOutputBufferInfoResult::Buffer(b) => b,
                DequeuedOutputBufferInfoResult::TryAgainLater => return Ok(None),
                _ => continue,
            };
            let (flags, pts) = (buf.info().flags(), buf.info().presentation_time_us());
            // `buffer()` devolve a área inteira; o quadro ocupa só um pedaço.
            let (at, len) = (buf.info().offset() as usize, buf.info().size() as usize);
            let mut data = buf
                .buffer()
                .get(at..at + len)
                .context("o codificador devolveu um tamanho inválido")?
                .to_vec();
            self.codec.release_output_buffer(buf, false)?;
            if flags & FLAG_CONFIG != 0 {
                self.config = data;
                continue;
            }
            if data.is_empty() {
                continue;
            }
            let keyframe = flags & FLAG_KEYFRAME != 0;
            if keyframe && !data.starts_with(&self.config) {
                data.splice(0..0, self.config.iter().copied());
            }
            return Ok(Some(EncodedFrame {
                data,
                keyframe,
                width: self.size.0 as u16,
                height: self.size.1 as u16,
                encode_us: (monotonic_us() - pts).clamp(0, 1_000_000) as u32,
            }));
        }
    }

    fn set_bitrate(&mut self, bps: u32) {
        if self.bitrate.abs_diff(bps) * 20 < self.bitrate {
            return;
        }
        self.bitrate = bps;
        let mut p = MediaFormat::new();
        p.set_i32("video-bitrate", bps as i32);
        let _ = self.codec.set_parameters(p);
    }

    fn request_keyframe(&mut self) {
        let mut p = MediaFormat::new();
        p.set_i32("request-sync", 0);
        let _ = self.codec.set_parameters(p);
    }
}

impl Drop for HardwareVideo {
    fn drop(&mut self) {
        // A captura para de desenhar antes de a superfície sumir.
        let _ = java(|env| {
            env.call_method(&*self.service, "detach", "()V", &[])
                .map(|_| ())
        });
        let _ = self.codec.stop();
    }
}

/// Mouse e teclado remotos viram toques.
#[derive(Default)]
struct Fingers {
    down: bool,
    at: (f32, f32),
    size: Option<(Instant, f32, f32)>,
    ctrl: bool,
    shift: bool,
}

const DOWN: i32 = 0;
const MOVE: i32 = 1;
const UP: i32 = 2;

impl Fingers {
    fn place(&mut self, x: u16, y: u16) {
        if self
            .size
            .is_none_or(|s| s.0.elapsed() > Duration::from_millis(500))
            && let Some(Ok([w, h, _])) = capture().map(|c| screen(&c))
        {
            self.size = Some((Instant::now(), w as f32, h as f32));
        }
        if let Some((_, w, h)) = self.size {
            self.at = (
                f32::from(x) / 65535.0 * (w - 1.0),
                f32::from(y) / 65535.0 * (h - 1.0),
            );
        }
    }

    fn call(name: &str, sig: &str, args: &[JValue<'_, '_>]) {
        let Some(c) = control() else { return };
        if let Err(e) = java(|env| env.call_method(&*c, name, sig, args).map(|_| ())) {
            tracing::warn!("{name}: {e:#}");
        }
    }

    fn touch(&self, phase: i32) {
        Self::call(
            "touch",
            "(IFF)V",
            &[phase.into(), self.at.0.into(), self.at.1.into()],
        );
    }

    fn text(t: &str) {
        let Some(c) = control() else { return };
        let r = java(|env| {
            let s = env.new_string(t)?;
            env.call_method(&*c, "text", "(Ljava/lang/String;)V", &[(&s).into()])
                .map(|_| ())
        });
        if let Err(e) = r {
            tracing::warn!("texto: {e:#}");
        }
    }

    /// Constantes `GLOBAL_ACTION_*` do Android.
    fn nav(n: Nav) {
        let a = match n {
            Nav::Back => 1,
            Nav::Home => 2,
            Nav::Recents => 3,
            Nav::Notifications => 4,
            Nav::Lock => 8,
        };
        Self::call("nav", "(I)V", &[JValue::Int(a)]);
    }

    /// Constantes `KEYCODE_*` do Android.
    fn code(k: Key) -> Option<i32> {
        Some(match k {
            Key::Char(c @ 'a'..='z') => 29 + (c as i32 - 'a' as i32),
            Key::Char(c @ '0'..='9') => 7 + (c as i32 - '0' as i32),
            Key::Enter => 66,
            Key::Backspace => 67,
            Key::Delete => 112,
            Key::Tab => 61,
            Key::Space => 62,
            Key::Up => 19,
            Key::Down => 20,
            Key::Left => 21,
            Key::Right => 22,
            Key::Home => 122,
            Key::End => 123,
            Key::PageUp => 92,
            Key::PageDown => 93,
            _ => return None,
        })
    }
}

impl InputSink for Fingers {
    fn pointer_move(&mut self, x: u16, y: u16) {
        self.place(x, y);
        if self.down {
            self.touch(MOVE);
        }
    }

    fn input(&mut self, e: &Input) {
        match e {
            Input::Button {
                button, down, x, y, ..
            } => {
                self.place(*x, *y);
                match (button, down) {
                    (Button::Left, d) if *d != self.down => {
                        self.down = *d;
                        self.touch(if *d { DOWN } else { UP });
                    }
                    (Button::Right, true) => Self::nav(Nav::Back),
                    (Button::Middle, true) => Self::nav(Nav::Home),
                    _ => {}
                }
            }
            Input::Scroll { dx, dy } => {
                let k = 1.6;
                Self::call(
                    "swipe",
                    "(FFFF)V",
                    &[
                        self.at.0.into(),
                        self.at.1.into(),
                        (*dx as f32 * k).into(),
                        (*dy as f32 * k).into(),
                    ],
                );
            }
            Input::Key { key, down } => match key {
                Key::Ctrl => self.ctrl = *down,
                Key::Shift => self.shift = *down,
                Key::Escape if *down => Self::nav(Nav::Back),
                Key::Meta if *down => Self::nav(Nav::Home),
                k if *down => {
                    if let Some(c) = Self::code(*k) {
                        // META_CTRL_ON e META_SHIFT_ON.
                        let meta = i32::from(self.ctrl) * 0x1000 + i32::from(self.shift);
                        Self::call("key", "(II)V", &[c.into(), meta.into()]);
                    }
                }
                _ => {}
            },
            Input::Text(t) | Input::Paste(t) => Self::text(t),
            Input::ReleaseAll => {
                (self.ctrl, self.shift) = (false, false);
                if std::mem::take(&mut self.down) {
                    self.touch(UP);
                }
            }
            Input::Nav(n) => Self::nav(*n),
        }
    }
}
