//! Junta tudo: um socket que serve para receber e para fazer conexões.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use quinn::{ClientConfig, Connection, Endpoint};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinSet,
};
use tracing::debug;

use crate::{
    DeviceId, HostPlatform, Identity,
    auth::Throttle,
    discovery, host, net,
    protocol::*,
    relay,
    rendezvous::{FromServer, PeerInfo, Ticket, ToServer},
    viewer::{Phase, Viewer},
    wire,
};

/// Vantagem dada ao caminho direto antes de tentar o relay.
const RELAY_DELAY: Duration = Duration::from_millis(1200);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const RECONNECT_TRIES: u32 = 5;

pub struct NodeConfig {
    pub identity: Identity,
    pub name: String,
    pub password: String,
    /// Servidor de encontro, como `exemplo.com` ou `1.2.3.4:21710`.
    pub server: Option<String>,
    pub port: u16,
    pub sharing: bool,
    pub ask_approval: bool,
    /// Ignora os caminhos diretos. Serve para testar o relay.
    pub force_relay: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    Off,
    Connecting,
    Online,
    Failed(String),
}

pub enum NodeEvent {
    Server(ServerStatus),
    ApprovalNeeded {
        peer: DeviceId,
        name: String,
        reply: oneshot::Sender<bool>,
    },
    /// O pedido foi respondido, expirou ou foi cancelado.
    ApprovalClosed,
    WrongPassword {
        peer: DeviceId,
    },
    SessionStarted {
        peer: DeviceId,
        name: String,
    },
    SessionEnded {
        name: String,
    },
    FileReceived {
        path: PathBuf,
    },
}

type Pending = HashMap<DeviceId, Vec<oneshot::Sender<FromServer>>>;

pub(crate) struct Shared {
    pub platform: Arc<dyn HostPlatform>,
    pub throttle: Mutex<Throttle>,
    events: Box<dyn Fn(NodeEvent) + Send + Sync>,
    password: Mutex<String>,
    name: Mutex<String>,
    sharing: AtomicBool,
    ask_approval: AtomicBool,
    session: Mutex<Option<(DeviceId, Connection)>>,
}

/// Libera a vaga de sessão ao sair.
pub(crate) struct Slot {
    shared: Arc<Shared>,
    conn: usize,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut s = self.shared.session.lock().unwrap();
        if s.as_ref().is_some_and(|s| s.1.stable_id() == self.conn) {
            *s = None;
        }
    }
}

impl Shared {
    pub fn info(&self) -> HostInfo {
        HostInfo {
            name: self.name(),
            ..self.platform.info()
        }
    }
    pub fn emit(&self, e: NodeEvent) {
        (self.events)(e);
    }
    pub fn password(&self) -> String {
        self.password.lock().unwrap().clone()
    }
    pub fn name(&self) -> String {
        self.name.lock().unwrap().clone()
    }
    pub fn sharing(&self) -> bool {
        self.sharing.load(Ordering::Relaxed)
    }
    pub fn ask_approval(&self) -> bool {
        self.ask_approval.load(Ordering::Relaxed)
    }

    /// Uma sessão por vez. O mesmo aparelho pode substituir a própria sessão,
    /// o que cobre reconexões.
    pub fn claim_session(self: &Arc<Self>, peer: DeviceId, conn: &Connection) -> Option<Slot> {
        let mut s = self.session.lock().unwrap();
        if let Some((id, old)) = s.as_ref() {
            if *id != peer && old.close_reason().is_none() {
                return None;
            }
            old.close(host::CLOSE_BYE.into(), b"substituida");
        }
        *s = Some((peer, conn.clone()));
        Some(Slot {
            shared: self.clone(),
            conn: conn.stable_id(),
        })
    }
}

pub struct Node {
    shared: Arc<Shared>,
    identity: Identity,
    endpoint: Endpoint,
    client: ClientConfig,
    port: u16,
    /// Endereço do servidor atual. O relay roda na mesma máquina.
    relay_ip: Mutex<Option<IpAddr>>,
    force_relay: bool,
    server_tx: mpsc::UnboundedSender<ServerCmd>,
    rt: tokio::runtime::Handle,
}

enum ServerCmd {
    Use(Option<String>),
    Lookup(DeviceId, oneshot::Sender<FromServer>),
}

/// Resultado da busca por um caminho até o outro aparelho.
struct Path {
    conn: Connection,
    relayed: bool,
    /// O relay usa um socket próprio, que precisa viver tanto quanto a conexão.
    _endpoint: Option<Endpoint>,
}

impl Node {
    /// Precisa ser chamado dentro de um runtime do tokio.
    pub fn start(
        cfg: NodeConfig,
        platform: Arc<dyn HostPlatform>,
        events: impl Fn(NodeEvent) + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        // Se a porta padrão estiver ocupada, qualquer outra serve: o ID leva
        // até ela. Só a conexão digitando o IP precisa da porta padrão.
        let socket = net::bind_udp(cfg.port).or_else(|_| net::bind_udp(0))?;
        let port = socket.local_addr()?.port();
        let endpoint = net::endpoint(
            socket,
            Some(net::server_config(&cfg.identity, ALPN_PEER)?),
        )?;
        let (server_tx, server_rx) = mpsc::unbounded_channel();
        let node = Arc::new(Self {
            shared: Arc::new(Shared {
                platform,
                throttle: Mutex::default(),
                events: Box::new(events),
                password: Mutex::new(cfg.password),
                name: Mutex::new(cfg.name),
                sharing: cfg.sharing.into(),
                ask_approval: cfg.ask_approval.into(),
                session: Mutex::new(None),
            }),
            client: net::client_config(&cfg.identity, ALPN_PEER)?,
            identity: cfg.identity,
            endpoint: endpoint.clone(),
            port,
            relay_ip: Mutex::new(None),
            force_relay: cfg.force_relay,
            server_tx,
            rt: tokio::runtime::Handle::current(),
        });
        tokio::spawn(accept_loop(node.shared.clone(), endpoint));
        let id = node.id();
        tokio::spawn(async move {
            if let Err(e) = discovery::respond(id, port).await {
                tracing::warn!("busca na rede local desligada: {e:#}");
            }
        });
        tokio::spawn(server_loop(node.clone(), cfg.server, server_rx));
        Ok(node)
    }

    pub fn id(&self) -> DeviceId {
        self.identity.id()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn password(&self) -> String {
        self.shared.password()
    }

    pub fn set_password(&self, p: String) {
        *self.shared.password.lock().unwrap() = p;
    }

    /// Nome mostrado do outro lado nas próximas conexões.
    pub fn set_name(&self, n: String) {
        *self.shared.name.lock().unwrap() = n;
    }

    pub fn set_sharing(&self, on: bool) {
        self.shared.sharing.store(on, Ordering::Relaxed);
        if !on {
            self.end_session();
        }
    }

    pub fn set_ask_approval(&self, on: bool) {
        self.shared.ask_approval.store(on, Ordering::Relaxed);
    }

    pub fn set_server(&self, s: Option<String>) {
        let _ = self.server_tx.send(ServerCmd::Use(s));
    }

    /// Encerra a sessão em que este aparelho está sendo controlado.
    pub fn end_session(&self) {
        if let Some((_, c)) = self.shared.session.lock().unwrap().take() {
            c.close(host::CLOSE_BYE.into(), b"");
        }
    }

    /// Conecta por ID (`123 456 7890`) ou por endereço (`192.168.0.10`).
    pub fn connect(
        self: &Arc<Self>,
        target: &str,
        password: &str,
        quality: Quality,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Viewer> {
        let target = Target::parse(target)?;
        if let Target::Id(id) = target
            && id == self.id()
        {
            bail!("esse é o ID deste próprio aparelho");
        }
        let v = Viewer::new(quality, Box::new(wake));
        let (me, viewer, password) = (self.clone(), v.clone(), password.to_string());
        self.rt.spawn(async move {
            let end = me.drive(&viewer, target, &password).await;
            viewer.set_phase(Phase::Ended(end));
        });
        Ok(v)
    }

    async fn drive(&self, v: &Viewer, target: Target, password: &str) -> String {
        let mut connected_before = false;
        let mut tries = 0;
        loop {
            let r = tokio::select! {
                r = self.find_path(&target) => r,
                _ = v.stopped() => return "Sessão encerrada.".into(),
            };
            let r = match r {
                Ok(p) => v.run(p.conn, p.relayed, &self.shared.name(), password).await,
                Err(e) => Err(e),
            };
            if matches!(v.phase(), Phase::Active) {
                connected_before = true;
                tries = 0;
            }
            let e = match r {
                Ok(()) => return "A sessão foi encerrada.".into(),
                Err(e) => e,
            };
            debug!("tentativa falhou: {e:#}");
            tries += 1;
            let refused = e.downcast_ref::<Denied>().is_some();
            if v.is_stopped() || refused || !connected_before || tries > RECONNECT_TRIES {
                return format!("{e}");
            }
            v.set_phase(Phase::Reconnecting);
            tokio::time::sleep(Duration::from_millis(500) * tries).await;
        }
    }

    async fn find_path(&self, target: &Target) -> Result<Path> {
        match target {
            Target::Addr(host, port) => {
                let addrs = tokio::net::lookup_host((host.as_str(), *port))
                    .await
                    .with_context(|| format!("endereço não encontrado: {host}"))?;
                let mut set = JoinSet::new();
                for a in addrs.take(4) {
                    set.spawn(direct(self.endpoint.clone(), self.client.clone(), a, None));
                }
                first(set, "Ninguém respondeu nesse endereço.").await
            }
            Target::Id(id) => self.find_by_id(*id).await,
        }
    }

    async fn find_by_id(&self, id: DeviceId) -> Result<Path> {
        let mut set: JoinSet<Result<Path>> = JoinSet::new();
        let (ep, cfg) = (self.endpoint.clone(), self.client.clone());
        if !self.force_relay {
            set.spawn(async move {
                let addr = discovery::find(id, Duration::from_secs(3))
                    .await
                    .context("não está na rede local")?;
                direct(ep, cfg, addr, Some(id)).await
            });
        }
        let (tx, rx) = oneshot::channel();
        let asked = self.server_tx.send(ServerCmd::Lookup(id, tx)).is_ok();
        let mut not_found = "Aparelho não encontrado. Confira o ID e se o AnyRust está aberto do outro lado.";
        if asked {
            // A busca local corre enquanto o servidor responde. Um relatório de
            // "não encontrado" do servidor não cancela a busca local.
            let answer = tokio::time::timeout(Duration::from_secs(4), rx).await;
            match answer {
                Ok(Ok(FromServer::Peer(p))) => self.try_peer(&mut set, *p, id),
                Ok(Ok(FromServer::SlowDown)) => {
                    not_found = "Muitas buscas seguidas. Espere alguns segundos.";
                }
                Ok(Ok(_)) => {}
                _ => {
                    not_found = "Aparelho não encontrado na rede local, e não há servidor AnyRust conectado para procurar fora dela.";
                }
            }
        }
        first(set, not_found).await
    }

    fn try_peer(&self, set: &mut JoinSet<Result<Path>>, p: PeerInfo, id: DeviceId) {
        let addrs = if self.force_relay { &[] } else { &p.addrs[..] };
        for a in addrs.iter().take(10) {
            set.spawn(direct(
                self.endpoint.clone(),
                self.client.clone(),
                *a,
                Some(id),
            ));
        }
        let relay_ip = *self.relay_ip.lock().unwrap();
        if let (Some(t), Some(relay)) = (p.relay, relay_ip) {
            let cfg = self.client.clone();
            set.spawn(async move {
                tokio::time::sleep(RELAY_DELAY).await;
                let ep = relay_endpoint(SocketAddr::new(relay, t.port), t, None).await?;
                let addr = SocketAddr::new(relay, t.port);
                let mut path = direct(ep.clone(), cfg, addr, Some(id)).await?;
                path.relayed = true;
                path._endpoint = Some(ep);
                Ok(path)
            });
        }
    }

    /// Alguém quer falar conosco: abre passagem no NAT e deixa o relay pronto.
    fn prepare_for(&self, p: PeerInfo, server: IpAddr) {
        if !self.shared.sharing() {
            return;
        }
        let Ok(punch) = net::client_config(&self.identity, ALPN_PUNCH) else {
            return;
        };
        for a in p.addrs.iter().take(10).copied() {
            let (ep, punch) = (self.endpoint.clone(), punch.clone());
            tokio::spawn(async move {
                // O que importa é o pacote sair; a conexão em si falha.
                if let Ok(c) = ep.connect_with(punch, a, "anyrust") {
                    let _ = tokio::time::timeout(Duration::from_secs(3), c).await;
                }
            });
        }
        if let Some(t) = p.relay {
            let (shared, identity) = (self.shared.clone(), self.identity.clone());
            tokio::spawn(async move {
                let r = async {
                    let cfg = net::server_config(&identity, ALPN_PEER)?;
                    let ep =
                        relay_endpoint(SocketAddr::new(server, t.port), t, Some(cfg)).await?;
                    let inc = tokio::time::timeout(Duration::from_secs(20), ep.accept())
                        .await?
                        .context("relay fechado")?;
                    let r = host::handle(shared, inc.await?).await;
                    ep.wait_idle().await;
                    r
                };
                if let Err(e) = r.await {
                    debug!("relay não usado: {e:#}");
                }
            });
        }
    }
}

async fn relay_endpoint(
    addr: SocketAddr,
    t: Ticket,
    server: Option<quinn::ServerConfig>,
) -> Result<Endpoint> {
    let host = server.is_some();
    let s = relay::bind_to_relay(net::bind_udp(0)?, addr, t.token, host).await?;
    net::endpoint(s, server)
}

async fn direct(
    ep: Endpoint,
    cfg: ClientConfig,
    addr: SocketAddr,
    expect: Option<DeviceId>,
) -> Result<Path> {
    let conn = tokio::time::timeout(CONNECT_TIMEOUT, ep.connect_with(cfg, addr, "anyrust")?)
        .await
        .map_err(|_| anyhow!("tempo esgotado"))??;
    if let Some(id) = expect
        && net::peer_id(&conn)? != id
    {
        conn.close(host::CLOSE_DENIED.into(), b"");
        bail!("outro aparelho respondeu em {addr}");
    }
    Ok(Path {
        conn,
        relayed: false,
        _endpoint: None,
    })
}

/// O primeiro caminho que funcionar vence; os outros são cancelados.
async fn first(mut set: JoinSet<Result<Path>>, none: &str) -> Result<Path> {
    while let Some(r) = set.join_next().await {
        match r {
            Ok(Ok(p)) => return Ok(p),
            Ok(Err(e)) => debug!("caminho falhou: {e:#}"),
            Err(e) => debug!("caminho falhou: {e}"),
        }
    }
    Err(anyhow!("{none}"))
}

async fn accept_loop(shared: Arc<Shared>, ep: Endpoint) {
    while let Some(inc) = ep.accept().await {
        let shared = shared.clone();
        tokio::spawn(async move {
            let r = async { host::handle(shared, inc.await?).await };
            if let Err(e) = r.await {
                debug!("conexão recebida terminou: {e:#}");
            }
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Id(DeviceId),
    Addr(String, u16),
}

impl Target {
    fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        if s.is_empty() {
            bail!("digite o ID ou o endereço do outro aparelho");
        }
        if s.chars()
            .all(|c| c.is_ascii_digit() || c.is_whitespace() || c == '-')
        {
            return Ok(Self::Id(s.parse()?));
        }
        let (h, p) = split_host_port(s, DEFAULT_PORT)?;
        Ok(Self::Addr(h, p))
    }
}

/// Entende `host`, `host:porta`, `[ipv6]:porta` e IPv6 puro.
fn split_host_port(s: &str, default: u16) -> Result<(String, u16)> {
    let s = s.trim();
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok((a.ip().to_string(), a.port()));
    }
    if let Ok(ip) = s.trim_matches(['[', ']']).parse::<IpAddr>() {
        return Ok((ip.to_string(), default));
    }
    let (h, p) = match s.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().context("porta inválida")?),
        None => (s, default),
    };
    if h.is_empty() || !h.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)) {
        bail!("endereço inválido: {s}");
    }
    Ok((h.to_string(), p))
}

/// Mantém o registro no servidor, reconectando quando cai.
async fn server_loop(
    node: Arc<Node>,
    mut server: Option<String>,
    mut cmds: mpsc::UnboundedReceiver<ServerCmd>,
) {
    let mut wait = Duration::from_secs(1);
    loop {
        let Some(addr) = server.clone().filter(|s| !s.trim().is_empty()) else {
            node.shared.emit(NodeEvent::Server(ServerStatus::Off));
            match cmds.recv().await {
                Some(ServerCmd::Use(s)) => server = s,
                // Sem servidor: descartar o canal avisa quem perguntou.
                Some(ServerCmd::Lookup(..)) => {}
                None => return,
            }
            continue;
        };
        node.shared.emit(NodeEvent::Server(ServerStatus::Connecting));
        let mut pending = Pending::new();
        let mut online = false;
        let r = serve_registration(&node, &addr, &mut cmds, &mut pending, &mut online).await;
        *node.relay_ip.lock().unwrap() = None;
        if online {
            wait = Duration::from_secs(1);
        }
        match r {
            Ok(new) => {
                server = new;
                continue;
            }
            Err(e) => {
                debug!("servidor: {e:#}");
                node.shared
                    .emit(NodeEvent::Server(ServerStatus::Failed(format!("{e:#}"))));
            }
        }
        let retry = tokio::time::sleep(wait);
        tokio::pin!(retry);
        loop {
            tokio::select! {
                () = &mut retry => break,
                c = cmds.recv() => match c {
                    Some(ServerCmd::Use(s)) => { server = s; break }
                    Some(ServerCmd::Lookup(..)) => {}
                    None => return,
                }
            }
        }
        wait = (wait * 2).min(Duration::from_secs(30));
    }
}

/// Termina com `Ok` quando pedem outro servidor.
async fn serve_registration(
    node: &Node,
    addr: &str,
    cmds: &mut mpsc::UnboundedReceiver<ServerCmd>,
    pending: &mut Pending,
    online: &mut bool,
) -> Result<Option<String>> {
    let (host, port) = split_host_port(addr, SERVER_PORT)?;
    let cfg = net::client_config(&node.identity, ALPN_SERVER)?;
    let mut last = anyhow!("servidor não encontrado: {host}");
    let mut conn = None;
    for a in tokio::net::lookup_host((host.as_str(), port)).await?.take(4) {
        let c = node.endpoint.connect_with(cfg.clone(), a, "anyrust")?;
        match tokio::time::timeout(Duration::from_secs(5), c).await {
            Ok(Ok(c)) => {
                conn = Some(c);
                break;
            }
            Ok(Err(e)) => last = e.into(),
            Err(_) => last = anyhow!("o servidor não respondeu"),
        }
    }
    let conn = conn.ok_or(last)?;
    let server_ip = net::canonical(conn.remote_address()).ip();
    let (mut tx, mut rx) = conn.open_bi().await?;
    wire::send(
        &mut tx,
        &ToServer::Register {
            addrs: net::local_addrs(node.port),
        },
    )
    .await?;
    // `wire::recv` não pode ser interrompido no meio, então a leitura tem uma
    // tarefa só dela.
    let (in_tx, mut in_rx) = mpsc::channel(16);
    let reader = tokio::spawn(async move {
        while let Ok(m) = wire::recv::<FromServer>(&mut rx, wire::MAX_PREAUTH).await {
            if in_tx.send(m).await.is_err() {
                break;
            }
        }
    });
    let _abort = AbortOnDrop(reader);
    loop {
        tokio::select! {
            m = in_rx.recv() => match m.context("o servidor encerrou a conexão")? {
                FromServer::Registered { .. } => {
                    *online = true;
                    *node.relay_ip.lock().unwrap() = Some(server_ip);
                    node.shared.emit(NodeEvent::Server(ServerStatus::Online));
                }
                FromServer::Incoming(p) => node.prepare_for(*p, server_ip),
                FromServer::Peer(p) => answer(pending, p.id, FromServer::Peer(p)),
                FromServer::NotFound { target } => {
                    answer(pending, target, FromServer::NotFound { target });
                }
                FromServer::SlowDown => {
                    for (_, v) in pending.drain() {
                        for t in v {
                            let _ = t.send(FromServer::SlowDown);
                        }
                    }
                }
            },
            c = cmds.recv() => match c.context("encerrando")? {
                ServerCmd::Use(s) => {
                    conn.close(host::CLOSE_BYE.into(), b"");
                    return Ok(s);
                }
                ServerCmd::Lookup(id, t) => {
                    pending.entry(id).or_default().push(t);
                    wire::send(&mut tx, &ToServer::Connect { target: id }).await?;
                }
            },
        }
    }
}

fn answer(pending: &mut Pending, id: DeviceId, m: FromServer) {
    for t in pending.remove(&id).unwrap_or_default() {
        let _ = t.send(m.clone());
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_what_people_type() {
        let addr = |h: &str, p| Target::Addr(h.into(), p);
        assert_eq!(
            Target::parse(" 123 456 7890 ").unwrap(),
            Target::Id(DeviceId(1_234_567_890))
        );
        assert_eq!(Target::parse("192.168.0.10").unwrap(), addr("192.168.0.10", DEFAULT_PORT));
        assert_eq!(Target::parse("192.168.0.10:99").unwrap(), addr("192.168.0.10", 99));
        assert_eq!(Target::parse("[::1]:99").unwrap(), addr("::1", 99));
        assert_eq!(Target::parse("fe80::1").unwrap(), addr("fe80::1", DEFAULT_PORT));
        assert_eq!(Target::parse("pc.local").unwrap(), addr("pc.local", DEFAULT_PORT));
        assert!(Target::parse("").is_err());
        assert!(Target::parse("123").is_err());
        assert!(Target::parse("a b").is_err());
    }
}
