//! Mede captura sintética, codificação e decodificação sem rede.
//! `cargo run --release -p anyrust-core --example bench -- 1920 1080`

use std::time::{Duration, Instant};

use anyrust_core::{
    platform::VideoSource,
    video::{H264Decoder, SoftwareVideo, TestPattern},
};

fn main() -> anyhow::Result<()> {
    let a: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let (w, h) = (*a.first().unwrap_or(&1920), *a.get(1).unwrap_or(&1080));
    for noisy in [false, true] {
        for bps in [2_000_000, 16_000_000] {
            let mut t = TestPattern::new(w, h);
            t.noisy = noisy;
            let mut v = SoftwareVideo::new(t, 3840, bps);
            let mut d = H264Decoder::new()?;
            let (mut enc, mut dec, mut bytes) = (vec![], vec![], 0);
            for i in 0..90 {
                let Some(f) = v.next_frame(Duration::from_millis(100))? else {
                    continue;
                };
                let s = Instant::now();
                d.decode(&f.data, true)?;
                if i >= 30 {
                    dec.push(s.elapsed().as_secs_f64() * 1e3);
                    enc.push(f64::from(f.encode_us) / 1e3);
                    bytes += f.data.len();
                }
            }
            let p = |v: &mut Vec<f64>, q: f64| {
                v.sort_by(f64::total_cmp);
                v[(v.len() as f64 * q) as usize]
            };
            println!(
                "{w}x{h} ruído={noisy} alvo={}Mb/s: real a 60fps={:.1}Mb/s  codificar p50={:.1}ms p95={:.1}ms  decodificar p50={:.1}ms p95={:.1}ms",
                bps / 1_000_000,
                bytes as f64 * 8.0 * 60.0 / enc.len() as f64 / 1e6,
                p(&mut enc, 0.5),
                p(&mut enc, 0.95),
                p(&mut dec, 0.5),
                p(&mut dec, 0.95),
            );
        }
    }
    Ok(())
}
