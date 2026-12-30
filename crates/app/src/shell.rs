//! Ligação entre a interface e recursos do sistema que só existem no celular.

/// Texto vindo do teclado do celular.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    Text(String),
    Backspace,
    Enter,
}

/// O que falta autorizar para o celular ser controlado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub capture: bool,
    pub control: bool,
    /// Esta versão do app traz o serviço de toque.
    pub can_control: bool,
}

pub trait Shell: Send + Sync + 'static {
    fn show_keyboard(&self, _show: bool) {}
    /// Esconde as barras do sistema durante a sessão.
    fn immersive(&self, _on: bool) {}
    fn take_typed(&self) -> Vec<Typed> {
        Vec::new()
    }
    /// `None` em computadores, onde nada precisa ser autorizado.
    fn permissions(&self) -> Option<Permissions> {
        None
    }
    fn request_capture(&self) {}
    fn stop_capture(&self) {}
    fn open_control_settings(&self) {}
    /// Vibração curta, quando um arrasto começa.
    fn haptic(&self) {}
    fn copy(&self, _text: &str) {}
    /// Pixels cobertos em cima e embaixo pelo sistema e pelo teclado.
    fn insets(&self) -> (i32, i32) {
        (0, 0)
    }
}

#[cfg(not(target_os = "android"))]
pub struct NoShell;
#[cfg(not(target_os = "android"))]
impl Shell for NoShell {}
