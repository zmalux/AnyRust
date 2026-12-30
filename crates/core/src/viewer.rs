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
use quinn::{Connection, RecvStream};
use tokio::sync::{Notify, mpsc};

use crate::{
    auth::{Pake, Role},
    net,
    protocol::*,
    video::{H264Decoder, Rgba},
    wire,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Connecting,
    WaitingApproval,
    Active,
    Reconnecting,
    Ended(String),
}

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
    stopped: std::sync::atomic::AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Viewer {
    pub(crate) fn new(quality: Quality, wake: Box<dyn Fn() + Send + Sync>) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                phase: Phase::Connecting,
                info: None,
                stats: Stats::default(),
                notice: None,
                clipboard: None,
            }),
            frame: Mutex::new(None),
            cmds: Mutex::new(mpsc::unbounded_channel().0),
            conn: Mutex::new(None),
            seq: AtomicU32::new(0),
            quality: Mutex::new(quality),
            display: Mutex::new(0),
            stop: Notify::new(),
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
            let _ = c.send_datagram(d.into());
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
        password: &str,
    ) -> Result<()> {
        let (mut tx, mut rx) = conn.open_bi().await?;
        let (pake, msg) = Pake::start(Role::Viewer, password);
        wire::send(
            &mut tx,
            &Hello {
                version: VERSION,
                name: name.into(),
                platform: Platform::current(),
                pake: msg,
            },
        )
        .await?;
        let their = match wire::recv(&mut rx, wire::MAX_PREAUTH).await? {
            HelloReply::Challenge { pake } => pake,
            HelloReply::Denied(d) => return Err(d.into()),
        };
        let (_, key) = pake.finish(&their)?;
        let binding = net::channel_binding(&conn)?;
        wire::send(
            &mut tx,
            &Proof {
                mac: key.proof(Role::Viewer, &binding),
            },
        )
        .await?;
        let info = loop {
            match wire::recv(&mut rx, wire::MAX_CONTROL).await? {
                AuthReply::WaitingApproval => self.set_phase(Phase::WaitingApproval),
                AuthReply::Denied(d) => return Err(d.into()),
                AuthReply::Accepted { mac, info } => {
                    if !key.verify(Role::Host, &binding, &mac) {
                        // Quem respondeu não sabe a senha: não é o aparelho certo.
                        return Err(Denied::WrongPassword.into());
                    }
                    break info;
                }
            }
        };

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        *self.0.cmds.lock().unwrap() = cmd_tx;
        *self.0.conn.lock().unwrap() = Some(conn.clone());
        {
            let mut s = self.0.state.lock().unwrap();
            s.info = Some(info);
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
        std::thread::Builder::new().name("anyrust-decode".into()).spawn({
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
                    ToViewer::Bye(_) => return Ok::<_, anyhow::Error>(()),
                }
                (self.0.wake)();
            }
        };
        // Repete a última confirmação, porque um datagrama pode se perder.
        let ticker = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                send_ack(&conn, acked.load(Ordering::Relaxed));
                self.0.state.lock().unwrap().stats.rtt = conn.rtt();
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        };
        let r = tokio::select! {
            r = streams => r,
            r = commands => r,
            r = control => r,
            r = ticker => r,
            _ = self.stopped() => Ok(()),
        };
        *self.0.conn.lock().unwrap() = None;
        let deliberate = matches!(
            conn.close_reason(),
            Some(quinn::ConnectionError::ApplicationClosed(ref c))
                if c.error_code == crate::host::CLOSE_BYE.into()
        );
        conn.close(crate::host::CLOSE_BYE.into(), b"");
        if deliberate { Ok(()) } else { r }
    }
}

fn send_ack(conn: &Connection, frame: u64) {
    if frame != u64::MAX {
        let d = postcard::to_stdvec(&Datagram::Ack { frame }).expect("tamanho fixo");
        let _ = conn.send_datagram(d.into());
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
    tokio::io::copy(&mut f, &mut s).await?;
    s.finish()?;
    // Espera a confirmação para o envio não morrer junto com o stream.
    let _ = s.stopped().await;
    Ok(())
}
