//! Windows: captura por DXGI Desktop Duplication, com GDI de reserva, e
//! entrada por SendInput.

use std::{
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use anyrust_core::{
    protocol::{Button, Key},
    video::{Bgra, ScreenGrabber},
};
use windows_capture::{
    d3d11::StagingTexture,
    dxgi_duplication_api::{DxgiDuplicationApi, DxgiDuplicationFormat, Error as DxgiError},
    monitor::Monitor,
};
use windows_sys::Win32::{
    Foundation::{LPARAM, RECT},
    Graphics::Gdi::*,
    System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    },
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

use super::{Inject, Rect};

pub fn displays() -> Vec<Rect> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, r: *mut RECT, out: LPARAM) -> i32 {
        // SAFETY: `out` é o vetor abaixo, vivo durante toda a enumeração, e o
        // Windows garante `r` válido dentro do callback.
        let (out, r) = unsafe { (&mut *(out as *mut Vec<Rect>), *r) };
        out.push(Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
            handle: m as isize,
        });
        1
    }
    let mut v: Vec<Rect> = Vec::new();
    // SAFETY: o callback só usa o ponteiro durante esta chamada.
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(add),
            (&raw mut v) as LPARAM,
        );
    }
    // O monitor principal começa sempre em (0, 0).
    v.sort_by_key(|r| (r.x, r.y) != (0, 0));
    v
}

/// Se o DXGI já funcionou nesta máquina, uma falha é passageira (troca de
/// resolução, tela do UAC) e o GDI fica só por um instante.
static DXGI_WORKS: AtomicBool = AtomicBool::new(false);

pub struct Grabber {
    kind: Kind,
}

enum Kind {
    Dxgi(Dxgi),
    Gdi(Gdi),
}

struct Dxgi {
    api: DxgiDuplicationApi,
    staging: Option<StagingTexture>,
    primed: bool,
}

// SAFETY: o objeto é criado, usado e destruído pela mesma thread de vídeo. O
// dispositivo D3D11 não é compartilhado com nenhuma outra.
unsafe impl Send for Dxgi {}

impl Grabber {
    pub fn new(r: Rect) -> Result<Self> {
        // Mantém a tela ligada enquanto alguém está vendo.
        // SAFETY: só altera o estado de energia desta thread.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
        let kind = match Dxgi::new(r) {
            Ok(d) => Kind::Dxgi(d),
            Err(e) => {
                tracing::info!("DXGI indisponível, usando GDI: {e:#}");
                Kind::Gdi(Gdi::new(r)?)
            }
        };
        Ok(Self { kind })
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        // SAFETY: desfaz o pedido feito em `new`.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

impl Dxgi {
    fn new(r: Rect) -> Result<Self> {
        let m = Monitor::from_raw_hmonitor(r.handle as *mut _);
        // Só BGRA de 8 bits: em telas HDR o Windows converte sozinho.
        let api = DxgiDuplicationApi::new_options(m, &[DxgiDuplicationFormat::Bgra8])?;
        // 0 e 1 são "sem rotação". O DXGI entrega a imagem deitada nos outros
        // casos, e o GDI já entrega girada.
        if api.duplication_desc().Rotation.0 > 1 {
            bail!("monitor girado");
        }
        Ok(Self {
            api,
            staging: None,
            primed: false,
        })
    }

    fn grab(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>,
    ) -> Result<bool> {
        let mut frame = match self.api.acquire_next_frame(timeout.as_millis() as u32) {
            Ok(f) => f,
            Err(DxgiError::Timeout) => return Ok(false),
            Err(e) => return Err(anyhow!("DXGI: {e}")),
        };
        // Só o cursor se mexeu. Ele é desenhado do outro lado.
        if self.primed && frame.frame_info().LastPresentTime == 0 {
            return Ok(false);
        }
        let (w, h) = (frame.width(), frame.height());
        if self.staging.is_none() {
            let format = frame.texture_desc().Format;
            self.staging = Some(StagingTexture::new(frame.device(), w, h, format)?);
        }
        let staging = self.staging.as_mut().expect("criada acima");
        let mut buf = frame.buffer_with(staging)?;
        let stride = buf.row_pitch() as usize;
        sink(Bgra {
            data: buf.as_raw_buffer(),
            stride,
            width: w as usize,
            height: h as usize,
        })?;
        self.primed = true;
        DXGI_WORKS.store(true, Ordering::Relaxed);
        Ok(true)
    }
}

/// Captura por GDI. Mais lenta, mas funciona em área de trabalho remota,
/// máquinas virtuais e monitores girados.
struct Gdi {
    r: Rect,
    screen: HDC,
    mem: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    last: Vec<u8>,
    born: Instant,
}

// SAFETY: os objetos GDI ficam com a thread de vídeo do início ao fim.
unsafe impl Send for Gdi {}

impl Gdi {
    fn new(r: Rect) -> Result<Self> {
        // SAFETY: cada objeto criado é verificado e liberado no Drop. A imagem
        // DIB tem `w * h * 4` bytes e vive tanto quanto `bitmap`.
        unsafe {
            let screen = GetDC(null_mut());
            if screen.is_null() {
                bail!("sem acesso à tela");
            }
            let mem = CreateCompatibleDC(screen);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: r.w,
                // Negativo: a primeira linha é a de cima.
                biHeight: -r.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(
                mem,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                null_mut(),
                0,
            );
            if mem.is_null() || bitmap.is_null() || bits.is_null() {
                DeleteDC(mem);
                ReleaseDC(null_mut(), screen);
                bail!("não foi possível criar a imagem de captura");
            }
            let old = SelectObject(mem, bitmap);
            Ok(Self {
                r,
                screen,
                mem,
                bitmap,
                old,
                bits: bits.cast(),
                last: Vec::new(),
                born: Instant::now(),
            })
        }
    }

    fn grab(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>,
    ) -> Result<bool> {
        if DXGI_WORKS.load(Ordering::Relaxed) && self.born.elapsed() > Duration::from_secs(5) {
            bail!("voltando para o DXGI");
        }
        let end = Instant::now() + timeout;
        let (w, h) = (self.r.w as usize, self.r.h as usize);
        loop {
            // SAFETY: os dois contextos são válidos, e `bits` aponta para
            // `w * h * 4` bytes enquanto `bitmap` existir.
            let data = unsafe {
                if BitBlt(
                    self.mem,
                    0,
                    0,
                    self.r.w,
                    self.r.h,
                    self.screen,
                    self.r.x,
                    self.r.y,
                    SRCCOPY | CAPTUREBLT,
                ) == 0
                {
                    bail!("a tela está protegida ou bloqueada");
                }
                GdiFlush();
                std::slice::from_raw_parts(self.bits, w * h * 4)
            };
            if data != self.last.as_slice() {
                sink(Bgra {
                    data,
                    stride: w * 4,
                    width: w,
                    height: h,
                })?;
                self.last.clear();
                self.last.extend_from_slice(data);
                return Ok(true);
            }
            if Instant::now() >= end {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: objetos criados em `new`, liberados uma única vez.
        unsafe {
            SelectObject(self.mem, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.mem);
            ReleaseDC(null_mut(), self.screen);
        }
    }
}

impl ScreenGrabber for Grabber {
    fn grab(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>,
    ) -> Result<bool> {
        match &mut self.kind {
            Kind::Dxgi(d) => d.grab(timeout, sink),
            Kind::Gdi(g) => g.grab(timeout, sink),
        }
        .context("captura")
    }
}

pub struct Injector;

impl Injector {
    #[allow(clippy::unnecessary_wraps)]
    pub fn new() -> Result<Self> {
        Ok(Self)
    }
}

fn send(inputs: &[INPUT]) {
    // SAFETY: a fatia é válida e o tamanho informado é o da estrutura.
    let n = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if n as usize != inputs.len() {
        // Acontece com janelas abertas como administrador.
        tracing::debug!("o Windows bloqueou parte da entrada");
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Código virtual e se é uma tecla estendida.
fn vk(k: Key) -> Option<(u16, bool)> {
    Some(match k {
        Key::Char(c) => {
            let mut b = [0u16; 2];
            let u = c.to_ascii_lowercase().encode_utf16(&mut b);
            if u.len() != 1 {
                return None;
            }
            // SAFETY: função pura sobre o layout atual.
            let r = unsafe { VkKeyScanW(b[0]) };
            if r == -1 {
                return None;
            }
            (r as u16 & 0xff, false)
        }
        Key::F(n @ 1..=24) => (VK_F1 + u16::from(n) - 1, false),
        Key::F(_) => return None,
        Key::Enter => (VK_RETURN, false),
        Key::Escape => (VK_ESCAPE, false),
        Key::Backspace => (VK_BACK, false),
        Key::Tab => (VK_TAB, false),
        Key::Space => (VK_SPACE, false),
        Key::Delete => (VK_DELETE, true),
        Key::Insert => (VK_INSERT, true),
        Key::Home => (VK_HOME, true),
        Key::End => (VK_END, true),
        Key::PageUp => (VK_PRIOR, true),
        Key::PageDown => (VK_NEXT, true),
        Key::Up => (VK_UP, true),
        Key::Down => (VK_DOWN, true),
        Key::Left => (VK_LEFT, true),
        Key::Right => (VK_RIGHT, true),
        Key::Ctrl => (VK_LCONTROL, false),
        Key::Shift => (VK_LSHIFT, false),
        Key::Alt => (VK_LMENU, false),
        Key::Meta => (VK_LWIN, true),
        Key::CapsLock => (VK_CAPITAL, false),
        Key::PrintScreen => (VK_SNAPSHOT, true),
    })
}

impl Inject for Injector {
    fn move_to(&mut self, x: i32, y: i32) {
        // Coordenadas absolutas vão de 0 a 65535 em todos os monitores juntos.
        // SAFETY: só lê medidas do sistema.
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        // O meio pixel evita cair no vizinho por arredondamento.
        let axis = |v: i32, o: i32, len: i32| {
            (((i64::from(v - o) * 2 + 1) * 32768) / i64::from(len.max(1))) as i32
        };
        send(&[mouse(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            axis(x, vx, vw),
            axis(y, vy, vh),
            0,
        )]);
    }

    fn button(&mut self, b: Button, down: bool) {
        let f = match (b, down) {
            (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (Button::Left, false) => MOUSEEVENTF_LEFTUP,
            (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
            (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        send(&[mouse(f, 0, 0, 0)]);
    }

    fn wheel(&mut self, dx: i32, dy: i32) {
        if dy != 0 {
            send(&[mouse(MOUSEEVENTF_WHEEL, 0, 0, dy * 120)]);
        }
        if dx != 0 {
            // No Windows o positivo vai para a direita.
            send(&[mouse(MOUSEEVENTF_HWHEEL, 0, 0, -dx * 120)]);
        }
    }

    fn key(&mut self, k: Key, down: bool) {
        let Some((vk, ext)) = vk(k) else { return };
        // SAFETY: função pura sobre o layout atual.
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
        let mut f = 0;
        if ext {
            f |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            f |= KEYEVENTF_KEYUP;
        }
        send(&[keyboard(vk, scan, f)]);
    }

    fn text(&mut self, t: &str) {
        let mut v = Vec::new();
        for c in t.chars() {
            if c == '\n' {
                v.push(keyboard(VK_RETURN, 0x1c, 0));
                v.push(keyboard(VK_RETURN, 0x1c, KEYEVENTF_KEYUP));
                continue;
            }
            for u in c.encode_utf16(&mut [0; 2]) {
                v.push(keyboard(0, *u, KEYEVENTF_UNICODE));
                v.push(keyboard(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }
        for c in v.chunks(64) {
            send(c);
        }
    }
}
