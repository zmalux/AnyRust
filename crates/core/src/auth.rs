//! Autenticação por senha com SPAKE2, amarrada à conexão TLS.
//!
//! A senha nunca trafega. Quem intercepta não consegue testá-la offline, e um
//! intermediário que abra duas conexões TLS é detectado, porque a confirmação
//! inclui material exportado da sessão TLS, que é diferente em cada conexão.

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use hmac::{Hmac, Mac};
use rand::Rng;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity as SpakeId, Password, Spake2};

const ID_VIEWER: &[u8] = b"anyrust v1 viewer";
const ID_HOST: &[u8] = b"anyrust v1 host";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Viewer,
    Host,
}

pub struct Pake {
    role: Role,
    state: Spake2<Ed25519Group>,
}

pub struct SessionKey(Vec<u8>);

impl Pake {
    pub fn start(role: Role, password: &str) -> (Self, Vec<u8>) {
        let pw = Password::new(normalize(password).as_bytes());
        let (v, h) = (SpakeId::new(ID_VIEWER), SpakeId::new(ID_HOST));
        let (state, msg) = match role {
            Role::Viewer => Spake2::<Ed25519Group>::start_a(&pw, &v, &h),
            Role::Host => Spake2::<Ed25519Group>::start_b(&pw, &v, &h),
        };
        (Self { role, state }, msg)
    }

    pub fn finish(self, peer_msg: &[u8]) -> Result<(Role, SessionKey)> {
        let key = self
            .state
            .finish(peer_msg)
            .map_err(|_| anyhow!("mensagem de autenticação inválida"))?;
        Ok((self.role, SessionKey(key)))
    }
}

impl SessionKey {
    fn mac(&self, who: Role, binding: &[u8]) -> Hmac<Sha256> {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC aceita qualquer chave");
        m.update(if who == Role::Viewer {
            b"viewer:"
        } else {
            b"host--:"
        });
        m.update(binding);
        m
    }

    /// Prova que `who` conhece a senha nesta conexão.
    pub fn proof(&self, who: Role, binding: &[u8]) -> Vec<u8> {
        self.mac(who, binding).finalize().into_bytes().to_vec()
    }

    /// Verifica a prova em tempo constante.
    pub fn verify(&self, who: Role, binding: &[u8], proof: &[u8]) -> bool {
        self.mac(who, binding).verify_slice(proof).is_ok()
    }
}

/// Ignora espaços e traços, que só existem para facilitar a leitura.
fn normalize(p: &str) -> String {
    p.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

/// Senha temporária de 8 caracteres, sem os que se confundem (0/o, 1/l/i).
pub fn random_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rng();
    let mut s = String::with_capacity(9);
    for i in 0..8 {
        if i == 4 {
            s.push('-');
        }
        s.push(ALPHABET[rng.random_range(0..ALPHABET.len())] as char);
    }
    s
}

/// Freio contra tentativa e erro.
///
/// Cada tentativa conta como falha até dar certo, então abrir várias conexões
/// ao mesmo tempo não rende tentativas extras.
#[derive(Default)]
pub struct Throttle {
    failures: u32,
    locked_until: Option<Instant>,
}

impl Throttle {
    pub const MAX_FAILURES: u32 = 5;
    pub const LOCK: Duration = Duration::from_secs(30);

    /// Registra o início de uma tentativa, ou devolve quanto falta para liberar.
    pub fn begin(&mut self, now: Instant) -> std::result::Result<(), Duration> {
        if let Some(until) = self.locked_until {
            if now < until {
                return Err(until - now);
            }
            self.locked_until = None;
            self.failures = 0;
        }
        self.failures += 1;
        if self.failures >= Self::MAX_FAILURES {
            self.locked_until = Some(now + Self::LOCK);
        }
        Ok(())
    }

    pub fn success(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pw_v: &str, pw_h: &str, bind_v: &[u8], bind_h: &[u8]) -> bool {
        let (v, mv) = Pake::start(Role::Viewer, pw_v);
        let (h, mh) = Pake::start(Role::Host, pw_h);
        let (_, kv) = v.finish(&mh).unwrap();
        let (_, kh) = h.finish(&mv).unwrap();
        let host_ok = kh.verify(Role::Viewer, bind_h, &kv.proof(Role::Viewer, bind_v));
        let viewer_ok = kv.verify(Role::Host, bind_v, &kh.proof(Role::Host, bind_h));
        assert_eq!(host_ok, viewer_ok);
        host_ok
    }

    #[test]
    fn right_password_passes_and_wrong_fails() {
        assert!(run("abcd-efgh", "abcd efgh", b"x", b"x"));
        assert!(!run("abcd-efgh", "abcd-efgj", b"x", b"x"));
    }

    #[test]
    fn man_in_the_middle_is_detected() {
        assert!(!run("abcd-efgh", "abcd-efgh", b"tls 1", b"tls 2"));
    }

    #[test]
    fn a_proof_cannot_be_reflected_back() {
        let (v, mv) = Pake::start(Role::Viewer, "p");
        let (h, _) = Pake::start(Role::Host, "p");
        drop(v);
        let (_, kh) = h.finish(&mv).unwrap();
        assert!(!kh.verify(Role::Viewer, b"x", &kh.proof(Role::Host, b"x")));
    }

    #[test]
    fn throttle_locks_and_recovers() {
        let mut t = Throttle::default();
        let now = Instant::now();
        for _ in 0..Throttle::MAX_FAILURES {
            assert!(t.begin(now).is_ok());
        }
        assert!(t.begin(now).is_err());
        assert!(t.begin(now + Throttle::LOCK).is_ok());
        t.success();
        assert!(t.begin(now).is_ok());
    }
}
