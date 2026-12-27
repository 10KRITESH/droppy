use crate::{font::Font, ui::*};
use std::time::Instant;
use tiny_skia::*;

type Rgb = [u8; 3];
fn mix(a: Rgb, b: Rgb, f: f32) -> Rgb {
    let f = f.clamp(0., 1.);
    std::array::from_fn(|i| (a[i] as f32 * (1. - f) + b[i] as f32 * f + 0.5) as u8)
}
fn col(c: Rgb, a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (255. * a) as u8)
}
fn paint(c: Rgb, a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(col(c, a));
    p
}
fn rect(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, fill: &Paint) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        p.fill_rect(r, fill, Transform::identity(), None)
    }
}
fn round(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let r = r.min(w / 2.).min(h / 2.).max(0.);
    let mut b = PathBuilder::new();
    let k = r * 0.5522848;
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    b.close();
    b.finish().expect("valid rounded rect path")
}
fn fill(p: &mut Pixmap, path: &Path, brush: &Paint) {
    p.fill_path(path, brush, FillRule::Winding, Transform::identity(), None)
}
fn stroke(p: &mut Pixmap, path: &Path, brush: &Paint, w: f32) {
    p.stroke_path(
        path,
        brush,
        &Stroke {
            width: w,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        },
        Transform::identity(),
        None,
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}
impl Damage {
    pub const FULL: Self = Self {
        x: 0,
        y: 0,
        w: WIDTH,
        h: HEIGHT,
    };
    pub const EMPTY: Self = Self {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    pub fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }
    pub fn from_bounds(b: Bounds) -> Self {
        let x0 = (b.x as i32 - 16).clamp(0, WIDTH as i32) as u32;
        let y0 = (TOP as i32 - 16).clamp(0, HEIGHT as i32) as u32;
        let x1 = ((b.x + b.w) as i32 + 16).clamp(0, WIDTH as i32) as u32;
        let y1 = ((TOP + b.h) as i32 + 22).clamp(0, HEIGHT as i32) as u32;
        Self {
            x: x0,
            y: y0,
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (self.x + self.w).max(other.x + other.w);
        let y1 = (self.y + self.h).max(other.y + other.h);
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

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
struct ShellCache {
    key: ShellKey,
    rect: Damage,
    pixels: Vec<PremultipliedColorU8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OrbKey {
    phase_q: i32,
    alpha_q: u32,
    blue: Rgb,
    lilac: Rgb,
}
struct OrbCache {
    key: OrbKey,
    /// Per pixel: (pre-halo base, inner rgb, halo weight [0..255], inner weight [0..255])
    samples: Box<[(Rgb, Rgb, u8, u8); 56 * 56]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TranscriptKey {
    revision: u64,
    turn: u64,
    scroll: isize,
    bx: u32,
    bh: u32,
    field_h: u32,
    alpha_q: u8,
    waiting: bool,
    details: bool,
    hover_details: bool,
    waiting_tick: (u64, i32),
    surface: Rgb,
    ink: Rgb,
    blue: Rgb,
}
struct TranscriptCache {
    key: TranscriptKey,
    rect: Damage,
    details: Option<(f32, f32)>,
    pixels: Vec<PremultipliedColorU8>,
}

#[inline]
fn lerp_u8(a: u8, b: u8, w: u8) -> u8 {
    let w = w as u32;
    ((a as u32 * (255 - w) + b as u32 * w + 127) / 255) as u8
}

#[inline]
fn blit_glyph(p: &mut Pixmap, bm: &crate::font::GlyphBitmap, x: i32, y: i32, rgb: Rgb, src_a: u32) {
    if bm.w == 0 || bm.h == 0 || src_a == 0 {
        return;
    }
    let dst_x0 = x + bm.ox;
    let dst_y0 = y + bm.oy;
    let pw = WIDTH as i32;
    let ph = HEIGHT as i32;
    let x_start = (-dst_x0).max(0) as usize;
    let y_start = (-dst_y0).max(0) as usize;
    let x_end = (pw - dst_x0).clamp(0, bm.w as i32) as usize;
    let y_end = (ph - dst_y0).clamp(0, bm.h as i32) as usize;
    if x_start >= x_end || y_start >= y_end {
        return;
    }
    let sr = rgb[0] as u32;
    let sg = rgb[1] as u32;
    let sb = rgb[2] as u32;
    let pixels = p.pixels_mut();
    for sy in y_start..y_end {
        let m_row = &bm.alpha[sy * bm.w + x_start..sy * bm.w + x_end];
        let d_off =
            (dst_y0 + sy as i32) as usize * WIDTH as usize + (dst_x0 + x_start as i32) as usize;
        let d_row = &mut pixels[d_off..d_off + m_row.len()];
        for (&mask, dst) in m_row.iter().zip(d_row.iter_mut()) {
            if mask == 0 {
                continue;
            }
            let cov = (mask as u32 * src_a + 127) / 255;
            if cov == 0 {
                continue;
            }
            let inv = 255 - cov;
            let da = dst.alpha() as u32;
            let out_a = (cov + (da * inv + 127) / 255).min(255);
            let out_r = ((sr * cov + dst.red() as u32 * inv + 127) / 255).min(out_a);
            let out_g = ((sg * cov + dst.green() as u32 * inv + 127) / 255).min(out_a);
            let out_b = ((sb * cov + dst.blue() as u32 * inv + 127) / 255).min(out_a);
            *dst =
                PremultipliedColorU8::from_rgba(out_r as u8, out_g as u8, out_b as u8, out_a as u8)
                    .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
}

#[inline]
fn paint_color(brush: &Paint) -> (Rgb, u32) {
    if let Shader::SolidColor(c) = brush.shader {
        let u = c.to_color_u8();
        ([u.red(), u.green(), u.blue()], u.alpha() as u32)
    } else {
        ([255, 255, 255], 255)
    }
}

struct HeaderCache {
    id: String,
    family: String,
    effort: String,
    name: String,
    name_w: f32,
    effort_label: String,
    effort_w: f32,
}

fn format_secs(mut n: u64, buf: &mut [u8; 21]) -> &str {
    let mut i = buf.len() - 1;
    buf[i] = b's';
    if n == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while n > 0 && i > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    std::str::from_utf8(&buf[i..]).unwrap_or("0s")
}

// The middle of each scanline has one colour. Compute the signed distance
// only in the rounded ends, mirroring the result for the other side.
fn shell(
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
// Only shade the small disc and its immediate halo, never the whole surface.
// Cache the shader output when phase/alpha/palette are unchanged.
fn orb(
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
        blue: s.blue,
        lilac: s.lilac,
    };
    let samples = if let Some(c) = cache.as_ref()
        && c.key == key
    {
        &c.samples
    } else {
        let blue = mix(s.blue, [12, 91, 255], 0.71);
        let violet = mix(s.lilac, [198, 41, 255], 0.76);
        let waves: [[f32; 3]; 56] = std::array::from_fn(|i| {
            let u = (i as f32 - 27.5) / 17.;
            std::array::from_fn(|k| {
                let t = k as f32;
                0.45 * (u * 3.4 + phase * 2.75 + t * 1.78).sin() * (1. - u * u) - 0.25 * u
                    + 0.14 * (t - 1.)
            })
        });
        let mut grid = Box::new([([0; 3], [0; 3], 0u8, 0u8); 56 * 56]);
        for j in -28..28 {
            let v = (j as f32 + 0.5) / 17.;
            for i in -28..28 {
                let u = (i as f32 + 0.5) / 17.;
                let r = (u * u + v * v).sqrt();
                if r > 1.64 {
                    continue;
                }
                let base = mix(blue, violet, (u + v) * 0.45 + 0.5);
                let mut c = mix([21, 14, 68], base, 0.14 + 0.69 * r * r - 0.16 * v);
                let rim = (1. - (r - 0.93).abs() * 11.).max(0.);
                c = mix(c, [198, 238, 255], rim * 0.22);
                for (k, shade) in [[44, 247, 255], [255, 122, 205], [205, 240, 255]]
                    .iter()
                    .enumerate()
                {
                    let dy = v - waves[(i + 28) as usize][k];
                    let glow = (1. - dy.abs() * 2.3).max(0.).powi(2);
                    c = mix(c, *shade, 0.76 * glow + 0.39 * (1. - dy.abs() * 9.).max(0.));
                }
                let light = (1. - ((u + 0.38).powi(2) + (v + 0.57).powi(2)) * 3.1).max(0.);
                c = mix(c, [230, 252, 255], light * light * 0.84);
                let halo_w = (alpha * 0.25 * ((1.64 - r) / 0.64).clamp(0., 1.).powi(2) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
                let inner_w = (alpha * (0.5 + 17. * (1. - r)).clamp(0., 1.) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
                grid[((j + 28) * 56 + i + 28) as usize] = (base, c, halo_w, inner_w);
            }
        }
        *cache = Some(OrbCache { key, samples: grid });
        &cache.as_ref().expect("orb cached").samples
    };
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
            *pixel = PremultipliedColorU8::from_rgba(r, g, b, 255)
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
}

fn line(p: &mut Pixmap, points: &[(f32, f32)], w: f32, brush: &Paint) {
    let Some(&(x0, y0)) = points.first() else {
        return;
    };
    let mut b = PathBuilder::new();
    b.move_to(x0, y0);
    for &(x, y) in &points[1..] {
        b.line_to(x, y)
    }
    if let Some(path) = b.finish() {
        stroke(p, &path, brush, w)
    }
}
fn label(p: &mut Pixmap, f: &mut Font, text: &str, mut x: f32, y: f32, size: f32, brush: &Paint) {
    // A negative size selects the semibold face for short labels.
    let (rgb, src_a) = paint_color(brush);
    if src_a == 0 {
        return;
    }
    let scale = size.abs() / f.em;
    let iy = y.round() as i32;
    let strong = size < 0.;
    for c in text.chars() {
        let mut ix = x.floor() as i32;
        let mut sub = ((x - ix as f32) * 4.).round() as u8;
        if sub == 4 {
            ix += 1;
            sub = 0;
        }
        let bm = f.bitmap(c, size, sub, strong);
        if bm.w > 0 {
            blit_glyph(p, bm, ix, iy, rgb, src_a);
        }
        x += scale * bm.advance;
    }
}
fn fitted(f: &mut Font, text: &str, size: f32, limit: f32) -> (String, f32) {
    let mut result = String::new();
    let mut width = 0.;
    let scale = size.abs() / f.em;
    let ell = f.weight('…', size < 0.).advance * scale;
    let mut truncated = false;
    for c in text.chars() {
        let step = f.weight(c, size < 0.).advance * scale;
        if width + step > limit {
            truncated = true;
            break;
        }
        result.push(c);
        width += step;
    }
    if truncated {
        while !result.is_empty() && width + ell > limit {
            if let Some(last) = result.pop() {
                width -= f.weight(last, size < 0.).advance * scale;
            }
        }
        if ell <= limit {
            result.push('…');
            width += ell;
        }
    }
    (result, width)
}
fn menu(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: Bounds, a: f32) {
    let m = &ui.picker;
    let s = &ui.style;
    let x = b.x;
    let left = x + 16.;
    let right = x + b.w - 16.;
    let t = TOP + 87.;
    let dim = paint(s.ink, a * 0.62);
    let ink = paint(s.ink, a);
    let accent = paint(s.blue, a);
    rect(p, left, TOP + 56., b.w - 32., 1., &paint(s.ink, a * 0.10));
    label(p, f, "Model", left + 9., t - 10., -12.5, &dim);
    label(p, f, "Reasoning", x + 343., t - 10., -12.5, &dim);
    label(
        p,
        f,
        if ui.refreshing {
            "Refreshing…"
        } else {
            "Refresh"
        },
        if ui.refreshing {
            right - 76.
        } else {
            right - 52.
        },
        t - 10.,
        12.5,
        if ui.refreshing {
            &dim
        } else if ui.hover == Hit::Refresh {
            &ink
        } else {
            &accent
        },
    );
    let Some(current) = m.groups.get(m.family) else {
        label(
            p,
            f,
            if m.failed {
                "Couldn’t load models. Check AGY and refresh."
            } else {
                "Loading models from AGY…"
            },
            left + 9.,
            t + 25.,
            14.,
            &ink,
        );
        return;
    };
    let bottom = TOP + b.h - 15.;
    rect(
        p,
        x + 325.,
        t + 3.,
        1.,
        (bottom - t - 6.).max(0.),
        &paint(s.ink, a * 0.09),
    );
    for (i, g) in m
        .groups
        .iter()
        .skip(m.first)
        .take(crate::models::VISIBLE)
        .enumerate()
    {
        let y = t + 36. * i as f32;
        if y + 33. > bottom {
            break;
        }
        let selected = i + m.first == m.family;
        let hot = ui.hover == Hit::Family(i);
        if selected || hot {
            fill(
                p,
                &round(left, y, 298., 34., 10.),
                &paint(
                    if selected { s.blue } else { s.ink },
                    a * if selected { 0.16 } else { 0.075 },
                ),
            );
        }
        let name = fitted(f, &g[0].family, 14.5, 238.).0;
        label(
            p,
            f,
            &name,
            left + 10.,
            y + 22.,
            14.5,
            if selected { &accent } else { &ink },
        );
        if g.len() > 1 {
            line(
                p,
                &[
                    (x + 294., y + 13.),
                    (x + 298., y + 17.),
                    (x + 294., y + 21.),
                ],
                1.5,
                if selected { &accent } else { &dim },
            );
        }
    }
    if m.groups.len() > crate::models::VISIBLE {
        let h = 212. * crate::models::VISIBLE as f32 / m.groups.len() as f32;
        let pos = m.first as f32 / (m.groups.len() - crate::models::VISIBLE) as f32;
        rect(
            p,
            x + 318.,
            t + (212. - h) * pos,
            2.,
            h,
            &paint(s.ink, a * 0.32),
        )
    }
    for (i, choice) in current.iter().take(crate::models::VISIBLE).enumerate() {
        let y = t + 36. * i as f32;
        if y + 33. > bottom {
            break;
        }
        let checked = choice.id == m.active.id
            || (choice.family == m.active.family && choice.effort == m.active.effort);
        let hot = ui.hover == Hit::Level(i) || (m.right && i == m.level);
        if hot || checked {
            fill(
                p,
                &round(x + 336., y, 168., 34., 10.),
                &paint(
                    if checked { s.blue } else { s.ink },
                    a * if checked { 0.14 } else { 0.08 },
                ),
            );
        }
        label(
            p,
            f,
            if choice.effort.is_empty() {
                "Default"
            } else {
                &choice.effort
            },
            x + 346.,
            y + 22.,
            14.5,
            if checked { &accent } else { &ink },
        );
        if checked {
            line(
                p,
                &[
                    (right - 26., y + 17.),
                    (right - 22., y + 21.),
                    (right - 15., y + 13.),
                ],
                1.85,
                &accent,
            );
        }
    }
}

fn header(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: Bounds,
    a: f32,
    e: f32,
    cache: &mut Option<HeaderCache>,
) {
    let s = &ui.style;
    let cy = TOP + 30.;
    let right = b.x + b.w;
    let t = a * ((e - 0.44) / 0.56).clamp(0., 1.) * ((b.w - 430.) / 70.).clamp(0., 1.);
    if t > 0. {
        let m = &ui.picker.active;
        let x = b.x + 56.;
        let hc = match cache.as_mut() {
            Some(c) if c.id == m.id && c.family == m.family && c.effort == m.effort => c,
            _ => {
                let (name, name_w) = fitted(
                    f,
                    m.title(),
                    -15.5,
                    if m.effort.is_empty() { 178. } else { 136. },
                );
                let effort_src = if m.effort.is_empty() {
                    String::new()
                } else {
                    format!("  {}", m.effort)
                };
                let (effort_label, effort_w) = fitted(f, &effort_src, 14., 62.);
                *cache = Some(HeaderCache {
                    id: m.id.clone(),
                    family: m.family.clone(),
                    effort: m.effort.clone(),
                    name,
                    name_w,
                    effort_label,
                    effort_w,
                });
                cache.as_mut().expect("header cached")
            }
        };
        let (w, ew) = (hc.name_w, hc.effort_w);
        if ui.hover == Hit::Model || ui.picker.open {
            fill(
                p,
                &round(x - 7., cy - 15., w + ew + 38., 30., 10.),
                &paint(s.ink, t * 0.085),
            );
        }
        label(p, f, &hc.name, x, cy + 5., -15.5, &paint(s.ink, t));
        label(
            p,
            f,
            &hc.effort_label,
            x + w,
            cy + 5.,
            14.,
            &paint(s.ink, t * 0.68),
        );
        let chevron = x + w + ew + 13.;
        let d = if ui.picker.open { -1.65 } else { 1.65 };
        if !ui.chat.waiting {
            line(
                p,
                &[
                    (chevron - 3.5, cy - d),
                    (chevron, cy + d),
                    (chevron + 3.5, cy - d),
                ],
                1.5,
                &paint(s.ink, t * 0.68),
            );
        }
        let badge_w = if ui.auto_approve { 112. } else { 96. };
        let badge_x = right - 92. - badge_w;
        let pill = round(badge_x - 8., cy - 13., badge_w + 6., 26., 10.);
        if ui.hover == Hit::AutoApprove && !ui.chat.waiting {
            fill(p, &pill, &paint(s.ink, t * 0.085));
        } else {
            stroke(
                p,
                &pill,
                &paint(
                    if ui.auto_approve {
                        [255, 194, 113]
                    } else {
                        s.ink
                    },
                    t * if ui.auto_approve { 0.24 } else { 0.12 },
                ),
                1.,
            );
        }
        if ui.auto_approve {
            let auto = paint([255, 194, 113], t * 0.95);
            let mut bolt = PathBuilder::new();
            bolt.move_to(badge_x + 7., cy - 7.);
            bolt.line_to(badge_x, cy + 1.);
            bolt.line_to(badge_x + 4., cy + 1.);
            bolt.line_to(badge_x + 2., cy + 7.);
            bolt.line_to(badge_x + 10., cy - 2.);
            bolt.line_to(badge_x + 6., cy - 2.);
            bolt.close();
            if let Some(path) = bolt.finish() {
                fill(p, &path, &auto);
            }
            label(p, f, "Auto-approve", badge_x + 15., cy + 4., 12.5, &auto);
        } else {
            let safe = paint(s.ink, t * 0.72);
            let mut shield = PathBuilder::new();
            let sx = badge_x + 4.;
            shield.move_to(sx + 5., cy - 6.5);
            shield.line_to(sx + 10., cy - 4.5);
            shield.line_to(sx + 9.5, cy + 1.5);
            shield.line_to(sx + 5., cy + 6.5);
            shield.line_to(sx + 0.5, cy + 1.5);
            shield.line_to(sx, cy - 4.5);
            shield.close();
            if let Some(path) = shield.finish() {
                stroke(p, &path, &safe, 1.3);
            }
            label(p, f, "Safe mode", sx + 16., cy + 4., 12.5, &safe);
        }
    }
    for (hit, x) in [(Hit::Expand, right - 65.), (Hit::Close, right - 30.)] {
        let hot = ui.hover == hit;
        let down = ui.pressed == hit && hot;
        let v = if down {
            0.23
        } else if hot {
            0.16
        } else {
            0.073
        };
        if let Some(circle) = PathBuilder::from_circle(x, cy, 14.) {
            fill(p, &circle, &paint(s.ink, a * v));
        }
        let fg = paint(s.ink, a * if hot { 1. } else { 0.78 });
        if hit == Hit::Close {
            for sign in [-1., 1.] {
                line(
                    p,
                    &[(x - 4. * sign, cy - 4.), (x + 4. * sign, cy + 4.)],
                    1.6,
                    &fg,
                );
            }
        } else {
            let d = (1. - e * 2.) * 1.95;
            line(
                p,
                &[(x - 4.8, cy - d), (x, cy + d), (x + 4.8, cy - d)],
                1.7,
                &fg,
            );
        }
    }
}

fn send(p: &mut Pixmap, ui: &Ui, b: Bounds, a: f32) {
    let x = b.x + b.w - 34.;
    let y = TOP + b.h - 34.;
    let active = !ui.draft.text.trim().is_empty() || ui.chat.waiting || ui.retry();
    let hot = ui.hover == Hit::Send;
    let down = hot && ui.pressed == Hit::Send;
    let shade = if active {
        mix([24, 134, 255], [255; 3], if hot { 0.16 } else { 0. })
    } else {
        ui.style.ink
    };
    if let Some(circle) = PathBuilder::from_circle(x, y, if down { 14. } else { 16. }) {
        fill(
            p,
            &circle,
            &paint(shade, a * if active { 1. } else { 0.12 }),
        );
    }
    let ink = paint(
        if active { [255; 3] } else { ui.style.ink },
        a * if active { 1. } else { 0.55 },
    );
    if ui.chat.waiting {
        fill(p, &round(x - 5., y - 5., 10., 10., 2.3), &ink);
    } else if ui.retry() {
        let mut arrow = PathBuilder::new();
        arrow.move_to(x - 5.8, y - 1.5);
        arrow.cubic_to(x - 4., y - 9., x + 6., y - 7., x + 6., y);
        arrow.cubic_to(x + 6., y + 7., x - 3., y + 8., x - 5., y + 3.);
        if let Some(path) = arrow.finish() {
            stroke(p, &path, &ink, 1.9);
        }
        line(
            p,
            &[(x - 6.3, y - 6.), (x - 6., y - 1.), (x - 1.5, y - 2.)],
            1.9,
            &ink,
        );
    } else {
        line(p, &[(x, y + 6.), (x, y - 6.)], 2., &ink);
        line(
            p,
            &[(x - 5.5, y - 0.5), (x, y - 6.), (x + 5.5, y - 0.5)],
            2.,
            &ink,
        );
    }
}

fn wrap(f: &mut Font, text: &str, width: f32) -> (Vec<String>, f32) {
    let scale = 15. / f.em;
    let mut rows = Vec::new();
    let mut longest = 0_f32;
    let flush = |row: &mut String,
                 rows: &mut Vec<String>,
                 longest: &mut f32,
                 used: &mut f32,
                 ink_used: &mut f32| {
        let len = row.trim_end_matches(' ').len();
        row.truncate(len);
        *longest = (*longest).max(*ink_used);
        rows.push(std::mem::take(row));
        *used = 0.;
        *ink_used = 0.;
    };
    for para in text.trim_matches('\n').split('\n') {
        let mut row = String::new();
        let mut used = 0_f32;
        let mut ink_used = 0_f32;
        for word in para.split_inclusive(' ') {
            let word_w: f32 = word.chars().map(|c| f.advance(c) * scale).sum();
            if used + word_w > width && !row.is_empty() {
                flush(&mut row, &mut rows, &mut longest, &mut used, &mut ink_used);
            }
            for ch in word.chars() {
                let w = f.advance(ch) * scale;
                if used + w > width && !row.is_empty() {
                    flush(&mut row, &mut rows, &mut longest, &mut used, &mut ink_used);
                }
                used += w;
                if ch != ' ' {
                    ink_used = used;
                }
                row.push(ch);
            }
        }
        flush(&mut row, &mut rows, &mut longest, &mut used, &mut ink_used);
    }
    (rows, longest.ceil())
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Question,
    Answer,
    Waiting,
    Error,
    Details,
}
struct Block {
    kind: Kind,
    rows: Vec<String>,
    width: f32,
    top: f32,
}
impl Block {
    fn height(&self) -> f32 {
        self.rows.len() as f32 * 21. + if self.kind == Kind::Question { 12. } else { 0. }
    }
}
fn explanation(text: &str) -> &'static str {
    let msg = text.to_lowercase();
    if msg.contains("stopped by you") {
        "Request stopped"
    } else if msg.contains("model selection") || msg.contains("unsupported model") {
        "Selected model is unavailable"
    } else if msg.contains("quota") || msg.contains("rate limit") {
        "AGY’s usage limit was reached"
    } else if msg.contains("login") || msg.contains("unauthenticated") {
        "Sign in to AGY to continue"
    } else if msg.contains("timeout") || msg.contains("timed out") {
        "The request timed out"
    } else if msg.contains("connect") || msg.contains("offline") {
        "Couldn’t connect to AGY"
    } else {
        "AGY couldn’t finish the request"
    }
}

pub struct Layout {
    pub max_scroll: isize,
    pub min_scroll: isize,
    pub last_damage: Damage,
    prev_damage: Damage,
    shell_cache: Option<ShellCache>,
    orb_cache: Option<OrbCache>,
    header_cache: Option<HeaderCache>,
    transcript_cache: Option<TranscriptCache>,
    last_stream_format: Option<Instant>,
    history_seqs: Vec<u64>,
    history_blocks: Vec<Block>,
    revision: u64,
    history_revision: Option<u64>,
    blocks: Vec<Block>,
    total: f32,
    latest: f32,
    stops: Vec<(usize, f32, f32)>,
    resize: Option<Motion>,
    phase: f32,
    since: Option<Instant>,
    seconds: u64,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            max_scroll: 0,
            min_scroll: 0,
            last_damage: Damage::FULL,
            prev_damage: Damage::EMPTY,
            shell_cache: None,
            orb_cache: None,
            header_cache: None,
            transcript_cache: None,
            last_stream_format: None,
            history_seqs: Vec::new(),
            history_blocks: Vec::new(),
            revision: 0,
            history_revision: None,
            blocks: Vec::new(),
            total: 0.,
            latest: 0.,
            stops: Vec::new(),
            resize: None,
            phase: 0.,
            since: None,
            seconds: 0,
        }
    }
}
impl Layout {
    pub fn animating(&self, now: Instant) -> bool {
        self.resize.as_ref().is_some_and(|r| r.active(now))
    }
    pub fn nearest(&self, x: f32, y: f32) -> usize {
        self.stops
            .iter()
            .min_by_key(|(_, px, py)| {
                (
                    ((y - py).abs() / ROW).round() as u32,
                    ((px - x).abs() * 10.) as u32,
                )
            })
            .map_or(0, |t| t.0)
    }
    pub fn vertical(&self, at: usize, direction: f32) -> usize {
        self.stops
            .iter()
            .find(|s| s.0 == at)
            .map_or(at, |s| self.nearest(s.1, s.2 + direction * ROW))
    }
    fn push(&mut self, f: &mut Font, kind: Kind, text: &str) {
        let (rows, width) = wrap(f, text, if kind == Kind::Question { 360. } else { 456. });
        if !self.blocks.is_empty() {
            self.total += 14.;
        }
        let block = Block {
            kind,
            rows,
            width,
            top: self.total,
        };
        self.total += block.height();
        self.blocks.push(block);
    }
    fn measure(&mut self, f: &mut Font, ui: &Ui, now: Instant) {
        if self.revision == ui.revision {
            return;
        }
        let c = &ui.chat;
        // Throttle full Markdown re-parsing on large streaming replies (>2 KiB)
        // to at most ~20 Hz; always format immediately when the turn finishes.
        if c.waiting
            && c.answer.len() > 2048
            && self.history_revision == Some(ui.turn)
            && self.last_stream_format.is_some_and(|t| {
                now.saturating_duration_since(t) < std::time::Duration::from_millis(50)
            })
        {
            return;
        }
        self.revision = ui.revision;
        self.last_stream_format = Some(now);
        if self.history_revision != Some(ui.turn) {
            // Reuse already-formatted & wrapped past turns; only wrap newly added turns.
            let mut new_seqs = Vec::with_capacity(ui.history.len());
            let mut new_blocks = Vec::with_capacity(ui.history.len() * 2);
            let mut prev_blocks = std::mem::take(&mut self.history_blocks);
            let mut prev_seqs = std::mem::take(&mut self.history_seqs);
            let mut total = 0_f32;
            for past in &ui.history {
                new_seqs.push(past.seq);
                if let Some(idx) = prev_seqs.iter().position(|&s| s == past.seq) {
                    let b_idx = idx * 2;
                    let mut q = std::mem::replace(
                        &mut prev_blocks[b_idx],
                        Block {
                            kind: Kind::Question,
                            rows: Vec::new(),
                            width: 0.,
                            top: 0.,
                        },
                    );
                    let mut a = std::mem::replace(
                        &mut prev_blocks[b_idx + 1],
                        Block {
                            kind: Kind::Answer,
                            rows: Vec::new(),
                            width: 0.,
                            top: 0.,
                        },
                    );
                    prev_seqs[idx] = u64::MAX;
                    if !new_blocks.is_empty() {
                        total += 14.;
                    }
                    q.top = total;
                    total += q.height();
                    new_blocks.push(q);
                    total += 14.;
                    a.top = total;
                    total += a.height();
                    new_blocks.push(a);
                } else {
                    let (q_rows, q_w) = wrap(f, &past.question, 360.);
                    if !new_blocks.is_empty() {
                        total += 14.;
                    }
                    let q = Block {
                        kind: Kind::Question,
                        rows: q_rows,
                        width: q_w,
                        top: total,
                    };
                    total += q.height();
                    new_blocks.push(q);
                    let plain = crate::format::plain(&past.answer);
                    let (a_rows, a_w) = wrap(f, &plain, 456.);
                    total += 14.;
                    let a = Block {
                        kind: Kind::Answer,
                        rows: a_rows,
                        width: a_w,
                        top: total,
                    };
                    total += a.height();
                    new_blocks.push(a);
                }
            }
            self.history_seqs = new_seqs;
            self.history_blocks = new_blocks;
            self.blocks.clear();
            self.total = total;
            self.latest = if self.history_blocks.is_empty() {
                0.
            } else {
                total + 14.
            };
            let (q_rows, q_w) = wrap(f, &c.question, 360.);
            if !self.history_blocks.is_empty() {
                self.total += 14.;
            }
            let q = Block {
                kind: Kind::Question,
                rows: q_rows,
                width: q_w,
                top: self.total,
            };
            self.total += q.height();
            self.blocks.push(q);
            self.history_revision = Some(ui.turn);
        }
        self.blocks.truncate(1);
        self.total = self.blocks[0].top + self.blocks[0].height();
        if c.waiting && c.answer.is_empty() {
            self.push(
                f,
                Kind::Waiting,
                if ui.tool { "Using tools" } else { "Thinking" },
            );
        } else if c.error {
            self.push(f, Kind::Error, explanation(&c.answer));
            if ui.details {
                self.push(f, Kind::Details, &c.answer);
            }
        } else {
            self.push(f, Kind::Answer, &crate::format::plain(&c.answer));
        }
    }
    fn transcript(&mut self, p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
        if self.blocks.is_empty() || a <= 0. {
            return;
        }
        let top = TOP + 61.;
        let view = (b.h - b.field_h - 88.).min(self.total);
        if view < 19. {
            return;
        }
        let s = &ui.style;
        let cache_key = TranscriptKey {
            revision: self.revision,
            turn: ui.turn,
            scroll: ui.chat.scroll,
            bx: b.x as u32,
            bh: b.h as u32,
            field_h: b.field_h as u32,
            alpha_q: (a * 255.).round() as u8,
            waiting: ui.chat.waiting,
            details: ui.details,
            hover_details: ui.hover == Hit::Details,
            waiting_tick: if ui.chat.waiting && ui.chat.answer.is_empty() {
                (self.seconds, (self.phase * 120.).round() as i32)
            } else {
                (0, 0)
            },
            surface: s.surface,
            ink: s.ink,
            blue: s.blue,
        };
        let rx0 = (b.x as usize).saturating_add(8).min(WIDTH as usize);
        let rx1 = ((b.x + b.w) as usize).saturating_sub(8).min(WIDTH as usize);
        let ry0 = (top as usize).min(HEIGHT as usize);
        let ry1 = ((top + view) as usize)
            .saturating_add(2)
            .min(HEIGHT as usize);
        let clip_rect = Damage {
            x: rx0 as u32,
            y: ry0 as u32,
            w: rx1.saturating_sub(rx0) as u32,
            h: ry1.saturating_sub(ry0) as u32,
        };
        if let Some(c) = self.transcript_cache.as_ref()
            && c.key == cache_key
            && c.rect == clip_rect
        {
            b.details = c.details;
            let rows = p.pixels_mut().as_chunks_mut::<{ WIDTH as usize }>().0;
            let w = clip_rect.w as usize;
            let x0 = clip_rect.x as usize;
            for dy in 0..clip_rect.h as usize {
                rows[clip_rect.y as usize + dy][x0..x0 + w]
                    .copy_from_slice(&c.pixels[dy * w..(dy + 1) * w]);
            }
            return;
        }
        let overflow = (self.total - view).max(0.);
        let offset = (self.latest.min(overflow) + ui.chat.scroll as f32 * 21.).clamp(0., overflow);
        let left = b.x + 23.;
        let right = b.x + b.w - 22.;
        for block in self.history_blocks.iter().chain(self.blocks.iter()) {
            let y = top + block.top - offset;
            if y + block.height() < top || y > top + view {
                continue;
            }
            let question = block.kind == Kind::Question;
            let x = if question {
                right - 13. - block.width
            } else {
                left
            };
            if question {
                let start = y.max(top);
                let h = (y + block.height()).min(top + view) - start;
                if h > 3. {
                    fill(
                        p,
                        &round(x - 13., start, block.width + 26., h, 16_f32.min(h / 2.)),
                        &paint([15, 115, 231], a),
                    );
                }
            }
            let tone = match block.kind {
                Kind::Question => [255; 3],
                Kind::Details | Kind::Waiting => mix(s.surface, s.ink, 0.72),
                Kind::Error => [255, 183, 142],
                Kind::Answer => s.ink,
            };
            let ink = paint(tone, a);
            let start = ((top - y) / 21.).floor().max(0.) as usize;
            let visible_rows = ((view / 21.).ceil() as usize).saturating_add(2);
            let mut sec_buf = [0u8; 21];
            for (i, row) in block.rows.iter().enumerate().skip(start).take(visible_rows) {
                let base = y + 16. + if question { 6. } else { 0. } + i as f32 * 21.;
                if base < top + 12. || base > top + view - 3. {
                    continue;
                }
                label(p, f, row, x, base, 15., &ink);
                if block.kind == Kind::Waiting {
                    label(
                        p,
                        f,
                        format_secs(self.seconds, &mut sec_buf),
                        right - 36.,
                        base,
                        13.,
                        &paint(s.ink, a * 0.56),
                    );
                    for i in 0..3 {
                        if let Some(dot) = PathBuilder::from_circle(
                            x + block.width + 10. + i as f32 * 6.,
                            base - 4.,
                            1.7,
                        ) {
                            fill(
                                p,
                                &dot,
                                &paint(
                                    s.blue,
                                    a * (0.60 + 0.39 * (self.phase - i as f32 * 1.2).cos()),
                                ),
                            )
                        }
                    }
                }
                if block.kind == Kind::Error {
                    let cx = right - 31.;
                    b.details = Some((cx, base - 5.));
                    label(
                        p,
                        f,
                        if ui.details { "Hide" } else { "Details" },
                        cx - 18.,
                        base,
                        13.5,
                        &paint(
                            s.blue,
                            if ui.hover == Hit::Details {
                                a
                            } else {
                                a * 0.85
                            },
                        ),
                    );
                }
            }
        }
        if overflow > 0. {
            let h = (view * view / self.total).max(14.);
            rect(
                p,
                right + 10.,
                top + offset / overflow * (view - h),
                2.,
                h,
                &paint(s.ink, a * 0.29),
            );
        }
        let rows = p.pixels().as_chunks::<{ WIDTH as usize }>().0;
        let rw = clip_rect.w as usize;
        let rh = clip_rect.h as usize;
        let rx = clip_rect.x as usize;
        let mut pixels = Vec::with_capacity(rw * rh);
        for dy in 0..rh {
            pixels.extend_from_slice(&rows[clip_rect.y as usize + dy][rx..rx + rw]);
        }
        self.transcript_cache = Some(TranscriptCache {
            key: cache_key,
            rect: clip_rect,
            details: b.details,
            pixels,
        });
    }
    fn prepare(&mut self, f: &mut Font, d: &Draft) -> usize {
        self.stops.clear();
        let mut row = 0;
        let mut x = 0.;
        for (i, ch) in d.text.char_indices() {
            let w = f.advance(ch) * 16. / f.em;
            if ch != '\n' && x + w > 424. {
                row += 1;
                x = 0.;
            }
            self.stops.push((i, x, row as f32 * ROW));
            if ch == '\n' {
                row += 1;
                x = 0.;
            } else {
                x += w
            }
        }
        self.stops.push((d.text.len(), x, row as f32 * ROW));
        (row + 1).min(3)
    }
    fn draft(&mut self, p: &mut Pixmap, f: &mut Font, ui: &Ui, b: Bounds, a: f32, e: f32) {
        let d = &ui.draft;
        let s = &ui.style;
        let open = e > 0.55;
        let cy = TOP + b.h - 12. - b.field_h + 22.;
        let alpha = a * if open {
            ((e - 0.55) / 0.33).min(1.)
        } else {
            (1. - e * 3.).max(0.)
        };
        let (x, y, limit, lines) = if open {
            let well = round(b.x + 12., cy - 22., b.w - 24., b.field_h, 22.);
            fill(p, &well, &paint(s.ink, alpha * 0.075));
            stroke(p, &well, &paint(s.ink, alpha * 0.095), 1.);
            send(p, ui, b, alpha);
            (b.x + 29., cy, b.w - 96., ((b.field_h - 44.) / ROW).round())
        } else {
            (b.x + 57., TOP + 30., b.w - 148., 0.)
        };
        let (_, cx, caret) = self
            .stops
            .iter()
            .copied()
            .find(|s| s.0 == d.cursor)
            .or_else(|| self.stops.last().copied())
            .unwrap_or((0, 0., 0.));
        let lookahead = 16_f32.min(limit * 0.25);
        let dx = x - (cx - (limit - lookahead)).max(0.);
        let dy = y - (caret - lines * ROW).max(0.);
        for s in &mut self.stops {
            s.1 += dx;
            s.2 += dy
        }
        if alpha == 0. {
            return;
        }
        let ink_a = (alpha * 255.) as u32;
        let selection = paint(s.blue, alpha * 0.28);
        let scale = 16. / f.em;
        for ((i, ch), &(_, px, py)) in d.text.char_indices().zip(&self.stops) {
            if py < y || py > y + lines * ROW || ch == '\n' || px < x {
                continue;
            }
            let adv = f.advance(ch) * scale;
            if px + adv > x + limit {
                continue;
            }
            if d.range().contains(&i) {
                rect(p, px, py - 10., adv, 21., &selection)
            }
            let mut ix = px.floor() as i32;
            let mut sub = ((px - ix as f32) * 4.).round() as u8;
            if sub == 4 {
                ix += 1;
                sub = 0;
            }
            let bm = f.bitmap(ch, 16., sub, false);
            if bm.w > 0 {
                blit_glyph(p, bm, ix, (py + 6.).round() as i32, s.ink, ink_a);
            }
        }
        if d.text.is_empty() {
            let placeholder = if ui.retry() {
                "Retry or ask something else…"
            } else if ui.chat.waiting {
                "Draft a follow-up…"
            } else if ui.carried {
                "New chat · context carried over"
            } else if !ui.chat.answer.is_empty() {
                "Ask a follow-up…"
            } else {
                "Ask anything…"
            };
            label(
                p,
                f,
                placeholder,
                x + 3.,
                y + 5.5,
                16.,
                &paint(s.ink, alpha * if s.contrast { 1. } else { 0.60 }),
            );
        }
        if d.range().is_empty() {
            rect(
                p,
                (dx + cx).round(),
                dy + caret - 9.5,
                1.6,
                19.5,
                &paint([82, 165, 255], alpha),
            )
        }
    }
    pub fn draw(&mut self, p: &mut Pixmap, f: &mut Font, ui: &Ui, now: Instant) -> Bounds {
        let since = *self.since.get_or_insert(now);
        self.phase = if ui.chat.waiting && ui.style.speed > 0. {
            now.duration_since(since).as_secs_f32() * 5.
        } else {
            0.
        };
        let show = ui.show.at(now);
        let e = ui.expand.at(now);
        self.seconds = ui
            .started
            .map_or(0, |start| now.saturating_duration_since(start).as_secs());
        self.measure(f, ui, now);
        let rows = self.prepare(f, &ui.draft);
        let capacity = 216. - (rows - 1) as f32 * ROW;
        let view = self.total.min(capacity);
        let extra = if ui.picker.open {
            let count = ui
                .picker
                .groups
                .get(ui.picker.family)
                .map_or(1, |g| g.len().max(ui.picker.groups.len()))
                .clamp(1, crate::models::VISIBLE);
            36. * count as f32 - 11.
        } else if view > 0. {
            view + 16.
        } else {
            0.
        };
        let resize = self.resize.get_or_insert_with(|| Motion::zero(now));
        resize.go(now, extra / 232., 375. * ui.style.speed);
        let mut b = Bounds::new(show, e);
        if !ui.picker.open {
            b.field_h = 44. + (rows - 1) as f32 * ROW;
        }
        b.h += ((resize.at(now) * 232. + b.field_h - 44.).min(232.) * show * e).round();
        b.menu = ui.picker.open;
        if b.menu {
            b.family_count = ui
                .picker
                .groups
                .len()
                .saturating_sub(ui.picker.first)
                .min(crate::models::VISIBLE);
            b.level_count = ui
                .picker
                .groups
                .get(ui.picker.family)
                .map_or(0, |g| g.len().min(crate::models::VISIBLE));
        }
        let overflow = (self.total - view).max(0.);
        self.min_scroll = -(self.latest.min(overflow) / 21.).ceil() as isize;
        self.max_scroll = ((overflow - self.latest).max(0.) / 21.).ceil() as isize;
        let curr_damage = if show == 0. {
            Damage::EMPTY
        } else {
            Damage::from_bounds(b)
        };
        let dirty = self.prev_damage.union(curr_damage);
        self.last_damage = dirty;
        self.prev_damage = curr_damage;
        if !dirty.is_empty() {
            let rows = p.pixels_mut().as_chunks_mut::<{ WIDTH as usize }>().0;
            let x0 = dirty.x as usize;
            let x1 = (dirty.x + dirty.w) as usize;
            for row in &mut rows[dirty.y as usize..(dirty.y + dirty.h) as usize] {
                row[x0..x1].fill(PremultipliedColorU8::TRANSPARENT);
            }
        }
        if show == 0. {
            return b;
        }
        shell(p, b, &ui.style, show, e, &mut self.shell_cache);
        let a = ((show - 0.71) / 0.29).clamp(0., 1.);
        if a == 0. || b.w < 300. {
            return b;
        }
        orb(
            p,
            b.x as i32 + 30,
            TOP as i32 + 30,
            1. - show + e + 0.32 * self.phase.sin(),
            &ui.style,
            a,
            &mut self.orb_cache,
        );
        header(p, f, ui, b, a, e, &mut self.header_cache);
        if ui.picker.open {
            if e > 0.85 && b.w >= 500. && b.h >= 127. {
                menu(p, f, ui, b, a * ((e - 0.85) / 0.15).min(1.));
            }
            return b;
        }
        let chat_alpha = a * ((e - 0.85) / 0.15).clamp(0., 1.) * ((b.w - 490.) / 30.).clamp(0., 1.);
        if chat_alpha > 0. {
            self.transcript(p, f, ui, &mut b, chat_alpha);
        }
        self.draft(p, f, ui, b, a, e);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chat_sizing_controls_and_previous_turns() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "hello");
        ui.submitted(now);
        ui.answered(
            "invalid model selection: --effort is not supported".into(),
            true,
        );
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert!(b.h < 220. && ui.retry());
        assert_eq!(b.hit(b.x + b.w - 34., TOP + b.h - 34.), Hit::Send);
        let (x, y) = b.details.unwrap();
        assert_eq!(b.hit(x, y), Hit::Details);
        assert!(
            !layout
                .blocks
                .iter()
                .flat_map(|b| &b.rows)
                .any(|s| s.contains("--effort"))
        );
        ui.toggle_details();
        assert!(layout.draw(&mut p, &mut f, &ui, now).h > b.h);
        ui.insert(now, "Hi");
        ui.submitted(now);
        ui.answered("Hello!".into(), false);
        assert!(ui.history.is_empty());
        ui.insert(now, "Next");
        ui.submitted(now);
        ui.answered("A long answer. ".repeat(180), false);
        let tall = layout.draw(&mut p, &mut f, &ui, now);
        assert!(tall.h > b.h && tall.h + TOP < HEIGHT as f32);
        assert!(layout.max_scroll > 0 && layout.min_scroll < 0);
        assert_eq!(ui.history.len(), 1);
    }
    #[test]
    fn wrap_preserves_indent_and_explanation_is_generic() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let (rows, _) = wrap(&mut f, "    indented\nline", 456.);
        assert_eq!(rows[0], "    indented");
        assert_eq!(rows[1], "line");
        let (_, w) = fitted(&mut f, "A very long model name indeed", -15.5, 90.);
        assert!(w <= 90.01);
        assert_eq!(
            explanation("unsupported model"),
            "Selected model is unavailable"
        );
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut style = Style::load();
        style.contrast = true;
        let mut cache = None;
        shell(&mut p, Bounds::new(1., 1.), &style, 1., 1., &mut cache);
    }
}
