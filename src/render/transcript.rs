use super::blocks::{Block, Kind};
use super::tokens::{
    ALPHA_DIM, ALPHA_WASH, CODE_ROW_H, FONT_BODY, FONT_CODE, FONT_META, RADIUS_LG, RADIUS_PILL,
    RADIUS_SM, TRANSCRIPT_ROW_H,
};
use super::{Damage, Rgb, fill, format_secs, label, label_kind, mix, paint, rect, round};
use crate::{
    font::{FaceKind, Font},
    format::SpanStyle,
    ui::{Bounds, HEIGHT, Hit, TOP, Ui, WIDTH},
};
use std::sync::Arc;
use tiny_skia::{PathBuilder, Pixmap, PremultipliedColorU8};

#[derive(Clone)]
pub struct CopyTarget {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub text: Arc<str>,
}

#[derive(Clone)]
pub struct LinkTarget {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub url: Arc<str>,
}

// The transcript owns its text. Keep only the matching block ordinal in the
// cache key, so expired copy feedback cannot pin another response allocation.
fn copied_index(ctx: &DrawContext<'_>, ui: &Ui) -> Option<usize> {
    let copied = ui.copied_block.as_ref()?;
    let blocks = ctx.history_groups.iter().flatten().chain(ctx.blocks);
    blocks
        .clone()
        .position(|b| b.raw_text.as_ref().is_some_and(|v| Arc::ptr_eq(v, copied)))
        .or_else(|| {
            blocks
                .into_iter()
                .position(|b| b.raw_text.as_ref() == Some(copied))
        })
}

#[derive(PartialEq, Eq)]
struct TranscriptKey {
    revision: u64,
    turn: u64,
    scroll: isize,
    bx: u32,
    bw: u32,
    bh: u32,
    field_h: u32,
    chip_h: u32,
    approval_h: u16,
    alpha_q: u8,
    waiting: bool,
    tool_label: bool,
    awaiting_permission: bool,
    details: bool,
    hover_details: bool,
    hover_copy: Option<usize>,
    hover_link: Option<usize>,
    copied_block: Option<usize>,
    surface: Rgb,
    opacity: u8,
    material: Option<crate::config::Material>,
    ink: Rgb,
    blue: Rgb,
}

pub struct TranscriptCache {
    key: TranscriptKey,
    waiting_at: Option<(f32, f32)>,
    rect: Damage,
    details: Option<(f32, f32)>,
    copy_targets: Vec<CopyTarget>,
    link_targets: Vec<LinkTarget>,
    pixels: Vec<PremultipliedColorU8>,
}

pub struct DrawContext<'a> {
    pub history_groups: &'a [Vec<Block>],
    pub blocks: &'a [Block],
    pub total: f32,
    pub latest: f32,
    pub revision: u64,
    pub scroll: isize,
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
    cache_key: &TranscriptKey,
    clip_rect: Damage,
) -> bool {
    if let Some(c) = ctx.cache.as_ref()
        && &c.key == cache_key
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
    let view = (b.h - b.field_h - b.chip_h - b.approval_h - 88.).min(ctx.total);
    if view < CODE_ROW_H {
        return;
    }
    let s = &ui.style;
    let cache_key = TranscriptKey {
        revision: ctx.revision,
        turn: ui.turn,
        scroll: ctx.scroll,
        bx: b.x as u32,
        bw: b.w as u32,
        bh: b.h as u32,
        field_h: b.field_h as u32,
        chip_h: b.chip_h as u32,
        approval_h: b.approval_h.round() as u16,
        alpha_q: (a * 255.).round() as u8,
        waiting: ui.chat.waiting,
        tool_label: ui.tool && ui.show_tool_activity,
        awaiting_permission: ui.chat.approval.is_some(),
        details: ui.details,
        hover_details: ui.hover == Hit::Details,
        hover_copy: match ui.hover {
            Hit::CopyBlock(i) => Some(i),
            _ => None,
        },
        hover_link: match ui.hover {
            Hit::Link(i) => Some(i),
            _ => None,
        },
        copied_block: copied_index(&ctx, ui),
        surface: s.surface,
        opacity: s.opacity,
        material: s.material,
        ink: s.ink,
        blue: s.blue,
    };
    let rx0 = (b.x as usize).saturating_add(8).min(WIDTH as usize);
    let rx1 = ((b.x + b.w) as usize).saturating_sub(8).min(WIDTH as usize);
    // The one-pixel question outline straddles the top of the viewport.
    let ry0 = (top as usize).saturating_sub(1).min(HEIGHT as usize);
    let ry1 = ((top + view) as usize)
        .saturating_add(2)
        .min(HEIGHT as usize);
    let clip_rect = Damage {
        x: rx0 as u32,
        y: ry0 as u32,
        w: rx1.saturating_sub(rx0) as u32,
        h: ry1.saturating_sub(ry0) as u32,
    };
    let right = b.x + b.w - 22.;
    if restore_cached(p, b, &mut ctx, &cache_key, clip_rect) {
        draw_waiting(p, f, ui, a, right, &ctx);
        return;
    }

    let overflow = (ctx.total - view).max(0.);
    let offset =
        (ctx.latest.min(overflow) + ctx.scroll as f32 * TRANSCRIPT_ROW_H).clamp(0., overflow);
    let left = b.x + 23.;
    let mut waiting_at = None;
    let code_bg = paint(mix(s.surface, s.ink, 0.09), a);
    let inline_bg = paint(mix(s.surface, s.ink, 0.14), a);
    let link_ink = paint(s.blue, a);

    let hot_link_ink = paint(mix(s.blue, s.ink, 0.25), a);
    for (block_idx, block) in ctx
        .history_groups
        .iter()
        .flatten()
        .chain(ctx.blocks)
        .enumerate()
    {
        let y = top + block.top - offset;
        if y + block.height() < top || y > top + view {
            continue;
        }
        if matches!(block.kind, Kind::CopyButton | Kind::Error) {
            let inline = block.kind == Kind::Error;
            let x = if inline { right - 96. } else { left - 4. };
            let size = Block::COPY_SIZE;
            let inline_pad = (size - TRANSCRIPT_ROW_H).max(0.) / 2.;
            let button_y = if inline { y - inline_pad } else { y };
            let tol = if inline { inline_pad + 0.5 } else { 0.5 };
            if button_y >= top - tol
                && button_y + size <= top + view + tol + 0.5
                && let Some(text) = &block.raw_text
            {
                let idx = ctx.copy_targets.len();
                let hot = ui.hover == Hit::CopyBlock(idx);
                let copied = cache_key.copied_block == Some(block_idx);
                let y = button_y;
                if hot {
                    fill(
                        p,
                        &round(x, y, size, size, RADIUS_SM),
                        &paint(s.ink, a * ALPHA_WASH),
                    );
                }
                let pad = (size - 18.) / 2.;
                let (ix, iy) = (x + pad, y + pad);
                if copied {
                    super::line(
                        p,
                        &[
                            (ix + 4.5, iy + 9.),
                            (ix + 7.5, iy + 12.),
                            (ix + 13.5, iy + 6.),
                        ],
                        1.5,
                        &paint(s.blue, a),
                    );
                } else {
                    let ink = paint(s.ink, a * if hot { 0.95 } else { ALPHA_DIM });
                    super::stroke(p, &round(ix + 7., iy + 7., 7., 7., 1.6), &ink, 1.2);
                    let mut back = PathBuilder::new();
                    back.move_to(ix + 5., iy + 11.);
                    back.quad_to(ix + 4., iy + 11., ix + 4., iy + 9.5);
                    back.line_to(ix + 4., iy + 5.5);
                    back.quad_to(ix + 4., iy + 4., ix + 5.5, iy + 4.);
                    back.line_to(ix + 9.5, iy + 4.);
                    back.quad_to(ix + 11., iy + 4., ix + 11., iy + 5.);
                    if let Some(path) = back.finish() {
                        super::stroke(p, &path, &ink, 1.2);
                    }
                }
                ctx.copy_targets.push(CopyTarget {
                    x,
                    y,
                    w: size,
                    h: size,
                    text: text.clone(),
                });
            }
            if !inline {
                continue;
            }
        }
        let question = block.kind == Kind::Question;
        if block.kind == Kind::CodeBlock {
            let start = y.max(top);
            let h = (y + block.height()).min(top + view) - start;
            if h > 6. {
                fill(
                    p,
                    &round(left - 6., start, right - left + 12., h, RADIUS_LG),
                    &code_bg,
                );
            }
            if y >= top - 4. && y + 20. <= top + view {
                let copy_idx = ctx.copy_targets.len();
                let is_copied = cache_key.copied_block == Some(block_idx);
                let is_hot = ui.hover == Hit::CopyBlock(copy_idx);
                let btn_label = if is_copied { "Copied" } else { "Copy" };
                let bx = right - if is_copied { 48. } else { 36. };
                let pill = round(bx - 6., y + 3., right - bx + 10., 18., 5.);
                fill(
                    p,
                    &pill,
                    &paint(
                        if is_copied { s.blue } else { s.ink },
                        a * if is_hot {
                            ALPHA_WASH
                        } else if is_copied {
                            0.12
                        } else {
                            0.05
                        },
                    ),
                );
                super::stroke(
                    p,
                    &pill,
                    &paint(
                        if is_copied { s.blue } else { s.ink },
                        a * if is_hot || is_copied { 0.32 } else { 0.14 },
                    ),
                    1.,
                );
                label(
                    p,
                    f,
                    btn_label,
                    bx,
                    y + 16.,
                    FONT_META,
                    &paint(
                        if is_copied { s.blue } else { s.ink },
                        a * if is_hot || is_copied { 0.96 } else { 0.72 },
                    ),
                );
                if let Some(ref code) = block.raw_text {
                    ctx.copy_targets.push(CopyTarget {
                        x: bx - 6.,
                        y,
                        w: right - bx + 12.,
                        h: 24.,
                        text: Arc::clone(code),
                    });
                }
            }
            let code_ink = paint(mix(s.surface, s.ink, 0.92), a);
            let start_row = ((top - (y + 24.)) / CODE_ROW_H).floor().max(0.) as usize;
            let visible_rows = ((view / CODE_ROW_H).ceil() as usize).saturating_add(2);
            for (i, range) in block
                .code_lines
                .iter()
                .enumerate()
                .skip(start_row)
                .take(visible_rows)
            {
                let base = y + 36. + i as f32 * CODE_ROW_H;
                if base < top + 12. || base > top + view - 3. {
                    continue;
                }
                if let Some(code) = &block.raw_text {
                    label_kind(
                        p,
                        f,
                        &code[range.clone()],
                        (left + 4., base),
                        FONT_CODE,
                        FaceKind::Mono,
                        &code_ink,
                    );
                }
            }
            continue;
        }

        // The clipped shell and text must agree on whether a question is
        // visible, including partial scroll steps and blank multiline rows.
        let start = ((top - y) / TRANSCRIPT_ROW_H).floor().max(0.) as usize;
        let visible_rows = ((view / TRANSCRIPT_ROW_H).ceil() as usize).saturating_add(2);
        let mut rows = block
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(visible_rows)
            .filter_map(|(i, row)| {
                let base = y + 16. + if question { 6. } else { 0. } + i as f32 * TRANSCRIPT_ROW_H;
                if base < top + 12.
                    || base > top + view - 3.
                    || (question && row.iter().all(|piece| piece.text.trim().is_empty()))
                {
                    return None;
                }
                Some((i, row, base))
            })
            .peekable();
        if question && rows.peek().is_none() {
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
                let bubble = round(
                    x - 13.,
                    start,
                    block.width + 26.,
                    h,
                    RADIUS_PILL.min(h / 2.),
                );
                let tint = if s.material.is_some() {
                    mix(s.surface, s.blue, 0.25)
                } else {
                    mix(s.surface, s.ink, 0.14)
                };
                fill(p, &bubble, &paint(tint, a));
                super::stroke(p, &bubble, &paint(s.ink, a * ALPHA_WASH), 1.);
            }
        }
        let tone = match block.kind {
            Kind::Question => s.ink,
            Kind::Details | Kind::Waiting => mix(s.surface, s.ink, 0.68),
            Kind::Error if s.ink[1] < 128 => [180, 42, 34],
            Kind::Error => [255, 138, 128],
            Kind::Answer | Kind::CodeBlock | Kind::CopyButton => s.ink,
        };
        let ink = paint(tone, a * if block.kind == Kind::Answer { 0.90 } else { 1. });
        for (i, row, base) in rows {
            for piece in row {
                let px = x + piece.x;
                match piece.style {
                    SpanStyle::Normal => {
                        label(p, f, &piece.text, px, base, FONT_BODY, &ink);
                    }
                    SpanStyle::Bold => {
                        label_kind(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            FONT_BODY,
                            FaceKind::Bold,
                            &ink,
                        );
                    }
                    SpanStyle::Code => {
                        fill(
                            p,
                            &round(px - 2.5, base - 12., piece.w + 5., 16., RADIUS_SM),
                            &inline_bg,
                        );
                        label_kind(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            FONT_CODE,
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
                            FONT_BODY,
                            if hot { &hot_link_ink } else { &link_ink },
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
            if block.kind == Kind::Waiting && ui.chat.approval.is_none() {
                waiting_at = Some((x + block.width + 10., base));
            }
            if block.kind == Kind::Error && i == 0 {
                let cx = right - 31.;
                b.details = Some((cx, base - 5.));
                label(
                    p,
                    f,
                    if ui.details { "Hide" } else { "Details" },
                    cx - 18.,
                    base,
                    FONT_CODE,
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
    let (mut pixels, mut copy_targets, mut link_targets) = ctx
        .cache
        .take()
        .map(|old| (old.pixels, old.copy_targets, old.link_targets))
        .unwrap_or_default();
    pixels.clear();
    pixels.reserve(rw * rh);
    copy_targets.clone_from(ctx.copy_targets);
    link_targets.clone_from(ctx.link_targets);
    for dy in 0..rh {
        pixels.extend_from_slice(&rows[clip_rect.y as usize + dy][rx..rx + rw]);
    }
    *ctx.cache = Some(TranscriptCache {
        key: cache_key,
        rect: clip_rect,
        details: b.details,
        waiting_at,
        copy_targets,
        link_targets,
        pixels,
    });
    draw_waiting(p, f, ui, a, right, &ctx);
}

fn draw_waiting(p: &mut Pixmap, f: &mut Font, ui: &Ui, a: f32, right: f32, ctx: &DrawContext<'_>) {
    let Some((x, base)) = ctx.cache.as_ref().and_then(|c| c.waiting_at) else {
        return;
    };
    let s = &ui.style;
    let mut sec_buf = [0u8; 21];
    label(
        p,
        f,
        format_secs(ctx.seconds, &mut sec_buf),
        right - 36.,
        base,
        13.,
        &paint(s.ink, a * 0.68),
    );
    for dot_i in 0..3 {
        if let Some(dot) = PathBuilder::from_circle(x + dot_i as f32 * 6., base - 4., 1.7) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::build_plain_block_with_width;
    use crate::ui::Style;
    use std::time::Instant;

    #[test]
    fn elapsed_time_changes_only_the_live_waiting_layer() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut ui = Ui::new(Style::load(), now);
        ui.insert(now, "test");
        ui.submitted(now);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = crate::render::Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        let t = now + std::time::Duration::from_secs(2);
        layout.draw(&mut canvas, &mut f, &ui, t);
        let cached = layout.transcript_cache.as_ref().unwrap();
        assert!(cached.waiting_at.is_some());
        let before = cached.pixels.clone();
        let first = canvas.clone();
        layout.draw(
            &mut canvas,
            &mut f,
            &ui,
            t + std::time::Duration::from_secs(1),
        );
        assert!(layout.transcript_cache.as_ref().unwrap().pixels == before);
        let top = (TOP as usize + 61) * WIDTH as usize;
        assert!(canvas.pixels()[top..] != first.pixels()[top..]);
        let restored = canvas.clone();
        layout.transcript_cache = None;
        layout.draw(
            &mut canvas,
            &mut f,
            &ui,
            t + std::time::Duration::from_secs(1),
        );
        assert!(
            canvas.data() == restored.data(),
            "cached frame differs from a fresh draw"
        );
    }

    #[test]
    fn copied_feedback_survives_reflow_without_owning_the_old_text() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "test");
        ui.submitted(now);
        ui.answered("text to copy".into(), false);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = crate::render::Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        let text = layout.copy_targets[0].text.clone();
        ui.copied_block = Some(text.clone());
        ui.style.panel_width = if ui.style.panel_width == 420. {
            520.
        } else {
            420.
        };
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert!(
            layout
                .transcript_cache
                .as_ref()
                .unwrap()
                .key
                .copied_block
                .is_some()
        );
        ui.copied_block = None;
        assert_eq!(Arc::strong_count(&text), 1);
    }

    #[test]
    fn question_background_requires_a_visible_text_row() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let ui = Ui::new(Style::load(), Instant::now());
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut bounds = Bounds::new(1., 1.);
        bounds.h = bounds.field_h + 88. + 63.;
        let mut has_bubble = |question, y, scroll| {
            canvas.fill(tiny_skia::Color::TRANSPARENT);
            let block = build_plain_block_with_width(&mut f, Kind::Question, question, y, 240.);
            draw_grouped(
                &mut canvas,
                &mut f,
                &ui,
                &mut bounds,
                1.,
                DrawContext {
                    history_groups: &[],
                    blocks: &[block],
                    total: 250.,
                    latest: 0.,
                    revision: 1,
                    scroll,
                    seconds: 0,
                    phase: 0.,
                    cache: &mut None,
                    copy_targets: &mut Vec::new(),
                    link_targets: &mut Vec::new(),
                },
            );
            // Exclude the scrollbar, which is drawn beyond the right edge of the bubble.
            let edge = (bounds.x + bounds.w - 20.) as usize;
            canvas
                .pixels()
                .as_chunks::<{ WIDTH as usize }>()
                .0
                .iter()
                .any(|row| row[..edge].iter().any(|px| px.alpha() > 0))
        };
        assert!(has_bubble("Test", 0., 0));
        assert!(!has_bubble("Test", 0., 1)); // Only 12px remain at the top.
        assert!(!has_bubble("Test", 44., 0)); // Only 19px visible at the bottom.
        assert!(has_bubble("Test\nSecond row", 0., 1));
        assert!(!has_bubble("Test\n\n\n\nLast", 0., 1));
    }
}
