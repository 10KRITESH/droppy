//! Synthetic backgrounds and cached miniature crops let users judge contrast
//! and material translucency without reading the desktop.
use crate::{config::Material, preview};
use gpui_kit::RenderImage;
use image::{Rgba, RgbaImage, imageops};
use std::sync::{Arc, OnceLock};

pub const PREVIEW_WIDTH: u32 = 1080;
pub const PREVIEW_HEIGHT: u32 = 320;
pub const MATERIAL_CARD_WIDTH: u32 = 180;
pub const MATERIAL_CARD_HEIGHT: u32 = 56;

const WALLPAPER_COUNT: usize = 3;

type Color = [f32; 3];

fn mix(a: Color, b: Color, amount: f32) -> Color {
    let t = amount.clamp(0., 1.);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub fn preview_bg(index: usize) -> &'static RgbaImage {
    static BACKGROUNDS: [OnceLock<RgbaImage>; WALLPAPER_COUNT] =
        [const { OnceLock::new() }; WALLPAPER_COUNT];
    let idx = index.min(WALLPAPER_COUNT - 1);
    BACKGROUNDS[idx].get_or_init(|| wallpaper(idx, PREVIEW_WIDTH, PREVIEW_HEIGHT))
}

pub fn material_card(wallpaper_index: usize, material: Material) -> Arc<RenderImage> {
    preview::texture(render_material_card(wallpaper_index, material))
}

pub fn wallpaper_swatch(index: usize) -> Arc<RenderImage> {
    preview::texture(wallpaper(index, 40, 40))
}

fn blend_pixel(dst: &mut Rgba<u8>, color: Color, alpha: f32) {
    let a = alpha.clamp(0., 1.);
    if a <= 0. {
        return;
    }
    let inv = 1. - a;
    for i in 0..3 {
        dst[i] = (dst[i] as f32 * inv + color[i] * a).round().clamp(0., 255.) as u8;
    }
    dst[3] = 255;
}

fn rounded_rect_sdf(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - r;
    let hy = (y1 - y0) * 0.5 - r;
    let dx = (px - cx).abs() - hx;
    let dy = (py - cy).abs() - hy;
    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r
}

fn render_material_card(wallpaper_index: usize, material: Material) -> RgbaImage {
    let bg = wallpaper(wallpaper_index, MATERIAL_CARD_WIDTH, MATERIAL_CARD_HEIGHT);
    let blur_sigma = match material {
        Material::Solid => 0.0,
        Material::Clear => 2.5,
        Material::Liquid => 4.5,
        Material::Frost | Material::Smoke | Material::Opal => 5.0,
    };
    let blurred = if blur_sigma > 0.0 {
        imageops::fast_blur(&bg, blur_sigma)
    } else {
        bg.clone()
    };
    let mut canvas = bg;

    // Match the overlay's actual material tinting so Clear vividly reveals the wallpaper.
    let (top_tint, bot_tint, fill_alpha, rim_color, rim_alpha, ink, orb_color) = match material {
        Material::Frost => (
            [249., 252., 255.],
            [222., 234., 250.],
            0.70,
            [255., 255., 255.],
            0.65,
            [23., 28., 60.],
            [62., 146., 212.],
        ),
        Material::Clear => (
            [44., 48., 56.],
            [14., 16., 20.],
            0.34,
            [255., 255., 255.],
            0.38,
            [242., 246., 255.],
            [121., 228., 244.],
        ),
        Material::Smoke => (
            [26., 28., 32.],
            [14., 15., 18.],
            0.78,
            [210., 214., 222.],
            0.22,
            [236., 238., 242.],
            [200., 204., 214.],
        ),
        Material::Opal => (
            [202., 248., 252.],
            [219., 207., 249.],
            0.64,
            [255., 255., 255.],
            0.58,
            [30., 25., 68.],
            [124., 104., 222.],
        ),
        Material::Liquid => (
            [44., 44., 48.],
            [18., 18., 20.],
            0.56,
            [255., 255., 255.],
            0.68,
            [245., 245., 247.],
            [232., 232., 236.],
        ),
        Material::Solid => (
            [24., 25., 28.],
            [16., 17., 20.],
            1.0,
            [150., 154., 162.],
            0.18,
            [236., 238., 242.],
            [210., 214., 220.],
        ),
    };

    let (x0, y0, x1, y1, radius) = (10., 8., 170., 48., 9.);
    for y in 0..MATERIAL_CARD_HEIGHT {
        let py = y as f32 + 0.5;
        let t = ((py - y0) / (y1 - y0)).clamp(0., 1.);
        let tint = mix(top_tint, bot_tint, t);
        let top_spec = (1. - t).powi(4);
        for x in 0..MATERIAL_CARD_WIDTH {
            let px = x as f32 + 0.5;
            let dst = canvas.get_pixel_mut(x, y);

            // Soft drop shadow beneath the miniature panel.
            let sd = rounded_rect_sdf(px, py - 2.5, x0, y0, x1, y1, radius);
            if sd > 0. && sd < 8. {
                let falloff = 1. - sd / 8.;
                blend_pixel(dst, [0., 0., 0.], 0.34 * falloff * falloff);
            }

            let d = rounded_rect_sdf(px, py, x0, y0, x1, y1, radius);
            let cover = (0.5 - d).clamp(0., 1.);
            if cover <= 0. {
                continue;
            }

            // Replace backdrop inside the panel with its blurred slice, then tint.
            let src_blur = blurred.get_pixel(x, y);
            let blur_rgb = [src_blur[0] as f32, src_blur[1] as f32, src_blur[2] as f32];
            blend_pixel(dst, blur_rgb, cover);
            blend_pixel(dst, tint, cover * fill_alpha);

            // Subtle top specular sheen and inner glass rim.
            if top_spec > 0.01 && material != Material::Solid {
                blend_pixel(dst, rim_color, cover * top_spec * 0.08);
            }
            let border = (1.2 + d).clamp(0., 1.) * cover;
            if border > 0. {
                blend_pixel(
                    dst,
                    rim_color,
                    border * (rim_alpha * (0.65 + 0.35 * (1. - t))),
                );
            }

            // Mini orb indicator.
            let od = (px - 26.).hypot(py - 28.) - 5.2;
            let o_cover = (0.5 - od).clamp(0., 1.);
            if o_cover > 0. {
                blend_pixel(dst, orb_color, o_cover * 0.90);
                let hi = (0.5 - ((px - 24.5).hypot(py - 26.2) - 1.8)).clamp(0., 1.);
                if hi > 0. {
                    blend_pixel(dst, [255., 255., 255.], hi * 0.55);
                }
            }

            // Mini prompt & response lines.
            let l1 = (0.5 - rounded_rect_sdf(px, py, 39., 21., 84., 25.5, 2.25)).clamp(0., 1.);
            if l1 > 0. {
                blend_pixel(dst, ink, l1 * 0.72);
            }
            let l2 = (0.5 - rounded_rect_sdf(px, py, 39., 30., 108., 33.5, 1.75)).clamp(0., 1.);
            if l2 > 0. {
                blend_pixel(dst, ink, l2 * 0.36);
            }

            // Mini action chip outline on the right.
            let cd = rounded_rect_sdf(px, py, 134., 21.5, 158., 34.5, 6.5);
            let c_fill = (0.5 - cd).clamp(0., 1.);
            if c_fill > 0. {
                blend_pixel(dst, ink, c_fill * 0.08);
            }
            let c_rim = (1. - (cd + 0.4).abs()).clamp(0., 1.);
            if c_rim > 0. {
                blend_pixel(dst, ink, c_rim * 0.28);
            }
        }
    }

    canvas
}

pub fn wallpaper(index: usize, width: u32, height: u32) -> RgbaImage {
    let mut image = RgbaImage::new(width, height);
    // Sample each silhouette once per column, including at thumbnail sizes.
    for col in 0..width {
        let x = (col as f32 + 0.5) / width as f32;
        let pixel = 1. / height as f32;
        let mut paint = |shade: &mut dyn FnMut(f32) -> Color| {
            for row in 0..height {
                let y = (row as f32 + 0.5) * pixel;
                let [r, g, b] = shade(y).map(|c| c.round() as u8);
                image.put_pixel(col, row, Rgba([r, g, b, 255]));
            }
        };
        match index {
            1 => paint(&mut sunrise(x, pixel, width as f32 * pixel)),
            2 => paint(&mut graphite(x, pixel)),
            _ => paint(&mut silk(x, pixel)),
        }
    }
    image
}

fn silk(x: f32, pixel: f32) -> impl Fn(f32) -> Color {
    // Calm, moody dark architectural folded silk waves matching Direction 1:
    // deep obsidian-slate base with sweeping sculptural silver-blue rim lights.
    let folds = [
        0.34 + 0.18 * (x * 3.1 - 0.3).sin() - 0.12 * x,
        0.56 - 0.22 * (x * 2.8 + 0.7).cos() + 0.08 * (1. - x),
        0.78 + 0.19 * (x * 3.6 - 1.1).sin() - 0.16 * x,
        1.02 - 0.16 * (x * 2.9 + 0.4).sin(),
    ];
    let deep = [11., 13., 17.];
    let mid = [26., 30., 38.];
    let sheen = [86., 96., 114.];
    let rim_hi = [164., 176., 196.];
    move |y| {
        let mut color = mix(mid, deep, (y * 0.85 + x * 0.25).clamp(0., 1.));
        for (i, edge) in folds.iter().enumerate() {
            let d = y - edge;
            let body = (1. - (d * 2.6).abs()).max(0.);
            let glow = (1. - d.abs() * 4.2).max(0.).powi(2);
            let rim = (1. - d.abs() * 34.).max(0.).powi(2);
            let dir_fade = if i % 2 == 0 {
                0.55 + 0.45 * (1. - x)
            } else {
                0.45 + 0.55 * x
            };
            let face = mix(deep, mid, body * 0.85);
            color = mix(color, face, (d / (pixel * 2.5) + 0.5).clamp(0., 1.));
            color = mix(color, sheen, glow * 0.42 * dir_fade);
            color = mix(color, rim_hi, rim * 0.48 * dir_fade);
        }
        // Subtle vignette keeps edges calm so the centered glass overlay pops.
        let vx = (x - 0.5).abs() * 2.;
        let vy = (y - 0.5).abs() * 2.;
        let vig = (vx * vx * 0.25 + vy * vy * 0.30).clamp(0., 0.45);
        mix(color, [9., 10., 13.], vig)
    }
}

fn sunrise(x: f32, pixel: f32, aspect: f32) -> impl Fn(f32) -> Color {
    let ridges: [f32; 4] = std::array::from_fn(|i| {
        let phase = i as f32 * 2.4;
        let t = x * 7. + phase;
        0.42 + i as f32 * 0.15
            + 0.1 * t.sin()
            + 0.035 * (2.7 * t).cos()
            + 0.009 * (10. * t).sin()
            + 0.003 * (32. * t).cos()
    });
    let dx = (x - 0.8) * aspect;
    move |y| {
        let distance = dx.hypot(y - 0.32);
        let sky = mix([174., 165., 203.], [255., 208., 164.], y * 2.);
        let mut color = mix(sky, [255., 237., 195.], 1. - distance * 1.6);
        color = mix(color, [255., 255., 234.], (0.107 - distance) / pixel + 0.5);
        for (i, ridge) in ridges.iter().enumerate() {
            let shade = mix([235., 168., 145.], [90., 62., 103.], i as f32 / 3.);
            let mist = mix(shade, [255., 219., 176.], (y - ridge) * 1.5);
            color = mix(color, mist, (y - ridge) / pixel + 0.5);
        }
        color
    }
}

fn graphite(x: f32, pixel: f32) -> impl Fn(f32) -> Color {
    let wave = (8. * x).sin() * 0.18;
    let bend = (11. * x + 1.).sin() * 0.09;
    move |y| {
        let t = y + wave + bend * (4. * y).cos();
        let gap = ((t * 20.).fract().abs() - 0.5).abs() / 20.;
        let line = (1. - gap / (0.002 + pixel)).max(0.);
        let light = (0.5 + 0.5 * (6. * y - x * 8.).cos()).powi(2);
        let v = 13. + 28. * light + line * (26. + 96. * light);
        [v, v + 1., v + 5.]
    }
}
