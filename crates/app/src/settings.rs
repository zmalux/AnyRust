//! Preferências, gravadas em JSON na pasta do aplicativo.

use std::path::{Path, PathBuf};

use anyrust_core::{
    identity::write_private,
    protocol::{Perms, Platform, Quality},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub name: String,
    pub server: String,
    /// Para entrar sem ninguém por perto. Vazia: só entra quem for aceito.
    #[serde(with = "sealed")]
    pub fixed_password: String,
    pub sharing: bool,
    /// Conectar entre redes diferentes sem servidor próprio.
    pub internet: bool,
    /// Windows: abrir como administrador, para controlar qualquer janela.
    pub admin: bool,
    /// Pergunta mesmo a quem sabe a senha.
    pub ask_approval: bool,
    /// Aceita pedidos sem senha, respondidos na tela.
    pub interactive: bool,
    pub discoverable: bool,
    pub perms: Perms,
    pub trusted: Vec<Trusted>,
    /// Guarda uma miniatura da última imagem de cada aparelho.
    pub thumbnails: bool,
    pub list_view: bool,
    pub quality: Quality,
    /// Celular controlando PC: `true` para tocar direto no alvo.
    pub direct_touch: bool,
    pub recents: Vec<Recent>,
}

/// Quem entra sem senha, porque já a informou uma vez.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Trusted {
    pub fingerprint: String,
    pub name: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Recent {
    pub target: String,
    pub name: String,
    #[serde(default)]
    pub platform: Option<Platform>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    /// Nome dado por quem usa este aparelho.
    #[serde(default)]
    pub alias: String,
}

/// A senha vai para o arquivo cifrada, quando o sistema permite.
mod sealed {
    use anyrust_core::secret;
    use serde::{Deserialize, Deserializer, Serializer};

    const PREFIX: &str = "cifrada:";

    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        if v.is_empty() || !cfg!(windows) {
            return s.serialize_str(v);
        }
        let c = secret::seal(v.as_bytes()).map_err(serde::ser::Error::custom)?;
        let hex: String = c.iter().map(|b| format!("{b:02x}")).collect();
        s.serialize_str(&format!("{PREFIX}{hex}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?;
        let Some(hex) = v.strip_prefix(PREFIX) else {
            return Ok(v);
        };
        let plain = || -> Option<String> {
            let c: Option<Vec<u8>> = hex
                .as_bytes()
                .chunks(2)
                .map(|b| u8::from_str_radix(std::str::from_utf8(b).ok()?, 16).ok())
                .collect();
            String::from_utf8(secret::open(&c?).ok()?).ok()
        };
        // Copiada de outra conta: sem senha, só entra quem for aceito.
        Ok(plain().unwrap_or_else(|| {
            tracing::warn!("a senha guardada é de outra conta e foi descartada");
            String::new()
        }))
    }
}

impl Recent {
    pub fn title(&self) -> &str {
        if self.alias.is_empty() {
            &self.name
        } else {
            &self.alias
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: String::new(),
            server: String::new(),
            fixed_password: String::new(),
            sharing: true,
            internet: true,
            admin: true,
            ask_approval: false,
            interactive: true,
            discoverable: true,
            perms: Perms::default(),
            trusted: Vec::new(),
            thumbnails: true,
            list_view: false,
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

    pub fn recent(&self, target: &str) -> Option<&Recent> {
        let t = key_of(target);
        self.recents.iter().find(|r| key_of(&r.target) == t)
    }

    /// Coloca no topo da lista, sem repetir nem perder favorito e apelido.
    pub fn remember(
        &mut self,
        target: &str,
        name: &str,
        platform: Platform,
        print: Option<String>,
    ) {
        let t = key_of(target);
        let old = self.recents.iter().position(|r| key_of(&r.target) == t);
        let mut r = old.map(|i| self.recents.remove(i)).unwrap_or(Recent {
            target: target.into(),
            name: String::new(),
            platform: None,
            fingerprint: None,
            favorite: false,
            alias: String::new(),
        });
        r.name = name.into();
        r.platform = Some(platform);
        r.fingerprint = print;
        self.recents.insert(0, r);
        // Favoritos não expiram.
        let mut left = 24;
        self.recents.retain(|r| {
            left -= i32::from(!r.favorite);
            r.favorite || left >= 0
        });
    }
}

/// `123 456 7890` e `1234567890` são o mesmo aparelho.
pub fn key_of(target: &str) -> String {
    target
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_lowercase()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_do_not_repeat_and_favorites_stay() {
        let mut s = Settings::default();
        s.remember("123 456 7890", "Sala", Platform::Windows, None);
        s.recents[0].favorite = true;
        s.recents[0].alias = "PC da sala".into();
        for i in 0..40 {
            s.remember(&format!("10.0.0.{i}"), "x", Platform::Linux, None);
        }
        assert_eq!(s.recents.len(), 25);
        s.remember("1234567890", "Sala 2", Platform::Windows, Some("ab".into()));
        assert_eq!(s.recents.len(), 25);
        assert_eq!(s.recents[0].title(), "PC da sala");
        assert!(s.recents[0].favorite);
    }

    #[test]
    fn the_password_survives_a_save() {
        let s = Settings {
            fixed_password: "uma senha boa".into(),
            ..Settings::default()
        };
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(j.contains("uma senha boa"), !cfg!(windows));
        let back: Settings = serde_json::from_str(&j).unwrap();
        assert_eq!(back.fixed_password, "uma senha boa");
        let broken = r#"{"fixed_password":"cifrada:zz"}"#;
        let s: Settings = serde_json::from_str(broken).unwrap();
        assert_eq!(s.fixed_password, "");
    }

    #[test]
    fn reads_preferences_from_older_versions() {
        let old = r#"{"name":"PC","fixed_password":"12345678","ask_approval":true,
            "recents":[{"target":"1","name":"a"}]}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.interactive && s.ask_approval);
        assert_eq!(s.recents[0].title(), "a");
    }
}
