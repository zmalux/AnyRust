//! Relay UDP para quando os dois lados estão atrás de NATs que não se deixam
//! atravessar.
//!
//! O relay só copia pacotes. O QUIC vai de ponta a ponta entre os aparelhos,
//! então o servidor não vê a tela, a senha nem o que é digitado.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use rand::Rng;
use tokio::net::UdpSocket;

pub type Token = [u8; 16];

const BIND: &[u8; 6] = b"ANYRB1";
const BOUND: &[u8; 6] = b"ANYRK1";
const TICKET_TTL: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(60);
const MAX_SESSIONS: usize = 4096;

struct Session {
    ends: [Option<SocketAddr>; 2],
    last: Instant,
}

#[derive(Default)]
struct State {
    sessions: HashMap<Token, Session>,
    routes: HashMap<SocketAddr, (Token, usize)>,
}

#[derive(Clone, Default)]
pub struct Relay(Arc<Mutex<State>>);

impl Relay {
    /// Cria uma passagem de uso único para dois aparelhos.
    pub fn ticket(&self) -> Option<Token> {
        let mut st = self.0.lock().unwrap();
        if st.sessions.len() >= MAX_SESSIONS {
            return None;
        }
        let token: Token = rand::rng().random();
        st.sessions.insert(
            token,
            Session {
                ends: [None, None],
                last: Instant::now(),
            },
        );
        Some(token)
    }

    /// Decide o que fazer com um pacote: para onde enviar e o quê.
    fn route<'a>(&self, from: SocketAddr, pkt: &'a [u8]) -> Option<(SocketAddr, &'a [u8])> {
        let mut st = self.0.lock().unwrap();
        let st = &mut *st;
        if let Some(rest) = pkt.strip_prefix(BIND) {
            let (side, token) = rest.split_first()?;
            let side = usize::from(*side);
            let token: Token = token.try_into().ok()?;
            let s = st.sessions.get_mut(&token)?;
            let end = s.ends.get_mut(side)?;
            // O primeiro a chegar fica com a vaga.
            if end.is_some_and(|a| a != from) {
                return None;
            }
            *end = Some(from);
            s.last = Instant::now();
            st.routes.insert(from, (token, side));
            return Some((from, BOUND));
        }
        let (token, side) = st.routes.get(&from)?;
        let s = st.sessions.get_mut(token)?;
        s.last = Instant::now();
        Some((s.ends[1 - side]?, pkt))
    }

    fn sweep(&self, now: Instant) {
        let mut st = self.0.lock().unwrap();
        let st = &mut *st;
        st.sessions.retain(|_, s| {
            let ttl = if s.ends.iter().all(Option::is_some) {
                IDLE
            } else {
                TICKET_TTL
            };
            now.duration_since(s.last) < ttl
        });
        st.routes.retain(|_, r| st.sessions.contains_key(&r.0));
    }

    pub async fn run(self, socket: UdpSocket) -> Result<()> {
        let socket = Arc::new(socket);
        let mut buf = vec![0u8; 65536];
        let mut sweep = tokio::time::interval(Duration::from_secs(10));
        loop {
            tokio::select! {
                _ = sweep.tick() => self.sweep(Instant::now()),
                r = socket.recv_from(&mut buf) => {
                    let Ok((n, from)) = r else { continue };
                    if let Some((to, pkt)) = self.route(from, &buf[..n]) {
                        // UDP pode perder pacotes; o QUIC retransmite.
                        let _ = socket.try_send_to(pkt, to);
                    }
                }
            }
        }
    }
}

/// Registra um socket no relay antes de entregá-lo ao QUIC.
pub async fn bind_to_relay(
    socket: std::net::UdpSocket,
    relay: SocketAddr,
    token: Token,
    host: bool,
) -> Result<std::net::UdpSocket> {
    socket.set_nonblocking(true)?;
    let relay = match (socket.local_addr()?, relay) {
        (SocketAddr::V6(_), SocketAddr::V4(v4)) => {
            SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port())
        }
        _ => relay,
    };
    let s = UdpSocket::from_std(socket)?;
    let msg = [BIND.as_slice(), &[u8::from(host)], &token].concat();
    let mut buf = [0u8; 2048];
    for _ in 0..12 {
        s.send_to(&msg, relay).await?;
        let wait = tokio::time::Instant::now() + Duration::from_millis(250);
        while let Ok(r) = tokio::time::timeout_at(wait, s.recv_from(&mut buf)).await {
            if let Ok((n, from)) = r
                && from == relay
                && &buf[..n] == BOUND
            {
                return Ok(s.into_std()?);
            }
        }
    }
    bail!("o servidor intermediário não respondeu")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(side: u8, token: &Token) -> Vec<u8> {
        [BIND.as_slice(), &[side], token].concat()
    }

    #[test]
    fn forwards_only_between_the_two_ends() {
        let r = Relay::default();
        let t = r.ticket().unwrap();
        let [a, b, c]: [SocketAddr; 3] =
            ["1.1.1.1:1", "2.2.2.2:2", "3.3.3.3:3"].map(|s| s.parse().unwrap());
        assert_eq!(r.route(a, &bind(0, &t)), Some((a, BOUND.as_slice())));
        assert_eq!(r.route(a, b"oi"), None, "o outro lado ainda não chegou");
        assert!(r.route(b, &bind(1, &t)).is_some());
        assert_eq!(r.route(a, b"oi"), Some((b, b"oi".as_slice())));
        assert_eq!(r.route(b, b"ola"), Some((a, b"ola".as_slice())));
        assert_eq!(r.route(c, &bind(1, &t)), None, "vaga já ocupada");
        assert_eq!(r.route(c, b"x"), None);
    }

    #[test]
    fn unknown_tokens_are_ignored_and_old_sessions_expire() {
        let r = Relay::default();
        let a: SocketAddr = "1.1.1.1:1".parse().unwrap();
        assert_eq!(r.route(a, &bind(0, &[7; 16])), None);
        let t = r.ticket().unwrap();
        r.route(a, &bind(0, &t));
        r.sweep(Instant::now() + TICKET_TTL);
        assert_eq!(r.route(a, &bind(0, &t)), None);
    }
}
