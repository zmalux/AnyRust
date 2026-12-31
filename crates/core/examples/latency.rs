//! Mede do clique até a imagem mudar, com a sessão inteira no caminho:
//! rede, autenticação, entrada, codificação, envio e decodificação.
//!
//! `cargo run --release -p anyrust-core --example latency -- [atraso ms] [perda %] [largura] [altura]`
//!
//! O atraso é só de ida; 10 simula um ping de 20 ms.

use std::{
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use anyrust_core::{
    HostPlatform, Identity, Node, NodeConfig,
    platform::{InputSink, VideoSource},
    protocol::*,
    video::{Bgra, ScreenGrabber, SoftwareVideo, TestPattern},
};

struct Screen {
    pattern: TestPattern,
    lit: Arc<AtomicBool>,
}

impl ScreenGrabber for Screen {
    fn grab(&mut self, _: Duration, sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>) -> Result<bool> {
        let (width, height) = (self.pattern.width, self.pattern.height);
        let v = if self.lit.load(Ordering::Acquire) {
            235
        } else {
            20
        };
        let mut data = self.pattern.draw().to_vec();
        // O canto superior esquerdo acende com o clique.
        for row in data.chunks_exact_mut(width * 4).take(64) {
            row[..64 * 4].fill(v);
        }
        sink(Bgra {
            data: &data,
            stride: width * 4,
            width,
            height,
        })?;
        Ok(true)
    }
}

struct Pc {
    lit: Arc<AtomicBool>,
    size: (usize, usize),
}

struct Mouse(Arc<AtomicBool>);

impl InputSink for Mouse {
    fn pointer_move(&mut self, _: u16, _: u16) {}
    fn input(&mut self, e: &Input) {
        if let Input::Button { down, .. } = e {
            self.0.store(*down, Ordering::Release);
        }
    }
}

impl HostPlatform for Pc {
    fn info(&self) -> HostInfo {
        HostInfo {
            name: String::new(),
            platform: Platform::current(),
            displays: vec![],
            can_control: true,
            perms: Perms::default(),
        }
    }
    fn open_video(&self, _: u8, q: Quality, bitrate: u32) -> Result<Box<dyn VideoSource>> {
        let s = Screen {
            pattern: TestPattern::new(self.size.0, self.size.1),
            lit: self.lit.clone(),
        };
        Ok(Box::new(SoftwareVideo::new(s, q.max_side(), bitrate)))
    }
    fn open_input(&self, _: u8) -> Result<Box<dyn InputSink>> {
        Ok(Box::new(Mouse(self.lit.clone())))
    }
}

/// Rede simulada: atrasa e perde pacotes nos dois sentidos.
fn slow_network(to: SocketAddr, delay: Duration, loss: f64) -> Result<SocketAddr> {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0")?);
    let back = Arc::new(UdpSocket::bind("127.0.0.1:0")?);
    let addr = front.local_addr()?;
    let client = Arc::new(std::sync::Mutex::new(None::<SocketAddr>));
    for up in [true, false] {
        let (rx, tx) = if up {
            (front.clone(), back.clone())
        } else {
            (back.clone(), front.clone())
        };
        let (q_tx, q_rx) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
        let c = client.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0; 65536];
            while let Ok((n, from)) = rx.recv_from(&mut buf) {
                if up {
                    *c.lock().unwrap() = Some(from);
                }
                if !rand::random_bool(loss) {
                    let _ = q_tx.send((Instant::now() + delay, buf[..n].to_vec()));
                }
            }
        });
        let c = client.clone();
        std::thread::spawn(move || {
            while let Ok((at, p)) = q_rx.recv() {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                let dest = if up { Some(to) } else { *c.lock().unwrap() };
                if let Some(d) = dest {
                    let _ = tx.send_to(&p, d);
                }
            }
        });
    }
    Ok(addr)
}

fn node(p: Pc) -> Result<Arc<Node>> {
    Node::start(
        NodeConfig {
            identity: Identity::generate()?,
            name: "medição".into(),
            password: "senha".into(),
            server: None,
            port: 0,
            sharing: true,
            ask_approval: false,
            interactive: true,
            discoverable: true,
            perms: Perms::default(),
            trusted: Vec::new(),
            internet: false,
            relays: anyrust_core::internet::Relays::Public,
            force_relay: false,
        },
        Arc::new(p),
        |_| {},
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    let a: Vec<f64> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let arg = |i: usize, d: f64| a.get(i).copied().unwrap_or(d);
    let (delay, loss) = (arg(0, 0.0), arg(1, 0.0));
    let size = (arg(2, 1920.0) as usize, arg(3, 1080.0) as usize);
    let pc = || Pc {
        lit: Arc::default(),
        size,
    };
    let (host, me) = (node(pc())?, node(pc())?);
    let to = SocketAddr::from(([127, 0, 0, 1], host.port()));
    let via = slow_network(to, Duration::from_secs_f64(delay / 1e3), loss / 100.0)?;
    let v = me.connect(
        &via.to_string(),
        anyrust_core::viewer::Entry::password("senha"),
        Quality::Balanced,
        || {},
    )?;
    let start = Instant::now();
    while v.stats().frames < 60 {
        anyhow::ensure!(start.elapsed() < Duration::from_secs(20), "{:?}", v.phase());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut ms = Vec::new();
    let mut on = false;
    while ms.len() < 100 {
        on = !on;
        let t = Instant::now();
        v.button(Button::Left, on, 0, 0);
        loop {
            anyhow::ensure!(t.elapsed() < Duration::from_secs(5), "a imagem não mudou");
            if let Some(f) = v.take_frame()
                && (f.data[(20 * f.width + 20) * 4] > 128) == on
            {
                break;
            }
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        tokio::time::sleep(Duration::from_millis(37)).await;
    }
    ms.sort_by(f64::total_cmp);
    let s = v.stats();
    println!(
        "{}x{} ping {:.0} ms, perda {loss}%: clique até a imagem p50 {:.0} ms, p95 {:.0} ms, máx {:.0} ms ({:.0} quadros/s, {:.1} Mb/s)",
        size.0,
        size.1,
        delay * 2.0,
        ms[50],
        ms[95],
        ms[99],
        s.fps,
        f64::from(s.kbps) / 1e3
    );
    Ok(())
}
