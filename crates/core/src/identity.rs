//! Identidade do aparelho: um certificado autoassinado e o ID derivado dele.
//!
//! O ID não é sorteado pelo servidor: ele é um resumo do certificado. Assim o
//! servidor não consegue trocar um aparelho por outro sem que o ID mude.

use std::{fmt, path::Path, str::FromStr};

use anyhow::{Context, Result, bail};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const ID_SPACE: u64 = 9_000_000_000;
const ID_BASE: u64 = 1_000_000_000;

/// ID público de 10 dígitos, mostrado como `123 456 7890`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub struct DeviceId(pub u64);

impl DeviceId {
    pub fn from_cert(cert: &CertificateDer<'_>) -> Self {
        let digest = Sha256::digest(cert.as_ref());
        let raw = u64::from_be_bytes(digest[..8].try_into().expect("8 bytes"));
        Self(ID_BASE + raw % ID_SPACE)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = format!("{:010}", self.0);
        write!(f, "{} {} {}", &s[..3], &s[3..6], &s[6..])
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({self})")
    }
}

impl FromStr for DeviceId {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let digits: String = s
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        if digits.len() != 10 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            bail!("o ID precisa ter 10 dígitos");
        }
        let n: u64 = digits.parse()?;
        if n < ID_BASE {
            bail!("esse ID não é válido");
        }
        Ok(Self(n))
    }
}

pub struct Identity {
    cert: CertificateDer<'static>,
    key: Vec<u8>,
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Self {
            cert: self.cert.clone(),
            key: self.key.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    cert: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    pub fn generate() -> Result<Self> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let cert = rcgen::CertificateParams::new(vec!["anyrust".to_string()])?.self_signed(&key)?;
        Ok(Self {
            cert: cert.der().clone(),
            key: key.serialize_der(),
        })
    }

    /// Carrega a identidade do disco, ou cria e grava uma nova.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let plain = crate::secret::open(&bytes)
                    .with_context(|| format!("não foi possível abrir {}", path.display()))?;
                if !crate::secret::is_sealed(&bytes) {
                    // Gravado por uma versão que ainda não cifrava.
                    write_private(path, &crate::secret::seal(&plain)?)?;
                }
                let s: Stored = postcard::from_bytes(&plain).with_context(|| {
                    format!("o arquivo de identidade {} está corrompido", path.display())
                })?;
                Ok(Self {
                    cert: s.cert.into(),
                    key: s.key,
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let id = Self::generate()?;
                let bytes = postcard::to_stdvec(&Stored {
                    cert: id.cert.to_vec(),
                    key: id.key.clone(),
                })?;
                write_private(path, &crate::secret::seal(&bytes)?)
                    .with_context(|| format!("não foi possível gravar {}", path.display()))?;
                Ok(id)
            }
            Err(e) => Err(e).with_context(|| format!("não foi possível ler {}", path.display())),
        }
    }

    pub fn id(&self) -> DeviceId {
        DeviceId::from_cert(&self.cert)
    }

    pub fn cert(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    pub fn key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.clone()).into()
    }
}

/// Grava de forma atômica e, no Unix, legível só pelo dono.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trips_through_its_display_form() {
        let id = Identity::generate().unwrap().id();
        assert_eq!(id.to_string().parse::<DeviceId>().unwrap(), id);
    }

    #[test]
    fn rejects_malformed_ids() {
        for bad in ["", "123", "12345678901", "abcdefghij", "0123456789"] {
            assert!(bad.parse::<DeviceId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn identity_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("anyrust-id-{}", rand::random::<u64>()));
        let path = dir.join("identity.bin");
        let a = Identity::load_or_create(&path).unwrap().id();
        let b = Identity::load_or_create(&path).unwrap().id();
        assert_eq!(a, b);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
