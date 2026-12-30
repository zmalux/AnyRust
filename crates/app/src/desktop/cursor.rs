//! Desenho do cursor, no formato que vai pela rede.

use anyrust_core::protocol::{Cursor, MAX_CURSOR};

/// Corta as margens transparentes e reduz o que for grande demais.
///
/// Um desenho todo transparente vira `InImage`: programas que trocam o cursor
/// por uma janela própria usam esse truque, e a janela já sai na captura.
pub fn pack(rgba: &[u8], w: usize, h: usize, hot: (i32, i32)) -> Cursor {
    let seen = |x: usize, y: usize| rgba[(y * w + x) * 4 + 3] > 8;
    let cols = || (0..w).filter(|x| (0..h).any(|y| seen(*x, y)));
    let rows = || (0..h).filter(|y| (0..w).any(|x| seen(x, *y)));
    let (Some(x0), Some(x1), Some(y0), Some(y1)) = (
        cols().next(),
        cols().next_back(),
        rows().next(),
        rows().next_back(),
    ) else {
        return Cursor::InImage;
    };
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    let step = cw.max(ch).div_ceil(usize::from(MAX_CURSOR));
    let (nw, nh) = (cw.div_ceil(step), ch.div_ceil(step));
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        for x in 0..nw {
            let i = ((y0 + y * step) * w + x0 + x * step) * 4;
            out.extend_from_slice(&rgba[i..i + 4]);
        }
    }
    let place = |v: i32, o: usize| ((v - o as i32) / step as i32) as i16;
    Cursor::Shape {
        width: nw as u16,
        height: nh as u16,
        hot_x: place(hot.0, x0),
        hot_y: place(hot.1, y0),
        rgba: out,
    }
}

/// Descobre a transparência comparando o mesmo cursor desenhado sobre preto e
/// sobre branco. Entradas em BGRX.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn from_black_and_white(black: &[u8], white: &[u8], w: usize, h: usize) -> Vec<u8> {
    let n = w * h;
    let mut out = vec![0u8; n * 4];
    let mut inverted = vec![false; n];
    for i in 0..n {
        let (b, k) = (&black[i * 4..i * 4 + 3], &white[i * 4..i * 4 + 3]);
        let diff = (0..3)
            .map(|c| i32::from(k[c]) - i32::from(b[c]))
            .max()
            .unwrap_or(0);
        if diff < -64 {
            // O cursor de texto inverte o fundo. Aqui ele vira preto.
            inverted[i] = true;
            out[i * 4 + 3] = 255;
            continue;
        }
        let a = (255 - diff).clamp(0, 255);
        if a == 0 {
            continue;
        }
        for c in 0..3 {
            out[i * 4 + c] = (i32::from(b[2 - c]) * 255 / a).min(255) as u8;
        }
        out[i * 4 + 3] = a as u8;
    }
    // Contorno branco, para o preto aparecer também em fundo escuro.
    for i in (0..n).filter(|i| inverted[*i]) {
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let (x, y) = (x + dx, y + dy);
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            let j = y as usize * w + x as usize;
            if out[j * 4 + 3] == 0 {
                out[j * 4..j * 4 + 4].fill(255);
            }
        }
    }
    out
}

/// Posição num monitor, de 0 a 65535, ou `None` fora dele.
pub fn within(r: super::Rect, x: i32, y: i32) -> Option<(u16, u16)> {
    let axis = |v: i32, o: i32, len: i32| {
        let v = v - o;
        (0..len)
            .contains(&v)
            // Arredonda para cima, para a volta cair no mesmo pixel.
            .then(|| (v as u64 * 65535).div_ceil((len - 1).max(1) as u64) as u16)
    };
    Some((axis(x, r.x, r.w)?, axis(y, r.y, r.h)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_go_away_and_the_hot_spot_follows() {
        let mut v = vec![0u8; 8 * 8 * 4];
        for (x, y) in [(3, 2), (4, 5)] {
            v[(y * 8 + x) * 4..][..4].copy_from_slice(&[9, 8, 7, 255]);
        }
        let c = pack(&v, 8, 8, (3, 2));
        assert!(c.is_valid());
        let Cursor::Shape {
            width,
            height,
            hot_x,
            hot_y,
            rgba,
        } = c
        else {
            panic!("{c:?}")
        };
        assert_eq!((width, height, hot_x, hot_y), (2, 4, 0, 0));
        assert_eq!(rgba[..4], [9, 8, 7, 255]);
    }

    #[test]
    fn a_blank_cursor_means_someone_else_draws_it() {
        assert_eq!(pack(&[0; 64], 4, 4, (0, 0)), Cursor::InImage);
    }

    #[test]
    fn huge_cursors_shrink() {
        let c = pack(&vec![255; 600 * 300 * 4], 600, 300, (599, 0));
        assert!(c.is_valid());
        assert!(matches!(
            c,
            Cursor::Shape {
                width: 200,
                height: 100,
                hot_x: 199,
                ..
            }
        ),);
    }

    #[test]
    fn transparency_comes_back() {
        // Vermelho opaco, transparente, azul pela metade e invertido.
        let black = [0, 0, 255, 0, 0, 0, 0, 0, 128, 0, 0, 0, 255, 255, 255, 0];
        let white = [0, 0, 255, 0, 255, 255, 255, 0, 255, 127, 127, 0, 0, 0, 0, 0];
        let v = from_black_and_white(&black, &white, 4, 1);
        assert_eq!(v[..4], [255, 0, 0, 255]);
        assert_eq!(v[7], 0);
        assert_eq!(v[8..12], [0, 0, 255, 128]);
        assert_eq!(v[12..], [0, 0, 0, 255]);
    }

    #[test]
    fn position_survives_the_round_trip() {
        let r = super::super::Rect {
            x: -1920,
            y: 0,
            w: 1920,
            h: 1080,
            handle: 0,
        };
        for x in [-1920, -1919, -700, -1] {
            for y in [0, 1, 539, 1078, 1079] {
                let (a, b) = within(r, x, y).unwrap();
                assert_eq!(super::super::to_pixel(r, a, b), (x, y));
            }
        }
        assert_eq!(within(r, 0, 0), None);
    }
}
