use super::{
    Damage, Rgb, fill, format_secs, label, label_kind, mix, paint, rect, round, wrap_bounded,
};
use crate::{
    font::{FaceKind, Font},
    format::{DocBlock, SpanStyle, StyledSpan},
    ui::{Bounds, HEIGHT, Hit, TOP, Ui, WIDTH},
};
use std::sync::Arc;
use tiny_skia::{PathBuilder, Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Question,
    Answer,
    CodeBlock,
    Waiting,
    Error,
    Details,
}

#[derive(Clone)]
pub struct SpanPiece {
    pub text: String,
    pub style: SpanStyle,
    pub url: Option<Arc<str>>,
    pub x: f32,
    pub w: f32,
}

pub struct Block {
    pub kind: Kind,
    pub rows: Vec<Vec<SpanPiece>>,
    code_lines: Vec<std::ops::Range<usize>>,
    pub raw_code: Option<Arc<str>>,
    pub width: f32,
    pub top: f32,
}

impl Block {
    pub fn height(&self) -> f32 {
        match self.kind {
            Kind::Question => self.rows.len() as f32 * 21. + 12.,
            Kind::CodeBlock => self.code_lines.len() as f32 * 19. + 30.,
            _ => self.rows.len() as f32 * 21.,
        }
    }
    #[cfg(test)]
    pub fn row_texts(&self) -> impl Iterator<Item = String> + '_ {
        self.rows
            .iter()
            .map(|pieces| pieces.iter().map(|p| p.text.as_str()).collect())
    }
}

#[derive(Clone)]
pub struct CopyTarget {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub code: Arc<str>,
}

#[derive(Clone)]
pub struct LinkTarget {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub url: Arc<str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TranscriptKey {
    revision: u64,
    turn: u64,
    scroll: isize,
    bx: u32,
    bh: u32,
    field_h: u32,
    chip_h: u32,
    alpha_q: u8,
    waiting: bool,
    details: bool,
    hover_details: bool,
    hover_copy: Option<usize>,
    hover_link: Option<usize>,
    copied_idx: Option<usize>,
    waiting_tick: (u64, i32),
    surface: Rgb,
    ink: Rgb,
    blue: Rgb,
}

pub struct TranscriptCache {
    key: TranscriptKey,
    rect: Damage,
    details: Option<(f32, f32)>,
    copy_targets: Vec<CopyTarget>,
    link_targets: Vec<LinkTarget>,
    pixels: Vec<PremultipliedColorU8>,
}

fn plain_rows(
    f: &mut Font,
    text: &str,
    max_w: f32,
    max_rows: usize,
) -> (Vec<Vec<SpanPiece>>, f32, bool) {
    let (lines, width, truncated) = wrap_bounded(f, text, max_w, max_rows);
    let rows = lines
        .into_iter()
        .map(|s| {
            vec![SpanPiece {
                text: s,
                style: SpanStyle::Normal,
                url: None,
                x: 0.,
                w: 0.,
            }]
        })
        .collect();
    (rows, width, truncated)
}

// Keep one shared code string. Only visible byte ranges need painting.
fn code_rows(
    f: &mut Font,
    code: &str,
    max_w: f32,
    max_rows: usize,
) -> (Vec<std::ops::Range<usize>>, bool) {
    if max_rows == 0 {
        return (Vec::new(), true);
    }
    let scale = 13.5 / f.em;
    let mut rows = Vec::new();
    let mut start = 0;
    let mut used = 0.;
    for (i, ch) in code.char_indices() {
        if ch == '\n' {
            rows.push(start..i);
            if rows.len() >= max_rows {
                return (rows, i + 1 < code.len());
            }
            start = i + 1;
            used = 0.;
            continue;
        }
        let w = f.advance_kind(ch, FaceKind::Mono) * scale;
        if used + w > max_w && start < i {
            rows.push(start..i);
            if rows.len() >= max_rows {
                return (rows, true);
            }
            start = i;
            used = 0.;
        }
        used += w;
    }
    if start < code.len() || rows.is_empty() {
        rows.push(start..code.len());
    }
    (rows, false)
}

fn span_face(style: SpanStyle) -> (FaceKind, f32) {
    match style {
        SpanStyle::Bold => (FaceKind::Bold, 15.),
        SpanStyle::Code => (FaceKind::Mono, 13.5),
        SpanStyle::Normal | SpanStyle::Link => (FaceKind::Regular, 15.),
    }
}

fn styled_rows(
    f: &mut Font,
    spans: &[StyledSpan],
    max_w: f32,
    budget: usize,
) -> (Vec<Vec<SpanPiece>>, f32, usize, bool) {
    let mut rows: Vec<Vec<SpanPiece>> = Vec::new();
    let mut current: Vec<SpanPiece> = Vec::new();
    let mut x = 0_f32;
    let mut longest = 0_f32;
    let mut used_cost = 0usize;
    let mut truncated = false;

    let flush_row = |f: &mut Font,
                     rows: &mut Vec<Vec<SpanPiece>>,
                     current: &mut Vec<SpanPiece>,
                     x: &mut f32,
                     longest: &mut f32,
                     used_cost: &mut usize| {
        if let Some(last) = current.last_mut() {
            let trimmed = last.text.trim_end_matches(' ');
            if trimmed.len() < last.text.len() {
                let (kind, size) = span_face(last.style);
                let spaces = (last.text.len() - trimmed.len()) as f32;
                last.w = (last.w - spaces * f.advance_kind(' ', kind) * size / f.em).max(0.);
                last.text.truncate(trimmed.len());
            }
        }
        let end_x = current.last().map_or(0., |p| p.x + p.w);
        *longest = (*longest).max(end_x);
        *used_cost += current.len().max(1);
        rows.push(std::mem::take(current));
        *x = 0.;
    };

    'outer: for span in spans {
        let (kind, size) = span_face(span.style);
        let scale = size / f.em;
        let pad = if span.style == SpanStyle::Code {
            3.
        } else {
            0.
        };
        for (line_idx, para) in span.text.split('\n').enumerate() {
            if line_idx > 0 {
                flush_row(
                    f,
                    &mut rows,
                    &mut current,
                    &mut x,
                    &mut longest,
                    &mut used_cost,
                );
                if used_cost >= budget {
                    truncated = true;
                    break 'outer;
                }
            }
            for word in para.split_inclusive(' ') {
                let mut word_w = if word.trim().is_empty() { 0. } else { pad * 2. };
                for c in word.chars() {
                    word_w += f.advance_kind(c, kind) * scale;
                    if x + word_w > max_w {
                        break;
                    }
                }
                if x + word_w > max_w && !current.is_empty() {
                    flush_row(
                        f,
                        &mut rows,
                        &mut current,
                        &mut x,
                        &mut longest,
                        &mut used_cost,
                    );
                    if used_cost >= budget {
                        truncated = true;
                        break 'outer;
                    }
                }
                let start_x = x + if span.style == SpanStyle::Code {
                    pad
                } else {
                    0.
                };
                let mut piece_text = String::new();
                let mut piece_w = 0_f32;
                let mut cur_x = start_x;
                for ch in word.chars() {
                    let w = f.advance_kind(ch, kind) * scale;
                    if cur_x + w > max_w && (!current.is_empty() || !piece_text.is_empty()) {
                        if !piece_text.is_empty() {
                            current.push(SpanPiece {
                                text: std::mem::take(&mut piece_text),
                                style: span.style,
                                url: span.url.clone(),
                                x: cur_x - piece_w,
                                w: piece_w,
                            });
                        }
                        flush_row(
                            f,
                            &mut rows,
                            &mut current,
                            &mut x,
                            &mut longest,
                            &mut used_cost,
                        );
                        if used_cost >= budget {
                            truncated = true;
                            break 'outer;
                        }
                        cur_x = if span.style == SpanStyle::Code {
                            pad
                        } else {
                            0.
                        };
                        piece_w = 0.;
                    }
                    cur_x += w;
                    piece_w += w;
                    piece_text.push(ch);
                }
                if !piece_text.is_empty() {
                    let px = cur_x - piece_w;
                    let can_merge = current.last().is_some_and(|last| {
                        last.style == span.style
                            && last.url == span.url
                            && span.style != SpanStyle::Code
                    });
                    if can_merge {
                        let last = current.last_mut().expect("checked");
                        last.text.push_str(&piece_text);
                        last.w += piece_w;
                    } else {
                        current.push(SpanPiece {
                            text: piece_text,
                            style: span.style,
                            url: span.url.clone(),
                            x: px,
                            w: piece_w,
                        });
                    }
                    x = cur_x
                        + if span.style == SpanStyle::Code {
                            pad
                        } else {
                            0.
                        };
                }
            }
        }
    }
    if !truncated && (!current.is_empty() || rows.is_empty()) {
        flush_row(
            f,
            &mut rows,
            &mut current,
            &mut x,
            &mut longest,
            &mut used_cost,
        );
    }
    (rows, longest.ceil(), used_cost, truncated)
}

// Bound work before Markdown parsing, including inputs made mostly of newlines.
fn display_prefix(text: &str) -> &str {
    let prefix = &text[..text.floor_char_boundary(text.len().min(64 * 1024))];
    let end = prefix
        .match_indices('\n')
        .nth(1023)
        .map_or(prefix.len(), |(i, _)| i);
    &prefix[..end]
}

pub fn block_cost(block: &Block) -> usize {
    block.rows.iter().map(|row| row.len().max(1)).sum::<usize>() + block.code_lines.len()
}

pub fn build_doc_blocks(f: &mut Font, text: &str, mut top: f32) -> (Vec<Block>, f32) {
    let mut out = Vec::new();
    let prefix = display_prefix(text);
    let mut truncated = prefix.len() != text.len();
    let mut budget = 4096usize;
    // A partial fence must never acquire a full-block Copy button.
    let docs = if truncated {
        let preview = build_plain_block(f, Kind::Answer, prefix, top);
        top += preview.height();
        out.push(preview);
        Vec::new()
    } else {
        crate::format::parse(prefix)
    };
    for doc in docs {
        if budget == 0 {
            truncated = true;
            break;
        }
        if !out.is_empty() {
            top += 10.;
        }
        let (block, cost, cut) = match doc {
            DocBlock::Prose(spans) => {
                let (rows, width, cost, cut) = styled_rows(f, &spans, 456., budget);
                (
                    Block {
                        kind: Kind::Answer,
                        rows,
                        code_lines: Vec::new(),
                        raw_code: None,
                        width,
                        top,
                    },
                    cost,
                    cut,
                )
            }
            DocBlock::CodeBlock { code } => {
                let (lines, cut) = code_rows(f, &code, 434., budget);
                let cost = lines.len();
                (
                    Block {
                        kind: Kind::CodeBlock,
                        rows: Vec::new(),
                        code_lines: lines,
                        raw_code: Some(code),
                        width: 434.,
                        top,
                    },
                    cost,
                    cut,
                )
            }
        };
        budget = budget.saturating_sub(cost);
        top += block.height();
        out.push(block);
        if cut {
            truncated = true;
            break;
        }
    }
    if truncated {
        top += 10.;
        let note = build_plain_block(
            f,
            Kind::Details,
            "Preview limited. Copy the latest reply for the full text.",
            top,
        );
        top += note.height();
        out.push(note);
    }
    if out.is_empty() {
        let (rows, width, _) = plain_rows(f, "", 456., 1);
        let b = Block {
            kind: Kind::Answer,
            rows,
            code_lines: Vec::new(),
            raw_code: None,
            width,
            top,
        };
        top += b.height();
        out.push(b);
    }
    (out, top)
}

pub fn build_plain_block(f: &mut Font, kind: Kind, text: &str, top: f32) -> Block {
    let max_w = if kind == Kind::Question { 360. } else { 456. };
    let (mut rows, width, truncated) = plain_rows(f, display_prefix(text), max_w, 2048);
    if truncated && let Some(last) = rows.last_mut() {
        last.clear();
        last.push(SpanPiece {
            text: "… (preview limited)".into(),
            style: SpanStyle::Normal,
            url: None,
            x: 0.,
            w: 0.,
        });
    }
    Block {
        kind,
        rows,
        code_lines: Vec::new(),
        raw_code: None,
        width,
        top,
    }
}

pub struct DrawContext<'a> {
    pub history_groups: &'a [Vec<Block>],
    pub blocks: &'a [Block],
    pub total: f32,
    pub latest: f32,
    pub revision: u64,
    pub seconds: u64,
    pub phase: f32,
    pub cache: &'a mut Option<TranscriptCache>,
    pub copy_targets: &'a mut Vec<CopyTarget>,
    pub link_targets: &'a mut Vec<LinkTarget>,
}

fn restore_cached(
    p: &mut Pixmap,
    b: &mut Bounds,
    ctx: &mut DrawContext<'_>,
    cache_key: TranscriptKey,
    clip_rect: Damage,
) -> bool {
    if let Some(c) = ctx.cache.as_ref()
        && c.key == cache_key
        && c.rect == clip_rect
    {
        b.details = c.details;
        ctx.copy_targets.extend_from_slice(&c.copy_targets);
        ctx.link_targets.extend_from_slice(&c.link_targets);
        let rows = p.pixels_mut().as_chunks_mut::<{ WIDTH as usize }>().0;
        let w = clip_rect.w as usize;
        let x0 = clip_rect.x as usize;
        for dy in 0..clip_rect.h as usize {
            rows[clip_rect.y as usize + dy][x0..x0 + w]
                .copy_from_slice(&c.pixels[dy * w..(dy + 1) * w]);
        }
        return true;
    }

    false
}

pub fn draw_grouped(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    mut ctx: DrawContext<'_>,
) {
    if ctx.blocks.is_empty() || a <= 0. {
        return;
    }
    let top = TOP + 61.;
    let view = (b.h - b.field_h - b.chip_h - 88.).min(ctx.total);
    if view < 19. {
        return;
    }
    let s = &ui.style;
    let cache_key = TranscriptKey {
        revision: ctx.revision,
        turn: ui.turn,
        scroll: ui.chat.scroll,
        bx: b.x as u32,
        bh: b.h as u32,
        field_h: b.field_h as u32,
        chip_h: b.chip_h as u32,
        alpha_q: (a * 255.).round() as u8,
        waiting: ui.chat.waiting,
        details: ui.details,
        hover_details: ui.hover == Hit::Details,
        hover_copy: match ui.hover {
            Hit::CopyCode(i) => Some(i),
            _ => None,
        },
        hover_link: match ui.hover {
            Hit::Link(i) => Some(i),
            _ => None,
        },
        copied_idx: ui.copied_block.as_ref().map(|c| c.as_ptr() as usize),
        waiting_tick: if ui.chat.waiting && ui.chat.answer.is_empty() {
            (ctx.seconds, (ctx.phase * 120.).round() as i32)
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
    if restore_cached(p, b, &mut ctx, cache_key, clip_rect) {
        return;
    }

    let overflow = (ctx.total - view).max(0.);
    let offset = (ctx.latest.min(overflow) + ui.chat.scroll as f32 * 21.).clamp(0., overflow);
    let left = b.x + 23.;
    let right = b.x + b.w - 22.;
    let code_bg = paint(mix(s.surface, s.ink, 0.09), a);
    let inline_bg = paint(mix(s.surface, s.ink, 0.14), a);
    let link_ink = paint(s.blue, a);

    for block in ctx.history_groups.iter().flatten().chain(ctx.blocks.iter()) {
        let y = top + block.top - offset;
        if y + block.height() < top || y > top + view {
            continue;
        }
        let question = block.kind == Kind::Question;
        if block.kind == Kind::CodeBlock {
            let start = y.max(top);
            let h = (y + block.height()).min(top + view) - start;
            if h > 6. {
                fill(
                    p,
                    &round(left - 6., start, right - left + 12., h, 10.),
                    &code_bg,
                );
            }
            if y >= top - 4. && y + 20. <= top + view {
                let copy_idx = ctx.copy_targets.len();
                let is_copied = ui
                    .copied_block
                    .as_ref()
                    .zip(block.raw_code.as_ref())
                    .is_some_and(|(a, b)| Arc::ptr_eq(a, b));
                let is_hot = ui.hover == Hit::CopyCode(copy_idx);
                let btn_label = if is_copied { "Copied" } else { "Copy" };
                let bx = right - if is_copied { 48. } else { 36. };
                if is_hot && !is_copied {
                    fill(
                        p,
                        &round(bx - 6., y + 3., right - bx + 10., 18., 5.),
                        &paint(s.ink, a * 0.10),
                    );
                }
                label(
                    p,
                    f,
                    btn_label,
                    bx,
                    y + 16.,
                    12.,
                    &paint(
                        if is_copied { s.blue } else { s.ink },
                        a * if is_hot || is_copied { 0.96 } else { 0.72 },
                    ),
                );
                if let Some(ref code) = block.raw_code {
                    ctx.copy_targets.push(CopyTarget {
                        x: bx - 6.,
                        y: y + 2.,
                        w: right - bx + 12.,
                        h: 20.,
                        code: Arc::clone(code),
                    });
                }
            }
            let code_ink = paint(mix(s.surface, s.ink, 0.92), a);
            let start_row = ((top - (y + 24.)) / 19.).floor().max(0.) as usize;
            let visible_rows = ((view / 19.).ceil() as usize).saturating_add(2);
            for (i, range) in block
                .code_lines
                .iter()
                .enumerate()
                .skip(start_row)
                .take(visible_rows)
            {
                let base = y + 36. + i as f32 * 19.;
                if base < top + 12. || base > top + view - 3. {
                    continue;
                }
                if let Some(code) = &block.raw_code {
                    label_kind(
                        p,
                        f,
                        &code[range.clone()],
                        (left + 4., base),
                        13.5,
                        FaceKind::Mono,
                        &code_ink,
                    );
                }
            }
            continue;
        }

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
            Kind::Answer | Kind::CodeBlock => s.ink,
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
            for piece in row {
                let px = x + piece.x;
                match piece.style {
                    SpanStyle::Normal => {
                        label(p, f, &piece.text, px, base, 15., &ink);
                    }
                    SpanStyle::Bold => {
                        label_kind(p, f, &piece.text, (px, base), 15., FaceKind::Bold, &ink);
                    }
                    SpanStyle::Code => {
                        fill(
                            p,
                            &round(px - 2.5, base - 12., piece.w + 5., 16., 4.),
                            &inline_bg,
                        );
                        label_kind(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            13.5,
                            FaceKind::Mono,
                            &paint(mix(s.surface, s.ink, 0.94), a),
                        );
                    }
                    SpanStyle::Link => {
                        let link_idx = ctx.link_targets.len();
                        let hot = ui.hover == Hit::Link(link_idx);
                        label(
                            p,
                            f,
                            &piece.text,
                            px,
                            base,
                            15.,
                            &if hot {
                                paint(mix(s.blue, [255; 3], 0.25), a)
                            } else {
                                link_ink.clone()
                            },
                        );
                        rect(
                            p,
                            px,
                            base + 2.,
                            piece.w,
                            1.,
                            &paint(s.blue, a * if hot { 0.9 } else { 0.5 }),
                        );
                        if let Some(ref url) = piece.url {
                            ctx.link_targets.push(LinkTarget {
                                x: px,
                                y: base - 13.,
                                w: piece.w,
                                h: 17.,
                                url: Arc::clone(url),
                            });
                        }
                    }
                }
            }
            if block.kind == Kind::Waiting {
                label(
                    p,
                    f,
                    format_secs(ctx.seconds, &mut sec_buf),
                    right - 36.,
                    base,
                    13.,
                    &paint(s.ink, a * 0.56),
                );
                for dot_i in 0..3 {
                    if let Some(dot) = PathBuilder::from_circle(
                        x + block.width + 10. + dot_i as f32 * 6.,
                        base - 4.,
                        1.7,
                    ) {
                        fill(
                            p,
                            &dot,
                            &paint(
                                s.blue,
                                a * (0.60 + 0.39 * (ctx.phase - dot_i as f32 * 1.2).cos()),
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
        let h = (view * view / ctx.total).max(14.);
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
    *ctx.cache = Some(TranscriptCache {
        key: cache_key,
        rect: clip_rect,
        details: b.details,
        copy_targets: ctx.copy_targets.clone(),
        link_targets: ctx.link_targets.clone(),
        pixels,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pathological_blank_lines_stay_bounded() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let fenced = format!("```\n{}end\n```", "\n".repeat(100_000));
        let (blocks, _) = build_doc_blocks(&mut f, &fenced, 0.);
        let total_cost: usize = blocks.iter().map(block_cost).sum();
        assert!(total_cost <= 2048);
        assert!(blocks.iter().all(|b| b.raw_code.is_none()));
        let plain = build_plain_block(&mut f, Kind::Details, &"a".repeat(80_000), 0.);
        assert!(plain.rows.len() <= 2048);
    }
}
