//! Preferências, gravadas em JSON na pasta do aplicativo.

use std::path::{Path, PathBuf};

use anyrust_core::{identity::write_private, protocol::Quality};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub name: String,
    pub server: String,
    /// Vazia: usa uma senha nova a cada vez que o app abre.
    pub fixed_password: String,
    pub sharing: bool,
    pub ask_approval: bool,
    pub quality: Quality,
    /// Celular controlando PC: `true` para tocar direto no alvo.
    pub direct_touch: bool,
    pub recents: Vec<Recent>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Recent {
    pub target: String,
    pub name: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: String::new(),
            server: String::new(),
            fixed_password: String::new(),
            sharing: true,
            ask_approval: false,
            quality: Quality::Balanced,
            direct_touch: false,
            recents: Vec::new(),
        }
    }
}

impl Settings {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    pub fn load(dir: &Path) -> Self {
        let Ok(b) = std::fs::read(Self::path(dir)) else {
            return Self::default();
        };
        serde_json::from_slice(&b).unwrap_or_else(|e| {
            tracing::warn!("preferências ilegíveis, usando o padrão: {e}");
            Self::default()
        })
    }

    pub fn save(&self, dir: &Path) {
        let b = serde_json::to_vec_pretty(self).expect("sempre serializa");
        if let Err(e) = write_private(&Self::path(dir), &b) {
            tracing::warn!("não foi possível gravar as preferências: {e}");
        }
    }

    /// Coloca no topo da lista, sem repetir.
    pub fn remember(&mut self, target: &str, name: &str) {
        self.recents.retain(|r| r.target != target);
        self.recents.insert(
            0,
            Recent {
                target: target.into(),
                name: name.into(),
            },
        );
        self.recents.truncate(8);
    }
}

#[cfg(not(target_os = "android"))]
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ANYRUST_DATA") {
        return d.into();
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("AnyRust")
}
