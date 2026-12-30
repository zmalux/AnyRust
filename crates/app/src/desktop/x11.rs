//! Linux com X11.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use anyrust_core::{
    platform::CursorSource,
    protocol::{Button, Cursor, Key},
    video::{Bgra, ScreenGrabber},
};
use enigo::{Axis, Coordinate, Direction, Enigo, Keyboard, Mouse, Settings};
use x11rb::{
    connection::Connection,
    protocol::{
        randr::ConnectionExt as _,
        xfixes::ConnectionExt as _,
        xproto::{ConnectionExt as _, ImageFormat, Window},
    },
    rust_connection::RustConnection,
};

use super::{Inject, Rect};

fn connect() -> Result<(RustConnection, Window)> {
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland") {
        bail!("compartilhar a tela no Linux só funciona em sessões X11 por enquanto");
    }
    let (c, n) = x11rb::connect(None).context("sem servidor X11")?;
    let root = c.setup().roots[n].root;
    Ok((c, root))
}

fn monitors() -> Result<Vec<Rect>> {
    let (c, root) = connect()?;
    let mut m = c.randr_get_monitors(root, true)?.reply()?.monitors;
    m.sort_by_key(|m| !m.primary);
    let v: Vec<Rect> = m
        .iter()
        .map(|m| Rect {
            x: m.x.into(),
            y: m.y.into(),
            w: m.width.into(),
            h: m.height.into(),
            handle: 0,
        })
        .collect();
    if !v.is_empty() {
        return Ok(v);
    }
    let g = c.get_geometry(root)?.reply()?;
    Ok(vec![Rect {
        x: 0,
        y: 0,
        w: g.width.into(),
        h: g.height.into(),
        handle: 0,
    }])
}

pub fn displays() -> Vec<Rect> {
    monitors().unwrap_or_default()
}

pub struct Grabber {
    conn: RustConnection,
    root: Window,
    r: Rect,
    last: Vec<u8>,
}

impl Grabber {
    pub fn new(r: Rect) -> Result<Self> {
        let (conn, root) = connect()?;
        Ok(Self {
            conn,
            root,
            r,
            last: Vec::new(),
        })
    }
}

impl ScreenGrabber for Grabber {
    fn grab(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>,
    ) -> Result<bool> {
        let end = Instant::now() + timeout;
        loop {
            let img = self
                .conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    self.root,
                    self.r.x as i16,
                    self.r.y as i16,
                    self.r.w as u16,
                    self.r.h as u16,
                    !0,
                )?
                .reply()
                .context("a resolução da tela mudou")?;
            if img.depth < 24 {
                bail!("a tela precisa ter 24 bits de cor");
            }
            if img.data != self.last {
                sink(Bgra {
                    data: &img.data,
                    stride: self.r.w as usize * 4,
                    width: self.r.w as usize,
                    height: self.r.h as usize,
                })?;
                self.last = img.data;
                return Ok(true);
            }
            if Instant::now() >= end {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

pub struct Pointer {
    conn: RustConnection,
    root: Window,
    serial: Option<u32>,
    /// Perguntar os monitores abre uma conexão, então vale por um tempo.
    rect: Option<(u8, Instant, Rect)>,
}

impl Pointer {
    pub fn new() -> Result<Self> {
        let (conn, root) = connect()?;
        conn.xfixes_query_version(4, 0)?.reply()?;
        Ok(Self {
            conn,
            root,
            serial: None,
            rect: None,
        })
    }
}

impl CursorSource for Pointer {
    fn position(&mut self, display: u8) -> Option<(u16, u16)> {
        let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        let r = match self.rect {
            Some((d, t, r)) if d == display && t.elapsed() < Duration::from_secs(1) => r,
            _ => {
                let r = super::rect_of(display).ok()?;
                self.rect = Some((display, Instant::now(), r));
                r
            }
        };
        super::cursor::within(r, p.root_x.into(), p.root_y.into())
    }

    fn look(&mut self) -> Option<Cursor> {
        let i = self.conn.xfixes_get_cursor_image().ok()?.reply().ok()?;
        if self.serial.replace(i.cursor_serial) == Some(i.cursor_serial) {
            return None;
        }
        // O X11 entrega ARGB já multiplicado pela transparência.
        let rgba: Vec<u8> = i
            .cursor_image
            .iter()
            .flat_map(|p| {
                let [b, g, r, a] = p.to_le_bytes();
                let un = |v: u8| (u32::from(v) * 255 / u32::from(a.max(1))).min(255) as u8;
                [un(r), un(g), un(b), a]
            })
            .collect();
        Some(super::cursor::pack(
            &rgba,
            i.width.into(),
            i.height.into(),
            (i.xhot.into(), i.yhot.into()),
        ))
    }
}

pub struct Injector(Enigo);

impl Injector {
    pub fn new() -> Result<Self> {
        Ok(Self(
            Enigo::new(&Settings::default()).map_err(|e| anyhow!("{e}"))?,
        ))
    }
}

fn dir(down: bool) -> Direction {
    if down {
        Direction::Press
    } else {
        Direction::Release
    }
}

fn log(r: enigo::InputResult<()>) {
    if let Err(e) = r {
        tracing::debug!("entrada: {e}");
    }
}

impl Inject for Injector {
    fn move_to(&mut self, x: i32, y: i32) {
        log(self.0.move_mouse(x, y, Coordinate::Abs));
    }

    fn button(&mut self, b: Button, down: bool) {
        let b = match b {
            Button::Left => enigo::Button::Left,
            Button::Right => enigo::Button::Right,
            Button::Middle => enigo::Button::Middle,
        };
        log(self.0.button(b, dir(down)));
    }

    fn wheel(&mut self, dx: i32, dy: i32) {
        if dy != 0 {
            log(self.0.scroll(-dy, Axis::Vertical));
        }
        if dx != 0 {
            log(self.0.scroll(-dx, Axis::Horizontal));
        }
    }

    fn key(&mut self, k: Key, down: bool) {
        use enigo::Key as E;
        let k = match k {
            Key::Char(c) => E::Unicode(c.to_ascii_lowercase()),
            Key::F(n) => {
                const F: [E; 12] = [
                    E::F1,
                    E::F2,
                    E::F3,
                    E::F4,
                    E::F5,
                    E::F6,
                    E::F7,
                    E::F8,
                    E::F9,
                    E::F10,
                    E::F11,
                    E::F12,
                ];
                match F.get(usize::from(n).wrapping_sub(1)) {
                    Some(k) => *k,
                    None => return,
                }
            }
            Key::Enter => E::Return,
            Key::Escape => E::Escape,
            Key::Backspace => E::Backspace,
            Key::Tab => E::Tab,
            Key::Space => E::Space,
            Key::Delete => E::Delete,
            Key::Insert => E::Insert,
            Key::Home => E::Home,
            Key::End => E::End,
            Key::PageUp => E::PageUp,
            Key::PageDown => E::PageDown,
            Key::Up => E::UpArrow,
            Key::Down => E::DownArrow,
            Key::Left => E::LeftArrow,
            Key::Right => E::RightArrow,
            Key::Ctrl => E::Control,
            Key::Shift => E::Shift,
            Key::Alt => E::Alt,
            Key::Meta => E::Meta,
            Key::CapsLock => E::CapsLock,
            Key::PrintScreen => E::PrintScr,
        };
        log(self.0.key(k, dir(down)));
    }

    fn text(&mut self, t: &str) {
        for (i, line) in t.split('\n').enumerate() {
            if i > 0 {
                log(self.0.key(enigo::Key::Return, Direction::Click));
            }
            if !line.is_empty() {
                log(self.0.text(line));
            }
        }
    }
}
