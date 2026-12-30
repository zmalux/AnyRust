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

use crate::{DeviceId, protocol::DISCOVERY_PORT};

const QUERY: &[u8; 5] = b"ANYQ1";
const REPLY: &[u8; 5] = b"ANYP1";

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
pub async fn respond(id: DeviceId, quic_port: u16) -> Result<()> {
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
        }
    }
}

/// Procura `id` na rede local e devolve o primeiro endereço que responder.
pub async fn find(id: DeviceId, wait: Duration) -> Option<SocketAddr> {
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
                return Some(SocketAddr::new(IpAddr::V4(match from.ip() {
                    IpAddr::V4(ip) => ip,
                    IpAddr::V6(_) => continue,
                }), port));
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
    }
}
