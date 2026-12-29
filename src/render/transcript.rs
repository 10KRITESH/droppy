use super::blocks::{Block, Kind};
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

#[derive(Clone)]
struct CopiedKey(Option<Arc<str>>);

impl PartialEq for CopiedKey {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl Eq for CopiedKey {}

#[derive(Clone, PartialEq, Eq)]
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
    copied_block: CopiedKey,
    waiting_tick: (u64, i32),
    surface: Rgb,
    opacity: u8,
    material: Option<crate::config::Material>,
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
    let view = (b.h - b.field_h - b.chip_h - b.approval_h - 88.).min(ctx.total);
    if view < 19. {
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
        copied_block: CopiedKey(ui.copied_block.clone()),
        waiting_tick: if ui.chat.waiting && ui.chat.answer.is_empty() && ui.chat.approval.is_none()
        {
            (ctx.seconds, (ctx.phase * 120.).round() as i32)
        } else {
            (0, 0)
        },
        surface: s.surface,
        opacity: s.opacity,
        material: s.material,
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
    if restore_cached(p, b, &mut ctx, cache_key.clone(), clip_rect) {
        return;
    }

    let overflow = (ctx.total - view).max(0.);
    let offset = (ctx.latest.min(overflow) + ctx.scroll as f32 * 21.).clamp(0., overflow);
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
        if matches!(block.kind, Kind::CopyButton | Kind::Error) {
            let inline = block.kind == Kind::Error;
            let x = if inline { right - 82. } else { left - 4. };
            let size = Block::COPY_SIZE;
            let button_y = if inline { y + 2. } else { y };
            if button_y >= top - 0.5
                && button_y + size <= top + view + 1.
                && let Some(text) = &block.raw_text
            {
                let idx = ctx.copy_targets.len();
                let hot = ui.hover == Hit::CopyBlock(idx);
                let copied = ui
                    .copied_block
                    .as_ref()
                    .is_some_and(|v| Arc::ptr_eq(v, text));
                let y = button_y;
                if hot {
                    fill(p, &round(x, y, size, size, 4.), &paint(s.ink, a * 0.10));
                }
                if copied {
                    super::line(
                        p,
                        &[(x + 4.5, y + 9.), (x + 7.5, y + 12.), (x + 13.5, y + 6.)],
                        1.5,
                        &paint(s.blue, a),
                    );
                } else {
                    let ink = paint(s.ink, a * if hot { 0.95 } else { 0.62 });
                    super::stroke(p, &round(x + 7., y + 7., 7., 7., 1.6), &ink, 1.2);
                    let mut back = PathBuilder::new();
                    back.move_to(x + 5., y + 11.);
                    back.quad_to(x + 4., y + 11., x + 4., y + 9.5);
                    back.line_to(x + 4., y + 5.5);
                    back.quad_to(x + 4., y + 4., x + 5.5, y + 4.);
                    back.line_to(x + 9.5, y + 4.);
                    back.quad_to(x + 11., y + 4., x + 11., y + 5.);
                    super::stroke(p, &back.finish().unwrap(), &ink, 1.2);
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
                    &round(left - 6., start, right - left + 12., h, 10.),
                    &code_bg,
                );
            }
            if y >= top - 4. && y + 20. <= top + view {
                let copy_idx = ctx.copy_targets.len();
                let is_copied = ui
                    .copied_block
                    .as_ref()
                    .zip(block.raw_text.as_ref())
                    .is_some_and(|(a, b)| Arc::ptr_eq(a, b));
                let is_hot = ui.hover == Hit::CopyBlock(copy_idx);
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
                if let Some(ref code) = block.raw_text {
                    ctx.copy_targets.push(CopyTarget {
                        x: bx - 6.,
                        y: y + 2.,
                        w: right - bx + 12.,
                        h: 20.,
                        text: Arc::clone(code),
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
                if let Some(code) = &block.raw_text {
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

        // The clipped shell and text must agree on whether a question is
        // visible, including partial scroll steps and blank multiline rows.
        let start = ((top - y) / 21.).floor().max(0.) as usize;
        let visible_rows = ((view / 21.).ceil() as usize).saturating_add(2);
        let mut rows = block
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(visible_rows)
            .filter_map(|(i, row)| {
                let base = y + 16. + if question { 6. } else { 0. } + i as f32 * 21.;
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
                let bubble = round(x - 13., start, block.width + 26., h, 13_f32.min(h / 2.));
                let tint = if s.material.is_some() {
                    mix(s.surface, s.blue, 0.25)
                } else {
                    mix(s.surface, s.ink, 0.14)
                };
                fill(p, &bubble, &paint(tint, a));
                super::stroke(p, &bubble, &paint(s.ink, a * 0.10), 1.);
            }
        }
        let tone = match block.kind {
            Kind::Question => s.ink,
            Kind::Details | Kind::Waiting => mix(s.surface, s.ink, 0.68),
            Kind::Error if s.ink[1] < 128 => s.warning(),
            Kind::Error => [255, 183, 142],
            Kind::Answer | Kind::CodeBlock | Kind::CopyButton => s.ink,
        };
        let ink = paint(tone, a * if block.kind == Kind::Answer { 0.90 } else { 1. });
        let mut sec_buf = [0u8; 21];
        for (i, row, base) in rows {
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
                                paint(mix(s.blue, s.ink, 0.25), a)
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
            if block.kind == Kind::Waiting && ui.chat.approval.is_none() {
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
            if block.kind == Kind::Error && i == 0 {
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
    use crate::render::build_plain_block_with_width;
    use crate::ui::Style;
    use std::time::Instant;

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
