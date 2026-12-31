//! Servidor de encontro: diz a cada aparelho onde o outro está.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing::{debug, info};

use crate::{
    DeviceId, Identity, net,
    protocol::ALPN_SERVER,
    relay::{Relay, Token},
    wire,
};

const MAX_ADDRS: usize = 8;
const MAX_DEVICES: usize = 100_000;

#[derive(Serialize, Deserialize, Debug)]
pub enum ToServer {
    Register { addrs: Vec<SocketAddr> },
    Connect { target: DeviceId },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum FromServer {
    Registered {
        id: DeviceId,
        observed: SocketAddr,
    },
    /// Resposta a `Connect`.
    Peer(Box<PeerInfo>),
    NotFound {
        target: DeviceId,
    },
    SlowDown,
    /// Alguém quer falar com este aparelho.
    Incoming(Box<PeerInfo>),
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PeerInfo {
    pub id: DeviceId,
    pub addrs: Vec<SocketAddr>,
    pub relay: Option<Ticket>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy)]
pub struct Ticket {
    /// O relay fica no mesmo endereço do servidor, nesta porta.
    pub port: u16,
    pub token: Token,
}

struct Device {
    session: u64,
    /// Consultada na hora da busca: o endereço muda quando o aparelho troca de rede.
    conn: quinn::Connection,
    local: Vec<SocketAddr>,
    tx: mpsc::Sender<FromServer>,
}

impl Device {
    fn addrs(&self) -> Vec<SocketAddr> {
        addrs_of(&self.conn, &self.local)
    }
}

fn addrs_of(conn: &quinn::Connection, local: &[SocketAddr]) -> Vec<SocketAddr> {
    let observed = net::canonical(conn.remote_address());
    let mut v = vec![observed];
    v.extend(local.iter().copied().filter(|a| *a != observed));
    v
}

type Devices = Arc<Mutex<HashMap<DeviceId, Device>>>;

pub struct Server {
    endpoint: quinn::Endpoint,
    relay_port: u16,
    relay: Relay,
    relay_socket: tokio::net::UdpSocket,
}

impl Server {
    pub fn bind(id: &Identity, port: u16) -> Result<Self> {
        let sock = net::bind_udp(port).with_context(|| format!("porta UDP {port} ocupada"))?;
        let port = sock.local_addr()?.port();
        // Com porta 0 (testes), o relay também usa uma porta qualquer.
        let want = port.checked_add(1).unwrap_or(0);
        let relay = net::bind_udp(want).or_else(|_| net::bind_udp(0))?;
        relay.set_nonblocking(true)?;
        Ok(Self {
            endpoint: net::endpoint(sock, Some(net::server_config(id, ALPN_SERVER)?))?,
            relay_port: relay.local_addr()?.port(),
            relay: Relay::default(),
            relay_socket: tokio::net::UdpSocket::from_std(relay)?,
        })
    }

    pub fn port(&self) -> u16 {
        self.endpoint.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    pub fn relay_port(&self) -> u16 {
        self.relay_port
    }

    pub async fn run(self) -> Result<()> {
        let devices = Devices::default();
        tokio::spawn(self.relay.clone().run(self.relay_socket));
        let mut session = 0;
        while let Some(incoming) = self.endpoint.accept().await {
            // Confirma o endereço antes de gastar processamento, contra
            // inundação com endereço forjado.
            if !incoming.remote_address_validated() {
                let _ = incoming.retry();
                continue;
            }
            session += 1;
            let (devices, relay, port) = (devices.clone(), self.relay.clone(), self.relay_port);
            tokio::spawn(async move {
                if let Err(e) = serve(incoming, devices, relay, port, session).await {
                    debug!("conexão encerrada: {e:#}");
                }
            });
        }
        Ok(())
    }
}

async fn serve(
    incoming: quinn::Incoming,
    devices: Devices,
    relay: Relay,
    relay_port: u16,
    session: u64,
) -> Result<()> {
    let conn = tokio::time::timeout(Duration::from_secs(10), incoming).await??;
    let id = crate::link::Connection::from(conn.clone()).peer_id()?;
    let observed = net::canonical(conn.remote_address());
    let (mut send, mut recv) =
        tokio::time::timeout(Duration::from_secs(10), conn.accept_bi()).await??;
    let ToServer::Register { mut addrs } = wire::recv(&mut recv, wire::MAX_PREAUTH).await? else {
        bail!("esperava registro");
    };
    addrs.truncate(MAX_ADDRS);

    let (tx, mut rx) = mpsc::channel(16);
    {
        let mut d = devices.lock().unwrap();
        if d.len() >= MAX_DEVICES && !d.contains_key(&id) {
            bail!("servidor cheio");
        }
        d.insert(
            id,
            Device {
                session,
                conn: conn.clone(),
                local: addrs.clone(),
                tx: tx.clone(),
            },
        );
    }
    info!(%id, "aparelho conectado");
    let _guard = Unregister {
        devices: devices.clone(),
        id,
        session,
    };
    wire::send(&mut send, &FromServer::Registered { id, observed }).await?;

    let writer = async {
        while let Some(m) = rx.recv().await {
            wire::send(&mut send, &m).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let reader = async {
        // Limita buscas para ninguém varrer IDs em massa.
        let (mut budget, mut last) = (10.0f64, Instant::now());
        loop {
            match wire::recv(&mut recv, wire::MAX_PREAUTH).await? {
                ToServer::Register { .. } => bail!("registro repetido"),
                ToServer::Connect { target } => {
                    let now = Instant::now();
                    budget = (budget + now.duration_since(last).as_secs_f64() * 0.5).min(10.0);
                    last = now;
                    if budget < 1.0 {
                        tx.send(FromServer::SlowDown).await?;
                        continue;
                    }
                    budget -= 1.0;
                    let found = {
                        let d = devices.lock().unwrap();
                        d.get(&target).map(|t| (t.addrs(), t.tx.clone()))
                    };
                    let Some((target_addrs, target_tx)) = found else {
                        tx.send(FromServer::NotFound { target }).await?;
                        continue;
                    };
                    let ticket = relay.ticket().map(|token| Ticket {
                        port: relay_port,
                        token,
                    });
                    let _ = target_tx.try_send(FromServer::Incoming(Box::new(PeerInfo {
                        id,
                        addrs: addrs_of(&conn, &addrs),
                        relay: ticket,
                    })));
                    tx.send(FromServer::Peer(Box::new(PeerInfo {
                        id: target,
                        addrs: target_addrs,
                        relay: ticket,
                    })))
                    .await?;
                }
            }
        }
        #[allow(unreachable_code)]
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! { r = writer => r, r = reader => r }
}

struct Unregister {
    devices: Devices,
    id: DeviceId,
    session: u64,
}

impl Drop for Unregister {
    fn drop(&mut self) {
        let mut d = self.devices.lock().unwrap();
        // Não apaga o registro de uma reconexão mais nova.
        if d.get(&self.id).is_some_and(|x| x.session == self.session) {
            d.remove(&self.id);
        }
        info!(id = %self.id, "aparelho saiu");
    }
}
