//! Sessões completas entre dois aparelhos, na rede de verdade (loopback).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use anyrust_core::{
    HostPlatform, Identity, Node, NodeConfig, NodeEvent,
    internet::Relays,
    node::{InternetStatus, ServerStatus},
    platform::{CursorSource, InputSink, VideoSource},
    protocol::*,
    rendezvous::Server,
    video::{SoftwareVideo, TestPattern},
    viewer::{Entry, Phase, Viewer},
};

#[derive(Default)]
struct Log {
    moves: Vec<(u16, u16)>,
    inputs: Vec<Input>,
    clipboard: Option<String>,
}

struct Fake {
    log: Arc<Mutex<Log>>,
    dir: PathBuf,
}

struct Sink(Arc<Mutex<Log>>);

impl InputSink for Sink {
    fn pointer_move(&mut self, x: u16, y: u16) {
        self.0.lock().unwrap().moves.push((x, y));
    }
    fn input(&mut self, e: &Input) {
        self.0.lock().unwrap().inputs.push(e.clone());
    }
}

/// Parado num canto, com um desenho de 2 x 1.
struct Pointer(Option<Cursor>);

fn drawing() -> Cursor {
    Cursor::Shape {
        width: 2,
        height: 1,
        hot_x: 1,
        hot_y: 0,
        rgba: vec![255, 0, 0, 255, 0, 0, 0, 0],
    }
}

impl CursorSource for Pointer {
    fn position(&mut self, _: u8) -> Option<(u16, u16)> {
        Some((1234, 65535))
    }
    fn look(&mut self) -> Option<Cursor> {
        self.0.take()
    }
}

impl HostPlatform for Fake {
    fn open_cursor(&self) -> Option<Box<dyn CursorSource>> {
        Some(Box::new(Pointer(Some(drawing()))))
    }
    fn info(&self) -> HostInfo {
        HostInfo {
            name: "PC de teste".into(),
            platform: Platform::Linux,
            displays: vec![Display {
                name: "1".into(),
                width: 1280,
                height: 720,
            }],
            can_control: true,
            perms: Perms::default(),
        }
    }
    fn open_video(&self, _: u8, q: Quality, bitrate: u32) -> Result<Box<dyn VideoSource>> {
        let t = TestPattern::new(1280, 720);
        Ok(Box::new(SoftwareVideo::new(t, q.max_side(), bitrate)))
    }
    fn open_input(&self, _: u8) -> Result<Box<dyn InputSink>> {
        Ok(Box::new(Sink(self.log.clone())))
    }
    fn clipboard_get(&self) -> Option<String> {
        self.log.lock().unwrap().clipboard.clone()
    }
    fn clipboard_set(&self, t: &str) {
        self.log.lock().unwrap().clipboard = Some(t.into());
    }
    fn download_dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

struct Device {
    node: Arc<Node>,
    log: Arc<Mutex<Log>>,
    dir: PathBuf,
    online: Arc<Mutex<bool>>,
    approvals: Arc<Mutex<Option<bool>>>,
    trusted: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<u32>>,
}

fn device(password: &str, server: Option<String>, force_relay: bool) -> Device {
    device_on(password, server, force_relay, None)
}

fn device_on(
    password: &str,
    server: Option<String>,
    force_relay: bool,
    internet: Option<Relays>,
) -> Device {
    let log = Arc::new(Mutex::new(Log::default()));
    let dir = std::env::temp_dir().join(format!("anyrust-t-{:x}", rand::random::<u64>()));
    let online = Arc::new(Mutex::new(false));
    let approvals = Arc::new(Mutex::new(None::<bool>));
    let (o, a) = (online.clone(), approvals.clone());
    let trusted = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::new(Mutex::new(0));
    let (tr, ak) = (trusted.clone(), asked.clone());
    let node = Node::start(
        NodeConfig {
            identity: Identity::generate().unwrap(),
            name: "teste".into(),
            password: password.into(),
            server,
            port: 0,
            sharing: true,
            ask_approval: false,
            interactive: true,
            discoverable: true,
            perms: Perms::default(),
            trusted: Vec::new(),
            internet: internet.is_some(),
            relays: internet.unwrap_or(Relays::Public),
            force_relay,
        },
        Arc::new(Fake {
            log: log.clone(),
            dir: dir.clone(),
        }),
        move |e| match e {
            NodeEvent::Internet(s) if s != InternetStatus::Off => {
                *o.lock().unwrap() = s == InternetStatus::Online;
            }
            NodeEvent::Server(s) if s != ServerStatus::Off => {
                *o.lock().unwrap() = s == ServerStatus::Online
            }
            NodeEvent::ApprovalNeeded { reply, .. } => {
                *ak.lock().unwrap() += 1;
                match *a.lock().unwrap() {
                    Some(yes) => {
                        let _ = reply.send(yes.then(Perms::default));
                    }
                    // Ninguém responde: segura o pedido aberto.
                    None => std::mem::forget(reply),
                }
            }
            NodeEvent::Trusted { fingerprint, .. } => tr.lock().unwrap().push(fingerprint),
            _ => {}
        },
    )
    .unwrap();
    Device {
        node,
        log,
        dir,
        online,
        approvals,
        trusted,
        asked,
    }
}

async fn until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "esperando: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn ended(v: &Viewer) -> String {
    let mut msg = String::new();
    until("fim da sessão", 20, || {
        if let Phase::Ended(m) = v.phase() {
            msg = m;
            return true;
        }
        false
    })
    .await;
    msg
}

fn by_ip(d: &Device) -> String {
    format!("127.0.0.1:{}", d.node.port())
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_session_carries_everything() {
    let host = device("segredo", None, false);
    let me = device("x", None, false);
    let v = me
        .node
        .connect(
            &by_ip(&host),
            Entry::password("segredo"),
            Quality::Balanced,
            || {},
        )
        .unwrap();
    until("vídeo", 15, || v.stats().frames > 30).await;
    assert_eq!(v.phase(), Phase::Active);
    // O nome escolhido nas configurações vale mais que o nome da máquina.
    assert_eq!(v.info().unwrap().name, "teste");
    let img = {
        let mut img = None;
        until("imagem", 5, || {
            img = v.take_frame();
            img.is_some()
        })
        .await;
        img.unwrap()
    };
    assert_eq!((img.width, img.height), (1280, 720));

    let mut look = None;
    until("cursor", 5, || {
        look = look.take().or_else(|| v.take_cursor());
        look.is_some() && v.cursor_at().is_some()
    })
    .await;
    assert_eq!(look, Some(drawing()));
    assert_eq!(v.cursor_at(), Some((1234, 65535)));

    v.pointer_move(100, 200);
    v.button(Button::Left, true, 100, 200);
    v.button(Button::Left, false, 300, 400);
    v.input(Input::Text("ação ç ã €".into()));
    until("entrada", 5, || host.log.lock().unwrap().inputs.len() >= 3).await;
    {
        let l = host.log.lock().unwrap();
        assert!(l.moves.contains(&(100, 200)) || l.moves.is_empty());
        assert_eq!(l.inputs[2], Input::Text("ação ç ã €".into()));
        assert!(matches!(
            l.inputs[1],
            Input::Button {
                down: false,
                x: 300,
                y: 400,
                ..
            }
        ));
    }

    v.send_clipboard("de lá pra cá".into());
    until("área de transferência", 5, || {
        host.log.lock().unwrap().clipboard.as_deref() == Some("de lá pra cá")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(v.take_clipboard(), None, "não deve devolver o eco");
    host.log.lock().unwrap().clipboard = Some("resposta".into());
    until("volta", 5, || {
        v.take_clipboard().as_deref() == Some("resposta")
    })
    .await;

    std::fs::create_dir_all(&me.dir).unwrap();
    let f = me.dir.join("foto.bin");
    let body: Vec<u8> = (0..3_000_000u32).map(|i| i as u8).collect();
    std::fs::write(&f, &body).unwrap();
    v.send_file(f);
    let got = host.dir.join("foto.bin");
    until("arquivo", 15, || got.exists()).await;
    assert_eq!(std::fs::read(&got).unwrap(), body);

    let s = v.stats();
    println!("{s:?}");
    host.node.end_session();
    assert_eq!(ended(&v).await, "A sessão foi encerrada.");
    until("soltar tudo", 5, || {
        host.log.lock().unwrap().inputs.last() == Some(&Input::ReleaseAll)
    })
    .await;
    let _ = std::fs::remove_dir_all(&host.dir);
    let _ = std::fs::remove_dir_all(&me.dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_is_refused_and_then_throttled() {
    let host = device("certa", None, false);
    let me = device("x", None, false);
    let v = me
        .node
        .connect(
            &by_ip(&host),
            Entry::password("errada"),
            Quality::Fast,
            || {},
        )
        .unwrap();
    until("pedir de novo", 10, || {
        v.phase() == Phase::Password { wrong: true }
    })
    .await;
    until("bloqueio", 20, || {
        assert_eq!(v.stats().frames, 0);
        assert!(v.info().is_none(), "nada vaza antes da senha");
        if v.phase() == (Phase::Password { wrong: true }) {
            v.use_password("errada", false);
        }
        matches!(v.phase(), Phase::Ended(_))
    })
    .await;
    assert!(ended(&v).await.starts_with("Muitas tentativas"));
}

fn ask(from: &Device, to: &Device) -> Viewer {
    from.node
        .connect(&by_ip(to), Entry::default(), Quality::Fast, || {})
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_password_the_owner_decides() {
    let host = device("", None, false);
    let me = device("", None, false);
    let v = ask(&me, &host);
    until("pedido", 10, || {
        v.phase() == Phase::WaitingApproval { password: false }
    })
    .await;
    assert!(v.info().is_none(), "nada vaza antes de aceitarem");
    // Só um pedido por vez.
    let other = device("", None, false);
    assert!(ended(&ask(&other, &host)).await.contains("outra sessão"));
    v.close();
    tokio::time::sleep(Duration::from_millis(300)).await;

    *host.approvals.lock().unwrap() = Some(true);
    let v = ask(&me, &host);
    until("vídeo", 15, || v.stats().frames > 5).await;

    // O dono tira o controle no meio da sessão.
    let p = Perms {
        control: false,
        clipboard: false,
        files: false,
    };
    host.node.set_perms(p);
    until("aviso", 5, || v.info().unwrap().perms == p).await;
    assert!(!v.info().unwrap().can_control);
    host.log.lock().unwrap().inputs.clear();
    v.input(Input::Text("não pode".into()));
    v.send_clipboard("nem isso".into());
    tokio::time::sleep(Duration::from_millis(400)).await;
    {
        let l = host.log.lock().unwrap();
        assert!(
            l.inputs.iter().all(|i| *i == Input::ReleaseAll),
            "{:?}",
            l.inputs
        );
        assert_eq!(l.clipboard, None);
    }

    // A rede cai: volta sozinho, sem perguntar e sem recuperar o controle.
    let asked = *host.asked.lock().unwrap();
    v.cut();
    until("queda", 5, || v.phase() == Phase::Reconnecting).await;
    until("volta", 10, || v.phase() == Phase::Active).await;
    assert_eq!(*host.asked.lock().unwrap(), asked);
    assert_eq!(v.info().unwrap().perms, p);
    // Encerrada pelo dono, não volta.
    host.node.end_session();
    ended(&v).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_refusals_stop_the_requests() {
    let host = device("", None, false);
    let me = device("", None, false);
    *host.approvals.lock().unwrap() = Some(false);
    for _ in 0..3 {
        assert!(ended(&ask(&me, &host)).await.contains("recusou"));
    }
    assert!(
        ended(&ask(&me, &host))
            .await
            .starts_with("Muitas tentativas")
    );
    assert_eq!(*host.asked.lock().unwrap(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn password_while_waiting_and_then_never_again() {
    let host = device("segredo", None, false);
    let me = device("", None, false);
    let v = ask(&me, &host);
    until("pedido", 10, || {
        v.phase() == Phase::WaitingApproval { password: true }
    })
    .await;
    v.use_password("segredo", true);
    until("sessão", 10, || v.phase() == Phase::Active).await;
    assert_eq!(host.trusted.lock().unwrap().len(), 1);
    v.close();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked = *host.asked.lock().unwrap();
    let v = ask(&me, &host);
    until("direto", 10, || v.phase() == Phase::Active).await;
    assert_eq!(*host.asked.lock().unwrap(), asked);
    v.close();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Sem senha no aparelho, a lista de conhecidos deixa de valer.
    host.node.set_password(String::new());
    let v = ask(&me, &host);
    until("pergunta", 10, || {
        matches!(v.phase(), Phase::WaitingApproval { .. })
    })
    .await;
    v.close();
    // Só com senha: ninguém é incomodado.
    host.node.set_interactive(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let v = ask(&me, &host);
    until("senha", 10, || {
        v.phase() == Phase::Password { wrong: false }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_decides_and_only_one_session_at_a_time() {
    let host = device("s", None, false);
    host.node.set_ask_approval(true);
    let (a, b) = (device("x", None, false), device("x", None, false));
    let go = |d: &Device| {
        d.node
            .connect(&by_ip(&host), Entry::password("s"), Quality::Fast, || {})
            .unwrap()
    };
    *host.approvals.lock().unwrap() = Some(false);
    assert!(ended(&go(&a)).await.contains("recusou"));
    *host.approvals.lock().unwrap() = Some(true);
    let v = go(&a);
    until("sessão", 10, || v.phase() == Phase::Active).await;
    assert!(ended(&go(&b)).await.contains("outra sessão"));
    v.close();
    until("vaga livre", 5, || true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let v = go(&b);
    until("segunda sessão", 10, || v.phase() == Phase::Active).await;
    host.node.set_sharing(false);
    ended(&v).await;
    assert!(ended(&go(&a)).await.contains("não está compartilhando"));
}

async fn through_server(force_relay: bool) {
    let server = Server::bind(&Identity::generate().unwrap(), 0).unwrap();
    let addr = Some(format!("127.0.0.1:{}", server.port()));
    tokio::spawn(server.run());
    let host = device("s", addr.clone(), force_relay);
    let me = device("x", addr, force_relay);
    until("registro", 10, || {
        *host.online.lock().unwrap() && *me.online.lock().unwrap()
    })
    .await;
    let v = me
        .node
        .connect(
            &host.node.id().to_string(),
            Entry::password("s"),
            Quality::Fast,
            || {},
        )
        .unwrap();
    until("vídeo", 15, || v.stats().frames > 20).await;
    assert_eq!(v.stats().relayed, force_relay);
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_a_device_by_id_through_the_server() {
    through_server(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_works_when_there_is_no_direct_path() {
    through_server(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_id_gives_a_clear_message() {
    let me = device("x", None, false);
    let v = me
        .node
        .connect("9 999 999 999", Entry::password("s"), Quality::Fast, || {})
        .unwrap();
    assert!(ended(&v).await.contains("não encontrado"));
}

/// Sem rede local e sem caminho direto: só o ID e um servidor de passagem.
#[tokio::test(flavor = "multi_thread")]
async fn the_id_works_across_the_internet() {
    let (_map, url, _server) = iroh::test_utils::run_relay_server().await.unwrap();
    let net = || {
        Some(Relays::Only(
            url.clone(),
            iroh::tls::CaTlsConfig::insecure_skip_verify(),
        ))
    };
    let host = device_on("segredo", None, true, net());
    let me = device_on("x", None, true, net());
    until("os dois na internet", 20, || {
        *host.online.lock().unwrap() && *me.online.lock().unwrap()
    })
    .await;
    let dial = |entry| {
        me.node
            .connect(&host.node.id().to_string(), entry, Quality::Balanced, || {})
            .unwrap()
    };
    let v = dial(Entry::password("segredo"));
    until("vídeo", 20, || v.stats().frames > 30).await;
    assert_eq!(v.phase(), Phase::Active);
    assert!(v.stats().relayed);
    v.button(Button::Left, true, 100, 200);
    v.input(Input::Text("ação".into()));
    until("entrada", 5, || host.log.lock().unwrap().inputs.len() >= 2).await;

    let f = std::env::temp_dir().join(format!("anyrust-net-{:x}.bin", rand::random::<u64>()));
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&f, &data).unwrap();
    v.send_file(f.clone());
    let there = host.dir.join(f.file_name().unwrap());
    until("arquivo", 20, || there.exists()).await;
    assert_eq!(std::fs::read(&there).unwrap(), data);

    // A queda volta sozinha, também por aqui.
    let before = v.stats().frames;
    v.cut();
    until("volta", 30, || {
        v.phase() == Phase::Active && v.stats().frames > before + 20
    })
    .await;
    v.close();

    let v = dial(Entry::password("errada"));
    until("senha recusada", 20, || {
        v.phase() == Phase::Password { wrong: true }
    })
    .await;
    v.close();
}

/// Usa os servidores públicos do iroh, então só roda quando pedido:
/// `cargo test -p anyrust-core --test session public -- --ignored`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "precisa de internet"]
async fn the_id_works_through_the_public_servers() {
    let host = device_on("segredo", None, true, Some(Relays::Public));
    let me = device_on("x", None, true, Some(Relays::Public));
    until("os dois na internet", 40, || {
        *host.online.lock().unwrap() && *me.online.lock().unwrap()
    })
    .await;
    // O registro do endereço leva um instante para ser publicado.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let start = std::time::Instant::now();
    let v = me
        .node
        .connect(
            &host.node.id().to_string(),
            Entry::password("segredo"),
            Quality::Balanced,
            || {},
        )
        .unwrap();
    until("vídeo", 40, || v.stats().frames > 30).await;
    println!("em {:?}: {:?}", start.elapsed(), v.stats());
    assert_eq!(v.phase(), Phase::Active);
    v.close();
}
