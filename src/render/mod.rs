mod blocks;
mod draft;
mod feedback;
mod focus;
mod measure;
mod pip;
#[cfg(test)]
mod reference;
mod selection;
pub use selection::SelectionPoint;
mod shell;
pub mod tokens;
mod transcript;
mod widgets;

use crate::{
    font::{FaceKind, Font},
    ui::*,
};
use std::time::Instant;
use tiny_skia::*;

use blocks::{Block, Kind, build_doc_blocks_with_width, build_plain_block_with_width};
#[cfg(test)]
use tokens::FONT_BODY;
use tokens::{DRAFT_ROW_H, MENU_ROW_H};
use transcript::TranscriptCache;
pub use transcript::{CopyTarget, LinkTarget, StepsTarget};

pub type Rgb = [u8; 3];

thread_local! {
    static FONT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

#[inline]
pub(super) fn font_scale() -> f32 {
    FONT_SCALE.with(std::cell::Cell::get)
}

#[inline]
pub(super) fn scaled_body() -> f32 {
    tokens::FONT_BODY * font_scale()
}

#[inline]
pub(super) fn scaled_code() -> f32 {
    tokens::FONT_CODE * font_scale()
}

#[inline]
pub(super) fn scaled_row_h() -> f32 {
    (tokens::TRANSCRIPT_ROW_H * font_scale()).round()
}

#[inline]
pub(super) fn scaled_code_row_h() -> f32 {
    (tokens::CODE_ROW_H * font_scale()).round()
}

#[inline]
pub(super) fn scaled_composer() -> f32 {
    tokens::FONT_COMPOSER * font_scale()
}

pub(super) fn with_font_scale<R>(scale: f32, f: impl FnOnce() -> R) -> R {
    let clamped = scale.clamp(0.9, 1.25);
    let prev = FONT_SCALE.with(|c| c.replace(clamped));
    let out = f();
    FONT_SCALE.with(|c| c.set(prev));
    out
}

#[inline]
pub fn mix(a: Rgb, b: Rgb, f: f32) -> Rgb {
    let f = f.clamp(0., 1.);
    std::array::from_fn(|i| (a[i] as f32 * (1. - f) + b[i] as f32 * f + 0.5) as u8)
}

pub fn col(c: Rgb, a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (255. * a.clamp(0., 1.)) as u8)
}

pub fn paint(c: Rgb, a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(col(c, a));
    p
}

pub fn rect(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, fill: &Paint) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        p.fill_rect(r, fill, Transform::identity(), None)
    }
}

pub fn round(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let finite = |v: f32| {
        if v.is_finite() {
            v.clamp(-1e6, 1e6)
        } else {
            0.
        }
    };
    let (x, y, w, h, r) = (finite(x), finite(y), finite(w), finite(h), finite(r));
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
    match b.finish() {
        Some(path) => path,
        None => match Rect::from_ltrb(0., 0., 0., 0.) {
            Some(rect) => PathBuilder::from_rect(rect),
            None => unreachable!("zero rect is always valid"),
        },
    }
}

pub fn fill(p: &mut Pixmap, path: &Path, brush: &Paint) {
    p.fill_path(path, brush, FillRule::Winding, Transform::identity(), None)
}

pub fn stroke(p: &mut Pixmap, path: &Path, brush: &Paint, w: f32) {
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

pub fn line(p: &mut Pixmap, points: &[(f32, f32)], w: f32, brush: &Paint) {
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

pub fn format_secs(mut n: u64, buf: &mut [u8; 21]) -> &str {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clip {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Clip {
    pub const FULL: Self = Self {
        x0: 0,
        y0: 0,
        x1: WIDTH as i32,
        y1: HEIGHT as i32,
    };

    #[inline]
    pub fn from_f32(x: f32, y: f32, w: f32, h: f32) -> Self {
        let x0 = (x.floor() as i32).clamp(0, WIDTH as i32);
        let y0 = (y.floor() as i32).clamp(0, HEIGHT as i32);
        let x1 = ((x + w).ceil() as i32).clamp(x0, WIDTH as i32);
        let y1 = ((y + h).ceil() as i32).clamp(y0, HEIGHT as i32);
        Self { x0, y0, x1, y1 }
    }
}

#[inline]
pub fn blit_glyph_clipped(
    p: &mut Pixmap,
    bm: &crate::font::GlyphBitmap,
    x: i32,
    y: i32,
    rgb: Rgb,
    src_a: u32,
    clip: Clip,
) {
    if bm.w == 0 || bm.h == 0 || src_a == 0 {
        return;
    }
    let dst_x0 = x + bm.ox;
    let dst_y0 = y + bm.oy;
    let cx0 = clip.x0.max(0);
    let cy0 = clip.y0.max(0);
    let cx1 = clip.x1.min(WIDTH as i32);
    let cy1 = clip.y1.min(HEIGHT as i32);
    let x_start = (cx0 - dst_x0).max(0) as usize;
    let y_start = (cy0 - dst_y0).max(0) as usize;
    let x_end = (cx1 - dst_x0).clamp(0, bm.w as i32) as usize;
    let y_end = (cy1 - dst_y0).clamp(0, bm.h as i32) as usize;
    if x_start >= x_end || y_start >= y_end {
        return;
    }
    let pixels = p.pixels_mut();
    if let Some(rgba) = bm.rgba.as_deref() {
        for sy in y_start..y_end {
            let s_off = (sy * bm.w + x_start) * 4;
            let s_row = &rgba[s_off..s_off + (x_end - x_start) * 4];
            let d_off =
                (dst_y0 + sy as i32) as usize * WIDTH as usize + (dst_x0 + x_start as i32) as usize;
            let d_row = &mut pixels[d_off..d_off + (x_end - x_start)];
            for (src, dst) in s_row.as_chunks::<4>().0.iter().zip(d_row.iter_mut()) {
                let ea = (src[3] as u32 * src_a + 127) / 255;
                if ea == 0 {
                    continue;
                }
                let er = (src[0] as u32 * src_a + 127) / 255;
                let eg = (src[1] as u32 * src_a + 127) / 255;
                let eb = (src[2] as u32 * src_a + 127) / 255;
                let inv = 255 - ea;
                let da = dst.alpha() as u32;
                let out_a = (ea + (da * inv + 127) / 255).min(255);
                let out_r = (er + (dst.red() as u32 * inv + 127) / 255).min(out_a);
                let out_g = (eg + (dst.green() as u32 * inv + 127) / 255).min(out_a);
                let out_b = (eb + (dst.blue() as u32 * inv + 127) / 255).min(out_a);
                *dst = PremultipliedColorU8::from_rgba(
                    out_r as u8,
                    out_g as u8,
                    out_b as u8,
                    out_a as u8,
                )
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
            }
        }
        return;
    }
    let sr = rgb[0] as u32;
    let sg = rgb[1] as u32;
    let sb = rgb[2] as u32;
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
pub(super) fn rect_clipped(
    p: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: &Paint,
    clip: Clip,
) {
    let x0 = x.max(clip.x0 as f32);
    let y0 = y.max(clip.y0 as f32);
    let x1 = (x + w).min(clip.x1 as f32);
    let y1 = (y + h).min(clip.y1 as f32);
    if x1 > x0 && y1 > y0 {
        rect(p, x0, y0, x1 - x0, y1 - y0, fill);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Bold,
}

impl Weight {
    #[inline]
    fn face(self) -> FaceKind {
        match self {
            Self::Regular => FaceKind::Regular,
            Self::Bold => FaceKind::Bold,
        }
    }
}

#[inline]
pub(super) fn subpixel_x(x: f32) -> (i32, u8) {
    let mut ix = x.floor() as i32;
    let mut sub = ((x - ix as f32) * 4.).round() as u8;
    if sub == 4 {
        ix += 1;
        sub = 0;
    }
    (ix, sub)
}

pub fn label(p: &mut Pixmap, f: &mut Font, text: &str, x: f32, y: f32, size: f32, brush: &Paint) {
    label_kind(p, f, text, (x, y), size, FaceKind::Regular, brush);
}

pub fn label_weight(
    p: &mut Pixmap,
    f: &mut Font,
    text: &str,
    pos: (f32, f32),
    size: f32,
    weight: Weight,
    brush: &Paint,
) {
    label_kind(p, f, text, pos, size, weight.face(), brush);
}

/// Computes the origin X for centering a zero-advance combining mark over its base glyph.
#[inline]
pub(super) fn combining_mark_x(base_x: f32, base_adv: f32, bm: &crate::font::GlyphBitmap) -> i32 {
    (base_x + (base_adv - bm.w as f32) * 0.5 - bm.ox as f32).round() as i32
}

pub fn label_kind(
    p: &mut Pixmap,
    f: &mut Font,
    text: &str,
    pos: (f32, f32),
    size: f32,
    kind: FaceKind,
    brush: &Paint,
) {
    label_kind_clipped(p, f, text, pos, size, kind, brush, Clip::FULL);
}

#[allow(clippy::too_many_arguments)]
pub fn label_kind_clipped(
    p: &mut Pixmap,
    f: &mut Font,
    text: &str,
    (mut x, y): (f32, f32),
    size: f32,
    kind: FaceKind,
    brush: &Paint,
    clip: Clip,
) {
    let (rgb, src_a) = paint_color(brush);
    if src_a == 0 {
        return;
    }
    let scale = size / f.em;
    let iy = y.round() as i32;
    let mut last_base: Option<(f32, f32)> = None;
    for c in text.chars() {
        if crate::font::is_zero_width(c) {
            continue;
        }
        if c == '\t' {
            let adv = scale * f.advance_kind('\t', kind);
            last_base = Some((x, adv));
            x += adv;
            continue;
        }
        let (ix, sub) = subpixel_x(x);
        let bm = f.bitmap(c, size, sub, kind);
        let adv = scale * bm.advance;
        if bm.w > 0 {
            let draw_x = if adv <= 0.01
                && let Some((bx, badv)) = last_base
            {
                combining_mark_x(bx, badv, bm)
            } else {
                ix
            };
            blit_glyph_clipped(p, bm, draw_x, iy, rgb, src_a, clip);
        }
        if adv > 0.01 {
            last_base = Some((x, adv));
            x += adv;
        }
    }
}

pub fn fitted(f: &mut Font, text: &str, size: f32, limit: f32) -> (String, f32) {
    fitted_weight(f, text, size, Weight::Regular, limit)
}

pub fn fitted_weight(
    f: &mut Font,
    text: &str,
    size: f32,
    weight: Weight,
    limit: f32,
) -> (String, f32) {
    fitted_kind(f, text, size, weight.face(), limit)
}

/// Ellipsize on an extended grapheme boundary. Measure with the same face and
/// advances as label_kind, including mono language tags and fallback glyphs.
pub(super) fn fitted_kind(
    f: &mut Font,
    text: &str,
    size: f32,
    kind: FaceKind,
    limit: f32,
) -> (String, f32) {
    use unicode_segmentation::UnicodeSegmentation;
    let limit = limit.max(0.);
    let scale = size / f.em;
    let ell = f.advance_kind('…', kind) * scale;
    let mut width = 0.;
    let mut prefix = (0, 0.);
    for (at, g) in text.grapheme_indices(true) {
        for ch in g.chars() {
            width += f.advance_kind(ch, kind) * scale;
        }
        if width > limit {
            if ell > limit {
                return (String::new(), 0.);
            }
            let mut out = text[..prefix.0].to_owned();
            out.push('…');
            return (out, prefix.1 + ell);
        }
        if width + ell <= limit {
            prefix = (at + g.len(), width);
        }
    }
    (text.to_owned(), width)
}

#[cfg(test)]
pub fn wrap(f: &mut Font, text: &str, width: f32) -> (Vec<String>, f32) {
    let (rows, longest, _) = wrap_bounded(f, text, width, usize::MAX);
    (rows.into_iter().map(|(s, _)| s).collect(), longest)
}

// A hard line break has no join. Soft wraps restore only whitespace
// discarded by layout, including a space that itself did not fit.
type WrappedLine = (String, Option<u32>);

fn wrap_bounded(
    f: &mut Font,
    text: &str,
    width: f32,
    max_rows: usize,
) -> (Vec<WrappedLine>, f32, bool) {
    if max_rows == 0 {
        return (Vec::new(), 0., !text.is_empty());
    }
    let scale = scaled_body() / f.em;
    let mut rows = Vec::new();
    let mut longest = 0_f32;
    let flush = |row: &mut String,
                 rows: &mut Vec<WrappedLine>,
                 longest: &mut f32,
                 used: &mut f32,
                 ink_used: &mut f32,
                 soft: Option<u32>| {
        let len = row.trim_end_matches(' ').len();
        let join = soft.map(|extra| extra + (row.len() - len) as u32);
        row.truncate(len);
        *longest = (*longest).max(*ink_used);
        rows.push((std::mem::take(row), join));
        *used = 0.;
        *ink_used = 0.;
    };
    let trimmed = text.trim_matches('\n');
    let mut paras = trimmed.split('\n').peekable();
    while let Some(para) = paras.next() {
        let mut row = String::new();
        let mut used = 0_f32;
        let mut ink_used = 0_f32;
        for word in para.split_inclusive(' ') {
            let mut word_w = 0_f32;
            for c in word.chars() {
                word_w += f.advance(c) * scale;
                if used + word_w > width {
                    break;
                }
            }
            if used + word_w > width && !row.is_empty() {
                flush(
                    &mut row,
                    &mut rows,
                    &mut longest,
                    &mut used,
                    &mut ink_used,
                    Some(0),
                );
                if rows.len() >= max_rows {
                    return (rows, longest.ceil(), true);
                }
            }
            for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(word, true) {
                let gw: f32 = grapheme.chars().map(|ch| f.advance(ch) * scale).sum();
                if used + gw > width && !row.is_empty() {
                    flush(
                        &mut row,
                        &mut rows,
                        &mut longest,
                        &mut used,
                        &mut ink_used,
                        Some(u32::from(grapheme == " ")),
                    );
                    if rows.len() >= max_rows {
                        return (rows, longest.ceil(), true);
                    }
                    // Drop leading single-space wrap padding on wrapped lines.
                    if grapheme == " " {
                        continue;
                    }
                }
                used += gw;
                if !grapheme.chars().all(|c| c == ' ') {
                    ink_used = used;
                }
                row.push_str(grapheme);
            }
        }
        flush(
            &mut row,
            &mut rows,
            &mut longest,
            &mut used,
            &mut ink_used,
            None,
        );
        if rows.len() >= max_rows {
            return (rows, longest.ceil(), paras.peek().is_some());
        }
    }
    (rows, longest.ceil(), false)
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(n.len())
        .any(|w| w.eq_ignore_ascii_case(n))
}

fn explanation(text: &str) -> &'static str {
    if contains_ascii_ci(text, "model selection") || contains_ascii_ci(text, "unsupported model") {
        "Selected model is unavailable"
    } else if contains_ascii_ci(text, "quota") || contains_ascii_ci(text, "rate limit") {
        "Provider usage limit reached"
    } else if contains_ascii_ci(text, "login") || contains_ascii_ci(text, "unauthenticated") {
        "Sign in to the provider to continue"
    } else if contains_ascii_ci(text, "timeout") || contains_ascii_ci(text, "timed out") {
        "The request timed out"
    } else if contains_ascii_ci(text, "connect") || contains_ascii_ci(text, "offline") {
        "Couldn’t connect to the provider"
    } else {
        "The provider couldn’t finish the request"
    }
}

pub struct Layout {
    pub max_scroll: isize,
    pub min_scroll: isize,
    pub last_damage: Damage,
    pub copy_targets: Vec<CopyTarget>,
    pub link_targets: Vec<LinkTarget>,
    pub steps_targets: Vec<StepsTarget>,
    prev_damage: Damage,
    caret: Option<draft::Caret>,
    shell_cache: Option<shell::ShellCache>,
    pip: pip::Pip,
    feedback: feedback::Motion,
    picker_motion: widgets::PickerMotion,
    focus: focus::Glide,
    copy_pulse: crate::motion::Pulse,
    controls: widgets::ControlMotion,
    header_cache: Option<widgets::HeaderCache>,
    approval_layout: Option<widgets::ApprovalLayout>,
    transcript_cache: Option<TranscriptCache>,
    transcript_visible: bool,
    last_stream_format: Option<Instant>,
    measure_due: Option<Instant>,
    history_seqs: Vec<u64>,
    history_blocks: Vec<Vec<Block>>,
    history_steps_sig: u64,
    revision: u64,
    measured_panel_width: u16,
    measured_font_scale: u16,
    history_revision: Option<u64>,
    blocks: Vec<Block>,
    total: f32,
    latest: f32,
    stops_text: String,
    stops_width: f32,
    stops_scale: u16,
    stops_base: Vec<(usize, f32, f32)>,
    stops_rows: usize,
    stops_total_rows: usize,
    stops: Vec<(usize, f32, f32)>,
    resize: Option<crate::motion::Spring>,
    field_spring: Option<crate::motion::Spring>,
    scroll_spring: Option<crate::motion::Spring>,
    transcript_anim_until: Option<Instant>,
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
            copy_targets: Vec::new(),
            link_targets: Vec::new(),
            steps_targets: Vec::new(),
            prev_damage: Damage::FULL,
            caret: None,
            shell_cache: None,
            pip: pip::Pip::default(),
            feedback: Default::default(),
            picker_motion: Default::default(),
            focus: Default::default(),
            copy_pulse: Default::default(),
            controls: widgets::ControlMotion::default(),
            header_cache: None,
            approval_layout: None,
            transcript_cache: None,
            transcript_visible: false,
            last_stream_format: None,
            measure_due: None,
            history_seqs: Vec::new(),
            history_blocks: Vec::new(),
            history_steps_sig: 0,
            revision: 0,
            measured_panel_width: 0,
            measured_font_scale: 100,
            history_revision: None,
            blocks: Vec::new(),
            total: 0.,
            latest: 0.,
            stops_text: String::new(),
            stops_width: 0.,
            stops_scale: 100,
            stops_base: Vec::new(),
            stops_rows: 1,
            stops_total_rows: 1,
            stops: Vec::new(),
            resize: None,
            field_spring: None,
            scroll_spring: None,
            transcript_anim_until: None,
            phase: 0.,
            since: None,
            seconds: 0,
        }
    }
}

impl Layout {
    pub fn pip_deadline(&self) -> Option<Instant> {
        self.pip.next.into_iter().chain(self.feedback.next).min()
    }
    // Cosmetic transitions request frames without blocking guarded input.
    pub fn effects_active(&self, now: Instant) -> bool {
        self.feedback.active
            || self.copy_pulse.active(now)
            || self.focus.active(now)
            || self.picker_motion.active(now)
            || self.controls.active(now)
            || self.header_cache.as_ref().is_some_and(|c| c.active(now))
    }
    pub fn request_gaze_frame(&mut self) {
        self.pip.request_gaze_frame();
    }
    pub fn pip_pointer(&mut self, pointer: Option<(f32, f32)>) {
        self.pip.pointer = pointer;
    }
    pub fn animating(&self, now: Instant) -> bool {
        self.resize.as_ref().is_some_and(|r| r.active(now))
            || self.field_spring.as_ref().is_some_and(|s| s.active(now))
            || self.scroll_spring.as_ref().is_some_and(|s| s.active(now))
            || self.transcript_anim_until.is_some_and(|until| now < until)
            || transcript::drawer_animating(now)
    }
    pub fn nearest(&self, draft: &Draft, x: f32, y: f32) -> usize {
        if draft.text != self.stops_text {
            return draft.cursor;
        }
        self.stops
            .iter()
            .min_by_key(|(_, px, py)| {
                (
                    ((y - py).abs() / DRAFT_ROW_H).round() as u32,
                    ((px - x).abs() * 10.) as u32,
                )
            })
            .map_or(0, |t| t.0)
    }
    pub fn at_draft_edge(&self, draft: &Draft, first: bool) -> bool {
        if draft.text.is_empty() {
            return true;
        }
        if self.stops_text != draft.text {
            return false;
        }
        let edge = if first {
            self.stops.first()
        } else {
            self.stops.last()
        };
        self.stops
            .iter()
            .find(|s| s.0 == draft.cursor)
            .zip(edge)
            .is_some_and(|(caret, end)| caret.2 == end.2)
    }
    pub fn vertical(&self, draft: &Draft, direction: f32) -> usize {
        if draft.text != self.stops_text {
            return draft.cursor;
        }
        let at = draft.cursor;
        self.stops.iter().find(|s| s.0 == at).map_or(at, |s| {
            self.nearest(draft, s.1, s.2 + direction * DRAFT_ROW_H)
        })
    }
    pub fn needs_measure(&self, ui: &Ui) -> bool {
        let fs_key = (ui.style.font_scale.clamp(0.9, 1.25) * 100.).round() as u16;
        self.revision != ui.revision
            || self.measured_panel_width != tokens::panel_width(ui.style.panel_width) as u16
            || self.measured_font_scale != fs_key
    }
    pub fn measure_due_at(&self) -> Option<Instant> {
        self.measure_due
    }
    pub fn measure_blocked(&self, ui: &Ui) -> bool {
        self.measure_due.is_some()
            && self.measured_panel_width == tokens::panel_width(ui.style.panel_width) as u16
    }
    pub fn draw(&mut self, p: &mut Pixmap, f: &mut Font, ui: &Ui, now: Instant) -> Bounds {
        let fs_key = ui.style.font_scale.clamp(0.9, 1.25);
        with_font_scale(fs_key, || self.draw_inner(p, f, ui, now))
    }

    fn draw_inner(&mut self, p: &mut Pixmap, f: &mut Font, ui: &Ui, now: Instant) -> Bounds {
        use tokens::{FIELD_H, PANEL_INSET, motion};
        self.copy_pulse = ui.copy_pulse;
        self.feedback.update(ui, now);
        self.controls.update(ui, now);
        self.pip.next = None;
        self.caret = None;
        self.transcript_visible = false;
        self.transcript_anim_until = None;
        self.copy_targets.clear();
        self.link_targets.clear();
        self.steps_targets.clear();
        let since = *self.since.get_or_insert(now);
        self.phase = if ui.chat.waiting && ui.style.speed > 0. {
            (now.duration_since(since).as_secs_f64() * motion::ORB_RADIANS_PER_SEC
                % std::f64::consts::TAU) as f32
        } else {
            0.
        };
        let show = ui.motion.show_spring.clamped_at(now);
        let e_raw = ui.motion.expand_spring.at(now);
        let e = e_raw.clamp(0., 1.);
        let e_phys = if ui.style.speed > 0. {
            e_raw.clamp(0., 1.025)
        } else {
            e
        };
        self.seconds = ui
            .started
            .map_or(0, |start| now.saturating_duration_since(start).as_secs());
        self.measure(f, ui, now);
        let panel_w = tokens::panel_width(ui.style.panel_width);
        if ui.chat.waiting
            && ui.chat.answer.is_empty()
            && let Some(blk) = self.blocks.last_mut()
            && blk.kind == Kind::Waiting
        {
            let want = if ui.chat.approval.is_some() {
                "Waiting for approval"
            } else if ui.tool && ui.show_tool_activity {
                "Using tools"
            } else {
                "Thinking"
            };
            let current = blk
                .rows
                .first()
                .and_then(|r| r.first())
                .map(|p| p.text.as_str());
            if current != Some(want) {
                let (prose_w, _, _) = blocks::wrap_widths(panel_w);
                *blk = build_plain_block_with_width(f, Kind::Waiting, want, blk.top, prose_w);
            }
        }
        let rows = self.prepare(f, &ui.draft, panel_w);
        let quick_open = !ui.picker.open
            && ui.quick_picker_open
            && !ui.menu_rows().is_empty()
            && ui.chat.approval.is_none();
        let chip_h = if !ui.picker.open && !quick_open {
            tokens::ATTACHMENT_SLOT
                * (usize::from(ui.attachment.visible()) + usize::from(ui.quote.is_some())) as f32
        } else {
            0.
        };
        let approval_h = if let Some(req) = &ui.chat.approval {
            if self
                .approval_layout
                .as_ref()
                .is_none_or(|layout| !layout.matches(req, panel_w))
            {
                self.approval_layout = Some(widgets::ApprovalLayout::new(f, req, panel_w));
            }
            self.approval_layout
                .as_ref()
                .map_or(0., |layout| layout.height(ui.approval_expanded))
        } else {
            self.approval_layout = None;
            0.
        };
        let canvas_max_extra =
            HEIGHT as f32 - TOP - tokens::HEADER_H - tokens::RULE - FIELD_H - 2. * PANEL_INSET;
        // All six tool actions must remain reachable even at the minimum transcript height.
        let max_extra = if quick_open && ui.tools_menu.is_some() {
            canvas_max_extra
        } else {
            ui.style.max_height.min(canvas_max_extra).max(160.)
        };
        let capacity =
            (max_extra - tokens::SPACE_XL - chip_h - approval_h - (rows - 1) as f32 * DRAFT_ROW_H)
                .max(40.);
        let view = self.total.min(capacity);
        let extra = if ui.picker.open {
            let count = ui
                .picker
                .groups
                .get(ui.picker.family)
                .map_or(1, |g| g.len().max(ui.picker.groups.len()))
                .clamp(1, crate::models::VISIBLE);
            MENU_ROW_H * count as f32 - 11.
        } else if quick_open {
            let count = ui.menu_rows().len().clamp(1, QUICK_VISIBLE);
            (MENU_ROW_H * count as f32 + 6.).min(max_extra)
        } else if view > 0. {
            view + tokens::SPACE_XL
        } else {
            0.
        };
        let resize = self.resize.get_or_insert_with(|| {
            crate::motion::Spring::zero(crate::motion::SpringParams::RESIZE, now)
        });
        resize.set_target(now, extra / max_extra, ui.style.speed);
        let mut b = Bounds::with_panel_width(show, e, panel_w);
        b.chip_h = chip_h;
        b.approval_h = approval_h;
        b.compact_safety_pill = ui.style.compact_safety_pill;
        let target_field_h = if !ui.picker.open && !quick_open {
            FIELD_H + (rows - 1) as f32 * DRAFT_ROW_H
        } else {
            FIELD_H
        };
        let field_spring = self.field_spring.get_or_insert_with(|| {
            crate::motion::Spring::settled(target_field_h, crate::motion::SpringParams::FIELD, now)
        });
        if ui.style.speed <= 0. {
            field_spring.snap(target_field_h, now);
        } else {
            field_spring.set_target(now, target_field_h, ui.style.speed);
        }
        if !ui.picker.open && !quick_open {
            b.field_h = field_spring.at(now).max(FIELD_H);
        }
        let min_extra = b.field_h - FIELD_H + chip_h + approval_h;
        let max_transcript_extra = (max_extra - min_extra).max(0.);
        let transcript_extra = (resize.at(now).clamp(0., 1.03) * max_extra)
            .max(0.)
            .min(max_transcript_extra);
        let density_pad = match ui.style.density {
            crate::config::Density::Compact => -4.,
            crate::config::Density::Balanced => 0.,
            crate::config::Density::Airy => 6.,
        };
        let ceiling = if approval_h > 0. {
            canvas_max_extra.max(max_extra)
        } else {
            max_extra
        };
        b.h += ((transcript_extra + min_extra + density_pad).clamp(0., ceiling) * show * e).round();
        // Apply subtle spring overshoot on pill↔panel morph (#03–#07) clamped inside canvas.
        if e_phys > 1.0005 && show > 0. {
            let over = e_phys - 1.;
            let max_w = (WIDTH as f32).max(b.w);
            let max_h = (HEIGHT as f32 - TOP).max(b.h);
            b.w = (b.w + (b.w * over * 0.45).round()).clamp(0., max_w);
            b.h = (b.h + (b.h * over * 0.45).round()).clamp(0., max_h);
            b.x = ((WIDTH as f32 - b.w) / 2.)
                .round()
                .clamp(0., (WIDTH as f32 - b.w).max(0.));
        }
        // Position-aware entrance (#09): offset from configured anchor while summoning/dismissing.
        let entrance_dy = if show > 0. && show < 0.999 && ui.style.speed > 0. {
            let inv = 1. - crate::motion::Ease::OutCubic.apply(show);
            let dx = match ui.style.horizontal_anchor {
                crate::config::HorizontalAnchor::Left => -16. * inv,
                crate::config::HorizontalAnchor::Right => 16. * inv,
                crate::config::HorizontalAnchor::Center => 0.,
            };
            b.x = (b.x + dx).round().clamp(0., (WIDTH as f32 - b.w).max(0.));
            match ui.style.anchor {
                crate::config::Anchor::Top => (-12. * inv).round() as i32,
                crate::config::Anchor::Bottom => (12. * inv).round() as i32,
                crate::config::Anchor::Center => 0,
            }
        } else {
            0
        };
        // Never let multiline composer height push past the live animated panel bounds.
        if !ui.picker.open && !quick_open {
            b.field_h = b.field_h.min((b.h - 2. * PANEL_INSET).max(FIELD_H));
        }
        // Decide the active layer before caching the shell. Otherwise opening
        // a picker can leave an empty composer well behind its final row.
        let menu_ready =
            b.chrome_visible && e > motion::CONTENT_START && b.w >= 380. && b.h >= 127.;
        b.menu = ui.picker.open && menu_ready;
        b.quick_menu = quick_open && menu_ready;
        self.picker_motion.update(ui, &b, now);
        b.header_busy = ui.notice.is_some() || ui.chat.approval.is_some() || ui.chat.waiting;
        b.auto_approve = ui.auto_approve;
        b.badge_visible &= ui.provider_kind.supports_approvals();
        b.refreshing = ui.refreshing;
        // Anchor the new turn at a stable position. Leave a few lines of
        // previous context visible, even while the first words arrive.
        let row_h = scaled_row_h();
        let anchor = if ui.auto_scroll {
            self.latest.min((self.total - view).max(0.))
        } else {
            (self.latest - 3. * row_h).max(0.)
        };
        let overflow = (self.total - view).max(anchor);
        self.min_scroll = -(anchor / row_h).ceil() as isize;
        self.max_scroll = ((overflow - anchor).max(0.) / row_h).ceil() as isize;
        let effective_scroll =
            if ui.auto_scroll && !ui.chat.manual_scroll && (ui.chat.waiting || ui.chat.follow_tail)
            {
                self.max_scroll
            } else {
                ui.chat.scroll
            };
        let target_offset =
            (anchor.min(overflow) + effective_scroll as f32 * row_h).clamp(0., overflow);
        let scroll_spring = self.scroll_spring.get_or_insert_with(|| {
            crate::motion::Spring::settled(target_offset, crate::motion::SpringParams::SCROLL, now)
        });
        let scroll_offset_px = if ui.style.speed <= 0. || ui.chat.manual_scroll || self.total <= 0.
        {
            scroll_spring.snap(target_offset, now);
            None
        } else {
            scroll_spring.set_target(now, target_offset, ui.style.speed);
            let s_px = scroll_spring.at(now).clamp(0., overflow);
            if (s_px - target_offset).abs() > 0.25 {
                Some(s_px)
            } else {
                None
            }
        };
        let base_damage = if show == 0. {
            Damage::EMPTY
        } else {
            Damage::from_bounds(b)
        };
        let curr_damage = if entrance_dy == 0 || base_damage.is_empty() {
            base_damage
        } else {
            let y0 = (base_damage.y as i32 + entrance_dy)
                .min(base_damage.y as i32)
                .clamp(0, HEIGHT as i32) as u32;
            let y1 = ((base_damage.y + base_damage.h) as i32 + entrance_dy)
                .max((base_damage.y + base_damage.h) as i32)
                .clamp(0, HEIGHT as i32) as u32;
            Damage {
                x: base_damage.x,
                y: y0,
                w: base_damage.w,
                h: y1.saturating_sub(y0),
            }
        };
        let dirty = self.prev_damage.union(curr_damage);
        self.last_damage = dirty;
        self.prev_damage = curr_damage;
        // The shell fills its entire cached rectangle. Only shrinking or
        // hiding the panel can leave pixels outside that rectangle.
        if dirty != curr_damage {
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
        shell::draw(p, b, &ui.style, show, e, &mut self.shell_cache);
        let a =
            ((show - motion::SHOW_CONTENT_START) / (1. - motion::SHOW_CONTENT_START)).clamp(0., 1.);
        if !b.chrome_visible {
            shift_region_y(p, base_damage, entrance_dy);
            return b;
        }
        let (pip_x, pip_y) = b.header_center();
        self.pip.draw(p, ui, now, pip_x, pip_y, a);
        widgets::header(
            p,
            f,
            ui,
            &mut b,
            a,
            e,
            &mut self.header_cache,
            now,
            &self.controls,
        );
        if ui.picker.open {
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
                widgets::menu(
                    p,
                    f,
                    ui,
                    b,
                    a * motion::content_alpha(e),
                    &self.picker_motion,
                );
            }
            shift_region_y(p, base_damage, entrance_dy);
            return b;
        }
        if quick_open {
            if b.quick_menu {
                widgets::quick_picker(
                    p,
                    f,
                    ui,
                    &mut b,
                    a * motion::content_alpha(e),
                    &self.picker_motion,
                );
            }
            shift_region_y(p, base_damage, entrance_dy);
            return b;
        }
        let chat_alpha =
            a * motion::content_alpha(e) * ((b.w - (panel_w - 30.)) / 30.).clamp(0., 1.);
        if chat_alpha > 0. {
            self.transcript_visible = transcript::draw_grouped(
                p,
                f,
                ui,
                &mut b,
                chat_alpha,
                transcript::DrawContext {
                    history_groups: &self.history_blocks,
                    blocks: &self.blocks,
                    total: self.total,
                    latest: anchor,
                    revision: self.revision,
                    scroll: effective_scroll,
                    scroll_offset_px,
                    seconds: self.seconds,
                    phase: self.phase,
                    now,
                    cache: &mut self.transcript_cache,
                    copy_targets: &mut self.copy_targets,
                    link_targets: &mut self.link_targets,
                    steps_targets: &mut self.steps_targets,
                    anim_until: &mut self.transcript_anim_until,
                },
            );
            if self.transcript_visible {
                self.feedback.scrollbar(
                    p,
                    ui,
                    b,
                    chat_alpha,
                    (self.total, anchor, effective_scroll, scroll_offset_px),
                    now,
                );
            }
        }
        // New chat reset dissolve shimmer (#12) across vacated content lane.
        if ui.style.speed > 0.
            && self.blocks.is_empty()
            && self.history_blocks.is_empty()
            && let Some(t) = ui.motion.reset_pulse.progress(now)
            && chat_alpha > 0.
        {
            let fade = 1. - crate::motion::Ease::OutCubic.apply(t);
            let lane_y = TOP + tokens::HEADER_H + 2.;
            let lane_h = (b.h - b.field_h - 72.).max(0.);
            let x0 = b.x + tokens::SPACE_LG;
            let w0 = (b.w - 2. * tokens::SPACE_LG).max(0.);
            if w0 > 20. {
                let sweep_y = if lane_h > 8. {
                    lane_y + lane_h * (0.2 + 0.6 * t)
                } else {
                    lane_y - 1.
                };
                let band_h = if lane_h > 8. {
                    (lane_h * 0.45).clamp(6., 28.)
                } else {
                    3.
                };
                let shimmer = round(
                    x0,
                    sweep_y.min(TOP + b.h - b.field_h - 10.),
                    w0,
                    band_h,
                    band_h / 2.,
                );
                fill(p, &shimmer, &paint(ui.style.ink, chat_alpha * 0.08 * fade));
                if lane_h > 12. {
                    let wash = round(x0, lane_y, w0, lane_h, tokens::RADIUS_MD);
                    fill(p, &wash, &paint(ui.style.ink, chat_alpha * 0.03 * fade));
                }
            }
        }
        let chip_alpha = a * ((e - 0.55) / 0.33).clamp(0., 1.);
        widgets::attachment_chip(p, f, ui, &mut b, chip_alpha, now);
        if let Some(layout) = &self.approval_layout {
            widgets::approval(p, f, ui, &mut b, chat_alpha, layout, now);
        }
        b.composer_visible = e > motion::DRAFT_HANDOFF && b.w >= 300. && b.h > 96.;
        self.draft(p, f, ui, b, a, e, now);
        self.focus.draw(p, ui, b, now, a);
        self.feedback.overlay(p, f, ui, &mut b, chip_alpha);
        shift_region_y(p, base_damage, entrance_dy);
        b
    }
}

fn shift_region_y(p: &mut Pixmap, rect: Damage, dy: i32) {
    if dy == 0 || rect.is_empty() {
        return;
    }
    let rows = p.pixels_mut().as_chunks_mut::<{ WIDTH as usize }>().0;
    let x0 = rect.x as usize;
    let x1 = (rect.x + rect.w).min(WIDTH) as usize;
    let sy0 = rect.y as i32;
    let sy1 = (rect.y + rect.h).min(HEIGHT) as i32;
    let dst_y0 = (sy0 + dy).min(sy0).clamp(0, HEIGHT as i32);
    let dst_y1 = (sy1 + dy).max(sy1).clamp(0, HEIGHT as i32);
    if dy > 0 {
        for y in (dst_y0..dst_y1).rev() {
            let src_y = y - dy;
            if src_y >= sy0 && src_y < sy1 {
                let (above, below) = rows.split_at_mut(y as usize);
                below[0][x0..x1].copy_from_slice(&above[src_y as usize][x0..x1]);
            } else {
                rows[y as usize][x0..x1].fill(PremultipliedColorU8::TRANSPARENT);
            }
        }
    } else {
        for y in dst_y0..dst_y1 {
            let src_y = y - dy;
            if src_y >= sy0 && src_y < sy1 {
                let (above, below) = rows.split_at_mut(src_y as usize);
                above[y as usize][x0..x1].copy_from_slice(&below[0][x0..x1]);
            } else {
                rows[y as usize][x0..x1].fill(PremultipliedColorU8::TRANSPARENT);
            }
        }
    }
}

/// Convert one row at a time, skipping shared-memory writes for unchanged pixels.
/// The destination must contain the last submitted frame on entry.
pub fn bgra_rect(src: &[u8], dst: &mut [u8], rect: Damage) -> Damage {
    let mut changed = Damage::EMPTY;
    let mut line = [[0u8; 4]; WIDTH as usize];
    let line = &mut line[..rect.w as usize];
    for y in rect.y..rect.y + rect.h {
        let start = (y * WIDTH + rect.x) as usize * 4;
        let range = start..start + rect.w as usize * 4;
        for (s, d) in src[range.clone()]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(line.iter_mut())
        {
            let px = u32::from_le_bytes(*s);
            *d = ((px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16))
                .to_le_bytes();
        }
        let row = dst[range].as_chunks_mut::<4>().0;
        if row == line {
            continue;
        }
        let mut left = 0;
        let mut right = line.len();
        // Compare cache lines at a time. Over-reporting at most 15 pixels per
        // side is cheaper than scanning individual channels on wide updates.
        while left + 16 <= right && row[left..left + 16] == line[left..left + 16] {
            left += 16;
        }
        while left + 16 <= right && row[right - 16..right] == line[right - 16..right] {
            right -= 16;
        }
        row[left..right].copy_from_slice(&line[left..right]);
        changed = changed.union(Damage {
            x: rect.x + left as u32,
            y,
            w: (right - left) as u32,
            h: 1,
        });
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::tokens::FONT_COMPOSER;
    use super::*;
    use std::time::Duration;
    #[test]
    fn composer_reflows_unchanged_text_at_the_live_panel_width() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        let count = (390. / (f.advance('m') * FONT_COMPOSER / f.em)).floor() as usize;
        ui.insert(now, &"m".repeat(count));
        for (width, rows) in [(580., 1), (420., 2), (520., 1)] {
            ui.style.panel_width = width;
            let b = layout.draw(&mut canvas, &mut f, &ui, now);
            assert_eq!(layout.stops_rows, rows);
            assert_eq!(b.field_h, 44. + (rows - 1) as f32 * DRAFT_ROW_H);
            let start = b.x + 56.;
            let end = b.x + b.w - 66.;
            for ((_, x, _), ch) in layout.stops.iter().zip(ui.draft.text.chars()) {
                assert!(*x >= start && x + f.advance(ch) * FONT_COMPOSER / f.em <= end);
            }
            let (_, x, y) = layout.stops.last().copied().unwrap();
            assert!(x + 2. <= end);
            assert_eq!(layout.nearest(&ui.draft, x, y), ui.draft.cursor);
        }
    }

    #[test]
    fn open_picker_tracks_panel_width_and_column_hits() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        style.blue = [120, 192, 240];
        let mut ui = Ui::new(style, now);
        ui.set_expanded(now, true);
        ui.picker.groups = crate::models::parse(
            "gemini-helium-low Gemini Helium (Low)\ngemini-helium-high Gemini Helium (High)",
        );
        ui.picker.open = true;
        ui.picker.align();
        for width in [520., 420., 580.] {
            ui.style.panel_width = width;
            let b = layout.draw(&mut canvas, &mut f, &ui, now);
            let y = TOP + 87. + 17.;
            let divider = b.x + b.picker_divider();
            assert_eq!(b.hit(divider - 12., y), Hit::Family(0));
            assert_eq!(b.hit(divider + 12., y), Hit::Level(0));
            assert_eq!(b.hit(b.x + b.w - 40., TOP + 72.), Hit::Refresh);
            // The selected level's fill reaches the right inset on every panel size.
            let pixel = |x: f32| canvas.pixel(x as u32, y as u32).unwrap();
            assert_ne!(pixel(b.x + b.w - 20.), pixel(b.x + b.w - 14.));
            assert_ne!(pixel(divider - 14.), pixel(divider - 9.));
            assert_ne!(pixel(divider + 14.), pixel(divider + 9.));
        }
    }

    #[test]
    fn stale_layout_cannot_move_cursor_into_replacement_text() {
        let layout = Layout {
            stops_text: "ab\ncd".into(),
            stops: vec![(2, 20., 0.), (5, 20., DRAFT_ROW_H)],
            ..Default::default()
        };
        let mut d = Draft::default();
        d.insert("é");
        d.move_to(layout.vertical(&d, 1.), false);
        assert_eq!(d.cursor, 2);
        d.move_to(5, false);
        d.move_to(1, false);
        d.step(false, false);
        assert_eq!(d.cursor, 0);
        d.insert("e\u{301}");
        d.move_to(1, false);
        assert_eq!(d.cursor, 3);
    }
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
        assert_eq!(layout.copy_targets.len(), 1);
        assert_eq!(&*layout.copy_targets[0].text, ui.chat.answer);
        assert_eq!(b.hit(b.x + b.w - 34., TOP + b.h - 34.), Hit::Send);
        let (x, y) = b.details.unwrap();
        assert_eq!(b.hit(x, y), Hit::Details);
        assert!(
            !layout
                .blocks
                .iter()
                .flat_map(Block::row_texts)
                .any(|s| s.contains("--effort"))
        );
        ui.toggle_details();
        assert!(layout.draw(&mut p, &mut f, &ui, now).h > b.h);
        ui.insert(now, "Hi");
        ui.submitted(now);
        ui.answered("Hello!".into(), false);
        assert_eq!(ui.history.len(), 1);
        assert!(ui.history[0].error);
        layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(layout.copy_targets.len(), 2);
        assert_eq!(&*layout.copy_targets[1].text, "Hello!");
        ui.insert(now, "Next");
        ui.submitted(now);
        ui.answered("A long answer. ".repeat(180), false);
        let tall = layout.draw(&mut p, &mut f, &ui, now);
        assert!(tall.h > b.h && tall.h + TOP < HEIGHT as f32);
        assert!(layout.max_scroll > 0 && layout.min_scroll < 0);
        assert_eq!(ui.history.len(), 2);
    }
    #[test]
    fn approval_only_makes_the_decision_bar_opaque() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        style.opacity = 65;
        style.material = Some(crate::config::Material::Smoke);
        let mut ui = Ui::new(style, now);
        ui.insert(now, "check disk space");
        ui.submitted(now);
        let header_alpha = |p: &Pixmap| p.pixel(WIDTH / 2, TOP as u32 + 50).unwrap().alpha();
        layout.draw(&mut p, &mut f, &ui, now);
        let before = header_alpha(&p);
        assert!(before < 255);
        ui.set_approval_prompt("Run command".into(), "df -h".into(), None);
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(header_alpha(&p), before);
        let (x, y, _, h) = b.approve_rect.unwrap();
        assert_eq!(p.pixel(x as u32, (y + h / 2.) as u32).unwrap().alpha(), 255);
        assert!(b.approval_text_rect.is_none()); // single-line approval is non-expandable
        ui.chat.approval = None;
        layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(header_alpha(&p), before);
    }

    #[test]
    fn approval_bar_reserves_space_and_targets_buttons() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "check disk space");
        ui.submitted(now);
        ui.set_approval_prompt("Run command".into(), "df -h".into(), None);
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert!(b.h + TOP <= HEIGHT as f32);
        let (x, y, w, h) = b.approve_rect.unwrap();
        assert_eq!(b.hit(x + w / 2., y + h / 2.), Hit::Approve);
        let (x, y, w, h) = b.approve_always_rect.unwrap();
        assert_eq!(b.hit(x + w / 2., y + h / 2.), Hit::ApproveAlways);
        let (x, y, w, h) = b.deny_rect.unwrap();
        assert_eq!(b.hit(x + w / 2., y + h / 2.), Hit::Deny);
    }
    #[test]
    fn approval_bar_never_overlaps_header_while_expanding() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        // Isolate from host ryoku/shell.json motion.reduce setting.
        let style = Style::test_default();
        let mut ui = Ui::new(style, now);
        ui.insert(now, "check disk space");
        ui.submitted(now);
        ui.set_approval_prompt("Run command".into(), "df -h".into(), None);
        // Halfway through expand animation the approval bar must stay hidden instead of drawing over the header.
        let mid = layout.draw(&mut p, &mut f, &ui, now + Duration::from_millis(120));
        assert!(mid.approve_rect.is_none());
        assert!(mid.deny_rect.is_none());
        // Once settled, the bar sits cleanly below the header.
        let settled = layout.draw(&mut p, &mut f, &ui, now + Duration::from_millis(600));
        let (_, y, _, _) = settled.approve_rect.unwrap();
        assert!(y >= TOP + 58.);
    }
    #[test]
    fn long_approval_detail_expands_and_keeps_rects_valid() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "inspect files");
        ui.submitted(now);
        ui.set_approval_prompt(
            "Run command".into(),
            format!("echo {}", "payload ".repeat(25)),
            Some(120),
        );
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert!(b.approval_h > 42.);
        assert!(b.h + TOP <= HEIGHT as f32);
        let (tx, ty, tw, th) = b.approval_text_rect.unwrap();
        assert_eq!(b.hit(tx + tw / 2., ty + th / 2.), Hit::ApprovalDetail);
        ui.approval_expanded = true;
        let expanded = layout.draw(&mut p, &mut f, &ui, now);
        assert!(expanded.approval_h > b.approval_h);
        assert!(expanded.h + TOP <= HEIGHT as f32);
        for (rect, hit) in [
            (expanded.approve_rect.unwrap(), Hit::Approve),
            (expanded.approve_always_rect.unwrap(), Hit::ApproveAlways),
            (expanded.deny_rect.unwrap(), Hit::Deny),
        ] {
            assert_eq!(
                expanded.hit(rect.0 + rect.2 / 2., rect.1 + rect.3 / 2.),
                hit
            );
        }
    }
    #[test]
    fn label_kind_tab_draws_no_ink_and_matches_four_spaces() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let brush = paint([255, 255, 255], 1.);
        let mut p_tab = Pixmap::new(WIDTH, HEIGHT).unwrap();
        label_kind(
            &mut p_tab,
            &mut f,
            "\t",
            (10., 30.),
            FONT_BODY,
            FaceKind::Regular,
            &brush,
        );
        assert!(p_tab.pixels().iter().all(|px| px.alpha() == 0));

        let mut p_a = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut p_b = Pixmap::new(WIDTH, HEIGHT).unwrap();
        label_kind(
            &mut p_a,
            &mut f,
            "a\tb",
            (10., 30.),
            FONT_BODY,
            FaceKind::Mono,
            &brush,
        );
        label_kind(
            &mut p_b,
            &mut f,
            "a    b",
            (10., 30.),
            FONT_BODY,
            FaceKind::Mono,
            &brush,
        );
        assert_eq!(p_a.data(), p_b.data());
    }
    #[test]
    fn blink_matches_full_raster_and_only_updates_the_caret() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut reference = p.clone();
        let mut layout = Layout::default();
        let mut full = Layout::default();
        let now = Instant::now();
        let mut ui = Ui::new(Style::load(), now);
        ui.style.speed = 1.;
        ui.insert(now, "multi-line\ntext");
        let t = now + Duration::from_secs(1);
        layout.draw(&mut p, &mut f, &ui, t);
        for visible in [false, true, false, true] {
            ui.caret_on = visible;
            assert!(layout.blink(&mut p, visible));
            assert_eq!(layout.last_damage.w * layout.last_damage.h, 42);
            full.draw(&mut reference, &mut f, &ui, t);
            assert!(p.data() == reference.data());
        }
    }

    #[test]
    fn throttled_stream_uses_a_measurement_deadline() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut ui = Ui::new(Style::load(), now);
        ui.insert(now, "test");
        ui.submitted(now);
        layout.measure(&mut f, &ui, now);
        ui.chat.answer = "stream ".repeat(400);
        ui.revision += 1;
        layout.measure(&mut f, &ui, now);
        assert!(layout.needs_measure(&ui));
        assert!(layout.measure_blocked(&ui));
        assert_eq!(layout.measure_due_at(), Some(now + tokens::STREAM_THROTTLE));
        layout.measure(&mut f, &ui, now + Duration::from_millis(51));
        assert!(!layout.needs_measure(&ui));
    }
    #[test]
    fn hidden_transcript_has_no_targets() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "test");
        ui.submitted(now);
        ui.answered(
            "[link](https://example.com)\n\n~~~\ncode\n~~~".into(),
            false,
        );
        layout.draw(&mut p, &mut f, &ui, now);
        assert!(!layout.link_targets.is_empty());
        assert_eq!(layout.copy_targets.len(), 2);
        assert_eq!(&*layout.copy_targets[1].text, ui.chat.answer);
        ui.set_expanded(now, false);
        layout.draw(&mut p, &mut f, &ui, now);
        assert!(layout.link_targets.is_empty() && layout.copy_targets.is_empty());
    }
    #[test]
    fn wrap_preserves_indent_and_explanation_is_generic() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let (rows, _) = wrap(&mut f, "    indented\nline", 456.);
        assert_eq!(rows[0], "    indented");
        assert_eq!(rows[1], "line");
        let (_, w) = fitted_weight(
            &mut f,
            "A very long model name indeed",
            15.5,
            Weight::Bold,
            90.,
        );
        assert!(w <= 90.01);
        assert_eq!(
            explanation("unsupported model"),
            "Selected model is unavailable"
        );
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut style = Style::load();
        style.contrast = true;
        let mut cache = None;
        shell::draw(&mut p, Bounds::new(1., 1.), &style, 1., 1., &mut cache);
    }

    #[test]
    fn hides_tool_activity_and_respects_panel_width() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        style.panel_width = 420.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "hello");
        ui.submitted(now);
        ui.tool = true;
        ui.show_tool_activity = true;
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(b.w, 420.);
        assert!(
            layout
                .blocks
                .iter()
                .flat_map(Block::row_texts)
                .any(|s| s == "Using tools")
        );
        ui.show_tool_activity = false;
        layout.draw(&mut p, &mut f, &ui, now);
        assert!(
            layout
                .blocks
                .iter()
                .flat_map(Block::row_texts)
                .any(|s| s == "Thinking")
        );
        assert!(
            !layout
                .blocks
                .iter()
                .flat_map(Block::row_texts)
                .any(|s| s == "Using tools")
        );
    }
    #[test]
    fn header_is_busy_while_waiting_for_response() {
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
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert!(b.header_busy);
        assert_ne!(b.hit(b.x + 25., TOP + 30.), Hit::Model);
        assert_ne!(b.hit(b.x + 80., TOP + 30.), Hit::Model);
    }

    #[test]
    fn auto_scroll_follows_streaming_tail_unless_manually_scrolled() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.auto_scroll = true;
        ui.insert(now, "stream");
        ui.submitted(now);
        ui.chat.answer = "Line of streaming text.\n".repeat(30);
        ui.revision += 1;
        layout.draw(&mut p, &mut f, &ui, now);
        assert!(layout.max_scroll > 0);
        let mut tail_px = Pixmap::new(WIDTH, HEIGHT).unwrap();
        layout.draw(&mut tail_px, &mut f, &ui, now);

        ui.chat.manual_scroll = true;
        ui.chat.follow_tail = false;
        ui.chat.scroll = 0;
        let mut top_px = Pixmap::new(WIDTH, HEIGHT).unwrap();
        layout.draw(&mut top_px, &mut f, &ui, now);
        assert_ne!(tail_px.data(), top_px.data());
    }

    #[test]
    fn wcag_contrast_passes_for_opaque_themes_and_buttons() {
        use crate::config::{Appearance, Material};
        use crate::ui::{contrast_ratio, ensure_contrast};
        let cases = [
            (Material::Smoke, false),
            (Material::Solid, false),
            (Material::Frost, false),
            (Material::Frost, true),
            (Material::Opal, false),
            (Material::Opal, true),
        ];
        for (material, high_contrast) in cases {
            let prefs = Appearance {
                material,
                opacity: 100,
                high_contrast,
                ..Default::default()
            };
            let s = Style::test_default().with_appearance(&prefs);
            // Primary ink and ALPHA_DIM secondary text on surface
            assert!(
                contrast_ratio(s.ink, s.surface) >= 4.5,
                "{material:?} hc={high_contrast} ink"
            );
            let dim_fg = mix(s.surface, s.ink, tokens::ALPHA_DIM);
            assert!(
                contrast_ratio(dim_fg, s.surface) >= 4.5,
                "{material:?} hc={high_contrast} dim={}",
                contrast_ratio(dim_fg, s.surface)
            );
            // Approval Always allow foreground at full alpha
            let pill_bg = mix(s.surface, s.ink, 0.085);
            for tint in [
                mix(pill_bg, s.ink, tokens::ALPHA_HOVER),
                mix(pill_bg, s.blue, tokens::ALPHA_PRESSED),
                mix(pill_bg, s.blue, 0.28),
            ] {
                let fg = ensure_contrast(s.blue, tint, s.ink, 4.5);
                assert!(
                    contrast_ratio(fg, tint) >= 4.5,
                    "{material:?} hc={high_contrast} always={}",
                    contrast_ratio(fg, tint)
                );
            }
            // Allow button rest, hover, and pressed
            for (hot, mix_amt) in [(false, 0.), (true, 0.14), (true, 0.24)] {
                let (bg, fg) = widgets::accent_button(s.blue, hot, mix_amt);
                assert!(
                    contrast_ratio(fg, bg) >= 4.5,
                    "{material:?} hc={high_contrast} allow hot={hot}"
                );
            }
            // Warning marker at full alpha on pill background
            assert!(
                contrast_ratio(s.warning(), pill_bg) >= 4.5,
                "{material:?} hc={high_contrast} warn={}",
                contrast_ratio(s.warning(), pill_bg)
            );
        }
    }

    #[test]
    fn inline_code_stays_within_max_width_and_short_approval_not_clickable() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let spans = vec![crate::format::StyledSpan {
            text: "one two three four five six seven eight nine ten".into(),
            style: crate::format::SpanStyle::Code,
            url: None,
        }];
        let max_w = 180.;
        let (rows, _, _, _, _) = blocks::styled_rows(&mut f, &spans, max_w, 256);
        for row in &rows {
            for piece in row {
                assert!(
                    piece.x + piece.w + tokens::CODE_PAD <= max_w + 0.5,
                    "inline code overflow: {} + {} + {} > {max_w}",
                    piece.x,
                    piece.w,
                    tokens::CODE_PAD
                );
            }
        }
        // Short single-line approval must not expose Hit::ApprovalDetail.
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "hi");
        ui.submitted(now);
        ui.set_approval_prompt("Run command".into(), "ls".into(), None);
        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(b.approval_pages, 0);
        assert!(b.approval_text_rect.is_none());
    }
    #[test]
    fn wrap_bounded_scales_with_font_scale() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let text = "The quick brown fox jumps over the lazy dog";
        let (rows_1x, w_1x, _) = with_font_scale(1.0, || wrap_bounded(&mut f, text, 600., 8));
        let (rows_big, w_big, _) = with_font_scale(1.25, || wrap_bounded(&mut f, text, 600., 8));
        assert_eq!(rows_1x.len(), 1);
        assert_eq!(rows_big.len(), 1);
        assert!(
            w_big > w_1x,
            "expected scaled width > unscaled width: {w_big} vs {w_1x}"
        );
    }

    #[test]
    fn expanded_approval_stays_visible_with_low_max_height_and_multiline_draft() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.max_height = 160.;
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "line one\nline two\nline three");
        ui.set_approval_prompt(
            "Run command".into(),
            "step1\nstep2\nstep3\nstep4\nstep5\nstep6\nstep7".into(),
            None,
        );
        ui.approval_expanded = true;

        let b = layout.draw(&mut p, &mut f, &ui, now);
        assert!(b.approval_id.is_some());
        assert!(b.approval_pages > 0);
        assert!(b.approval_text_rect.is_some());
        assert!(b.h + TOP <= HEIGHT as f32);

        let approve = b.approve_rect.expect("approve button must stay visible");
        let deny = b.deny_rect.expect("deny button must stay visible");
        assert_eq!(
            b.hit(approve.0 + approve.2 / 2., approve.1 + approve.3 / 2.),
            Hit::Approve
        );
        assert_eq!(b.hit(deny.0 + deny.2 / 2., deny.1 + deny.3 / 2.), Hit::Deny);
    }
}
