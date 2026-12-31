//! Lado que compartilha a tela.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};
use tracing::{debug, warn};

use crate::{
    DeviceId, HostPlatform,
    auth::{Pake, Role, SessionKey},
    flow::Flow,
    internet,
    link::{Connection, RecvStream, SendStream},
    node::{NodeEvent, Shared},
    platform::{CursorSource, EncodedFrame},
    protocol::*,
    video::FPS,
    wire,
};

/// Prazo para a pessoa aceitar ou recusar.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

/// Encerra a sessão com um código conhecido.
pub const CLOSE_BYE: u32 = 1;
pub const CLOSE_DENIED: u32 = 2;

pub(crate) async fn handle(shared: Arc<Shared>, conn: Connection) -> Result<()> {
    let peer = conn.peer_id()?;
    let (mut tx, mut rx) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi()).await??;
    let hello: Hello =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, wire::recv(&mut rx, wire::MAX_PREAUTH)).await??;

    let fingerprint = conn.peer_fingerprint()?;
    let name = clean_name(&hello.name);
    let early = if hello.version != VERSION {
        Some(Denied::Version { host: VERSION })
    } else if !shared.sharing() {
        Some(Denied::NotSharing)
    } else {
        None
    };
    if let Some(d) = early {
        wire::send(&mut tx, &HelloReply::Denied(d)).await?;
        return refuse(&conn, tx).await;
    }

    // `key` só existe quando houve senha; é ela que prova ao outro lado que
    // este é o aparelho certo.
    let binding = conn.channel_binding()?;
    let mut key = None;
    let mut ask = false;
    let mut perms = shared.default_perms();
    match hello.auth {
        Auth::Ask if shared.is_trusted(&fingerprint) => {
            wire::send(&mut tx, &HelloReply::Known).await?;
        }
        Auth::Ask => {
            let deny = if !shared.interactive() {
                Some(Denied::NeedsPassword)
            } else if shared.in_session_with_other(peer) {
                Some(Denied::Busy)
            } else {
                shared.asks.lock().unwrap().begin(Instant::now()).err()
            };
            if let Some(d) = deny {
                wire::send(&mut tx, &HelloReply::Denied(d)).await?;
                return refuse(&conn, tx).await;
            }
            // Daqui em diante, qualquer saída libera a vez de perguntar.
            wire::send(
                &mut tx,
                &HelloReply::Asking {
                    password: !shared.password().is_empty(),
                },
            )
            .await
            .inspect_err(|_| shared.asks.lock().unwrap().release())?;
            ask = true;
        }
        Auth::Password { pake, remember } => {
            let secret = shared.password();
            let begun = shared.throttle.lock().unwrap().begin(Instant::now());
            let deny = match begun {
                Err(left) => Some(Denied::TooManyAttempts {
                    wait_secs: left.as_secs() as u32 + 1,
                }),
                Ok(()) if secret.is_empty() => Some(Denied::WrongPassword),
                Ok(()) => None,
            };
            if let Some(d) = deny {
                wire::send(&mut tx, &HelloReply::Denied(d)).await?;
                return refuse(&conn, tx).await;
            }
            key = check(&mut tx, &mut rx, &secret, &pake, &binding).await?;
            if key.is_none() {
                shared.emit(NodeEvent::WrongPassword { peer });
                wire::send(&mut tx, &AuthReply::Denied(Denied::WrongPassword)).await?;
                return refuse(&conn, tx).await;
            }
            shared.throttle.lock().unwrap().success();
            if remember {
                shared.trust(&fingerprint);
                shared.emit(NodeEvent::Trusted {
                    fingerprint: fingerprint.clone(),
                    name: name.clone(),
                });
            }
            ask = shared.ask_approval();
        }
        Auth::Resume { pake } => {
            let old = shared.resumable(&fingerprint);
            if let Some((secret, p)) = &old {
                key = check(&mut tx, &mut rx, secret, &pake, &binding).await?;
                perms = *p;
            }
            if key.is_none() {
                let d = Denied::Expired;
                if old.is_none() {
                    wire::send(&mut tx, &HelloReply::Denied(d)).await?;
                } else {
                    wire::send(&mut tx, &AuthReply::Denied(d)).await?;
                }
                return refuse(&conn, tx).await;
            }
        }
    }

    if ask {
        // Quem usou a senha não passou pela fila de pedidos.
        let queued = key.is_none();
        if !queued {
            wire::send(&mut tx, &AuthReply::WaitingApproval).await?;
        }
        let (reply, answer) = tokio::sync::oneshot::channel();
        shared.emit(NodeEvent::ApprovalNeeded {
            peer,
            name: name.clone(),
            knows_password: !queued,
            reply,
        });
        let answer = tokio::select! {
            r = tokio::time::timeout(APPROVAL_TIMEOUT, answer) => match r {
                Ok(Ok(p)) => p,
                _ => None,
            },
            // Quem pediu desistiu, ou vai voltar com a senha.
            _ = conn.closed() => {
                shared.emit(NodeEvent::ApprovalClosed);
                if queued {
                    shared.asks.lock().unwrap().release();
                }
                return Ok(());
            }
        };
        shared.emit(NodeEvent::ApprovalClosed);
        if queued {
            shared
                .asks
                .lock()
                .unwrap()
                .end(answer.is_some(), Instant::now());
        }
        let Some(p) = answer else {
            wire::send(&mut tx, &AuthReply::Denied(Denied::Rejected)).await?;
            return refuse(&conn, tx).await;
        };
        perms = p;
        // No Android, aceitar abre a autorização de captura do sistema.
        let end = Instant::now() + APPROVAL_TIMEOUT;
        while !shared.platform.ready() && Instant::now() < end && !conn.is_closed() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    if !shared.platform.ready() {
        wire::send(&mut tx, &AuthReply::Denied(Denied::NotSharing)).await?;
        return refuse(&conn, tx).await;
    }

    let Some(_slot) = shared.claim_session(peer, &conn) else {
        wire::send(&mut tx, &AuthReply::Denied(Denied::Busy)).await?;
        return refuse(&conn, tx).await;
    };
    shared.set_perms(perms);
    let resume = shared.new_resume(&fingerprint);
    let mac = key
        .map(|k| k.proof(Role::Host, &binding))
        .unwrap_or_default();
    let info = shared.info();
    wire::send(&mut tx, &AuthReply::Accepted { mac, info, resume }).await?;
    shared.emit(NodeEvent::SessionStarted {
        peer,
        name: name.clone(),
        perms,
    });
    let r = session(&shared, &conn, tx, rx, peer).await;
    let left = conn.was_closed_with(CLOSE_BYE);
    conn.close(CLOSE_BYE, b"");
    // Só uma queda de rede deixa voltar sem pedir de novo.
    let dropped = r.is_err() && !left && !shared.ended_here(&conn);
    shared.session_over(&fingerprint, dropped);
    shared.emit(NodeEvent::SessionEnded { name });
    r
}

/// Confere a senha sem que ela trafegue. `None` se estiver errada.
async fn check(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    secret: &str,
    theirs: &[u8],
    binding: &[u8; 32],
) -> Result<Option<SessionKey>> {
    let (pake, msg) = Pake::start(Role::Host, secret);
    wire::send(tx, &HelloReply::Challenge { pake: msg }).await?;
    let proof: Proof =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, wire::recv(rx, wire::MAX_PREAUTH)).await??;
    Ok(pake
        .finish(theirs)
        .ok()
        .map(|k| k.1)
        .filter(|k| k.verify(Role::Viewer, binding, &proof.mac)))
}

/// Limita os pedidos na tela: um por vez, e uma pausa depois de recusas
/// seguidas, para ninguém vencer pelo cansaço.
#[derive(Default)]
pub(crate) struct Asks {
    open: bool,
    refused: Vec<Instant>,
}

impl Asks {
    const MAX_REFUSED: usize = 3;
    const WINDOW: Duration = Duration::from_secs(60);

    fn begin(&mut self, now: Instant) -> std::result::Result<(), Denied> {
        self.refused.retain(|t| now - *t < Self::WINDOW);
        if self.refused.len() >= Self::MAX_REFUSED {
            let left = Self::WINDOW - (now - self.refused[0]);
            return Err(Denied::TooManyAttempts {
                wait_secs: left.as_secs() as u32 + 1,
            });
        }
        if self.open {
            return Err(Denied::Busy);
        }
        self.open = true;
        Ok(())
    }

    fn release(&mut self) {
        self.open = false;
    }

    fn end(&mut self, accepted: bool, now: Instant) {
        self.open = false;
        if accepted {
            self.refused.clear();
        } else {
            self.refused.push(now);
        }
    }
}

/// Deixa a recusa chegar antes de fechar.
async fn refuse(conn: &Connection, mut tx: SendStream) -> Result<()> {
    let _ = tx.finish();
    let _ = tokio::time::timeout(Duration::from_secs(3), conn.closed()).await;
    conn.close(CLOSE_DENIED, b"");
    Ok(())
}

/// O nome vem do outro lado e aparece na nossa tela.
fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(48).collect();
    if s.trim().is_empty() {
        "Aparelho sem nome".into()
    } else {
        s
    }
}

struct VideoCtl {
    display: AtomicU8,
    quality: AtomicU8,
    /// Passando por um servidor público, que só aguenta pouco.
    narrow: AtomicBool,
    reopen: AtomicBool,
    keyframe: AtomicBool,
}

impl VideoCtl {
    fn quality(&self) -> Quality {
        if self.narrow.load(Ordering::Relaxed) {
            Quality::Narrow
        } else {
            quality_from(self.quality.load(Ordering::Relaxed))
        }
    }
}

fn quality_from(n: u8) -> Quality {
    match n {
        0 => Quality::Fast,
        2 => Quality::Sharp,
        _ => Quality::Balanced,
    }
}

enum Pointer {
    Move { seq: u32, x: u16, y: u16 },
    Event(Input),
    Display(u8),
}

async fn session(
    shared: &Arc<Shared>,
    conn: &Connection,
    mut tx: SendStream,
    mut rx: RecvStream,
    peer: DeviceId,
) -> Result<()> {
    let platform = shared.platform.clone();
    let ctl = Arc::new(VideoCtl {
        display: AtomicU8::new(0),
        quality: AtomicU8::new(Quality::default() as u8),
        narrow: AtomicBool::new(conn.relayed().unwrap_or_default()),
        reopen: AtomicBool::new(false),
        keyframe: AtomicBool::new(false),
    });
    let flow = Arc::new(Flow::new(ctl.quality().max_bitrate(), FPS));
    if ctl.narrow.load(Ordering::Relaxed) {
        flow.with(|f| f.set_pace(Some(internet::RELAY_BPS), Instant::now()));
    }
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ToViewer>();
    let (frame_tx, mut frame_rx) = mpsc::unbounded_channel::<(u64, EncodedFrame)>();
    let (input_tx, input_rx) = std_mpsc::channel::<Pointer>();

    // Encerra as threads em qualquer saída desta função.
    struct CloseFlow(Arc<Flow>);
    impl Drop for CloseFlow {
        fn drop(&mut self) {
            self.0.close();
        }
    }
    let _close = CloseFlow(flow.clone());

    std::thread::Builder::new()
        .name("anyrust-video".into())
        .spawn({
            let (platform, flow, ctl, out) =
                (platform.clone(), flow.clone(), ctl.clone(), out_tx.clone());
            move || video_loop(&*platform, &flow, &ctl, &frame_tx, &out)
        })?;
    std::thread::Builder::new()
        .name("anyrust-entrada".into())
        .spawn({
            let (platform, out) = (platform.clone(), out_tx.clone());
            let shared = shared.clone();
            move || input_loop(&*platform, &shared, &input_rx, &out)
        })?;

    if let Some(cursor) = platform.open_cursor() {
        std::thread::Builder::new()
            .name("anyrust-cursor".into())
            .spawn({
                let (flow, ctl, out, conn) =
                    (flow.clone(), ctl.clone(), out_tx.clone(), conn.clone());
                move || cursor_loop(cursor, &flow, &ctl, &conn, &out)
            })?;
    }

    // Último texto que passou em qualquer direção, para não devolver o eco.
    let clip = Arc::new(std::sync::Mutex::new(
        blocking(&platform, |p| p.clipboard_get()).await,
    ));

    let frames = async {
        while let Some((id, f)) = frame_rx.recv().await {
            send_frame(conn, id, &f).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let control_out = async {
        while let Some(m) = out_rx.recv().await {
            wire::send(&mut tx, &m).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let control_in = async {
        loop {
            match wire::recv::<ToHost>(&mut rx, wire::MAX_CONTROL).await? {
                ToHost::Quality(q) => {
                    let before = ctl.quality();
                    ctl.quality.store(q as u8, Ordering::Relaxed);
                    if ctl.quality() == before {
                        // Reabrir custa uma imagem inteira à toa.
                        continue;
                    }
                    flow.with(|f| f.set_max_bitrate(ctl.quality().max_bitrate()));
                    ctl.reopen.store(true, Ordering::Release);
                }
                ToHost::Display(d) => {
                    ctl.display.store(d, Ordering::Relaxed);
                    ctl.reopen.store(true, Ordering::Release);
                    let _ = input_tx.send(Pointer::Display(d));
                }
                ToHost::Keyframe => ctl.keyframe.store(true, Ordering::Relaxed),
                ToHost::Clipboard(_) if !shared.perms().clipboard => {}
                ToHost::Clipboard(t) => {
                    *clip.lock().unwrap() = Some(t.clone());
                    blocking(&platform, move |p| p.clipboard_set(&t)).await;
                }
                ToHost::Bye => return Ok::<_, anyhow::Error>(()),
            }
        }
    };
    let datagrams = async {
        loop {
            let d = conn.read_datagram().await?;
            match postcard::from_bytes(&d) {
                Ok(Datagram::Move { seq, x, y }) => {
                    let _ = input_tx.send(Pointer::Move { seq, x, y });
                }
                Ok(Datagram::Ack { frame }) => flow.with(|f| f.on_ack(frame, Instant::now())),
                Ok(Datagram::CursorAt { .. }) => {}
                Err(e) => debug!("datagrama inválido: {e}"),
            }
        }
        #[allow(unreachable_code)]
        Ok::<_, anyhow::Error>(())
    };
    let streams = async {
        loop {
            let mut s = conn.accept_uni().await?;
            let mut kind = [0u8];
            s.read_exact(&mut kind).await?;
            match kind[0] {
                STREAM_INPUT => {
                    let input_tx = input_tx.clone();
                    tokio::spawn(async move {
                        while let Ok(e) = wire::recv::<Input>(&mut s, wire::MAX_CONTROL).await {
                            if input_tx.send(Pointer::Event(e)).is_err() {
                                break;
                            }
                        }
                    });
                }
                STREAM_FILE => {
                    let (shared, out) = (shared.clone(), out_tx.clone());
                    tokio::spawn(async move {
                        let note = match receive_file(&shared, s).await {
                            Ok(p) => {
                                shared.emit(NodeEvent::FileReceived { path: p.clone() });
                                let name = p.file_name().unwrap_or_default().to_string_lossy();
                                format!("Arquivo recebido: {name}")
                            }
                            Err(e) => format!("O arquivo não chegou: {e:#}"),
                        };
                        let _ = out.send(ToViewer::Notice(note));
                    });
                }
                k => bail!("tipo de stream desconhecido: {k}"),
            }
        }
        #[allow(unreachable_code)]
        Ok::<_, anyhow::Error>(())
    };
    let watch = async {
        let mut last = shared.info();
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let info = shared.info();
            if info.displays != last.displays
                || info.can_control != last.can_control
                || info.perms != last.perms
            {
                if last.perms.control && !info.perms.control {
                    // O que estava apertado não pode ficar assim.
                    let _ = input_tx.send(Pointer::Event(Input::ReleaseAll));
                }
                let _ = out_tx.send(ToViewer::Info(info.clone()));
                last = info.clone();
            }
            let now = blocking(&platform, |p| p.clipboard_get()).await;
            let mut c = clip.lock().unwrap();
            if now.is_some() && now != *c {
                *c = now.clone();
                if !info.perms.clipboard {
                    continue;
                }
                if let Some(t) = now.filter(|t| t.len() < wire::MAX_CONTROL / 2) {
                    let _ = out_tx.send(ToViewer::Clipboard(t));
                }
            }
        }
        #[allow(unreachable_code)]
        Ok::<_, anyhow::Error>(())
    };

    // Pela internet, a sessão pode começar por um servidor e achar o caminho
    // direto depois, ou perdê-lo.
    let path = async {
        while let Some(now) = conn.relayed() {
            if ctl.narrow.swap(now, Ordering::Relaxed) != now {
                debug!(%peer, relayed = now, "o caminho mudou");
                let max = ctl.quality().max_bitrate();
                flow.with(|f| {
                    f.set_pace(now.then_some(internet::RELAY_BPS), Instant::now());
                    f.restart(max);
                });
                ctl.reopen.store(true, Ordering::Release);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        std::future::pending::<Result<()>>().await
    };

    let r = tokio::select! {
        r = path => r,
        r = frames => r.context("vídeo"),
        r = control_out => r.context("controle"),
        r = control_in => r.context("controle"),
        r = datagrams => r.context("datagramas"),
        r = streams => r.context("streams"),
        r = watch => r,
    };
    debug!(%peer, "sessão encerrada: {r:?}");
    r
}

async fn blocking<R: Send + 'static>(
    p: &Arc<dyn HostPlatform>,
    f: impl FnOnce(&dyn HostPlatform) -> R + Send + 'static,
) -> R {
    let p = p.clone();
    tokio::task::spawn_blocking(move || f(&*p))
        .await
        .expect("a plataforma não deve entrar em pânico")
}

async fn send_frame(conn: &Connection, id: u64, f: &EncodedFrame) -> Result<()> {
    let mut s = conn.open_uni().await?;
    let header = FrameHeader {
        id,
        keyframe: f.keyframe,
        width: f.width,
        height: f.height,
        encode_us: f.encode_us,
        len: f.data.len() as u32,
    };
    s.write_all(&[STREAM_VIDEO]).await?;
    wire::send(&mut s, &header).await?;
    s.write_all(&f.data).await?;
    s.finish()?;
    Ok(())
}

fn video_loop(
    platform: &dyn HostPlatform,
    flow: &Flow,
    ctl: &VideoCtl,
    frames: &mpsc::UnboundedSender<(u64, EncodedFrame)>,
    out: &mpsc::UnboundedSender<ToViewer>,
) {
    let mut id = 0u64;
    let mut failures = 0u32;
    'open: while !flow.is_closed() {
        ctl.reopen.store(false, Ordering::Release);
        let quality = ctl.quality();
        let display = ctl.display.load(Ordering::Relaxed);
        let mut src = match platform.open_video(display, quality, flow.with(|f| f.bitrate())) {
            Ok(s) => s,
            Err(e) => {
                warn!("captura: {e:#}");
                failures += 1;
                // Troca de resolução e tela de UAC derrubam a captura por um
                // instante. Só avisa se não voltar.
                if failures == 10 {
                    let _ = out.send(ToViewer::Notice(format!(
                        "Não foi possível capturar a tela: {e:#}"
                    )));
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        while flow.wait_ready() {
            if ctl.reopen.load(Ordering::Acquire) {
                continue 'open;
            }
            if ctl.keyframe.swap(false, Ordering::Relaxed) {
                src.request_keyframe();
            }
            src.set_bitrate(flow.with(|f| f.bitrate()));
            match src.next_frame(Duration::from_millis(100)) {
                Ok(Some(f)) => {
                    failures = 0;
                    flow.with(|s| s.on_sent(id, f.data.len(), f.keyframe, Instant::now()));
                    if frames.send((id, f)).is_err() {
                        return;
                    }
                    id += 1;
                }
                Ok(None) => {}
                Err(e) => {
                    debug!("a captura caiu e será reaberta: {e:#}");
                    failures += 1;
                    std::thread::sleep(Duration::from_millis(50));
                    continue 'open;
                }
            }
        }
    }
}

/// Conta a quem vê como é o cursor daqui e onde ele está.
fn cursor_loop(
    mut src: Box<dyn CursorSource>,
    flow: &Flow,
    ctl: &VideoCtl,
    conn: &Connection,
    out: &mpsc::UnboundedSender<ToViewer>,
) {
    let mut last = None;
    let mut sent = Instant::now();
    let mut seq = 0u32;
    while !flow.is_closed() {
        if let Some(c) = src.look()
            && out.send(ToViewer::Cursor(c)).is_err()
        {
            return;
        }
        let at = src.position(ctl.display.load(Ordering::Relaxed));
        // Repete parado, porque um datagrama pode se perder.
        if let Some((x, y)) = at
            && (at != last || sent.elapsed() > Duration::from_millis(400))
        {
            seq = seq.wrapping_add(1);
            let d = postcard::to_stdvec(&Datagram::CursorAt { seq, x, y }).expect("tamanho fixo");
            conn.send_datagram(d.into());
            sent = Instant::now();
        }
        last = at;
        std::thread::sleep(Duration::from_millis(12));
    }
}

/// `true` se `a` veio depois de `b`, mesmo com o contador dando a volta.
pub(crate) fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

fn input_loop(
    platform: &dyn HostPlatform,
    shared: &Shared,
    rx: &std_mpsc::Receiver<Pointer>,
    out: &mpsc::UnboundedSender<ToViewer>,
) {
    let mut sink = match platform.open_input(0) {
        Ok(s) => s,
        Err(e) => {
            let _ = out.send(ToViewer::Notice(format!("Sem controle remoto: {e:#}")));
            return;
        }
    };
    let mut last = 0u32;
    while let Ok(p) = rx.recv() {
        let perms = shared.perms();
        let allowed = match &p {
            Pointer::Display(_) | Pointer::Event(Input::ReleaseAll) => true,
            Pointer::Event(Input::Paste(_)) => perms.control && perms.clipboard,
            _ => perms.control,
        };
        if !allowed {
            continue;
        }
        match p {
            Pointer::Move { seq, x, y } => {
                // Datagramas chegam fora de ordem; movimento velho é ignorado.
                if newer(seq, last) {
                    last = seq;
                    sink.pointer_move(x, y);
                }
            }
            Pointer::Event(e) => {
                if let Input::Button { seq, .. } = e
                    && newer(seq, last)
                {
                    last = seq;
                }
                if let Input::Paste(t) = &e {
                    platform.clipboard_set(t);
                }
                sink.input(&e);
                if let Some(n) = sink.take_notice() {
                    let _ = out.send(ToViewer::Notice(n));
                }
            }
            Pointer::Display(d) => sink.set_display(d),
        }
    }
    // Nada pode ficar pressionado depois que a sessão acaba.
    sink.input(&Input::ReleaseAll);
}

async fn receive_file(shared: &Shared, mut s: RecvStream) -> Result<PathBuf> {
    if !shared.perms().files {
        bail!("o envio de arquivos não foi liberado");
    }
    let _slot = shared
        .files
        .try_acquire()
        .context("já há arquivos demais chegando")?;
    let h: FileHeader = wire::recv(&mut s, wire::MAX_PREAUTH).await?;
    let dir = shared
        .platform
        .download_dir()
        .context("este aparelho não recebe arquivos")?;
    tokio::fs::create_dir_all(&dir).await?;
    let part = dir.join(format!(".anyrust-{:016x}.part", rand::random::<u64>()));
    let r = async {
        let mut f = tokio::fs::File::create(&part).await?;
        let mut left = h.size;
        let mut buf = vec![0; 64 * 1024];
        while left > 0 {
            if !shared.perms().files {
                bail!("o envio de arquivos foi bloqueado");
            }
            let n = s.read(&mut buf).await?;
            if n == 0 {
                bail!("o envio foi interrompido");
            }
            left = left
                .checked_sub(n as u64)
                .context("o arquivo veio maior que o anunciado")?;
            f.write_all(&buf[..n]).await?;
        }
        f.sync_all().await?;
        drop(f);
        mark_from_internet(&part);
        let dest = free_path(&dir, &safe_file_name(&h.name));
        tokio::fs::rename(&part, &dest).await?;
        Ok(dest)
    }
    .await;
    if r.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    r
}

/// Marca o arquivo como baixado, para o Windows avisar antes de abri-lo.
fn mark_from_internet(p: &Path) {
    if cfg!(windows) {
        let mut stream = p.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        if let Err(e) = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n") {
            debug!("sem marca de origem: {e}");
        }
    }
}

/// Caracteres que mudam a direção do texto e fazem `exe` parecer `jpg`.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Tira qualquer caminho do nome recebido e o que o Windows não aceita.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let s: String = base
        .chars()
        .map(|c| {
            if c.is_control() || is_bidi(c) || r#"<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(150)
        .collect();
    let s = s.trim_matches(['.', ' ']).to_string();
    let stem = s.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if s.is_empty() || reserved {
        format!("arquivo_{s}")
    } else {
        s
    }
}

fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("sempre há um nome livre")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_cannot_escape_the_folder() {
        for (bad, good) in [
            ("../../etc/passwd", "passwd"),
            (r"C:\Windows\evil.dll", "evil.dll"),
            ("a:b.txt", "a_b.txt"),
            ("..", "arquivo_"),
            ("CON.txt", "arquivo_CON.txt"),
            ("com1", "arquivo_com1"),
            ("foto\u{202e}gpj.exe", "foto_gpj.exe"),
            ("férias 2026.jpg", "férias 2026.jpg"),
        ] {
            assert_eq!(safe_file_name(bad), good, "{bad}");
        }
    }

    #[test]
    fn sequence_comparison_wraps() {
        assert!(newer(1, 0));
        assert!(!newer(0, 1));
        assert!(newer(2, u32::MAX));
    }
}
