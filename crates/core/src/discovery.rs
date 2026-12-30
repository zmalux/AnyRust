//! Descoberta na rede local, para conectar pelo ID sem servidor nenhum.
//!
//! A resposta não é confiável por si só. Quem conecta confere se o certificado
//! do aparelho corresponde ao ID pedido.

use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use anyhow::Result;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::{net::UdpSocket, time::Instant};

use crate::{
    DeviceId,
    protocol::{DISCOVERY_PORT, Platform},
};

const QUERY: &[u8; 5] = b"ANYQ1";
const REPLY: &[u8; 5] = b"ANYP1";
const SCAN: &[u8; 5] = b"ANYQ2";
const HERE: &[u8; 5] = b"ANYP2";
const MAX_NAME: usize = 48;

/// Aparelho visto na rede local. O nome é o que ele diz de si mesmo.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: DeviceId,
    pub name: String,
    pub platform: Platform,
}

fn here(id: DeviceId, (platform, name): (Platform, String)) -> Vec<u8> {
    let name: String = name.chars().take(MAX_NAME).collect();
    let body = postcard::to_stdvec(&(id.0, platform, name)).expect("sempre serializa");
    [HERE.as_slice(), &body].concat()
}

fn parse_here(b: &[u8]) -> Option<Found> {
    let (id, platform, name): (u64, Platform, String) =
        postcard::from_bytes(b.strip_prefix(HERE)?).ok()?;
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    Some(Found {
        id: DeviceId(id),
        name,
        platform,
    })
}

fn query(id: DeviceId) -> Vec<u8> {
    [QUERY.as_slice(), &id.0.to_be_bytes()].concat()
}

fn parse_query(b: &[u8]) -> Option<DeviceId> {
    let rest = b.strip_prefix(QUERY)?;
    Some(DeviceId(u64::from_be_bytes(rest.try_into().ok()?)))
}

fn reply(id: DeviceId, port: u16) -> Vec<u8> {
    [REPLY.as_slice(), &id.0.to_be_bytes(), &port.to_be_bytes()].concat()
}

fn parse_reply(b: &[u8]) -> Option<(DeviceId, u16)> {
    let rest = b.strip_prefix(REPLY)?;
    if rest.len() != 10 {
        return None;
    }
    let id = u64::from_be_bytes(rest[..8].try_into().ok()?);
    Some((DeviceId(id), u16::from_be_bytes([rest[8], rest[9]])))
}

/// Responde a quem procurar por `id` na rede local.
///
/// `hello` diz nome e sistema para quem estiver listando a rede, ou `None` para
/// ficar de fora da lista.
pub async fn respond(
    id: DeviceId,
    quic_port: u16,
    hello: impl Fn() -> Option<(Platform, String)>,
) -> Result<()> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).into())?;
    let s = UdpSocket::from_std(s.into())?;
    let mut buf = [0u8; 64];
    loop {
        // No Windows, um ICMP de porta fechada aparece como erro de leitura.
        let Ok((n, from)) = s.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if parse_query(&buf[..n]) == Some(id) {
            let _ = s.send_to(&reply(id, quic_port), from).await;
        } else if buf[..n] == *SCAN
            && let Some(h) = hello()
        {
            let _ = s.send_to(&here(id, h), from).await;
        }
    }
}

/// Socket pronto para perguntar a todos, e para onde mandar.
async fn broadcaster() -> Option<(UdpSocket, HashSet<Ipv4Addr>)> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    s.set_broadcast(true).ok()?;
    let mut targets: HashSet<Ipv4Addr> = [Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST].into();
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(v4) = &i.addr
            && let Some(b) = v4.broadcast
        {
            targets.insert(b);
        }
    }
    Some((s, targets))
}

/// Lista os aparelhos da rede local, menos `me`.
pub async fn scan(me: DeviceId, wait: Duration) -> Vec<Found> {
    let Some((s, targets)) = broadcaster().await else {
        return Vec::new();
    };
    let deadline = Instant::now() + wait;
    let mut found: Vec<Found> = Vec::new();
    let mut buf = [0u8; 256];
    while Instant::now() < deadline && found.len() < 64 {
        for t in &targets {
            let _ = s.send_to(SCAN, (*t, DISCOVERY_PORT)).await;
        }
        let round = (Instant::now() + Duration::from_millis(400)).min(deadline);
        while let Ok(r) = tokio::time::timeout_at(round, s.recv_from(&mut buf)).await {
            let Ok((n, _)) = r else { continue };
            if let Some(f) = parse_here(&buf[..n])
                && f.id != me
                && !found.iter().any(|x| x.id == f.id)
            {
                found.push(f);
            }
        }
    }
    found.sort_by_key(|f| f.name.to_lowercase());
    found
}

/// Procura `id` na rede local e devolve o primeiro endereço que responder.
pub async fn find(id: DeviceId, wait: Duration) -> Option<SocketAddr> {
    let (s, targets) = broadcaster().await?;
    let deadline = Instant::now() + wait;
    let mut buf = [0u8; 64];
    while Instant::now() < deadline {
        for t in &targets {
            let _ = s.send_to(&query(id), (*t, DISCOVERY_PORT)).await;
        }
        let round = (Instant::now() + Duration::from_millis(300)).min(deadline);
        while let Ok(r) = tokio::time::timeout_at(round, s.recv_from(&mut buf)).await {
            let Ok((n, from)) = r else { continue };
            if let Some((got, port)) = parse_reply(&buf[..n])
                && got == id
            {
                return Some(SocketAddr::new(
                    IpAddr::V4(match from.ip() {
                        IpAddr::V4(ip) => ip,
                        IpAddr::V6(_) => continue,
                    }),
                    port,
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_round_trip_and_reject_garbage() {
        let id = DeviceId(1_234_567_890);
        assert_eq!(parse_query(&query(id)), Some(id));
        assert_eq!(parse_reply(&reply(id, 21700)), Some((id, 21700)));
        assert_eq!(parse_query(b"ANYQ1abc"), None);
        assert_eq!(parse_reply(&query(id)), None);
        let f = parse_here(&here(id, (Platform::Android, "Celular\n da Ana".into()))).unwrap();
        assert_eq!(
            (f.id, f.platform, f.name.as_str()),
            (id, Platform::Android, "Celular da Ana")
        );
        assert_eq!(parse_here(b"ANYP2"), None);
    }
}
