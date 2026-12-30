//! Miniaturas da última imagem de cada aparelho, para a lista de recentes.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyrust_core::{identity::write_private, video::Rgba};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::settings::key_of;

const WIDTH: usize = 360;

#[derive(Clone)]
pub struct Thumb {
    size: [usize; 2],
    rgba: Vec<u8>,
}

/// Reduz a imagem tirando a média de cada bloco.
pub fn shrink(f: &Rgba) -> Option<Thumb> {
    let step = f.width.div_ceil(WIDTH).max(1);
    let (w, h) = (f.width / step, f.height / step);
    if w == 0 || h == 0 {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            for dy in 0..step {
                let row = ((y * step + dy) * f.width + x * step) * 4;
                for px in f.data[row..row + step * 4].as_chunks::<4>().0 {
                    for c in 0..3 {
                        sum[c] += u32::from(px[c]);
                    }
                }
            }
            let n = (step * step) as u32;
            rgba.extend(sum.map(|s| (s / n) as u8));
            rgba.push(255);
        }
    }
    Some(Thumb { size: [w, h], rgba })
}

pub struct Thumbs {
    dir: PathBuf,
    loaded: HashMap<String, Option<TextureHandle>>,
}

impl Thumbs {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.join("miniaturas"),
            loaded: HashMap::new(),
        }
    }

    fn path(&self, target: &str) -> PathBuf {
        let name: String = key_of(target)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.dir.join(name + ".png")
    }

    pub fn save(&mut self, target: &str, t: &Thumb) {
        let r = (|| -> anyhow::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let mut png = std::io::Cursor::new(Vec::new());
            image::write_buffer_with_format(
                &mut png,
                &t.rgba,
                t.size[0] as u32,
                t.size[1] as u32,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
            write_private(&self.path(target), png.get_ref())?;
            Ok(())
        })();
        if let Err(e) = r {
            tracing::warn!("miniatura: {e:#}");
        }
        self.loaded.remove(&key_of(target));
    }

    pub fn get(&mut self, ctx: &egui::Context, target: &str) -> Option<TextureHandle> {
        let k = key_of(target);
        if let Some(t) = self.loaded.get(&k) {
            return t.clone();
        }
        let t = std::fs::read(self.path(target))
            .ok()
            .and_then(|b| image::load_from_memory(&b).ok())
            .map(|i| {
                let i = i.into_rgba8();
                let size = [i.width() as usize, i.height() as usize];
                let img = ColorImage::from_rgba_unmultiplied(size, i.as_raw());
                ctx.load_texture(format!("mini-{k}"), img, TextureOptions::LINEAR)
            });
        self.loaded.insert(k, t.clone());
        t
    }

    pub fn forget(&mut self, target: &str) {
        let _ = std::fs::remove_file(self.path(target));
        self.loaded.remove(&key_of(target));
    }

    pub fn clear(&mut self) {
        let Ok(files) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for f in files.flatten() {
            if f.path().extension().is_some_and(|e| e == "png") {
                let _ = std::fs::remove_file(f.path());
            }
        }
        self.loaded.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_and_averages() {
        let (width, height) = (720, 400);
        let data = [[0u8, 0, 0, 255], [200, 100, 50, 255]]
            .concat()
            .repeat(width * height / 2);
        let t = shrink(&Rgba {
            width,
            height,
            data,
        })
        .unwrap();
        assert_eq!(t.size, [360, 200]);
        assert_eq!(t.rgba[..4], [100, 50, 25, 255]);
        assert_eq!(t.rgba.len(), 360 * 200 * 4);
    }
}
