mod blocks;
mod draft;
mod measure;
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

use blocks::{Block, Kind, build_doc_blocks_with_width, build_plain_block_with_width};
use transcript::TranscriptCache;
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
        if c == '\t' {
            x += scale * f.advance_kind('\t', kind);
            continue;
        }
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

#[cfg(test)]
pub fn wrap(f: &mut Font, text: &str, width: f32) -> (Vec<String>, f32) {
    let (rows, longest, _) = wrap_bounded(f, text, width, usize::MAX);
    (rows, longest)
}

pub fn wrap_bounded(
    f: &mut Font,
    text: &str,
    width: f32,
    max_rows: usize,
) -> (Vec<String>, f32, bool) {
    if max_rows == 0 {
        return (Vec::new(), 0., !text.is_empty());
    }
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
                flush(&mut row, &mut rows, &mut longest, &mut used, &mut ink_used);
                if rows.len() >= max_rows {
                    return (rows, longest.ceil(), true);
                }
            }
            for ch in word.chars() {
                let w = f.advance(ch) * scale;
                if used + w > width && !row.is_empty() {
                    flush(&mut row, &mut rows, &mut longest, &mut used, &mut ink_used);
                    if rows.len() >= max_rows {
                        return (rows, longest.ceil(), true);
                    }
                }
                used += w;
                if ch != ' ' {
                    ink_used = used;
                }
                row.push(ch);
            }
        }
        flush(&mut row, &mut rows, &mut longest, &mut used, &mut ink_used);
        if rows.len() >= max_rows {
            return (rows, longest.ceil(), paras.peek().is_some());
        }
    }
    (rows, longest.ceil(), false)
}

fn explanation(text: &str) -> &'static str {
    let msg = text.to_lowercase();
    if msg.contains("model selection") || msg.contains("unsupported model") {
        "Selected model is unavailable"
    } else if msg.contains("quota") || msg.contains("rate limit") {
        "Provider usage limit reached"
    } else if msg.contains("login") || msg.contains("unauthenticated") {
        "Sign in to the provider to continue"
    } else if msg.contains("timeout") || msg.contains("timed out") {
        "The request timed out"
    } else if msg.contains("connect") || msg.contains("offline") {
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
    prev_damage: Damage,
    shell_cache: Option<shell::ShellCache>,
    pip: Pixmap,
    orb_cache: Option<orb::OrbCache>,
    header_cache: Option<widgets::HeaderCache>,
    approval_layout: Option<widgets::ApprovalLayout>,
    transcript_cache: Option<TranscriptCache>,
    last_stream_format: Option<Instant>,
    history_seqs: Vec<u64>,
    history_blocks: Vec<Vec<Block>>,
    revision: u64,
    measured_panel_width: u16,
    history_revision: Option<u64>,
    blocks: Vec<Block>,
    total: f32,
    latest: f32,
    stops_text: String,
    stops_width: f32,
    stops_base: Vec<(usize, f32, f32)>,
    stops_rows: usize,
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
            prev_damage: Damage::FULL,
            shell_cache: None,
            pip: Pixmap::decode_png(include_bytes!("../../assets/droppy-44.png"))
                .expect("valid embedded droppy icon"),
            orb_cache: None,
            header_cache: None,
            approval_layout: None,
            transcript_cache: None,
            last_stream_format: None,
            history_seqs: Vec::new(),
            history_blocks: Vec::new(),
            revision: 0,
            measured_panel_width: 0,
            history_revision: None,
            blocks: Vec::new(),
            total: 0.,
            latest: 0.,
            stops_text: String::new(),
            stops_width: 0.,
            stops_base: Vec::new(),
            stops_rows: 1,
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
    pub fn nearest(&self, draft: &Draft, x: f32, y: f32) -> usize {
        if draft.text != self.stops_text {
            return draft.cursor;
        }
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
        self.stops
            .iter()
            .find(|s| s.0 == at)
            .map_or(at, |s| self.nearest(draft, s.1, s.2 + direction * ROW))
    }
    pub fn needs_measure(&self, ui: &Ui) -> bool {
        self.revision != ui.revision
            || self.measured_panel_width != ui.style.panel_width.clamp(420., 580.).round() as u16
    }
    pub fn draw(&mut self, p: &mut Pixmap, f: &mut Font, ui: &Ui, now: Instant) -> Bounds {
        self.copy_targets.clear();
        self.link_targets.clear();
        let since = *self.since.get_or_insert(now);
        self.phase = if ui.chat.waiting && ui.style.speed > 0. {
            (now.duration_since(since).as_secs_f64() * 5. % std::f64::consts::TAU) as f32
        } else {
            0.
        };
        let show = ui.show.at(now);
        let e = ui.expand.at(now);
        self.seconds = ui
            .started
            .map_or(0, |start| now.saturating_duration_since(start).as_secs());
        self.measure(f, ui, now);
        let panel_w = ui.style.panel_width.clamp(420., 580.).round();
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
            && !ui.quick_prompts.is_empty()
            && ui.chat.approval.is_none();
        let chip_h = if !ui.picker.open && !quick_open && ui.attachment.visible() {
            42.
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
                .unwrap()
                .height(ui.approval_expanded)
        } else {
            self.approval_layout = None;
            0.
        };
        let capacity = (216. - chip_h - approval_h - (rows - 1) as f32 * ROW).max(40.);
        let view = self.total.min(capacity);
        let extra = if ui.picker.open {
            let count = ui
                .picker
                .groups
                .get(ui.picker.family)
                .map_or(1, |g| g.len().max(ui.picker.groups.len()))
                .clamp(1, crate::models::VISIBLE);
            36. * count as f32 - 11.
        } else if quick_open {
            let count = ui.quick_prompts.len().clamp(1, QUICK_VISIBLE);
            (36. * count as f32 + 6.).min(232.)
        } else if view > 0. {
            view + 16.
        } else {
            0.
        };
        let resize = self.resize.get_or_insert_with(|| Motion::zero(now));
        resize.go(now, extra / 232., 375. * ui.style.speed);
        let mut b = Bounds::with_panel_width(show, e, panel_w);
        b.chip_h = chip_h;
        b.approval_h = approval_h;
        if !ui.picker.open && !quick_open {
            b.field_h = 44. + (rows - 1) as f32 * ROW;
        }
        let min_extra = b.field_h - 44. + chip_h + approval_h;
        let max_transcript_extra = (232. - min_extra).max(0.);
        let transcript_extra = (resize.at(now) * 232.).min(max_transcript_extra);
        b.h += ((transcript_extra + min_extra).min(232.) * show * e).round();
        b.menu = ui.picker.open;
        b.quick_menu = quick_open;
        b.header_busy = ui.notice.is_some() || ui.chat.approval.is_some() || ui.chat.waiting;
        b.auto_approve = ui.auto_approve;
        b.badge_visible &= ui.provider_kind.supports_approvals();
        b.refreshing = ui.refreshing;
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
        let effective_scroll =
            if ui.auto_scroll && !ui.chat.manual_scroll && (ui.chat.waiting || ui.chat.follow_tail)
            {
                self.max_scroll
            } else {
                ui.chat.scroll
            };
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
        let x = b.x as i32 + 30;
        let y = TOP as i32 + 30;
        if ui.chat.waiting {
            orb::draw(
                p,
                x,
                y,
                1. - show + e + 0.32 * self.phase.sin(),
                &ui.style,
                a,
                &mut self.orb_cache,
            );
        } else {
            p.draw_pixmap(
                x - self.pip.width() as i32 / 2,
                y - self.pip.height() as i32 / 2,
                self.pip.as_ref(),
                &PixmapPaint {
                    opacity: a,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
        widgets::header(p, f, ui, &mut b, a, e, &mut self.header_cache);
        if ui.picker.open {
            if e > 0.85 && b.w >= 380. && b.h >= 127. {
                widgets::menu(p, f, ui, b, a * ((e - 0.85) / 0.15).min(1.));
            }
            return b;
        }
        if quick_open {
            if e > 0.85 && b.w >= 380. && b.h >= 127. {
                widgets::quick_picker(p, f, ui, &mut b, a * ((e - 0.85) / 0.15).min(1.));
            }
            return b;
        }
        let chat_alpha =
            a * ((e - 0.85) / 0.15).clamp(0., 1.) * ((b.w - (panel_w - 30.)) / 30.).clamp(0., 1.);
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
                    scroll: effective_scroll,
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
        if let Some(layout) = &self.approval_layout {
            widgets::approval(p, f, ui, &mut b, chat_alpha, layout);
        }
        self.draft(p, f, ui, b, a, e);
        b
    }
}

pub fn bgra_rect(src: &[u8], dst: &mut [u8], rect: Damage) {
    if rect.is_empty() {
        return;
    }
    let stride = WIDTH as usize * 4;
    let x0 = rect.x as usize * 4;
    let x1 = (rect.x + rect.w) as usize * 4;
    for y in rect.y as usize..(rect.y + rect.h) as usize {
        let row = y * stride;
        for (s, d) in src[row + x0..row + x1]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst[row + x0..row + x1].as_chunks_mut::<4>().0)
        {
            let px = u32::from_ne_bytes(*s);
            *d = ((px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16))
                .to_ne_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let count = (390. / (f.advance('m') * 16. / f.em)).floor() as usize;
        ui.insert(now, &"m".repeat(count));
        for (width, rows) in [(580., 1), (420., 2), (520., 1)] {
            ui.style.panel_width = width;
            let b = layout.draw(&mut canvas, &mut f, &ui, now);
            assert_eq!(layout.stops_rows, rows);
            assert_eq!(b.field_h, 44. + (rows - 1) as f32 * ROW);
            let start = b.x + 56.;
            let end = b.x + b.w - 66.;
            for ((_, x, _), ch) in layout.stops.iter().zip(ui.draft.text.chars()) {
                assert!(*x >= start && x + f.advance(ch) * 16. / f.em <= end);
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
            stops: vec![(2, 20., 0.), (5, 20., ROW)],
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
        assert!(ui.history.is_empty());
        layout.draw(&mut p, &mut f, &ui, now);
        assert_eq!(&*layout.copy_targets[0].text, "Hello!");
        ui.insert(now, "Next");
        ui.submitted(now);
        ui.answered("A long answer. ".repeat(180), false);
        let tall = layout.draw(&mut p, &mut f, &ui, now);
        assert!(tall.h > b.h && tall.h + TOP < HEIGHT as f32);
        assert!(layout.max_scroll > 0 && layout.min_scroll < 0);
        assert_eq!(ui.history.len(), 1);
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
        let (x, y, _, h) = b.approval_text_rect.unwrap();
        assert_eq!(p.pixel(x as u32, (y + h / 2.) as u32).unwrap().alpha(), 255);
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
        let style = Style::load();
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
            15.,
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
            15.,
            FaceKind::Mono,
            &brush,
        );
        label_kind(
            &mut p_b,
            &mut f,
            "a    b",
            (10., 30.),
            15.,
            FaceKind::Mono,
            &brush,
        );
        assert_eq!(p_a.data(), p_b.data());
    }
    #[test]
    fn throttled_stream_requests_another_frame() {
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
}
