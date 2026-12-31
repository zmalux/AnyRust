//! Núcleo do AnyRust: protocolo, rede, criptografia, vídeo e gestos.
//!
//! Nada aqui depende de interface gráfica nem de um sistema operacional
//! específico. Quem captura a tela e injeta entrada implementa [`HostPlatform`].

pub mod auth;
pub mod discovery;
pub mod flow;
pub mod gestures;
pub mod harden;
pub mod host;
pub mod identity;
pub mod internet;
pub mod link;
pub mod net;
pub mod node;
pub mod platform;
pub mod protocol;
pub mod relay;
pub mod rendezvous;
pub mod secret;
pub mod video;
pub mod viewer;
pub mod wire;

pub use identity::{DeviceId, Identity};
pub use node::{Node, NodeConfig, NodeEvent};
pub use platform::HostPlatform;
