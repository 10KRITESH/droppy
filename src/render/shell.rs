use super::{Damage, Rgb, mix};
use crate::ui::{Bounds, HEIGHT, Style, TOP, WIDTH};
use tiny_skia::{Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy, PartialEq, Eq)]
struct ShellKey {
    w: u32,
    h: u32,
    x: u32,
    show: u32,
    expand: u32,
    surface: Rgb,
    ink: Rgb,
    blue: Rgb,
    contrast: bool,
}

pub struct ShellCache {
    key: ShellKey,
    rect: Damage,
    pixels: Vec<PremultipliedColorU8>,
}

// The middle of each scanline has one colour. Compute the signed distance
// only in the rounded ends, mirroring the result for the other side.
pub fn draw(
    p: &mut Pixmap,
    b: Bounds,
    s: &Style,
    show: f32,
    expand: f32,
    cache: &mut Option<ShellCache>,
) {
    let rect = Damage::from_bounds(b);
    let key = ShellKey {
        w: b.w as u32,
        h: b.h as u32,
        x: b.x as u32,
        show: (show * 1000.).round() as u32,
        expand: (expand * 1000.).round() as u32,
        surface: s.surface,
        ink: s.ink,
        blue: s.blue,
        contrast: s.contrast,
    };
    let rows = p.pixels_mut().as_chunks_mut::<{ WIDTH as usize }>().0;
    if let Some(c) = cache.as_ref()
        && c.key == key
    {
        let w = c.rect.w as usize;
        let x0 = c.rect.x as usize;
        for dy in 0..c.rect.h as usize {
            let src = &c.pixels[dy * w..(dy + 1) * w];
            rows[c.rect.y as usize + dy][x0..x0 + w].copy_from_slice(src);
        }
        return;
    }

    let r = (b.h / 2.).min(30. - expand * 4.);
    let a = (show * 2.4).min(1.);
    let first = (b.x as usize).saturating_sub(14);
    let end = ((b.x + b.w) as usize + 14).min(WIDTH as usize);
    let edge = r.ceil() as usize + 14;
    let hy = b.h / 2. - r;
    let h_end = ((TOP + b.h) as usize + 19).min(HEIGHT as usize);
    for (y, row) in rows.iter_mut().enumerate().take(h_end) {
        let v = y as f32 + 0.5 - TOP;
        let t = (v / b.h).clamp(0., 1.);
        let base = mix(s.surface, s.ink, 0.052 * (1. - t).powi(2));
        let rim = mix(
            base,
            mix(s.ink, s.blue, t),
            if s.contrast {
                0.6
            } else {
                0.14 + 0.19 * (1. - t).powi(5)
            },
        );
        let dy = ((v - b.h / 2.).abs() - hy).max(0.);
        let sy = ((v - b.h / 2. - 4.).abs() - hy).max(0.);
        let pixel = |dx: f32| {
            let d = (dx * dx + dy * dy).sqrt() - r;
            let cover = (0.5 - d).clamp(0., 1.);
            let shade = (1. - ((dx * dx + sy * sy).sqrt() - r) / 14.).clamp(0., 1.);
            let opacity = (a * (cover + (1. - cover) * 0.39 * shade * shade)).clamp(0., 1.);
            let alpha = (opacity * 255.) as u8;
            let rgb = mix(base, rim, (1.5 + d).clamp(0., 1.));
            let ch = |k: usize| ((rgb[k] as f32 * cover * a) as u8).min(alpha);
            PremultipliedColorU8::from_rgba(ch(0), ch(1), ch(2), alpha)
                .unwrap_or(PremultipliedColorU8::TRANSPARENT)
        };
        if first + edge < end.saturating_sub(edge) {
            row[first + edge..end - edge].fill(pixel(0.));
        }
        for i in 0..edge {
            if first + i < WIDTH as usize && end > i {
                let c = pixel((r + 13.5 - i as f32).max(0.));
                row[first + i] = c;
                row[end - 1 - i] = c;
            }
        }
    }

    let rw = rect.w as usize;
    let rh = rect.h as usize;
    let rx = rect.x as usize;
    let mut pixels = Vec::with_capacity(rw * rh);
    for dy in 0..rh {
        pixels.extend_from_slice(&rows[rect.y as usize + dy][rx..rx + rw]);
    }
    *cache = Some(ShellCache { key, rect, pixels });
}
