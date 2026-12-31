//! Junta tudo: um socket que serve para receber e para fazer conexões.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use quinn::{ClientConfig, Endpoint};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
};
use tracing::debug;

use crate::{
    DeviceId, HostPlatform, Identity,
    auth::Throttle,
    discovery, host,
    internet::{self, Relays},
    link::Connection,
    net,
    protocol::*,
    relay,
    rendezvous::{FromServer, PeerInfo, Ticket, ToServer},
    viewer::{Entry, Phase, UsePassword, Viewer},
    wire,
};

/// Vantagem dada à rede local antes de sair para a internet.
const LOCAL_FIRST: Duration = Duration::from_millis(600);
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
    /// Pergunta mesmo a quem sabe a senha.
    pub ask_approval: bool,
    /// Aceita pedidos sem senha, respondidos na tela.
    pub interactive: bool,
    /// Aparece para outros AnyRust da rede local.
    pub discoverable: bool,
    pub perms: Perms,
    /// Impressões digitais de quem entra sem perguntar.
    pub trusted: Vec<String>,
    /// Acesso pela internet sem servidor próprio.
    pub internet: bool,
    pub relays: Relays,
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

/// Se outros aparelhos acham este pela internet, só com o ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InternetStatus {
    Off,
    Connecting,
    Online,
}

pub enum NodeEvent {
    Server(ServerStatus),
    Internet(InternetStatus),
    ApprovalNeeded {
        peer: DeviceId,
        name: String,
        knows_password: bool,
        /// `None` recusa.
        reply: oneshot::Sender<Option<Perms>>,
    },
    /// O pedido foi respondido, expirou ou foi cancelado.
    ApprovalClosed,
    WrongPassword {
        peer: DeviceId,
    },
    /// Entrou com senha e pediu para não precisar mais dela.
    Trusted {
        fingerprint: String,
        name: String,
    },
    SessionStarted {
        peer: DeviceId,
        name: String,
        perms: Perms,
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
    /// Arquivos chegando ao mesmo tempo.
    pub files: tokio::sync::Semaphore,
    events: Box<dyn Fn(NodeEvent) + Send + Sync>,
    password: Mutex<String>,
    name: Mutex<String>,
    sharing: AtomicBool,
    ask_approval: AtomicBool,
    interactive: AtomicBool,
    pub discoverable: AtomicBool,
    default_perms: Mutex<Perms>,
    perms: Mutex<Perms>,
    trusted: Mutex<Vec<String>>,
    pub asks: Mutex<host::Asks>,
    resume: Mutex<Option<Resume>>,
    /// Última conexão encerrada por quem está neste aparelho.
    ended: Mutex<Option<(bool, usize)>>,
    session: Mutex<Option<(DeviceId, Connection)>>,
}

/// Permite voltar a uma sessão que caiu sem perguntar de novo.
struct Resume {
    fingerprint: String,
    secret: String,
    perms: Perms,
    /// `None` enquanto a sessão está de pé.
    until: Option<Instant>,
}

/// Quanto tempo uma sessão que caiu pode ser retomada.
const RESUME_WINDOW: Duration = Duration::from_secs(90);

/// Libera a vaga de sessão ao sair.
pub(crate) struct Slot {
    shared: Arc<Shared>,
    conn: (bool, usize),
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
        let info = self.platform.info();
        let perms = self.perms();
        HostInfo {
            name: self.name(),
            can_control: info.can_control && perms.control,
            perms,
            ..info
        }
    }
    pub fn perms(&self) -> Perms {
        *self.perms.lock().unwrap()
    }
    pub fn set_perms(&self, p: Perms) {
        *self.perms.lock().unwrap() = p;
        if let Some(r) = self.resume.lock().unwrap().as_mut() {
            r.perms = p;
        }
    }
    pub fn default_perms(&self) -> Perms {
        *self.default_perms.lock().unwrap()
    }
    pub fn interactive(&self) -> bool {
        self.interactive.load(Ordering::Relaxed)
    }
    /// A lista só vale enquanto houver senha: sem ela, ninguém entra sozinho.
    pub fn is_trusted(&self, fingerprint: &str) -> bool {
        !self.password().is_empty()
            && !self.ask_approval()
            && self
                .trusted
                .lock()
                .unwrap()
                .iter()
                .any(|t| t == fingerprint)
    }
    pub fn trust(&self, fingerprint: &str) {
        let mut t = self.trusted.lock().unwrap();
        if !t.iter().any(|t| t == fingerprint) {
            t.push(fingerprint.into());
        }
    }
    pub fn in_session_with_other(&self, peer: DeviceId) -> bool {
        let s = self.session.lock().unwrap();
        s.as_ref()
            .is_some_and(|(id, c)| *id != peer && !c.is_closed())
    }
    pub fn new_resume(&self, fingerprint: &str) -> String {
        let secret = format!("{:032x}", rand::random::<u128>());
        *self.resume.lock().unwrap() = Some(Resume {
            fingerprint: fingerprint.into(),
            secret: secret.clone(),
            perms: self.perms(),
            until: None,
        });
        secret
    }
    pub fn resumable(&self, fingerprint: &str) -> Option<(String, Perms)> {
        let r = self.resume.lock().unwrap();
        r.as_ref()
            .filter(|r| r.fingerprint == fingerprint)
            .filter(|r| r.until.is_none_or(|t| Instant::now() < t))
            .map(|r| (r.secret.clone(), r.perms))
    }
    pub fn session_over(&self, fingerprint: &str, dropped: bool) {
        let mut r = self.resume.lock().unwrap();
        // Uma sessão mais nova pode já ter ocupado o lugar.
        if self
            .session
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| !s.1.is_closed())
        {
            return;
        }
        if dropped {
            if let Some(r) = r.as_mut().filter(|r| r.fingerprint == fingerprint) {
                r.until = Some(Instant::now() + RESUME_WINDOW);
            }
        } else {
            *r = None;
        }
    }
    pub fn ended_here(&self, conn: &Connection) -> bool {
        *self.ended.lock().unwrap() == Some(conn.stable_id())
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
            if *id != peer && !old.is_closed() {
                return None;
            }
            old.close(host::CLOSE_BYE, b"substituida");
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
    relays: Relays,
    internet: internet::Slot,
    internet_on: watch::Sender<bool>,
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
        let endpoint = net::endpoint(socket, Some(net::server_config(&cfg.identity, ALPN_PEER)?))?;
        let (server_tx, server_rx) = mpsc::unbounded_channel();
        let node = Arc::new(Self {
            shared: Arc::new(Shared {
                files: tokio::sync::Semaphore::new(4),
                platform,
                throttle: Mutex::default(),
                events: Box::new(events),
                password: Mutex::new(cfg.password),
                name: Mutex::new(cfg.name),
                sharing: cfg.sharing.into(),
                ask_approval: cfg.ask_approval.into(),
                interactive: cfg.interactive.into(),
                discoverable: cfg.discoverable.into(),
                default_perms: Mutex::new(cfg.perms),
                perms: Mutex::new(cfg.perms),
                trusted: Mutex::new(cfg.trusted),
                asks: Mutex::default(),
                resume: Mutex::new(None),
                ended: Mutex::new(None),
                session: Mutex::new(None),
            }),
            client: net::client_config(&cfg.identity, ALPN_PEER)?,
            identity: cfg.identity,
            endpoint: endpoint.clone(),
            port,
            relay_ip: Mutex::new(None),
            force_relay: cfg.force_relay,
            server_tx,
            relays: cfg.relays,
            internet: internet::Slot::default(),
            internet_on: watch::channel(cfg.internet).0,
            rt: tokio::runtime::Handle::current(),
        });
        tokio::spawn(accept_loop(node.shared.clone(), endpoint));
        let (id, s) = (node.id(), node.shared.clone());
        tokio::spawn(async move {
            let hello = || {
                let on = s.sharing() && s.discoverable.load(Ordering::Relaxed);
                on.then(|| (Platform::current(), s.name()))
            };
            if let Err(e) = discovery::respond(id, port, hello).await {
                tracing::warn!("busca na rede local desligada: {e:#}");
            }
        });
        tokio::spawn(internet_loop(node.clone()));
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

    pub fn set_interactive(&self, on: bool) {
        self.shared.interactive.store(on, Ordering::Relaxed);
    }

    pub fn set_discoverable(&self, on: bool) {
        self.shared.discoverable.store(on, Ordering::Relaxed);
    }

    /// Vale para as próximas sessões.
    pub fn set_default_perms(&self, p: Perms) {
        *self.shared.default_perms.lock().unwrap() = p;
    }

    /// Vale para a sessão que está acontecendo agora.
    pub fn set_perms(&self, p: Perms) {
        self.shared.set_perms(p);
    }

    pub fn set_trusted(&self, t: Vec<String>) {
        *self.shared.trusted.lock().unwrap() = t;
    }

    /// Outros AnyRust na rede local.
    pub async fn scan(&self, wait: Duration) -> Vec<discovery::Found> {
        discovery::scan(self.id(), wait).await
    }

    pub fn set_internet(&self, on: bool) {
        self.internet_on.send_if_modified(|v| {
            let changed = *v != on;
            *v = on;
            changed
        });
    }

    pub fn set_server(&self, s: Option<String>) {
        let _ = self.server_tx.send(ServerCmd::Use(s));
    }

    /// Encerra a sessão em que este aparelho está sendo controlado.
    pub fn end_session(&self) {
        if let Some((_, c)) = self.shared.session.lock().unwrap().take() {
            *self.shared.ended.lock().unwrap() = Some(c.stable_id());
            c.close(host::CLOSE_BYE, b"");
        }
    }

    /// Conecta por ID (`123 456 7890`) ou por endereço (`192.168.0.10`).
    pub fn connect(
        self: &Arc<Self>,
        target: &str,
        entry: Entry,
        quality: Quality,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Viewer> {
        let target = Target::parse(target)?;
        if let Target::Id(id) = target
            && id == self.id()
        {
            bail!("esse é o ID deste próprio aparelho");
        }
        let v = Viewer::new(quality, entry, Box::new(wake));
        let (me, viewer) = (self.clone(), v.clone());
        self.rt.spawn(async move {
            let end = me.drive(&viewer, target).await;
            viewer.set_phase(Phase::Ended(end));
        });
        Ok(v)
    }

    async fn drive(&self, v: &Viewer, target: Target) -> String {
        let mut connected_before = false;
        let mut tries = 0;
        loop {
            let r = tokio::select! {
                r = self.find_path(&target) => r,
                _ = v.stopped() => return "Sessão encerrada.".into(),
            };
            let r = match r {
                Ok(p) => {
                    let by_id = matches!(target, Target::Id(_));
                    v.run(p.conn, p.relayed, &self.shared.name(), by_id).await
                }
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
            if v.is_stopped() {
                return format!("{e}");
            }
            if e.is::<UsePassword>() {
                v.set_phase(Phase::Connecting);
                continue;
            }
            let denied = e.downcast_ref::<Denied>();
            if let Some(d @ (Denied::WrongPassword | Denied::NeedsPassword)) = denied {
                let wrong = *d == Denied::WrongPassword;
                v.set_phase(Phase::Password { wrong });
                tokio::select! {
                    () = v.password_given() => {}
                    () = v.stopped() => return "Sessão encerrada.".into(),
                }
                v.set_phase(Phase::Connecting);
                continue;
            }
            tries += 1;
            if denied.is_some() || !connected_before || tries > RECONNECT_TRIES {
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
        let internet = self.internet.lock().unwrap().clone();
        let mut not_found = "Aparelho não encontrado na sua rede. Confira o ID, se o AnyRust está aberto do outro lado e se os dois estão no mesmo Wi-Fi. Uma VPN ligada, como a Mullvad, também pode bloquear a rede local.";
        if let Some(net) = internet {
            not_found = if internet::is_reachable(&net) {
                "Aparelho não encontrado. Confira o ID e se o AnyRust está aberto, atualizado e com internet do outro lado."
            } else {
                "Aparelho não encontrado na sua rede, e este aparelho ainda não conseguiu sair para a internet. Confira a conexão e tente de novo."
            };
            let (relays, me) = (self.relays.clone(), self.identity.clone());
            set.spawn(async move {
                tokio::time::sleep(LOCAL_FIRST).await;
                let conn = internet::dial(&net, &relays, &me, id).await?;
                Ok(Path {
                    relayed: conn.relayed().unwrap_or_default(),
                    conn,
                    _endpoint: None,
                })
            });
        }
        let (tx, rx) = oneshot::channel();
        let asked = self.server_tx.send(ServerCmd::Lookup(id, tx)).is_ok();
        if asked {
            // A busca local corre enquanto o servidor responde. Um relatório de
            // "não encontrado" do servidor não cancela a busca local.
            let answer = tokio::time::timeout(Duration::from_secs(4), rx).await;
            match answer {
                Ok(Ok(FromServer::Peer(p))) => self.try_peer(&mut set, *p, id),
                Ok(Ok(FromServer::SlowDown)) => {
                    not_found = "Muitas buscas seguidas. Espere alguns segundos.";
                }
                _ => {}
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
                    let ep = relay_endpoint(SocketAddr::new(server, t.port), t, Some(cfg)).await?;
                    let inc = tokio::time::timeout(Duration::from_secs(20), ep.accept())
                        .await?
                        .context("relay fechado")?;
                    let r = host::handle(shared, inc.await?.into()).await;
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
    let conn = Connection::from(conn);
    if let Some(id) = expect
        && conn.peer_id()? != id
    {
        conn.close(host::CLOSE_DENIED, b"");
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

/// Conexões recebidas ao mesmo tempo, contando as que ainda se apresentam.
const MAX_CONNECTIONS: usize = 64;

async fn accept_loop(shared: Arc<Shared>, ep: Endpoint) {
    // Quem ainda não provou nada não pode ocupar memória sem limite.
    let room = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    while let Some(inc) = ep.accept().await {
        let Ok(slot) = room.clone().try_acquire_owned() else {
            inc.refuse();
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let r = async { host::handle(shared, inc.await?.into()).await };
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
    if h.is_empty()
        || !h
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
    {
        bail!("endereço inválido: {s}");
    }
    Ok((h.to_string(), p))
}

/// Deixa este aparelho alcançável pela internet, enquanto isso estiver ligado.
async fn internet_loop(node: Arc<Node>) {
    let mut on = node.internet_on.subscribe();
    let say = |s| node.shared.emit(NodeEvent::Internet(s));
    loop {
        if !*on.borrow_and_update() {
            say(InternetStatus::Off);
            if on.changed().await.is_err() {
                return;
            }
            continue;
        }
        say(InternetStatus::Connecting);
        let ep = match internet::open(node.id(), &node.relays).await {
            Ok(ep) => ep,
            Err(e) => {
                tracing::warn!("internet: {e:#}");
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(10)) => {}
                    _ = on.changed() => {}
                }
                continue;
            }
        };
        *node.internet.lock().unwrap() = Some(ep.clone());
        let status = async {
            let mut last = InternetStatus::Connecting;
            let mut from = internet::local_address();
            loop {
                // No Android o iroh não percebe a troca do Wi-Fi pelos dados.
                let now = internet::local_address();
                if now != from {
                    from = now;
                    ep.network_change().await;
                }
                let now = if internet::is_reachable(&ep) {
                    InternetStatus::Online
                } else {
                    InternetStatus::Connecting
                };
                if now != last {
                    last = now;
                    say(now);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            () = internet_accept(&node, &ep) => {}
            () = status => {}
            _ = on.changed() => {}
        }
        *node.internet.lock().unwrap() = None;
        ep.close().await;
    }
}

async fn internet_accept(node: &Arc<Node>, ep: &iroh::Endpoint) {
    let room = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    while let Some(inc) = ep.accept().await {
        let Ok(slot) = room.clone().try_acquire_owned() else {
            inc.refuse();
            continue;
        };
        let node = node.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let r = async {
                let conn = internet::welcome(inc, &node.identity).await?;
                host::handle(node.shared.clone(), conn).await
            };
            if let Err(e) = r.await {
                debug!("conexão pela internet terminou: {e:#}");
            }
        });
    }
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
        node.shared
            .emit(NodeEvent::Server(ServerStatus::Connecting));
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
    for a in tokio::net::lookup_host((host.as_str(), port))
        .await?
        .take(4)
    {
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
        assert_eq!(
            Target::parse("192.168.0.10").unwrap(),
            addr("192.168.0.10", DEFAULT_PORT)
        );
        assert_eq!(
            Target::parse("192.168.0.10:99").unwrap(),
            addr("192.168.0.10", 99)
        );
        assert_eq!(Target::parse("[::1]:99").unwrap(), addr("::1", 99));
        assert_eq!(
            Target::parse("fe80::1").unwrap(),
            addr("fe80::1", DEFAULT_PORT)
        );
        assert_eq!(
            Target::parse("pc.local").unwrap(),
            addr("pc.local", DEFAULT_PORT)
        );
        assert!(Target::parse("").is_err());
        assert!(Target::parse("123").is_err());
        assert!(Target::parse("a b").is_err());
    }
}
