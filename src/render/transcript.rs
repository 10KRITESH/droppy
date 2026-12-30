use super::blocks::{Block, Kind, metrics::*, span_face};
use super::tokens::{
    ALPHA_COPIED, ALPHA_DIM, ALPHA_PRESSED, ALPHA_WASH, CODE_HEADER_TINT, CODE_PAD, CODE_ROW_H,
    FONT_CODE, FONT_META, FONT_NOTICE, MIN_TARGET, RADIUS_LG, RADIUS_PILL, RADIUS_SM, RULE,
    SCROLLBAR_W, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, TRANSCRIPT_ROW_H,
};
use super::{
    Clip, Damage, Rgb, fill, fitted_kind, format_secs, label, label_kind_clipped, mix, paint,
    rect_clipped, round,
};
use crate::{
    font::{FaceKind, Font},
    format::SpanStyle,
    ui::{Bounds, GLASS_TEXT_OPACITY, HEIGHT, Hit, TOP, Ui, WIDTH},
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
    pub block_idx: Option<usize>,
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
            ui.copied_block_idx.filter(|&idx| {
                blocks
                    .clone()
                    .nth(idx)
                    .is_some_and(|b| b.raw_text.as_ref() == Some(copied))
            })
        })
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
    pressed: bool,
    hover_details: bool,
    hover_copy: Option<usize>,
    hover_link: Option<usize>,
    copied_block: Option<usize>,
    surface: Rgb,
    opacity: u8,
    material: Option<crate::config::Material>,
    ink: Rgb,
    blue: Rgb,
    semantic_inks: [Rgb; 4],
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
        pressed: ui.hover == ui.pressed
            && matches!(ui.hover, Hit::Details | Hit::Link(_) | Hit::CopyBlock(_)),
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
        semantic_inks: [s.muted(), s.info(), s.success(), s.danger()],
    };
    let rx0 = (b.x as usize)
        .saturating_add(SPACE_MD as usize)
        .min(WIDTH as usize);
    let rx1 = ((b.x + b.w) as usize)
        .saturating_sub(SPACE_MD as usize)
        .min(WIDTH as usize);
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
    let vp_clip = Clip::from_f32(left - 10., top, right - left + 20., view);
    let mut waiting_at = None;
    let code_bg_rgb = mix(s.surface, s.ink, 0.09);
    let code_bg = paint(code_bg_rgb, a);
    let code_header_rgb = mix(s.surface, s.ink, CODE_HEADER_TINT);
    let code_header_bg = paint(code_header_rgb, a);
    let inline_bg = paint(mix(s.surface, s.ink, 0.14), a);
    let table_head_bg = paint(mix(s.surface, s.ink, 0.08), a);
    let table_rule = paint(s.ink, a * 0.12);
    let quote_rail = paint(s.ink, a * 0.28);
    let link_ink = paint(s.info(), a);

    let hot_link_ink = paint(
        if cache_key.pressed {
            s.ink
        } else {
            mix(s.info(), s.ink, 0.25)
        },
        a,
    );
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
                        &paint(
                            s.ink,
                            a * if cache_key.pressed {
                                ALPHA_PRESSED
                            } else {
                                ALPHA_WASH
                            },
                        ),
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
                        &paint(s.success(), a),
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
                    block_idx: Some(block_idx),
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
                    &round(
                        left - CODE_OUTSET,
                        start,
                        right - left + 2. * CODE_OUTSET,
                        h,
                        RADIUS_LG,
                    ),
                    &code_bg,
                );
            }
            let block_bottom = y + block.height();
            let header_y = y.max(top);
            let header_h =
                Block::CODE_HEADER_H.min((block_bottom.min(top + view) - header_y).max(0.));
            let code_clip = Clip::from_f32(
                left - CODE_OUTSET,
                (header_y + Block::CODE_HEADER_H).max(top),
                right - left + 2. * CODE_OUTSET,
                (block_bottom.min(top + view) - (header_y + Block::CODE_HEADER_H).max(top)).max(0.),
            );
            let code_ink = paint(mix(s.surface, s.ink, 0.92), a);
            let start_row = ((top - (y + Block::CODE_HEADER_H)) / CODE_ROW_H)
                .floor()
                .max(0.) as usize;
            let visible_rows = ((view / CODE_ROW_H).ceil() as usize).saturating_add(3);
            if code_clip.y1 > code_clip.y0 {
                for (i, range) in block
                    .code_lines
                    .iter()
                    .enumerate()
                    .skip(start_row)
                    .take(visible_rows)
                {
                    let base = y + Block::CODE_HEADER_H + CODE_BASE + i as f32 * CODE_ROW_H;
                    // At scroll boundaries avoid stray descenders under the header.
                    // Keep partial rows in very short views so every line remains reachable.
                    if view >= Block::CODE_HEADER_H + 2. * CODE_ROW_H + SPACE_XS
                        && (base - CODE_BASE < code_clip.y0 as f32
                            || base - CODE_BASE + CODE_ROW_H > code_clip.y1 as f32)
                    {
                        continue;
                    }
                    if let Some(code) = &block.raw_text {
                        label_kind_clipped(
                            p,
                            f,
                            &code[range.clone()],
                            (left + SPACE_SM, base),
                            FONT_CODE,
                            FaceKind::Mono,
                            &code_ink,
                            code_clip,
                        );
                    }
                }
            }
            // Dedicated header band prevents the sticky Copy pill from ever overlapping code.
            if header_h >= MIN_TARGET {
                fill(
                    p,
                    &round(
                        left - CODE_OUTSET,
                        header_y,
                        right - left + 2. * CODE_OUTSET,
                        header_h,
                        RADIUS_LG,
                    ),
                    &code_header_bg,
                );
                rect_clipped(
                    p,
                    left - CODE_OUTSET,
                    header_y + header_h - RULE,
                    right - left + 2. * CODE_OUTSET,
                    RULE,
                    &paint(s.ink, a * 0.08),
                    vp_clip,
                );
                let copy_idx = ctx.copy_targets.len();
                let is_copied = cache_key.copied_block == Some(block_idx);
                let is_hot = ui.hover == Hit::CopyBlock(copy_idx);
                let btn_label = if is_copied { "Copied" } else { "Copy" };
                let copy_width = if is_copied {
                    CODE_COPIED_WIDTH
                } else {
                    CODE_COPY_WIDTH
                };
                let copy_x = right + CODE_OUTSET - copy_width;
                let bx = copy_x + CODE_OUTSET;
                // Always reserve the wider Copied label, so a long language
                // identifier stays stationary when the user copies the code.
                let lang_end = right + CODE_OUTSET - CODE_COPIED_WIDTH - SPACE_SM;
                if let Some(ref lang) = block.code_lang {
                    let short = lang.split_whitespace().next().unwrap_or("");
                    if !short.is_empty() {
                        let lang_x = left + SPACE_SM;
                        let (label, _) =
                            fitted_kind(f, short, FONT_META, FaceKind::Mono, lang_end - lang_x);
                        label_kind_clipped(
                            p,
                            f,
                            &label,
                            (lang_x, header_y + CODE_HEADER_BASE),
                            FONT_META,
                            FaceKind::Mono,
                            &paint(s.ink, a * ALPHA_DIM),
                            Clip {
                                x1: lang_end.floor() as i32,
                                ..vp_clip
                            },
                        );
                    }
                }
                let pill = round(
                    copy_x,
                    header_y + SPACE_SM,
                    right - copy_x + SPACE_SM,
                    Block::CODE_HEADER_H - 2. * SPACE_SM,
                    5.,
                );
                let copy_ink = if is_copied { s.success() } else { s.ink };
                fill(
                    p,
                    &pill,
                    &paint(
                        copy_ink,
                        a * if is_hot {
                            ALPHA_WASH
                        } else if is_copied {
                            ALPHA_COPIED
                        } else {
                            0.06
                        },
                    ),
                );
                super::stroke(
                    p,
                    &pill,
                    &paint(
                        copy_ink,
                        a * if is_hot && cache_key.pressed {
                            0.75
                        } else if is_hot || is_copied {
                            0.34
                        } else {
                            0.16
                        },
                    ),
                    RULE,
                );
                label_kind_clipped(
                    p,
                    f,
                    btn_label,
                    (bx, header_y + CODE_HEADER_BASE),
                    FONT_META,
                    FaceKind::Regular,
                    &paint(
                        copy_ink,
                        a * if is_copied {
                            1.
                        } else if is_hot {
                            0.96
                        } else {
                            0.78
                        },
                    ),
                    vp_clip,
                );
                if let Some(ref code) = block.raw_text {
                    ctx.copy_targets.push(CopyTarget {
                        x: copy_x,
                        y: header_y,
                        w: copy_width,
                        h: header_h,
                        text: Arc::clone(code),
                        block_idx: Some(block_idx),
                    });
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
                let base = y
                    + SPACE_XL
                    + if question { QUESTION_PAD_Y } else { 0. }
                    + i as f32 * TRANSCRIPT_ROW_H;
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
            right - QUESTION_PAD_X - block.width
        } else {
            left
        };
        if question {
            let start = y.max(top);
            let h = (y + block.height()).min(top + view) - start;
            if h > 3. {
                let bubble = round(
                    x - QUESTION_PAD_X,
                    start,
                    block.width + 2. * QUESTION_PAD_X,
                    h,
                    RADIUS_PILL.min(h / 2.),
                );
                let tint = if s.material.is_some() {
                    mix(s.surface, s.blue, 0.25)
                } else {
                    mix(s.surface, s.ink, 0.14)
                };
                fill(p, &bubble, &paint(tint, a));
                super::stroke(p, &bubble, &paint(s.ink, a * ALPHA_WASH), RULE);
            }
        }
        let tone = match block.kind {
            Kind::Question => s.ink,
            Kind::Details | Kind::Waiting => s.muted(),
            Kind::Error => s.danger(),
            Kind::Answer | Kind::CodeBlock | Kind::CopyButton => s.ink,
        };
        let soften_prose = block.kind == Kind::Answer && s.opacity >= GLASS_TEXT_OPACITY;
        let ink = paint(tone, a * if soften_prose { 0.90 } else { 1. });
        if let Some(ref tbl) = block.table {
            if !tbl.stacked && tbl.header_rows > 0 {
                let hy0 = (y + SPACE_XS).max(top);
                let hy1 =
                    (y + tbl.header_rows as f32 * TRANSCRIPT_ROW_H + TABLE_RULE_Y).min(top + view);
                if hy1 > hy0 {
                    rect_clipped(
                        p,
                        left - SPACE_XS,
                        hy0,
                        right - left + 2. * SPACE_XS,
                        hy1 - hy0,
                        &table_head_bg,
                        vp_clip,
                    );
                }
                let rule_y = y + tbl.header_rows as f32 * TRANSCRIPT_ROW_H + TABLE_RULE_Y;
                rect_clipped(
                    p,
                    left - SPACE_XS,
                    rule_y,
                    right - left + 2. * SPACE_XS,
                    RULE,
                    &table_rule,
                    vp_clip,
                );
            }
            for &sep_row in &tbl.row_seps {
                let ry = y + sep_row as f32 * TRANSCRIPT_ROW_H + TABLE_RULE_Y;
                rect_clipped(
                    p,
                    left - SPACE_XS,
                    ry,
                    right - left + 2. * SPACE_XS,
                    RULE,
                    &table_rule,
                    vp_clip,
                );
            }
        }
        for (i, row, base) in rows {
            if block.row_quotes.get(i).copied().unwrap_or(false) {
                rect_clipped(
                    p,
                    left,
                    base - 13.,
                    SPACE_XS,
                    TRANSCRIPT_ROW_H,
                    &quote_rail,
                    vp_clip,
                );
            }
            for piece in row {
                let px = x + piece.x;
                let (face, size) = span_face(piece.style);
                match piece.style {
                    SpanStyle::Normal | SpanStyle::Bold | SpanStyle::Italic => {
                        label_kind_clipped(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            size,
                            face,
                            &ink,
                            vp_clip,
                        );
                    }
                    SpanStyle::Code => {
                        fill(
                            p,
                            &round(
                                px - CODE_PAD,
                                base - INLINE_ASCENT,
                                piece.w + CODE_PAD * 2.,
                                INLINE_HEIGHT,
                                RADIUS_SM,
                            ),
                            &inline_bg,
                        );
                        label_kind_clipped(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            size,
                            face,
                            &paint(mix(s.surface, s.ink, 0.94), a),
                            vp_clip,
                        );
                    }
                    SpanStyle::Link => {
                        let link_idx = ctx.link_targets.len();
                        let hot = ui.hover == Hit::Link(link_idx);
                        label_kind_clipped(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            size,
                            face,
                            if hot { &hot_link_ink } else { &link_ink },
                            vp_clip,
                        );
                        rect_clipped(
                            p,
                            px,
                            base + SPACE_XS,
                            piece.w,
                            RULE,
                            &paint(s.info(), a * if hot { 0.9 } else { 0.5 }),
                            vp_clip,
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
                label_kind_clipped(
                    p,
                    f,
                    if ui.details { "Hide" } else { "Details" },
                    (cx - 18., base),
                    FONT_CODE,
                    FaceKind::Regular,
                    if ui.hover == Hit::Details {
                        &hot_link_ink
                    } else {
                        &link_ink
                    },
                    vp_clip,
                );
            }
        }
    }
    if overflow > 0. {
        let h = (view * view / ctx.total).max(14.);
        rect_clipped(
            p,
            right + 10.,
            top + offset / overflow * (view - h),
            SCROLLBAR_W,
            h,
            &paint(s.ink, a * 0.29),
            Clip::FULL,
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
        FONT_NOTICE,
        &paint(s.muted(), a),
    );
    for dot_i in 0..3 {
        if let Some(dot) = PathBuilder::from_circle(x + dot_i as f32 * 6., base - 4., 1.7) {
            fill(
                p,
                &dot,
                &paint(
                    s.info(),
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
    fn long_fence_identifier_keeps_copy_and_copied_targets_clear() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut capture = |language: &str, copied: bool| {
            let mut style = Style::test_default();
            style.speed = 0.;
            style.panel_width = 420.;
            let mut ui = Ui::new(style, now);
            ui.insert(now, "show code");
            ui.submitted(now);
            ui.answered(format!("```{language}\necho hi\n```"), false);
            let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
            let mut layout = crate::render::Layout::default();
            layout.draw(&mut canvas, &mut f, &ui, now);
            if copied {
                ui.copied_block = Some(layout.copy_targets[0].text.clone());
                layout.draw(&mut canvas, &mut f, &ui, now);
            }
            let target = &layout.copy_targets[0];
            assert_eq!(target.text.as_ref(), "echo hi");
            assert_eq!(target.w, if copied { 60. } else { 48. });
            assert!(target.h >= MIN_TARGET);
            let clip = Clip::from_f32(target.x, target.y, target.w, target.h);
            let mut pixels = Vec::new();
            for y in clip.y0..clip.y1 {
                let start = y as usize * WIDTH as usize;
                pixels.extend_from_slice(
                    &canvas.pixels()[start + clip.x0 as usize..start + clip.x1 as usize],
                );
            }
            pixels
        };
        for copied in [false, true] {
            assert!(capture("sh", copied) == capture(&"W".repeat(128), copied));
        }
    }

    #[test]
    fn duplicate_code_block_copy_preserves_second_ordinal_across_reflow() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 0.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "two blocks");
        ui.submitted(now);
        ui.answered("```\necho hi\n```\n\n```\necho hi\n```".into(), false);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = crate::render::Layout::default();
        layout.draw(&mut canvas, &mut f, &ui, now);
        assert!(layout.copy_targets.len() >= 2);
        // Copy a fresh equal Arc pointing at the second block ordinal.
        let second_target = &layout.copy_targets[1];
        let second_text: Arc<str> = Arc::from(&*second_target.text);
        let second_idx = second_target.block_idx;
        ui.copied_block = Some(second_text);
        ui.copied_block_idx = second_idx;
        ui.style.panel_width = 440.;
        layout.draw(&mut canvas, &mut f, &ui, now);
        let got = layout.transcript_cache.as_ref().unwrap().key.copied_block;
        assert_eq!(got, second_idx);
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
