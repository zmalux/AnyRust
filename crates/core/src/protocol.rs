//! Mensagens trocadas entre os dois aparelhos.

use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 3;
pub const ALPN_PEER: &[u8] = b"anyrust-peer/1";
/// Usado só para abrir passagem no NAT; o aperto de mão falha de propósito.
pub const ALPN_PUNCH: &[u8] = b"anyrust-punch/1";
pub const ALPN_INTERNET: &[u8] = b"anyrust-net/1";
pub const ALPN_SERVER: &[u8] = b"anyrust-rdv/1";
/// Porta UDP padrão para conexão direta por IP.
pub const DEFAULT_PORT: u16 = 21700;
pub const DISCOVERY_PORT: u16 = 21701;
/// Porta UDP padrão do servidor. O relay usa a porta seguinte.
pub const SERVER_PORT: u16 = 21710;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Windows,
    Linux,
    MacOs,
    Android,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "android") {
            Self::Android
        } else if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    pub fn is_phone(self) -> bool {
        self == Self::Android
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostInfo {
    pub name: String,
    pub platform: Platform,
    pub displays: Vec<Display>,
    /// Falso quando o aparelho só permite ver (ex.: acessibilidade desligada).
    pub can_control: bool,
    /// O que a pessoa liberou nesta sessão.
    pub perms: Perms,
}

/// O que quem se conecta pode fazer. Ver a tela está sempre incluído.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Perms {
    pub control: bool,
    pub clipboard: bool,
    pub files: bool,
}

impl Default for Perms {
    fn default() -> Self {
        Self {
            control: true,
            clipboard: true,
            files: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    /// Menor atraso: até 720p, 60 quadros.
    Fast,
    /// Até 1080p.
    #[default]
    Balanced,
    /// Resolução original.
    Sharp,
    /// O que cabe num servidor público de passagem. Quem compartilha escolhe
    /// sozinho, nunca vem de quem assiste.
    Narrow,
}

impl Quality {
    pub fn max_side(self) -> u32 {
        match self {
            Self::Fast => 1280,
            Self::Balanced => 1920,
            Self::Sharp => 3840,
            Self::Narrow => 960,
        }
    }

    pub fn max_bitrate(self) -> u32 {
        match self {
            Self::Fast => 6_000_000,
            Self::Balanced => 16_000_000,
            Self::Sharp => 40_000_000,
            // Por quadro. O total quem segura é `Flow::set_pace`.
            Self::Narrow => 1_000_000,
        }
    }
}

// ---- Aperto de mão, no stream de controle ----

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub version: u16,
    pub name: String,
    pub platform: Platform,
    pub auth: Auth,
}

/// Como quem se conecta quer entrar.
#[derive(Serialize, Deserialize)]
pub enum Auth {
    /// Sem senha: a pessoa do outro lado decide.
    Ask,
    /// `remember` pede para entrar sem senha nas próximas vezes.
    Password { pake: Vec<u8>, remember: bool },
    /// Volta a uma sessão que caiu, com o código recebido no começo dela.
    Resume { pake: Vec<u8> },
}

#[derive(Serialize, Deserialize)]
pub enum HelloReply {
    Challenge {
        pake: Vec<u8>,
    },
    /// A pessoa do outro lado está vendo o pedido. `password` diz se também
    /// dá para entrar com senha.
    Asking {
        password: bool,
    },
    /// Entrada liberada sem perguntar, porque este aparelho já é conhecido.
    Known,
    Denied(Denied),
}

#[derive(Serialize, Deserialize)]
pub struct Proof {
    pub mac: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
pub enum AuthReply {
    /// A senha está certa e a pessoa do outro lado precisa aceitar.
    WaitingApproval,
    Accepted {
        /// Vazio quando não houve senha.
        mac: Vec<u8>,
        info: HostInfo,
        /// Código para voltar se a conexão cair.
        resume: String,
    },
    Denied(Denied),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Denied {
    WrongPassword,
    /// Só entra com senha; ninguém será perguntado.
    NeedsPassword,
    /// O código da sessão que caiu não vale mais.
    Expired,
    TooManyAttempts {
        wait_secs: u32,
    },
    Rejected,
    Busy,
    Version {
        host: u16,
    },
    NotSharing,
}

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => f.write_str("Senha incorreta."),
            Self::NeedsPassword => f.write_str("Esse aparelho só aceita conexões com senha."),
            Self::Expired => f.write_str("A sessão anterior acabou. Conecte de novo."),
            Self::TooManyAttempts { wait_secs } => write!(
                f,
                "Muitas tentativas seguidas. Tente de novo em {wait_secs} segundos."
            ),
            Self::Rejected => f.write_str("A pessoa do outro lado recusou a conexão."),
            Self::Busy => f.write_str("Esse aparelho já está em outra sessão."),
            Self::Version { host } => write!(
                f,
                "As versões do AnyRust são diferentes (a sua fala o protocolo {VERSION}, a outra o {host}). Atualize os dois aparelhos."
            ),
            Self::NotSharing => f.write_str("Esse aparelho não está compartilhando a tela agora."),
        }
    }
}

impl std::error::Error for Denied {}

// ---- Sessão ----

/// Controle, de quem vê para quem compartilha.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ToHost {
    Quality(Quality),
    Display(u8),
    Keyframe,
    Clipboard(String),
    Bye,
}

/// Controle, de quem compartilha para quem vê.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ToViewer {
    Info(HostInfo),
    Clipboard(String),
    Notice(String),
    Bye(String),
    Cursor(Cursor),
}

/// Aparência do cursor de quem compartilha.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    /// Um programa escondeu o cursor.
    Hidden,
    /// O sistema já desenhou o cursor dentro da imagem.
    InImage,
    /// Existe um cursor, mas o sistema não deixa ler o desenho.
    Unknown,
    Shape {
        width: u16,
        height: u16,
        /// Ponto que clica. Pode ficar fora do desenho.
        hot_x: i16,
        hot_y: i16,
        /// RGBA, sem multiplicar pela transparência.
        rgba: Vec<u8>,
    },
}

/// Maior lado de um cursor transmitido.
pub const MAX_CURSOR: u16 = 256;

impl Cursor {
    /// Falso quando os dados não combinam com o tamanho anunciado.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Shape {
                width,
                height,
                rgba,
                ..
            } => {
                (1..=MAX_CURSOR).contains(width)
                    && (1..=MAX_CURSOR).contains(height)
                    && rgba.len() == usize::from(*width) * usize::from(*height) * 4
            }
            _ => true,
        }
    }
}

/// Pacotes avulsos, sem retransmissão. Só o mais novo interessa.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Datagram {
    Move {
        seq: u32,
        x: u16,
        y: u16,
    },
    /// Último quadro já decodificado e pronto para a tela.
    Ack {
        frame: u64,
    },
    /// Onde o cursor está de verdade, de quem compartilha para quem vê.
    CursorAt {
        seq: u32,
        x: u16,
        y: u16,
    },
}

/// Coordenadas vão de 0 a 65535 na tela inteira, então não dependem da
/// resolução do vídeo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Input {
    Button {
        seq: u32,
        button: Button,
        down: bool,
        x: u16,
        y: u16,
    },
    /// Em pontos de rolagem; 120 equivale a um clique da roda.
    Scroll {
        dx: i32,
        dy: i32,
    },
    Key {
        key: Key,
        down: bool,
    },
    /// Texto pronto, com acentos. Não depende do layout do teclado remoto.
    Text(String),
    /// Cola este texto. Vai junto com a entrada para não chegar antes nem
    /// depois das teclas vizinhas.
    Paste(String),
    /// Solta tudo que ficou pressionado (perda de foco, por exemplo).
    ReleaseAll,
    Nav(Nav),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// Botões do Android.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Nav {
    Back,
    Home,
    Recents,
    Notifications,
    Lock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Key {
    /// Letra, número ou símbolo usado em atalhos, como o C de Ctrl+C.
    Char(char),
    F(u8),
    Enter,
    Escape,
    Backspace,
    Tab,
    Space,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Ctrl,
    Shift,
    Alt,
    Meta,
    CapsLock,
    PrintScreen,
}

/// Primeiro byte de cada stream unidirecional.
pub const STREAM_VIDEO: u8 = 1;
pub const STREAM_FILE: u8 = 2;
pub const STREAM_INPUT: u8 = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameHeader {
    pub id: u64,
    pub keyframe: bool,
    pub width: u16,
    pub height: u16,
    /// Tempo gasto entre capturar e terminar de codificar.
    pub encode_us: u32,
    pub len: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileHeader {
    pub name: String,
    pub size: u64,
}

/// Limite de um quadro comprimido.
pub const MAX_FRAME: u32 = 16 * 1024 * 1024;
