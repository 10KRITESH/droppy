mod orb;
mod shell;
mod transcript;
mod widgets;

use crate::{
    font::{FaceKind, Font},
    ui::*,
};
use std::time::{Duration, Instant};
use tiny_skia::*;

use transcript::{Block, Kind, TranscriptCache, build_doc_blocks, build_plain_block};
pub use transcript::{CopyTarget, LinkTarget};

pub type Rgb = [u8; 3];

#[inline]
pub fn mix(a: Rgb, b: Rgb, f: f32) -> Rgb {
    let f = f.clamp(0., 1.);
    std::array::from_fn(|i| (a[i] as f32 * (1. - f) + b[i] as f32 * f + 0.5) as u8)
}

#[inline]
pub fn lerp_u8(a: u8, b: u8, w: u8) -> u8 {
    let w = w as u32;
    ((a as u32 * (255 - w) + b as u32 * w + 127) / 255) as u8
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

#[inline]
pub fn blit_glyph(
    p: &mut Pixmap,
    bm: &crate::font::GlyphBitmap,
    x: i32,
    y: i32,
    rgb: Rgb,
    src_a: u32,
) {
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

pub fn label(p: &mut Pixmap, f: &mut Font, text: &str, x: f32, y: f32, size: f32, brush: &Paint) {
    let kind = if size < 0. {
        FaceKind::Bold
    } else {
        FaceKind::Regular
    };
    label_kind(p, f, text, (x, y), size.abs(), kind, brush);
}

pub fn label_kind(
    p: &mut Pixmap,
    f: &mut Font,
    text: &str,
    (mut x, y): (f32, f32),
    size: f32,
    kind: FaceKind,
    brush: &Paint,
) {
    let (rgb, src_a) = paint_color(brush);
    if src_a == 0 {
        return;
    }
    let scale = size / f.em;
    let iy = y.round() as i32;
    for c in text.chars() {
        let mut ix = x.floor() as i32;
        let mut sub = ((x - ix as f32) * 4.).round() as u8;
        if sub == 4 {
            ix += 1;
            sub = 0;
        }
        let bm = f.bitmap(c, size, sub, kind);
        if bm.w > 0 {
            blit_glyph(p, bm, ix, iy, rgb, src_a);
        }
        x += scale * bm.advance;
    }
}

pub fn fitted(f: &mut Font, text: &str, size: f32, limit: f32) -> (String, f32) {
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

pub fn wrap(f: &mut Font, text: &str, width: f32) -> (Vec<String>, f32) {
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
    pub copy_targets: Vec<CopyTarget>,
    pub link_targets: Vec<LinkTarget>,
    prev_damage: Damage,
    shell_cache: Option<shell::ShellCache>,
    orb_cache: Option<orb::OrbCache>,
    header_cache: Option<widgets::HeaderCache>,
    transcript_cache: Option<TranscriptCache>,
    last_stream_format: Option<Instant>,
    history_seqs: Vec<u64>,
    history_blocks: Vec<Vec<Block>>,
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
            copy_targets: Vec::new(),
            link_targets: Vec::new(),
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
    fn measure(&mut self, f: &mut Font, ui: &Ui, now: Instant) {
        if self.revision == ui.revision {
            return;
        }
        let c = &ui.chat;
        if c.waiting
            && c.answer.len() > 2048
            && self.history_revision == Some(ui.turn)
            && self
                .last_stream_format
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(50))
        {
            return;
        }
        self.revision = ui.revision;
        self.last_stream_format = Some(now);
        if self.history_revision != Some(ui.turn) {
            let mut new_seqs = Vec::with_capacity(ui.history.len());
            let mut new_groups = Vec::with_capacity(ui.history.len());
            let mut prev_groups: Vec<Option<Vec<Block>>> = std::mem::take(&mut self.history_blocks)
                .into_iter()
                .map(Some)
                .collect();
            let mut prev_seqs = std::mem::take(&mut self.history_seqs);
            let mut total = 0_f32;
            for past in &ui.history {
                new_seqs.push(past.seq);
                if let Some(idx) = prev_seqs.iter().position(|&s| s == past.seq)
                    && let Some(mut group) = prev_groups[idx].take()
                {
                    prev_seqs[idx] = u64::MAX;
                    for blk in &mut group {
                        if !new_groups.is_empty() || blk.kind != Kind::Question {
                            total += if blk.kind == Kind::Question { 14. } else { 10. };
                        }
                        blk.top = total;
                        total += blk.height();
                    }
                    new_groups.push(group);
                } else {
                    let mut group = Vec::new();
                    if !new_groups.is_empty() {
                        total += 14.;
                    }
                    let q = build_plain_block(f, Kind::Question, &past.question, total);
                    total += q.height();
                    group.push(q);
                    total += 14.;
                    let (ans_blocks, next_top) = build_doc_blocks(f, &past.answer, total);
                    total = next_top;
                    group.extend(ans_blocks);
                    new_groups.push(group);
                }
            }
            self.history_seqs = new_seqs;
            self.history_blocks = new_groups;
            self.blocks.clear();
            self.total = total;
            self.latest = if self.history_blocks.is_empty() {
                0.
            } else {
                total + 14.
            };
            if !self.history_blocks.is_empty() {
                self.total += 14.;
            }
            let q = build_plain_block(f, Kind::Question, &c.question, self.total);
            self.total += q.height();
            self.blocks.push(q);
            self.history_revision = Some(ui.turn);
        }

        self.blocks.truncate(1);
        self.total = self.blocks[0].top + self.blocks[0].height();
        if c.waiting && c.answer.is_empty() {
            self.total += 14.;
            let blk = build_plain_block(
                f,
                Kind::Waiting,
                if ui.tool { "Using tools" } else { "Thinking" },
                self.total,
            );
            self.total += blk.height();
            self.blocks.push(blk);
        } else if c.error {
            self.total += 14.;
            let err_blk = build_plain_block(f, Kind::Error, explanation(&c.answer), self.total);
            self.total += err_blk.height();
            self.blocks.push(err_blk);
            if ui.details {
                self.total += 14.;
                let det = build_plain_block(f, Kind::Details, &c.answer, self.total);
                self.total += det.height();
                self.blocks.push(det);
            }
        } else {
            self.total += 14.;
            let (ans_blocks, next_top) = build_doc_blocks(f, &c.answer, self.total);
            self.total = next_top;
            self.blocks.extend(ans_blocks);
        }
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
            widgets::send(p, ui, b, alpha);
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
            let bm = f.bitmap(ch, 16., sub, FaceKind::Regular);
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
        if d.range().is_empty() && ui.caret_on {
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
        let chip_h = if !ui.picker.open && ui.attachment.visible() {
            34.
        } else {
            0.
        };
        let capacity = (216. - chip_h - (rows - 1) as f32 * ROW).max(40.);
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
        b.chip_h = chip_h;
        if !ui.picker.open {
            b.field_h = 44. + (rows - 1) as f32 * ROW;
        }
        b.h += ((resize.at(now) * 232. + b.field_h - 44. + chip_h).min(232.) * show * e).round();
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
        shell::draw(p, b, &ui.style, show, e, &mut self.shell_cache);
        let a = ((show - 0.71) / 0.29).clamp(0., 1.);
        if a == 0. || b.w < 300. {
            return b;
        }
        orb::draw(
            p,
            b.x as i32 + 30,
            TOP as i32 + 30,
            1. - show + e + 0.32 * self.phase.sin(),
            &ui.style,
            a,
            &mut self.orb_cache,
        );
        widgets::header(p, f, ui, b, a, e, &mut self.header_cache);
        if ui.picker.open {
            if e > 0.85 && b.w >= 500. && b.h >= 127. {
                widgets::menu(p, f, ui, b, a * ((e - 0.85) / 0.15).min(1.));
            }
            return b;
        }
        let chat_alpha = a * ((e - 0.85) / 0.15).clamp(0., 1.) * ((b.w - 490.) / 30.).clamp(0., 1.);
        if chat_alpha > 0. {
            transcript::draw_grouped(
                p,
                f,
                ui,
                &mut b,
                chat_alpha,
                transcript::DrawContext {
                    history_groups: &self.history_blocks,
                    blocks: &self.blocks,
                    total: self.total,
                    latest: self.latest,
                    revision: self.revision,
                    seconds: self.seconds,
                    phase: self.phase,
                    cache: &mut self.transcript_cache,
                    copy_targets: &mut self.copy_targets,
                    link_targets: &mut self.link_targets,
                },
            );
        }
        let chip_alpha = a * ((e - 0.55) / 0.33).clamp(0., 1.);
        widgets::attachment_chip(p, f, ui, &mut b, chip_alpha);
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
                .flat_map(Block::row_texts)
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
        shell::draw(&mut p, Bounds::new(1., 1.), &style, 1., 1., &mut cache);
    }
}
