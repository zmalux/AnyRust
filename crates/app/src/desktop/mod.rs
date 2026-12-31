//! Compartilhamento da tela de um computador.

use std::path::PathBuf;

use anyhow::Result;
use anyrust_core::{
    HostPlatform,
    platform::{CursorSource, InputSink, VideoSource},
    protocol::*,
    video::SoftwareVideo,
};

mod cursor;
#[cfg(windows)]
pub mod startup;
#[cfg(windows)]
pub use sys::{elevate, is_elevated, pick_files};

#[cfg(all(unix, not(target_os = "android")))]
#[path = "x11.rs"]
mod sys;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

pub struct Desktop;

impl HostPlatform for Desktop {
    fn info(&self) -> HostInfo {
        HostInfo {
            name: device_name(),
            platform: Platform::current(),
            displays: sys::displays()
                .into_iter()
                .enumerate()
                .map(|(i, r)| Display {
                    name: format!("Monitor {}", i + 1),
                    width: r.w as u32,
                    height: r.h as u32,
                })
                .collect(),
            can_control: true,
            perms: Perms::default(),
        }
    }

    fn open_video(&self, display: u8, q: Quality, bitrate: u32) -> Result<Box<dyn VideoSource>> {
        let g = sys::Grabber::new(rect_of(display)?)?;
        Ok(Box::new(SoftwareVideo::new(g, q.max_side(), bitrate)))
    }

    fn open_input(&self, display: u8) -> Result<Box<dyn InputSink>> {
        Ok(Box::new(Sink {
            inner: sys::Injector::new()?,
            rect: rect_of(display)?,
            held: Vec::new(),
            buttons: Vec::new(),
            wheel: (0, 0),
            notice: None,
            warned: None,
        }))
    }

    fn open_cursor(&self) -> Option<Box<dyn CursorSource>> {
        match sys::Pointer::new() {
            Ok(p) => Some(Box::new(p)),
            Err(e) => {
                tracing::warn!("cursor: {e:#}");
                None
            }
        }
    }

    fn clipboard_get(&self) -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    fn clipboard_set(&self, text: &str) {
        let r = arboard::Clipboard::new().and_then(|mut c| c.set_text(text));
        if let Err(e) = r {
            tracing::warn!("área de transferência: {e}");
        }
    }

    fn download_dir(&self) -> Option<PathBuf> {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        // Uma pasta só para isto. Se o programa morasse nela, uma DLL recebida
        // seria carregada na próxima vez que ele abrisse.
        Some(
            PathBuf::from(home)
                .join("Downloads")
                .join("AnyRust")
                .join("Recebidos"),
        )
    }
}

pub fn device_name() -> String {
    let env = std::env::var(if cfg!(windows) {
        "COMPUTERNAME"
    } else {
        "HOSTNAME"
    });
    env.ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Computador".into())
}

/// Posição e tamanho de um monitor na área de trabalho, em pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Identificador do monitor no sistema, quando houver.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub handle: isize,
}

fn rect_of(display: u8) -> Result<Rect> {
    let all = sys::displays();
    all.get(usize::from(display))
        .or(all.first())
        .copied()
        .ok_or_else(|| anyhow::anyhow!("nenhum monitor encontrado"))
}

const BLOCKED: &str = "Essa janela roda como administrador, e o Windows não deixa o AnyRust clicar nela. No PC, abra o AnyRust de novo e aceite o pedido de administrador.";

/// O que cada sistema precisa saber fazer.
pub(crate) trait Inject {
    /// Move o cursor para um pixel da área de trabalho.
    fn move_to(&mut self, x: i32, y: i32);
    fn button(&mut self, b: Button, down: bool);
    /// Em cliques da roda. Positivo sobe e vai para a esquerda.
    fn wheel(&mut self, dx: i32, dy: i32);
    fn key(&mut self, k: Key, down: bool);
    fn text(&mut self, t: &str);
    /// O sistema recusa entrada nossa na janela deste ponto.
    fn is_blocked_at(&self, _x: i32, _y: i32) -> bool {
        false
    }
}

/// Pixel da área de trabalho para uma posição de 0 a 65535 no monitor.
fn to_pixel(r: Rect, x: u16, y: u16) -> (i32, i32) {
    let axis =
        |v: u16, o: i32, len: i32| o + (i64::from(v) * i64::from((len - 1).max(0)) / 65535) as i32;
    (axis(x, r.x, r.w), axis(y, r.y, r.h))
}

/// Traduz a entrada remota e lembra o que ficou pressionado.
struct Sink<I> {
    inner: I,
    rect: Rect,
    held: Vec<Key>,
    buttons: Vec<Button>,
    wheel: (i32, i32),
    notice: Option<String>,
    warned: Option<std::time::Instant>,
}

impl<I: Inject> Sink<I> {
    fn chord(&mut self, k: Key) {
        self.inner.key(Key::Ctrl, true);
        self.inner.key(k, true);
        self.inner.key(k, false);
        self.inner.key(Key::Ctrl, false);
    }
}

impl<I: Inject + Send> InputSink for Sink<I> {
    fn pointer_move(&mut self, x: u16, y: u16) {
        let (x, y) = to_pixel(self.rect, x, y);
        self.inner.move_to(x, y);
    }

    fn input(&mut self, e: &Input) {
        match e {
            Input::Button {
                button, down, x, y, ..
            } => {
                self.pointer_move(*x, *y);
                self.inner.button(*button, *down);
                self.buttons.retain(|b| b != button);
                if *down {
                    self.buttons.push(*button);
                    let (x, y) = to_pixel(self.rect, *x, *y);
                    let quiet = self.warned.is_none_or(|t| t.elapsed().as_secs() > 20);
                    if quiet && self.inner.is_blocked_at(x, y) {
                        self.warned = Some(std::time::Instant::now());
                        self.notice = Some(BLOCKED.into());
                    }
                }
            }
            Input::Scroll { dx, dy } => {
                // Junta os passinhos do toque até formar cliques da roda.
                self.wheel.0 += dx;
                self.wheel.1 += dy;
                let step = (self.wheel.0 / 120, self.wheel.1 / 120);
                self.wheel.0 -= step.0 * 120;
                self.wheel.1 -= step.1 * 120;
                if step != (0, 0) {
                    self.inner.wheel(step.0, step.1);
                }
            }
            Input::Key { key, down } => {
                self.inner.key(*key, *down);
                self.held.retain(|k| k != key);
                if *down {
                    self.held.push(*key);
                }
            }
            Input::Text(t) => self.inner.text(t),
            Input::Paste(_) => self.chord(Key::Char('v')),
            Input::ReleaseAll => {
                for k in std::mem::take(&mut self.held) {
                    self.inner.key(k, false);
                }
                for b in std::mem::take(&mut self.buttons) {
                    self.inner.button(b, false);
                }
            }
            Input::Nav(_) => {}
        }
    }

    fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    fn set_display(&mut self, d: u8) {
        if let Ok(r) = rect_of(d) {
            self.rect = r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Rec(Vec<String>);

    impl Inject for Rec {
        fn move_to(&mut self, x: i32, y: i32) {
            self.0.push(format!("mover {x},{y}"));
        }
        fn button(&mut self, b: Button, down: bool) {
            self.0.push(format!("{b:?} {down}"));
        }
        fn wheel(&mut self, dx: i32, dy: i32) {
            self.0.push(format!("roda {dx},{dy}"));
        }
        fn key(&mut self, k: Key, down: bool) {
            self.0.push(format!("{k:?} {down}"));
        }
        fn text(&mut self, t: &str) {
            self.0.push(t.into());
        }
    }

    fn sink() -> Sink<Rec> {
        Sink {
            inner: Rec::default(),
            rect: Rect {
                x: -1920,
                y: 100,
                w: 1920,
                h: 1080,
                handle: 0,
            },
            held: vec![],
            buttons: vec![],
            wheel: (0, 0),
            notice: None,
            warned: None,
        }
    }

    #[test]
    fn corners_map_to_the_monitor_even_left_of_the_main_one() {
        let mut s = sink();
        s.pointer_move(0, 0);
        s.pointer_move(65535, 65535);
        assert_eq!(s.inner.0, ["mover -1920,100", "mover -1,1179"]);
    }

    #[test]
    fn small_scrolls_add_up_and_nothing_stays_pressed() {
        let mut s = sink();
        for _ in 0..5 {
            s.input(&Input::Scroll { dx: 0, dy: -50 });
        }
        assert_eq!(s.inner.0, ["roda 0,-1", "roda 0,-1"]);
        s.inner.0.clear();
        s.input(&Input::Key {
            key: Key::Ctrl,
            down: true,
        });
        s.input(&Input::ReleaseAll);
        s.input(&Input::ReleaseAll);
        assert_eq!(s.inner.0, ["Ctrl true", "Ctrl false"]);
    }
}
