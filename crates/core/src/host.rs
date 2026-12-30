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
use quinn::{Connection, RecvStream};
use tokio::{io::AsyncWriteExt, sync::mpsc};
use tracing::{debug, warn};

use crate::{
    DeviceId, HostPlatform,
    auth::{Pake, Role},
    flow::Flow,
    net,
    node::{NodeEvent, Shared},
    platform::EncodedFrame,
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
    let peer = net::peer_id(&conn)?;
    let (mut tx, mut rx) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi()).await??;
    let hello: Hello =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, wire::recv(&mut rx, wire::MAX_PREAUTH)).await??;

    let early = if hello.version != VERSION {
        Some(Denied::Version { host: VERSION })
    } else if !shared.sharing() || !shared.platform.ready() {
        Some(Denied::NotSharing)
    } else {
        shared
            .throttle
            .lock()
            .unwrap()
            .begin(Instant::now())
            .err()
            .map(|left| Denied::TooManyAttempts {
                wait_secs: left.as_secs() as u32 + 1,
            })
    };
    if let Some(d) = early {
        wire::send(&mut tx, &HelloReply::Denied(d)).await?;
        return refuse(&conn, tx).await;
    }

    let (pake, msg) = Pake::start(Role::Host, &shared.password());
    wire::send(&mut tx, &HelloReply::Challenge { pake: msg }).await?;
    let proof: Proof =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, wire::recv(&mut rx, wire::MAX_PREAUTH)).await??;
    let binding = net::channel_binding(&conn)?;
    let key = pake
        .finish(&hello.pake)
        .ok()
        .map(|k| k.1)
        .filter(|k| k.verify(Role::Viewer, &binding, &proof.mac));
    let Some(key) = key else {
        shared.emit(NodeEvent::WrongPassword { peer });
        wire::send(&mut tx, &AuthReply::Denied(Denied::WrongPassword)).await?;
        return refuse(&conn, tx).await;
    };
    shared.throttle.lock().unwrap().success();

    let name = clean_name(&hello.name);
    if shared.ask_approval() {
        wire::send(&mut tx, &AuthReply::WaitingApproval).await?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        shared.emit(NodeEvent::ApprovalNeeded {
            peer,
            name: name.clone(),
            reply,
        });
        let ok = tokio::select! {
            r = tokio::time::timeout(APPROVAL_TIMEOUT, answer) => matches!(r, Ok(Ok(true))),
            _ = conn.closed() => false,
        };
        shared.emit(NodeEvent::ApprovalClosed);
        if !ok {
            wire::send(&mut tx, &AuthReply::Denied(Denied::Rejected)).await?;
            return refuse(&conn, tx).await;
        }
    }

    let Some(_slot) = shared.claim_session(peer, &conn) else {
        wire::send(&mut tx, &AuthReply::Denied(Denied::Busy)).await?;
        return refuse(&conn, tx).await;
    };
    let info = shared.info();
    let mac = key.proof(Role::Host, &binding);
    wire::send(&mut tx, &AuthReply::Accepted { mac, info }).await?;
    shared.emit(NodeEvent::SessionStarted {
        peer,
        name: name.clone(),
    });
    let r = session(&shared, &conn, tx, rx, peer).await;
    conn.close(CLOSE_BYE.into(), b"");
    shared.emit(NodeEvent::SessionEnded { name });
    r
}

/// Deixa a recusa chegar antes de fechar.
async fn refuse(conn: &Connection, mut tx: quinn::SendStream) -> Result<()> {
    let _ = tx.finish();
    let _ = tokio::time::timeout(Duration::from_secs(3), conn.closed()).await;
    conn.close(CLOSE_DENIED.into(), b"");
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
    reopen: AtomicBool,
    keyframe: AtomicBool,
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
    mut tx: quinn::SendStream,
    mut rx: RecvStream,
    peer: DeviceId,
) -> Result<()> {
    let platform = shared.platform.clone();
    let flow = Arc::new(Flow::new(Quality::default().max_bitrate(), FPS));
    let ctl = Arc::new(VideoCtl {
        display: AtomicU8::new(0),
        quality: AtomicU8::new(Quality::default() as u8),
        reopen: AtomicBool::new(false),
        keyframe: AtomicBool::new(false),
    });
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

    std::thread::Builder::new().name("anyrust-video".into()).spawn({
        let (platform, flow, ctl, out) =
            (platform.clone(), flow.clone(), ctl.clone(), out_tx.clone());
        move || video_loop(&*platform, &flow, &ctl, &frame_tx, &out)
    })?;
    std::thread::Builder::new().name("anyrust-entrada".into()).spawn({
        let (platform, out) = (platform.clone(), out_tx.clone());
        move || input_loop(&*platform, &input_rx, &out)
    })?;

    // Último texto que passou em qualquer direção, para não devolver o eco.
    let clip = Arc::new(std::sync::Mutex::new(blocking(&platform, |p| p.clipboard_get()).await));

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
                    ctl.quality.store(q as u8, Ordering::Relaxed);
                    flow.with(|f| f.set_max_bitrate(q.max_bitrate()));
                    ctl.reopen.store(true, Ordering::Release);
                }
                ToHost::Display(d) => {
                    ctl.display.store(d, Ordering::Relaxed);
                    ctl.reopen.store(true, Ordering::Release);
                    let _ = input_tx.send(Pointer::Display(d));
                }
                ToHost::Keyframe => ctl.keyframe.store(true, Ordering::Relaxed),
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
            if info.displays != last.displays || info.can_control != last.can_control {
                let _ = out_tx.send(ToViewer::Info(info.clone()));
                last = info;
            }
            let now = blocking(&platform, |p| p.clipboard_get()).await;
            let mut c = clip.lock().unwrap();
            if now.is_some() && now != *c {
                *c = now.clone();
                if let Some(t) = now.filter(|t| t.len() < wire::MAX_CONTROL / 2) {
                    let _ = out_tx.send(ToViewer::Clipboard(t));
                }
            }
        }
        #[allow(unreachable_code)]
        Ok::<_, anyhow::Error>(())
    };

    let r = tokio::select! {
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
        let quality = quality_from(ctl.quality.load(Ordering::Relaxed));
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

/// `true` se `a` veio depois de `b`, mesmo com o contador dando a volta.
fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

fn input_loop(
    platform: &dyn HostPlatform,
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
            }
            Pointer::Display(d) => sink.set_display(d),
        }
    }
    // Nada pode ficar pressionado depois que a sessão acaba.
    sink.input(&Input::ReleaseAll);
}

async fn receive_file(shared: &Shared, mut s: RecvStream) -> Result<PathBuf> {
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
        while left > 0 {
            let Some(c) = s.read_chunk(256 * 1024, true).await? else {
                bail!("o envio foi interrompido");
            };
            left = left
                .checked_sub(c.bytes.len() as u64)
                .context("o arquivo veio maior que o anunciado")?;
            f.write_all(&c.bytes).await?;
        }
        f.sync_all().await?;
        drop(f);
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

/// Tira qualquer caminho do nome recebido e o que o Windows não aceita.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let s: String = base
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"|?*"#.contains(c) {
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
