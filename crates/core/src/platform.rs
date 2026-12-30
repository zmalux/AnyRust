//! O que cada sistema precisa oferecer para compartilhar a tela.

use std::{path::PathBuf, time::Duration};

use anyhow::Result;

use crate::protocol::{Cursor, HostInfo, Input, Quality};

/// Quadro H.264 pronto para enviar.
pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub width: u16,
    pub height: u16,
    pub encode_us: u32,
}

/// Fonte de vídeo. Roda numa thread própria e pode bloquear até `timeout`.
pub trait VideoSource: Send {
    /// `None` quando a tela não mudou dentro do prazo.
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<EncodedFrame>>;
    fn set_bitrate(&mut self, bps: u32);
    fn request_keyframe(&mut self);
}

pub trait InputSink: Send {
    fn pointer_move(&mut self, x: u16, y: u16);
    fn input(&mut self, event: &Input);
    /// Troca o monitor ao qual as coordenadas se referem.
    fn set_display(&mut self, _display: u8) {}
    /// Aviso para quem controla, como uma entrada recusada pelo sistema.
    fn take_notice(&mut self) -> Option<String> {
        None
    }
}

/// Cursor da tela compartilhada. É consultado muitas vezes por segundo.
pub trait CursorSource: Send {
    /// Posição no monitor, de 0 a 65535, ou `None` se estiver em outro.
    fn position(&mut self, display: u8) -> Option<(u16, u16)>;
    /// A aparência, só quando ela muda.
    fn look(&mut self) -> Option<Cursor>;
}

pub trait HostPlatform: Send + Sync + 'static {
    fn info(&self) -> HostInfo;
    /// Falso quando o sistema ainda não autorizou a captura.
    fn ready(&self) -> bool {
        true
    }
    fn open_video(
        &self,
        display: u8,
        quality: Quality,
        bitrate: u32,
    ) -> Result<Box<dyn VideoSource>>;
    fn open_input(&self, display: u8) -> Result<Box<dyn InputSink>>;
    /// `None` se este aparelho não tem cursor.
    fn open_cursor(&self) -> Option<Box<dyn CursorSource>> {
        None
    }
    fn clipboard_get(&self) -> Option<String> {
        None
    }
    fn clipboard_set(&self, _text: &str) {}
    /// Pasta que recebe arquivos, ou `None` para recusar.
    fn download_dir(&self) -> Option<PathBuf> {
        None
    }
}
