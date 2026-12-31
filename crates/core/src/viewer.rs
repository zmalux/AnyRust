//! Lado que vê e controla.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Notify, mpsc},
};

use crate::{
    auth::{Pake, Role},
    link::{Connection, RecvStream},
    protocol::*,
    video::{H264Decoder, Rgba},
    wire,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Connecting,
    /// A pessoa do outro lado está decidindo. `password` diz se dá para entrar
    /// com senha em vez de esperar.
    WaitingApproval {
        password: bool,
    },
    /// Só falta a senha. `wrong` quando a última estava errada.
    Password {
        wrong: bool,
    },
    Active,
    Reconnecting,
    Ended(String),
}

/// Como entrar no outro aparelho.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    /// `None` pede para a pessoa do outro lado aceitar.
    pub password: Option<String>,
    /// Pede para o outro lado não exigir mais a senha deste aparelho.
    pub remember: bool,
    /// Impressão digital vista da última vez. Se mudar, não conecta.
    pub known: Option<String>,
}

impl Entry {
    pub fn password(p: &str) -> Self {
        Self {
            password: Some(p.into()),
            ..Self::default()
        }
    }
}

/// Sinal interno: a senha chegou enquanto se esperava a resposta.
#[derive(Debug)]
pub(crate) struct UsePassword;
impl std::fmt::Display for UsePassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("tentando com a senha")
    }
}
impl std::error::Error for UsePassword {}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub rtt: Duration,
    /// Da captura até a imagem pronta aqui (estimativa: não há relógio comum).
    pub latency: Duration,
    pub encode: Duration,
    pub decode: Duration,
    pub fps: f32,
    pub kbps: u32,
    pub relayed: bool,
    pub frames: u64,
}

struct State {
    phase: Phase,
    info: Option<HostInfo>,
    stats: Stats,
    notice: Option<(Instant, String)>,
    clipboard: Option<String>,
    cursor: Option<Cursor>,
    /// Ordem do aviso, quando chegou e posição.
    cursor_at: Option<(u32, Instant, (u16, u16))>,
}

enum Cmd {
    Control(ToHost),
    Input(Input),
    File(PathBuf),
}

/// Sessão vista de quem controla. Clonar é barato; todos os clones falam com a
/// mesma sessão.
#[derive(Clone)]
pub struct Viewer(Arc<Inner>);

pub(crate) struct Inner {
    state: Mutex<State>,
    frame: Mutex<Option<Rgba>>,
    cmds: Mutex<mpsc::UnboundedSender<Cmd>>,
    conn: Mutex<Option<Connection>>,
    seq: AtomicU32,
    quality: Mutex<Quality>,
    display: Mutex<u8>,
    stop: Notify,
    entry: Mutex<Entry>,
    /// Código para voltar à sessão se a rede cair.
    resume: Mutex<Option<String>>,
    fingerprint: Mutex<Option<String>>,
    given: Notify,
    stopped: std::sync::atomic::AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Viewer {
    pub(crate) fn new(quality: Quality, entry: Entry, wake: Box<dyn Fn() + Send + Sync>) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                phase: Phase::Connecting,
                info: None,
                stats: Stats::default(),
                notice: None,
                clipboard: None,
                cursor: None,
                cursor_at: None,
            }),
            frame: Mutex::new(None),
            cmds: Mutex::new(mpsc::unbounded_channel().0),
            conn: Mutex::new(None),
            seq: AtomicU32::new(0),
            quality: Mutex::new(quality),
            display: Mutex::new(0),
            stop: Notify::new(),
            entry: Mutex::new(entry),
            resume: Mutex::new(None),
            fingerprint: Mutex::new(None),
            given: Notify::new(),
            stopped: false.into(),
            wake,
        }))
    }

    pub fn phase(&self) -> Phase {
        self.0.state.lock().unwrap().phase.clone()
    }

    pub fn info(&self) -> Option<HostInfo> {
        self.0.state.lock().unwrap().info.clone()
    }

    /// Impressão digital do outro aparelho, depois de conectado.
    pub fn fingerprint(&self) -> Option<String> {
        self.0.fingerprint.lock().unwrap().clone()
    }

    /// Entra com senha, durante a espera ou depois de um erro.
    pub fn use_password(&self, password: &str, remember: bool) {
        {
            let mut e = self.0.entry.lock().unwrap();
            e.password = Some(password.into());
            e.remember = remember;
        }
        self.0.given.notify_one();
    }

    pub(crate) async fn password_given(&self) {
        self.0.given.notified().await;
    }

    pub fn stats(&self) -> Stats {
        self.0.state.lock().unwrap().stats
    }

    /// Aviso recente vindo do outro lado.
    pub fn notice(&self) -> Option<String> {
        let s = self.0.state.lock().unwrap();
        s.notice
            .as_ref()
            .filter(|n| n.0.elapsed() < Duration::from_secs(6))
            .map(|n| n.1.clone())
    }

    /// Imagem mais nova, se houver uma que ainda não foi desenhada.
    pub fn take_frame(&self) -> Option<Rgba> {
        self.0.frame.lock().unwrap().take()
    }

    /// Texto que o outro lado copiou desde a última consulta.
    pub fn take_clipboard(&self) -> Option<String> {
        self.0.state.lock().unwrap().clipboard.take()
    }

    /// Aparência nova do cursor remoto, se mudou desde a última consulta.
    pub fn take_cursor(&self) -> Option<Cursor> {
        self.0.state.lock().unwrap().cursor.take()
    }

    /// Onde o cursor remoto está de verdade, se o outro lado contou há pouco.
    pub fn cursor_at(&self) -> Option<(u16, u16)> {
        let s = self.0.state.lock().unwrap();
        s.cursor_at
            .filter(|(_, t, _)| t.elapsed() < Duration::from_secs(2))
            .map(|(.., p)| p)
    }

    pub fn quality(&self) -> Quality {
        *self.0.quality.lock().unwrap()
    }

    pub fn display(&self) -> u8 {
        *self.0.display.lock().unwrap()
    }

    fn send(&self, c: Cmd) {
        // Sem sessão ativa o comando não tem destino.
        let _ = self.0.cmds.lock().unwrap().send(c);
    }

    fn next_seq(&self) -> u32 {
        self.0.seq.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }

    pub fn pointer_move(&self, x: u16, y: u16) {
        let seq = self.next_seq();
        if let Some(c) = self.0.conn.lock().unwrap().as_ref() {
            let d = postcard::to_stdvec(&Datagram::Move { seq, x, y }).expect("tamanho fixo");
            c.send_datagram(d.into());
        }
    }

    pub fn button(&self, button: Button, down: bool, x: u16, y: u16) {
        let seq = self.next_seq();
        self.input(Input::Button {
            seq,
            button,
            down,
            x,
            y,
        });
    }

    pub fn input(&self, i: Input) {
        self.send(Cmd::Input(i));
    }

    pub fn set_quality(&self, q: Quality) {
        *self.0.quality.lock().unwrap() = q;
        self.send(Cmd::Control(ToHost::Quality(q)));
    }

    pub fn set_display(&self, d: u8) {
        *self.0.display.lock().unwrap() = d;
        self.send(Cmd::Control(ToHost::Display(d)));
    }

    pub fn send_clipboard(&self, t: String) {
        self.send(Cmd::Control(ToHost::Clipboard(t)));
    }

    pub fn send_file(&self, p: PathBuf) {
        self.send(Cmd::File(p));
    }

    pub fn close(&self) {
        self.0.stopped.store(true, Ordering::Release);
        self.0.stop.notify_one();
        self.set_phase(Phase::Ended("Sessão encerrada.".into()));
    }

    /// Simula uma queda de rede.
    #[doc(hidden)]
    pub fn cut(&self) {
        if let Some(c) = self.0.conn.lock().unwrap().as_ref() {
            c.close(99, b"");
        }
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }

    pub(crate) async fn stopped(&self) {
        if !self.is_stopped() {
            self.0.stop.notified().await;
        }
    }

    pub(crate) fn set_phase(&self, p: Phase) {
        {
            let mut s = self.0.state.lock().unwrap();
            if !matches!(s.phase, Phase::Ended(_)) {
                s.phase = p;
            }
        }
        (self.0.wake)();
    }

    fn set_notice(&self, t: String) {
        self.0.state.lock().unwrap().notice = Some((Instant::now(), t));
        (self.0.wake)();
    }

    /// Faz a autenticação e conduz a sessão até ela acabar.
    ///
    /// `Ok(())` é um fim normal; `Err` com [`Denied`] é uma recusa; qualquer
    /// outro erro é queda de rede e pode ser tentado de novo.
    pub(crate) async fn run(
        &self,
        conn: Connection,
        relayed: bool,
        name: &str,
        by_id: bool,
    ) -> Result<()> {
        let fingerprint = conn.peer_fingerprint()?;
        let entry = self.0.entry.lock().unwrap().clone();
        // Um IP pode passar a outro aparelho; um ID, não.
        if by_id && entry.known.as_ref().is_some_and(|k| *k != fingerprint) {
            conn.close(crate::host::CLOSE_DENIED, b"");
            bail!(
                "A identidade desse aparelho mudou desde a última vez. Se ele foi reinstalado, remova-o da lista e conecte de novo."
            );
        }
        let (mut tx, mut rx) = conn.open_bi().await?;
        let resume = self.0.resume.lock().unwrap().take();
        let secret = resume.as_ref().or(entry.password.as_ref());
        let (pake, auth) = match secret {
            None => (None, Auth::Ask),
            Some(s) => {
                let (p, msg) = Pake::start(Role::Viewer, s);
                let auth = if resume.is_some() {
                    Auth::Resume { pake: msg }
                } else {
                    Auth::Password {
                        pake: msg,
                        remember: entry.remember,
                    }
                };
                (Some(p), auth)
            }
        };
        wire::send(
            &mut tx,
            &Hello {
                version: VERSION,
                name: name.into(),
                platform: Platform::current(),
                auth,
            },
        )
        .await?;
        let binding = conn.channel_binding()?;
        let mut key = None;
        // Um aviso antigo não pode interromper a espera. Descartar antes de
        // mostrar o pedido: depois, a senha pode já ter sido digitada.
        let _ = tokio::time::timeout(Duration::ZERO, self.password_given()).await;
        match (wire::recv(&mut rx, wire::MAX_PREAUTH).await?, pake) {
            (HelloReply::Denied(d), _) => return Err(d.into()),
            (HelloReply::Challenge { pake: theirs }, Some(p)) => {
                let k = p.finish(&theirs)?.1;
                let mac = k.proof(Role::Viewer, &binding);
                wire::send(&mut tx, &Proof { mac }).await?;
                key = Some(k);
            }
            (HelloReply::Asking { password }, None) => {
                self.set_phase(Phase::WaitingApproval { password });
            }
            (HelloReply::Known, None) => {}
            _ => bail!("resposta inesperada do outro lado"),
        }
        let (info, resume) = loop {
            let reply = tokio::select! {
                r = wire::recv(&mut rx, wire::MAX_CONTROL) => r?,
                () = self.password_given(), if key.is_none() => {
                    conn.close(crate::host::CLOSE_BYE, b"");
                    return Err(UsePassword.into());
                }
                () = self.stopped() => {
                    conn.close(crate::host::CLOSE_BYE, b"");
                    bail!("Sessão encerrada.");
                }
            };
            match reply {
                AuthReply::WaitingApproval => {
                    self.set_phase(Phase::WaitingApproval { password: false });
                }
                AuthReply::Denied(d) => return Err(d.into()),
                AuthReply::Accepted { mac, info, resume } => {
                    if key
                        .as_ref()
                        .is_some_and(|k| !k.verify(Role::Host, &binding, &mac))
                    {
                        // Quem respondeu não sabe a senha: não é o aparelho certo.
                        return Err(Denied::WrongPassword.into());
                    }
                    break (info, resume);
                }
            }
        };
        *self.0.resume.lock().unwrap() = Some(resume);
        *self.0.fingerprint.lock().unwrap() = Some(fingerprint);

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        *self.0.cmds.lock().unwrap() = cmd_tx;
        *self.0.conn.lock().unwrap() = Some(conn.clone());
        {
            let mut s = self.0.state.lock().unwrap();
            s.info = Some(info);
            // Cada conexão recomeça a contagem.
            s.cursor_at = None;
            s.stats.relayed = relayed;
        }
        self.set_phase(Phase::Active);
        wire::send(&mut tx, &ToHost::Quality(self.quality())).await?;
        if self.display() != 0 {
            wire::send(&mut tx, &ToHost::Display(self.display())).await?;
        }

        let mut input = conn.open_uni().await?;
        input.set_priority(10)?;
        input.write_all(&[STREAM_INPUT]).await?;

        let acked = Arc::new(AtomicU64::new(u64::MAX));
        let (frame_tx, frame_rx) = std_mpsc::channel();
        let (key_tx, mut key_rx) = mpsc::unbounded_channel::<()>();
        std::thread::Builder::new()
            .name("anyrust-decode".into())
            .spawn({
                let (me, conn, acked) = (self.clone(), conn.clone(), acked.clone());
                move || decode_loop(&me, &conn, &acked, &frame_rx, &key_tx)
            })?;

        let streams = async {
            loop {
                let s = conn.accept_uni().await?;
                let frame_tx = frame_tx.clone();
                tokio::spawn(async move {
                    if let Ok(f) = read_frame(s).await {
                        let _ = frame_tx.send(f);
                    }
                });
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        };
        let commands = async {
            loop {
                tokio::select! {
                    c = cmd_rx.recv() => match c {
                        Some(Cmd::Control(m)) => wire::send(&mut tx, &m).await?,
                        Some(Cmd::Input(i)) => wire::send(&mut input, &i).await?,
                        Some(Cmd::File(p)) => {
                            let (me, conn) = (self.clone(), conn.clone());
                            tokio::spawn(async move {
                                if let Err(e) = send_file(&conn, &p).await {
                                    me.set_notice(format!("Não foi possível enviar o arquivo: {e:#}"));
                                }
                            });
                        }
                        None => return Ok::<_, anyhow::Error>(()),
                    },
                    Some(()) = key_rx.recv() => wire::send(&mut tx, &ToHost::Keyframe).await?,
                }
            }
        };
        let control = async {
            loop {
                match wire::recv::<ToViewer>(&mut rx, wire::MAX_CONTROL).await? {
                    ToViewer::Info(i) => self.0.state.lock().unwrap().info = Some(i),
                    ToViewer::Clipboard(t) => self.0.state.lock().unwrap().clipboard = Some(t),
                    ToViewer::Notice(t) => self.set_notice(t),
                    ToViewer::Cursor(c) if c.is_valid() => {
                        self.0.state.lock().unwrap().cursor = Some(c);
                    }
                    ToViewer::Cursor(_) => tracing::debug!("cursor inválido"),
                    ToViewer::Bye(_) => return Ok::<_, anyhow::Error>(()),
                }
                (self.0.wake)();
            }
        };
        let datagrams = async {
            loop {
                let d = conn.read_datagram().await?;
                let Ok(Datagram::CursorAt { seq, x, y }) = postcard::from_bytes(&d) else {
                    continue;
                };
                {
                    let mut s = self.0.state.lock().unwrap();
                    if s.cursor_at
                        .is_some_and(|(last, ..)| !crate::host::newer(seq, last))
                    {
                        continue;
                    }
                    let same = s.cursor_at.is_some_and(|(.., p)| p == (x, y));
                    s.cursor_at = Some((seq, Instant::now(), (x, y)));
                    if same {
                        continue;
                    }
                }
                (self.0.wake)();
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        };
        // Repete a última confirmação, porque um datagrama pode se perder.
        let ticker = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                send_ack(&conn, acked.load(Ordering::Relaxed));
                let mut s = self.0.state.lock().unwrap();
                s.stats.rtt = conn.rtt();
                s.stats.relayed = conn.relayed().unwrap_or(relayed);
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        };
        let r = tokio::select! {
            r = streams => r,
            r = commands => r,
            r = control => r,
            r = datagrams => r,
            r = ticker => r,
            _ = self.stopped() => Ok(()),
        };
        *self.0.conn.lock().unwrap() = None;
        let deliberate = conn.was_closed_with(crate::host::CLOSE_BYE);
        conn.close(crate::host::CLOSE_BYE, b"");
        if deliberate { Ok(()) } else { r }
    }
}

fn send_ack(conn: &Connection, frame: u64) {
    if frame != u64::MAX {
        let d = postcard::to_stdvec(&Datagram::Ack { frame }).expect("tamanho fixo");
        conn.send_datagram(d.into());
    }
}

struct Received {
    header: FrameHeader,
    data: Vec<u8>,
    /// Quanto o quadro levou para chegar inteiro depois do primeiro byte.
    transfer: Duration,
}

async fn read_frame(mut s: RecvStream) -> Result<Received> {
    let mut kind = [0u8];
    s.read_exact(&mut kind).await?;
    let start = Instant::now();
    if kind[0] != STREAM_VIDEO {
        bail!("stream inesperado");
    }
    let header: FrameHeader = wire::recv(&mut s, wire::MAX_PREAUTH).await?;
    if header.len > MAX_FRAME {
        bail!("quadro grande demais");
    }
    let mut data = vec![0; header.len as usize];
    s.read_exact(&mut data).await?;
    Ok(Received {
        header,
        data,
        transfer: start.elapsed(),
    })
}

/// Quadros guardados à espera de um que falta. O emissor mantém bem menos que
/// isso a caminho.
const MAX_WAITING: usize = 256;

fn decode_loop(
    me: &Viewer,
    conn: &Connection,
    acked: &AtomicU64,
    rx: &std_mpsc::Receiver<Received>,
    keyframe: &mpsc::UnboundedSender<()>,
) {
    let mut dec = match H264Decoder::new() {
        Ok(d) => d,
        Err(e) => {
            me.set_notice(format!("Não foi possível iniciar o vídeo: {e:#}"));
            return;
        }
    };
    let mut waiting: BTreeMap<u64, Received> = BTreeMap::new();
    let mut next = 0u64;
    let (mut mark, mut frames, mut bytes) = (Instant::now(), 0u32, 0usize);
    while let Ok(f) = rx.recv() {
        waiting.insert(f.header.id, f);
        // Junta o que já chegou, para saber qual é o mais novo.
        while let Ok(f) = rx.try_recv() {
            waiting.insert(f.header.id, f);
        }
        if waiting.len() > MAX_WAITING {
            // O outro lado pula quadros de propósito, ou algo se perdeu de vez.
            me.set_notice("O vídeo chegou fora de ordem.".into());
            conn.close(0, b"video");
            return;
        }
        while let Some(f) = waiting.remove(&next) {
            next += 1;
            let latest = !waiting.contains_key(&next);
            let start = Instant::now();
            let img = match dec.decode(&f.data, latest) {
                Ok(i) => i,
                Err(e) => {
                    tracing::debug!("quadro {} com erro: {e:#}", f.header.id);
                    let _ = keyframe.send(());
                    None
                }
            };
            let took = start.elapsed();
            acked.store(f.header.id, Ordering::Relaxed);
            send_ack(conn, f.header.id);
            frames += 1;
            bytes += f.data.len();
            {
                let mut s = me.0.state.lock().unwrap();
                let st = &mut s.stats;
                st.frames += 1;
                st.decode = took;
                st.encode = Duration::from_micros(f.header.encode_us.into());
                st.rtt = conn.rtt();
                st.latency = st.encode + st.rtt / 2 + f.transfer + took;
                let e = mark.elapsed();
                if e > Duration::from_millis(500) {
                    st.fps = frames as f32 / e.as_secs_f32();
                    st.kbps = (bytes as f32 * 8.0 / 1000.0 / e.as_secs_f32()) as u32;
                    (mark, frames, bytes) = (Instant::now(), 0, 0);
                }
            }
            if let Some(i) = img {
                *me.0.frame.lock().unwrap() = Some(i);
                (me.0.wake)();
            }
        }
    }
}

async fn send_file(conn: &Connection, path: &std::path::Path) -> Result<()> {
    let mut f = tokio::fs::File::open(path).await?;
    let meta = f.metadata().await?;
    if !meta.is_file() {
        bail!("só é possível enviar arquivos, não pastas");
    }
    let name = path
        .file_name()
        .context("arquivo sem nome")?
        .to_string_lossy()
        .into_owned();
    let mut s = conn.open_uni().await?;
    // Arquivos cedem a vez ao vídeo e aos comandos.
    s.set_priority(-10)?;
    s.write_all(&[STREAM_FILE]).await?;
    wire::send(
        &mut s,
        &FileHeader {
            name,
            size: meta.len(),
        },
    )
    .await?;
    let mut buf = vec![0; 64 * 1024];
    loop {
        // Por um servidor público, o arquivo não pode ocupar tudo: o mouse e o
        // teclado vão pelo mesmo lugar.
        let slow = conn.relayed() == Some(true);
        let max = if slow { 8 * 1024 } else { buf.len() };
        let n = f.read(&mut buf[..max]).await?;
        if n == 0 {
            break;
        }
        s.write_all(&buf[..n]).await?;
        if slow {
            let bps = f64::from(crate::internet::RELAY_BPS) * 0.8;
            tokio::time::sleep(Duration::from_secs_f64(n as f64 * 8.0 / bps)).await;
        }
    }
    s.finish()?;
    // Espera a confirmação para o envio não morrer junto com o stream.
    s.stopped().await;
    Ok(())
}
