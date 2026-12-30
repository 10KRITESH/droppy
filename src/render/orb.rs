use super::{Rgb, lerp_u8, mix};
use crate::ui::{HEIGHT, Style, WIDTH};
use tiny_skia::{Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy, PartialEq, Eq)]
struct OrbKey {
    phase_q: i32,
    alpha_q: u32,
    ink: Rgb,
    surface: Rgb,
    blue: Rgb,
    lilac: Rgb,
}

pub struct OrbCache {
    key: OrbKey,
    /// Per pixel: (pre-halo base, inner rgb, halo weight [0..255], inner weight [0..255])
    samples: Box<[(Rgb, Rgb, u8, u8); 56 * 56]>,
}

// Only shade the small disc and its immediate halo, never the whole surface.
// Cache the shader output when phase/alpha/palette are unchanged.
pub fn draw(
    p: &mut Pixmap,
    x: i32,
    y: i32,
    phase: f32,
    s: &Style,
    alpha: f32,
    cache: &mut Option<OrbCache>,
) {
    let key = OrbKey {
        phase_q: (phase * 120.).round() as i32,
        alpha_q: (alpha * 255.).round() as u32,
        ink: s.ink,
        surface: s.surface,
        blue: s.blue,
        lilac: s.lilac,
    };
    if cache.as_ref().is_none_or(|c| c.key != key) {
        let cached = cache.get_or_insert_with(|| OrbCache {
            key,
            samples: Box::new([([0; 3], [0; 3], 0u8, 0u8); 56 * 56]),
        });
        cached.key = key;
        let blue = mix(s.blue, s.ink, 0.08);
        let violet = mix(s.lilac, s.blue, 0.35);
        let core = mix(s.surface, violet, 0.28);
        let rim_tint = mix(s.blue, s.ink, 0.65);
        let highlight = mix(s.blue, s.ink, 0.78);
        let wave_shades = [
            mix(s.blue, s.ink, 0.45),
            mix(s.lilac, s.ink, 0.35),
            mix(s.blue, s.ink, 0.72),
        ];
        let waves: [[f32; 3]; 56] = std::array::from_fn(|i| {
            let u = (i as f32 - 27.5) / 17.;
            std::array::from_fn(|k| {
                let t = k as f32;
                0.45 * (u * 3.4 + phase * 2.75 + t * 1.78).sin() * (1. - u * u) - 0.25 * u
                    + 0.14 * (t - 1.)
            })
        });
        let grid = &mut *cached.samples;
        for j in -28..28 {
            let v = (j as f32 + 0.5) / 17.;
            for i in -28..28 {
                let u = (i as f32 + 0.5) / 17.;
                let r = (u * u + v * v).sqrt();
                if r > 1.64 {
                    continue;
                }
                let base = mix(blue, violet, (u + v) * 0.45 + 0.5);
                let mut c = mix(core, base, 0.14 + 0.69 * r * r - 0.16 * v);
                let rim = (1. - (r - 0.93).abs() * 11.).max(0.);
                c = mix(c, rim_tint, rim * 0.22);
                for (k, shade) in wave_shades.iter().enumerate() {
                    let dy = v - waves[(i + 28) as usize][k];
                    let glow = (1. - dy.abs() * 2.3).max(0.).powi(2);
                    c = mix(c, *shade, 0.76 * glow + 0.39 * (1. - dy.abs() * 9.).max(0.));
                }
                let light = (1. - ((u + 0.38).powi(2) + (v + 0.57).powi(2)) * 3.1).max(0.);
                c = mix(c, highlight, light * light * 0.84);
                let halo_w = (alpha * 0.25 * ((1.64 - r) / 0.64).clamp(0., 1.).powi(2) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
                let inner_w = (alpha * (0.5 + 17. * (1. - r)).clamp(0., 1.) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
                grid[((j + 28) * 56 + i + 28) as usize] = (base, c, halo_w, inner_w);
            }
        }
    }
    let Some(cached) = cache.as_ref() else {
        return;
    };
    let samples = &cached.samples;
    let pixels = p.pixels_mut();
    for j in -28..28 {
        let py = j + y;
        if !(0..HEIGHT as i32).contains(&py) {
            continue;
        }
        let row_off = py as usize * WIDTH as usize;
        let s_off = (j + 28) as usize * 56;
        for i in -28..28 {
            let (base, c, halo_w, inner_w) = samples[s_off + (i + 28) as usize];
            if halo_w == 0 && inner_w == 0 {
                continue;
            }
            let px = x + i;
            if !(0..WIDTH as i32).contains(&px) {
                continue;
            }
            let pixel = &mut pixels[row_off + px as usize];
            let hr = lerp_u8(pixel.red(), base[0], halo_w);
            let hg = lerp_u8(pixel.green(), base[1], halo_w);
            let hb = lerp_u8(pixel.blue(), base[2], halo_w);
            let r = lerp_u8(hr, c[0], inner_w);
            let g = lerp_u8(hg, c[1], inner_w);
            let b = lerp_u8(hb, c[2], inner_w);
            *pixel = PremultipliedColorU8::from_rgba(
                r,
                g,
                b,
                lerp_u8(lerp_u8(pixel.alpha(), 255, halo_w), 255, inner_w),
            )
            .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
}
