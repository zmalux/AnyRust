//! Codificação e decodificação H.264 por software, com conversão de cor SIMD.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use fast_image_resize as fir;
use openh264::{
    OpenH264API,
    encoder::{
        BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod,
        RateControlMode, UsageType, VuiConfig,
    },
    formats::{YUVSlices, YUVSource},
};
use openh264_sys2 as sys;
use yuv::{
    BufferStoreMut, YuvConversionMode, YuvPlanarImage, YuvPlanarImageMut, YuvRange,
    YuvStandardMatrix,
};

use crate::platform::{EncodedFrame, VideoSource};

pub const FPS: u32 = 60;
/// Quadros extras depois que a tela para, para a imagem ficar nítida.
const REFINE_FRAMES: u32 = 6;

/// Imagem BGRA emprestada da captura.
pub struct Bgra<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

pub trait ScreenGrabber: Send {
    /// Espera até `timeout` por uma mudança na tela e entrega a imagem.
    /// Devolve `false` se nada mudou.
    fn grab(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>,
    ) -> Result<bool>;
}

#[derive(Default)]
struct I420 {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

impl I420 {
    fn resize(&mut self, w: usize, h: usize) {
        if (self.w, self.h) != (w, h) {
            (self.w, self.h) = (w, h);
            self.data = vec![0; w * h * 3 / 2];
        }
    }

    fn planes(&self) -> (&[u8], &[u8], &[u8]) {
        let (y, uv) = self.data.split_at(self.w * self.h);
        let (u, v) = uv.split_at(self.w * self.h / 4);
        (y, u, v)
    }

    fn fill(&mut self, src: &Bgra<'_>) -> Result<()> {
        let (w, h) = (self.w, self.h);
        let (y, uv) = self.data.split_at_mut(w * h);
        let (u, v) = uv.split_at_mut(w * h / 4);
        let mut img = YuvPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(y),
            y_stride: w as u32,
            u_plane: BufferStoreMut::Borrowed(u),
            u_stride: (w / 2) as u32,
            v_plane: BufferStoreMut::Borrowed(v),
            v_stride: (w / 2) as u32,
            width: w as u32,
            height: h as u32,
        };
        // A captura pode ter um pixel a mais quando a tela tem tamanho ímpar.
        yuv::bgra_to_yuv420(
            &mut img,
            src.data,
            src.stride as u32,
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
            YuvConversionMode::Balanced,
        )
        .map_err(|e| anyhow!("conversão de cor: {e:?}"))
    }
}

/// Maior tamanho par que cabe em `max_side` sem distorcer.
pub fn fit(w: usize, h: usize, max_side: u32) -> (usize, usize) {
    // O codificador aceita no máximo 3840x2160 (ou em pé).
    let limit = (max_side as f64 / w.max(h) as f64)
        .min(2160.0 / w.min(h) as f64)
        .min(1.0);
    let even = |v: usize| (((v as f64 * limit).round() as usize) & !1).max(16);
    (even(w), even(h))
}

pub struct H264Encoder {
    inner: Encoder,
    bitrate: u32,
    applied: u32,
    started: Instant,
    dims: (usize, usize),
    ready: bool,
}

impl H264Encoder {
    pub fn new(bitrate: u32) -> Result<Self> {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        let cfg = EncoderConfig::new()
            // O modo "tela" da biblioteca estoura a taxa pedida em 4x ou mais e
            // leva o dobro do tempo (veja examples/bench.rs).
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(bitrate))
            .max_frame_rate(FrameRate::from_hz(FPS as f32))
            .complexity(Complexity::Low)
            .skip_frames(false)
            .scene_change_detect(false)
            .adaptive_quantization(false)
            .background_detection(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(0))
            .num_threads(threads.clamp(1, 4) as u16)
            .vui(VuiConfig::bt709());
        Ok(Self {
            inner: Encoder::with_api_config(OpenH264API::from_source(), cfg)?,
            bitrate,
            applied: bitrate,
            started: Instant::now(),
            dims: (0, 0),
            ready: false,
        })
    }

    pub fn set_bitrate(&mut self, bps: u32) {
        self.bitrate = bps;
    }

    pub fn force_keyframe(&mut self) {
        if self.ready {
            self.inner.force_intra_frame();
        }
    }

    /// Divide o quadro em fatias para codificar em paralelo. A biblioteca só
    /// permite isso com o codificador já iniciado.
    fn enable_slices(&mut self) -> Result<()> {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        // SAFETY: os ponteiros apontam para valores vivos do tipo que cada
        // opção espera, e o codificador já foi iniciado.
        unsafe {
            let api = self.inner.raw_api();
            let mut p = sys::SEncParamExt::default();
            let rc = api.get_option(
                sys::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT,
                (&raw mut p).cast(),
            );
            if rc != 0 {
                bail!("não foi possível ler a configuração do codificador ({rc})");
            }
            p.iMultipleThreadIdc = threads.clamp(1, 4) as u16;
            p.sSpatialLayers[0].sSliceArgument.uiSliceMode = sys::SM_FIXEDSLCNUM_SLICE;
            p.sSpatialLayers[0].sSliceArgument.uiSliceNum = threads.clamp(1, 4) as u32;
            let rc = api.set_option(
                sys::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT,
                (&raw mut p).cast(),
            );
            if rc != 0 {
                bail!("não foi possível dividir o quadro em fatias ({rc})");
            }
        }
        Ok(())
    }

    fn apply_bitrate(&mut self) {
        // Mudanças pequenas não compensam mexer no controle de taxa.
        if self.applied.abs_diff(self.bitrate) * 20 < self.applied {
            return;
        }
        let set = |api: &openh264::encoder::EncoderRawAPI, opt, bps: u32| {
            let mut info = sys::SBitrateInfo {
                iLayer: sys::SPATIAL_LAYER_ALL,
                iBitrate: bps as i32,
            };
            // SAFETY: `info` é o tipo que as duas opções de taxa esperam.
            unsafe { api.set_option(opt, (&raw mut info).cast()) }
        };
        // SAFETY: a taxa pode mudar a qualquer momento após o início.
        let api = unsafe { self.inner.raw_api() };
        // O teto nunca pode ficar abaixo do alvo.
        let (max, target) = (
            sys::ENCODER_OPTION_MAX_BITRATE,
            sys::ENCODER_OPTION_BITRATE,
        );
        let order = if self.bitrate > self.applied {
            [max, target]
        } else {
            [target, max]
        };
        for opt in order {
            set(api, opt, self.bitrate);
        }
        self.applied = self.bitrate;
    }

    pub fn encode<S: YUVSource>(&mut self, src: &S) -> Result<(Vec<u8>, bool)> {
        let dims = src.dimensions();
        if self.ready && dims != self.dims {
            bail!("o tamanho mudou; crie outro codificador");
        }
        if !self.ready {
            // O primeiro quadro só inicia o codificador.
            self.inner.encode(src)?;
            self.dims = dims;
            self.ready = true;
            if let Err(e) = self.enable_slices() {
                tracing::warn!("codificando em uma thread só: {e:#}");
            }
            self.inner.force_intra_frame();
        }
        self.apply_bitrate();
        let ts = openh264::Timestamp::from_millis(self.started.elapsed().as_millis() as u64);
        let out = self.inner.encode_at(src, ts)?;
        let key = matches!(out.frame_type(), FrameType::IDR | FrameType::I);
        Ok((out.to_vec(), key))
    }
}

/// [`VideoSource`] que junta captura, redução, conversão e codificação.
pub struct SoftwareVideo<G> {
    grabber: G,
    encoder: Option<H264Encoder>,
    yuv: I420,
    scaled: Vec<u8>,
    resizer: fir::Resizer,
    max_side: u32,
    bitrate: u32,
    want_key: bool,
    refine: u32,
    has_image: bool,
    last: Instant,
}

impl<G: ScreenGrabber> SoftwareVideo<G> {
    pub fn new(grabber: G, max_side: u32, bitrate: u32) -> Self {
        Self {
            grabber,
            encoder: None,
            yuv: I420::default(),
            scaled: Vec::new(),
            resizer: fir::Resizer::new(),
            max_side,
            bitrate,
            want_key: true,
            refine: 0,
            has_image: false,
            last: Instant::now(),
        }
    }

    fn encode(&mut self, started: Instant) -> Result<Option<EncodedFrame>> {
        let (w, h) = (self.yuv.w, self.yuv.h);
        if self.encoder.as_ref().is_none_or(|e| e.ready && e.dims != (w, h)) {
            self.encoder = Some(H264Encoder::new(self.bitrate)?);
        }
        let enc = self.encoder.as_mut().expect("criado acima");
        enc.set_bitrate(self.bitrate);
        if std::mem::take(&mut self.want_key) {
            enc.force_keyframe();
        }
        let (y, u, v) = self.yuv.planes();
        let src = YUVSlices::new((y, u, v), (w, h), (w, w / 2, w / 2));
        let (data, keyframe) = enc.encode(&src)?;
        if data.is_empty() {
            return Ok(None);
        }
        Ok(Some(EncodedFrame {
            data,
            keyframe,
            width: w as u16,
            height: h as u16,
            encode_us: started.elapsed().as_micros() as u32,
        }))
    }
}

impl<G: ScreenGrabber> VideoSource for SoftwareVideo<G> {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<EncodedFrame>> {
        // Limita a taxa de quadros.
        let interval = Duration::from_secs(1) / FPS;
        let since = self.last.elapsed();
        if since < interval {
            std::thread::sleep(interval - since);
        }
        self.last = Instant::now();

        let pending = self.has_image && (self.want_key || self.refine > 0);
        let wait = if pending { interval } else { timeout };
        let (yuv, scaled, resizer) = (&mut self.yuv, &mut self.scaled, &mut self.resizer);
        let max_side = self.max_side;
        let mut started = Instant::now();
        let changed = self.grabber.grab(wait, &mut |f| {
            started = Instant::now();
            if f.data.len() < f.stride * f.height || f.stride < f.width * 4 {
                bail!("a captura devolveu uma imagem incompleta");
            }
            let (w, h) = fit(f.width, f.height, max_side);
            yuv.resize(w, h);
            if w + 1 >= f.width && h + 1 >= f.height {
                return yuv.fill(&f);
            }
            downscale(resizer, &f, scaled, w, h)?;
            yuv.fill(&Bgra {
                data: scaled,
                stride: w * 4,
                width: w,
                height: h,
            })
        })?;
        if changed {
            self.has_image = true;
            self.refine = REFINE_FRAMES;
        } else if pending {
            self.refine = self.refine.saturating_sub(1);
            started = Instant::now();
        } else {
            return Ok(None);
        }
        self.encode(started)
    }

    fn set_bitrate(&mut self, bps: u32) {
        self.bitrate = bps;
    }

    fn request_keyframe(&mut self) {
        self.want_key = true;
    }
}

fn downscale(
    resizer: &mut fir::Resizer,
    f: &Bgra<'_>,
    out: &mut Vec<u8>,
    w: usize,
    h: usize,
) -> Result<()> {
    out.resize(w * h * 4, 0);
    // O redutor não aceita linhas com sobra, então elas são compactadas antes.
    let row = f.width * 4;
    let packed: std::borrow::Cow<'_, [u8]> = if f.stride == row {
        f.data[..row * f.height].into()
    } else {
        let mut v = Vec::with_capacity(row * f.height);
        for line in f.data.chunks(f.stride).take(f.height) {
            v.extend_from_slice(&line[..row]);
        }
        v.into()
    };
    let src = fir::images::ImageRef::new(
        f.width as u32,
        f.height as u32,
        &packed,
        fir::PixelType::U8x4,
    )?;
    let mut dst =
        fir::images::Image::from_slice_u8(w as u32, h as u32, out, fir::PixelType::U8x4)?;
    let opts = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Bilinear))
        .use_alpha(false);
    resizer
        .resize(&src, &mut dst, &opts)
        .context("redução da imagem")
}

/// Imagem pronta para virar textura.
#[derive(Default)]
pub struct Rgba {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

pub struct H264Decoder(openh264::decoder::Decoder);

impl H264Decoder {
    pub fn new() -> Result<Self> {
        Ok(Self(openh264::decoder::Decoder::new()?))
    }

    /// Decodifica um quadro. Com `convert` falso, só atualiza o estado interno,
    /// o que basta para quadros que já ficaram velhos.
    pub fn decode(&mut self, data: &[u8], convert: bool) -> Result<Option<Rgba>> {
        let Some(f) = self.0.decode(data)? else {
            return Ok(None);
        };
        if !convert {
            return Ok(None);
        }
        let (w, h) = f.dimensions();
        let (ys, us, vs) = f.strides();
        let img = YuvPlanarImage {
            y_plane: f.y(),
            y_stride: ys as u32,
            u_plane: f.u(),
            u_stride: us as u32,
            v_plane: f.v(),
            v_stride: vs as u32,
            width: w as u32,
            height: h as u32,
        };
        let mut data = vec![0u8; w * h * 4];
        yuv::yuv420_to_rgba(
            &img,
            &mut data,
            (w * 4) as u32,
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
        )
        .map_err(|e| anyhow!("conversão de cor: {e:?}"))?;
        Ok(Some(Rgba {
            width: w,
            height: h,
            data,
        }))
    }
}

/// Tela sintética com movimento, para testes e medições.
pub struct TestPattern {
    pub width: usize,
    pub height: usize,
    pub tick: u32,
    /// Imagem granulada em movimento, como um vídeo em tela cheia.
    pub noisy: bool,
    buf: Vec<u8>,
}

impl TestPattern {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            tick: 0,
            noisy: false,
            buf: vec![0; width * height * 4],
        }
    }

    /// Fundo estático com "texto" e uma janela que se move.
    pub fn draw(&mut self) -> &[u8] {
        let (w, t) = (self.width, self.tick as usize);
        let (bx, by) = ((t * 7) % (w * 3 / 4), (t * 3) % (self.height / 2));
        for (y, row) in self.buf.chunks_exact_mut(w * 4).enumerate() {
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let inside = (bx..bx + w / 4).contains(&x) && (by..by + 200).contains(&y);
                let ink = (x / 2 * 31 + y / 2 * 17) % 7 == 0 && y % 20 < 12;
                let c = match (inside, ink) {
                    (true, false) => [200, 120, 40, 255],
                    (true, true) => [255, 255, 255, 255],
                    (false, true) => [30, 30, 30, 255],
                    (false, false) => [240, 240, 240, 255],
                };
                px.copy_from_slice(&c);
                if self.noisy {
                    let grain = ((x.wrapping_mul(7919) ^ y.wrapping_mul(104_729))
                        .wrapping_add(t * 13)
                        .wrapping_mul(2_654_435_761)
                        >> 9)
                        % 32;
                    let wave = ((x + t * 9) % 256).abs_diff(128) / 2 + ((y + t * 5) % 200) / 3;
                    px[..3].fill((40 + wave + grain) as u8);
                }
            }
        }
        self.tick += 1;
        &self.buf
    }
}

impl ScreenGrabber for TestPattern {
    fn grab(
        &mut self,
        _: Duration,
        sink: &mut dyn FnMut(Bgra<'_>) -> Result<()>,
    ) -> Result<bool> {
        let (width, height) = (self.width, self.height);
        let data = self.draw();
        sink(Bgra {
            data,
            stride: width * 4,
            width,
            height,
        })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_ratio_and_even_sizes() {
        assert_eq!(fit(1920, 1080, 1920), (1920, 1080));
        assert_eq!(fit(2560, 1440, 1920), (1920, 1080));
        assert_eq!(fit(1080, 2400, 1280), (576, 1280));
        assert_eq!(fit(1367, 769, 3840), (1366, 768));
        let (w, h) = fit(5120, 2880, 3840);
        assert!(w <= 3840 && h <= 2160);
    }

    #[test]
    fn picture_survives_encode_and_decode() {
        let mut v = SoftwareVideo::new(TestPattern::new(640, 360), 1920, 8_000_000);
        let mut d = H264Decoder::new().unwrap();
        let mut last = None;
        for i in 0..20 {
            let f = v.next_frame(Duration::from_millis(50)).unwrap().unwrap();
            assert_eq!(f.keyframe, i == 0, "quadro {i}");
            last = d.decode(&f.data, true).unwrap().or(last);
        }
        let img = last.unwrap();
        assert_eq!((img.width, img.height), (640, 360));
        // Compara com o último quadro desenhado (BGRA contra RGBA).
        let reference = &v.grabber.buf;
        let err: u64 = img
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .zip(reference.as_chunks::<4>().0)
            .map(|(a, b)| a[1].abs_diff(b[1]) as u64)
            .sum();
        let mean = err as f64 / (640.0 * 360.0);
        assert!(mean < 12.0, "erro médio {mean}");
    }

    #[test]
    fn keyframe_on_request_and_bitrate_change() {
        let mut t = TestPattern::new(640, 360);
        t.noisy = true;
        let mut v = SoftwareVideo::new(t, 1920, 2_000_000);
        let wait = Duration::from_millis(50);
        for _ in 0..5 {
            v.next_frame(wait).unwrap();
        }
        v.request_keyframe();
        assert!(v.next_frame(wait).unwrap().unwrap().keyframe);
        let size = |v: &mut SoftwareVideo<TestPattern>, bps| {
            v.set_bitrate(bps);
            (0..40)
                .map(|_| v.next_frame(wait).unwrap().unwrap().data.len())
                .skip(10)
                .sum::<usize>()
        };
        let high = size(&mut v, 8_000_000);
        let low = size(&mut v, 500_000);
        assert!(low * 2 < high, "baixa {low}, alta {high}");
    }
}
