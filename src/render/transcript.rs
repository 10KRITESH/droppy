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

#[derive(Clone)]
pub struct StepsTarget {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub turn_index: usize,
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
    selection: Option<(super::SelectionPoint, super::SelectionPoint)>,
    revision: u64,
    turn: u64,
    scroll: isize,
    anchor: u32,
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
    hover_steps: Option<usize>,
    copied_block: Option<usize>,
    surface: Rgb,
    opacity: u8,
    border_opacity: u16,
    border_width: u16,
    font_scale: u16,
    material: Option<crate::config::Material>,
    ink: Rgb,
    blue: Rgb,
    semantic_inks: [Rgb; 4],
}

pub struct TranscriptCache {
    pub(super) geometry: super::selection::Geometry,
    key: TranscriptKey,
    waiting_at: Option<(f32, f32)>,
    spinner_at: Option<(f32, f32)>,
    rect: Damage,
    details: Option<(f32, f32)>,
    copy_targets: Vec<CopyTarget>,
    link_targets: Vec<LinkTarget>,
    steps_targets: Vec<StepsTarget>,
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
    pub steps_targets: &'a mut Vec<StepsTarget>,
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
        ctx.steps_targets.extend_from_slice(&c.steps_targets);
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
) -> bool {
    if ctx.blocks.is_empty() || a <= 0. {
        return false;
    }
    let top = TOP + 61.;
    let view = (b.h - b.field_h - b.chip_h - b.approval_h - 97.).min(ctx.total);
    if view < CODE_ROW_H {
        return false;
    }
    let s = &ui.style;
    let cache_key = TranscriptKey {
        selection: ui.selection,
        revision: ctx.revision,
        turn: ui.turn,
        scroll: ctx.scroll,
        anchor: ctx.latest.to_bits(),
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
        hover_steps: match ui.hover {
            Hit::ToggleSteps(i) => Some(i),
            _ => None,
        },
        copied_block: copied_index(&ctx, ui),
        surface: s.surface,
        opacity: s.opacity,
        border_opacity: (s.inner_border_opacity.clamp(0., 1.) * 1000.).round() as u16,
        border_width: (s.border_width * 10.).round() as u16,
        font_scale: (s.font_scale.clamp(0.9, 1.25) * 100.).round() as u16,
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
        return true;
    }

    let row_h = super::scaled_row_h();
    let code_row_h = super::scaled_code_row_h();
    let code_sz = super::scaled_code();
    let inline_h = (INLINE_HEIGHT * super::font_scale()).round();
    let inline_ascent = INLINE_ASCENT * super::font_scale();
    let overflow = (ctx.total - view).max(ctx.latest);
    let offset = (ctx.latest.min(overflow) + ctx.scroll as f32 * row_h).clamp(0., overflow);
    let left = b.x + 23.;
    let vp_clip = Clip::from_f32(left - 10., top, right - left + 20., view);
    let mut geometry = ctx
        .cache
        .as_mut()
        .map(|c| std::mem::take(&mut c.geometry))
        .unwrap_or_default();
    geometry.clear();
    let mut waiting_at = None;
    let mut spinner_at = None;
    let code_bg_rgb = mix(s.surface, s.ink, 0.09);
    let code_bg = paint(code_bg_rgb, a);
    let code_header_rgb = mix(s.surface, s.ink, CODE_HEADER_TINT);
    let code_header_bg = paint(code_header_rgb, a);
    let inline_bg = paint(mix(s.surface, s.ink, 0.14), a);
    let liquid = s.is_liquid() && !s.contrast;
    let border_scale = s.inner_border_opacity.clamp(0., 1.);
    let border_w = s.border_width.clamp(0.5, 2.0);
    let liquid_inline_bg = paint(s.ink, a * 0.085);
    let liquid_inline_rim = paint(s.ink, a * 0.11 * border_scale);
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
        if matches!(block.kind, Kind::Steps)
            && let Some(meta) = &block.steps
        {
            let bw = (right - left).max(120.);
            let target_idx = ctx.steps_targets.len();
            let hot = ui.hover == Hit::ToggleSteps(target_idx);
            let border_scale_inner = s.inner_border_opacity.clamp(0., 1.);
            let border_w_inner = s.border_width.clamp(0.5, 2.0);
            let format_dur = |ms: u64| -> String {
                if ms < 10_000 {
                    let tenths = ((ms + 50) / 100).max(1);
                    if tenths.is_multiple_of(10) {
                        format!("{}s", tenths / 10)
                    } else {
                        format!("{:.1}s", tenths as f32 / 10.)
                    }
                } else {
                    format!("{}s", (ms + 500) / 1000)
                }
            };
            if meta.expanded {
                let bh = block.height();
                let card = round(left - 2., y, bw + 4., bh, RADIUS_LG + 2.);
                fill(p, &card, &paint(s.ink, a * 0.055));
                if border_scale_inner > 0.005 {
                    super::stroke(
                        p,
                        &card,
                        &paint(s.ink, a * 0.14 * border_scale_inner),
                        border_w_inner,
                    );
                }
                let hdr_text = if meta.running {
                    "Hide steps".to_owned()
                } else {
                    let count = meta.rows.len();
                    format!(
                        "{count} {} · {}",
                        if count == 1 { "step" } else { "steps" },
                        format_dur(meta.total_ms)
                    )
                };
                let hdr_col = paint(
                    if !meta.running && meta.has_failed {
                        s.danger()
                    } else {
                        s.ink
                    },
                    a * if hot {
                        0.95
                    } else if !meta.running && meta.has_failed {
                        0.90
                    } else {
                        ALPHA_DIM
                    },
                );
                let hdr_x = if meta.running {
                    right - super::widgets::text_width(f, &hdr_text, FONT_META) - 18.
                } else {
                    let ix = left + 15.;
                    let iy = y + 14.;
                    if meta.has_failed {
                        let fc = paint(s.danger(), a);
                        super::line(p, &[(ix - 3., iy - 3.), (ix + 3., iy + 3.)], 1.4, &fc);
                        super::line(p, &[(ix + 3., iy - 3.), (ix - 3., iy + 3.)], 1.4, &fc);
                    } else {
                        let sc = paint(s.success(), a * 0.92);
                        super::line(
                            p,
                            &[(ix - 3.5, iy), (ix - 1., iy + 2.5), (ix + 3.5, iy - 2.5)],
                            1.4,
                            &sc,
                        );
                    }
                    left + 28.
                };
                label_kind_clipped(
                    p,
                    f,
                    &hdr_text,
                    (hdr_x, y + 18.),
                    FONT_META,
                    FaceKind::Regular,
                    &hdr_col,
                    vp_clip,
                );
                let cx = hdr_x + super::widgets::text_width(f, &hdr_text, FONT_META) + 9.;
                super::line(
                    p,
                    &[(cx - 3., y + 12.5), (cx, y + 15.5), (cx + 3., y + 12.5)],
                    1.3,
                    &hdr_col,
                );
                // Vertical connector line between step icons.
                if meta.rows.len() > 1 {
                    let conn_x = left + 14.5;
                    let cy0 = y + Block::STEPS_HEADER_H + 17.;
                    let cy1 = y
                        + Block::STEPS_HEADER_H
                        + (meta.rows.len() - 1) as f32 * Block::STEPS_ROW_H
                        + 6.;
                    rect_clipped(
                        p,
                        conn_x,
                        cy0,
                        RULE,
                        (cy1 - cy0).max(0.),
                        &paint(s.ink, a * 0.14),
                        vp_clip,
                    );
                }
                for (ri, sr) in meta.rows.iter().enumerate() {
                    let ry = y + Block::STEPS_HEADER_H + ri as f32 * Block::STEPS_ROW_H;
                    let row_cy = ry + Block::STEPS_ROW_H * 0.5;
                    if sr.running {
                        let hl = round(left + 2., ry, bw - 4., Block::STEPS_ROW_H - 1., 6.);
                        fill(p, &hl, &paint(s.ink, a * 0.08));
                    } else if sr.failed {
                        let hl = round(left + 2., ry, bw - 4., Block::STEPS_ROW_H - 1., 6.);
                        fill(p, &hl, &paint(s.danger(), a * 0.14));
                    }
                    let ix = left + 15.;
                    if sr.failed {
                        let fc = paint(s.danger(), a);
                        super::line(
                            p,
                            &[(ix - 3.5, row_cy - 3.5), (ix + 3.5, row_cy + 3.5)],
                            1.5,
                            &fc,
                        );
                        super::line(
                            p,
                            &[(ix + 3.5, row_cy - 3.5), (ix - 3.5, row_cy + 3.5)],
                            1.5,
                            &fc,
                        );
                    } else if sr.running {
                        spinner_at = Some((ix, row_cy));
                    } else {
                        let sc = paint(s.success(), a * 0.95);
                        super::line(
                            p,
                            &[
                                (ix - 4., row_cy),
                                (ix - 1.2, row_cy + 2.8),
                                (ix + 4., row_cy - 3.),
                            ],
                            1.5,
                            &sc,
                        );
                    }
                    let dur_text = format_dur(sr.elapsed_ms);
                    let dur_w = super::widgets::text_width(f, &dur_text, FONT_META);
                    let dur_x = right - 10. - dur_w;
                    let verb_col = if sr.failed {
                        paint(s.danger(), a)
                    } else {
                        paint(s.muted(), a)
                    };
                    let vw = super::widgets::text_width(f, &sr.verb, FONT_NOTICE);
                    label_kind_clipped(
                        p,
                        f,
                        &sr.verb,
                        (left + 28., row_cy + 4.5),
                        FONT_NOTICE,
                        FaceKind::Regular,
                        &verb_col,
                        vp_clip,
                    );
                    let target_x = left + 28. + vw + 7.;
                    let target_w = (dur_x - target_x - 10.).max(20.);
                    let (fitted_t, _) =
                        fitted_kind(f, &sr.target, FONT_META, FaceKind::Mono, target_w);
                    label_kind_clipped(
                        p,
                        f,
                        &fitted_t,
                        (target_x, row_cy + 4.),
                        FONT_META,
                        FaceKind::Mono,
                        &paint(s.ink, a * if sr.running { 0.96 } else { 0.88 }),
                        vp_clip,
                    );
                    label_kind_clipped(
                        p,
                        f,
                        &dur_text,
                        (dur_x, row_cy + 4.),
                        FONT_META,
                        FaceKind::Regular,
                        &paint(s.muted(), a * 0.85),
                        vp_clip,
                    );
                }
                ctx.steps_targets.push(StepsTarget {
                    x: left - 2.,
                    y,
                    w: bw + 4.,
                    h: Block::STEPS_HEADER_H,
                    turn_index: meta.turn_index,
                });
            } else if meta.running {
                // Compact 1-line live activity ticker + clickable step count sub-line.
                let active = meta
                    .rows
                    .iter()
                    .rev()
                    .find(|r| r.running)
                    .or_else(|| meta.rows.last());
                let row_cy = y + 12.;
                spinner_at = Some((left + 7., row_cy));
                if let Some(sr) = active {
                    let dur_text = format_dur(sr.elapsed_ms);
                    let dur_w = super::widgets::text_width(f, &dur_text, FONT_NOTICE);
                    let dur_x = right - 24. - dur_w;
                    let vw = super::widgets::text_width(f, &sr.verb, FONT_NOTICE);
                    label_kind_clipped(
                        p,
                        f,
                        &sr.verb,
                        (left + 21., row_cy + 4.5),
                        FONT_NOTICE,
                        FaceKind::Regular,
                        &paint(s.muted(), a),
                        vp_clip,
                    );
                    let tx = left + 21. + vw + 7.;
                    let tw = (dur_x - tx - 10.).max(20.);
                    let (ft, _) = fitted_kind(f, &sr.target, FONT_META, FaceKind::Mono, tw);
                    label_kind_clipped(
                        p,
                        f,
                        &ft,
                        (tx, row_cy + 4.),
                        FONT_META,
                        FaceKind::Mono,
                        &paint(s.ink, a * 0.96),
                        vp_clip,
                    );
                    label_kind_clipped(
                        p,
                        f,
                        &dur_text,
                        (dur_x, row_cy + 4.),
                        FONT_NOTICE,
                        FaceKind::Regular,
                        &paint(s.muted(), a),
                        vp_clip,
                    );
                    waiting_at = Some((right - 14., row_cy + 4.));
                }
                let total = meta.rows.len();
                let done = meta.rows.iter().filter(|r| !r.running).count();
                let sub = if total <= 1 {
                    "Step 1 · Show steps".to_owned()
                } else {
                    format!("Step {total} · {done} completed")
                };
                let sub_col = paint(s.ink, a * if hot { 0.92 } else { 0.56 });
                let sub_w = super::widgets::text_width(f, &sub, FONT_META);
                label_kind_clipped(
                    p,
                    f,
                    &sub,
                    (left + 21., y + 34.),
                    FONT_META,
                    FaceKind::Regular,
                    &sub_col,
                    vp_clip,
                );
                let ax = left + 21. + sub_w + 7.;
                super::line(
                    p,
                    &[(ax, y + 27.5), (ax + 3.2, y + 30.2), (ax, y + 32.9)],
                    1.3,
                    &sub_col,
                );
                ctx.steps_targets.push(StepsTarget {
                    x: left,
                    y,
                    w: bw,
                    h: Block::STEPS_COMPACT_H,
                    turn_index: meta.turn_index,
                });
            } else {
                // Finished collapsed summary pill (`✓ 3 steps · 6s ▸`).
                let count = meta.rows.len();
                let pill_text = format!(
                    "{count} {} · {}",
                    if count == 1 { "step" } else { "steps" },
                    format_dur(meta.total_ms)
                );
                let tw = super::widgets::text_width(f, &pill_text, FONT_META);
                let pw = 24. + tw + 16.;
                let ph = Block::STEPS_PILL_H;
                let pill = round(left, y, pw, ph, ph / 2.);
                let base_rgb = if meta.has_failed { s.danger() } else { s.ink };
                fill(
                    p,
                    &pill,
                    &paint(
                        base_rgb,
                        a * if meta.has_failed {
                            0.14
                        } else if hot {
                            0.11
                        } else {
                            0.065
                        },
                    ),
                );
                if border_scale_inner > 0.005 || meta.has_failed {
                    super::stroke(
                        p,
                        &pill,
                        &paint(
                            base_rgb,
                            a * if meta.has_failed {
                                0.35
                            } else {
                                0.14 * border_scale_inner
                            },
                        ),
                        border_w_inner,
                    );
                }
                let iy = y + ph / 2.;
                let ix = left + 12.;
                if meta.has_failed {
                    let fc = paint(s.danger(), a);
                    super::line(p, &[(ix - 3., iy - 3.), (ix + 3., iy + 3.)], 1.4, &fc);
                    super::line(p, &[(ix + 3., iy - 3.), (ix - 3., iy + 3.)], 1.4, &fc);
                } else {
                    let sc = paint(s.success(), a * 0.92);
                    super::line(
                        p,
                        &[(ix - 3.5, iy), (ix - 1., iy + 2.5), (ix + 3.5, iy - 2.5)],
                        1.4,
                        &sc,
                    );
                }
                let tc = paint(s.ink, a * if hot { 0.96 } else { ALPHA_DIM });
                label_kind_clipped(
                    p,
                    f,
                    &pill_text,
                    (left + 22., iy + 4.),
                    FONT_META,
                    FaceKind::Regular,
                    &tc,
                    vp_clip,
                );
                let ax = left + 22. + tw + 6.;
                super::line(
                    p,
                    &[(ax, iy - 2.5), (ax + 2.8, iy), (ax, iy + 2.5)],
                    1.3,
                    &tc,
                );
                ctx.steps_targets.push(StepsTarget {
                    x: left,
                    y,
                    w: pw,
                    h: ph,
                    turn_index: meta.turn_index,
                });
            }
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
            let start_row = ((top - (y + Block::CODE_HEADER_H)) / code_row_h)
                .floor()
                .max(0.) as usize;
            let visible_rows = ((view / code_row_h).ceil() as usize).saturating_add(3);
            if code_clip.y1 > code_clip.y0 {
                for (i, range) in block
                    .code_lines
                    .iter()
                    .enumerate()
                    .skip(start_row)
                    .take(visible_rows)
                {
                    let base = y + Block::CODE_HEADER_H + CODE_BASE + i as f32 * code_row_h;
                    // At scroll boundaries avoid stray descenders under the header.
                    // Keep partial rows in very short views so every line remains reachable.
                    if view >= Block::CODE_HEADER_H + 2. * code_row_h + SPACE_XS
                        && (base - CODE_BASE < code_clip.y0 as f32
                            || base - CODE_BASE + code_row_h > code_clip.y1 as f32)
                    {
                        continue;
                    }
                    if let Some(code) = &block.raw_text {
                        geometry.start_row(block_idx, i, base - CODE_BASE, code_row_h, code_clip);
                        geometry.span(
                            f,
                            left + SPACE_SM,
                            &code[range.clone()],
                            FaceKind::Mono,
                            code_sz,
                        );
                        label_kind_clipped(
                            p,
                            f,
                            &code[range.clone()],
                            (left + SPACE_SM, base),
                            code_sz,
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
        let start = ((top - y) / row_h).floor().max(0.) as usize;
        let visible_rows = ((view / row_h).ceil() as usize).saturating_add(2);
        let has_quote_header = question && block.row_quotes.first().copied().unwrap_or(false);
        let mut rows = block
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(visible_rows)
            .filter_map(|(i, row)| {
                let q_gap = if has_quote_header && i > 0 {
                    QUESTION_QUOTE_GAP
                } else {
                    0.
                };
                let base = y
                    + SPACE_XL
                    + if question { QUESTION_PAD_Y } else { 0. }
                    + i as f32 * row_h
                    + q_gap;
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
                let pad_x = if liquid {
                    QUESTION_PAD_X + 2.
                } else {
                    QUESTION_PAD_X
                };
                let r = (if liquid { 16. } else { RADIUS_PILL }).min(h / 2.);
                let bx = x - pad_x;
                let bw = block.width + 2. * pad_x;
                let bubble = round(bx, start, bw, h, r);
                if liquid {
                    fill(p, &bubble, &paint(s.ink, a * 0.075));
                    let edge_a = a * 0.12 * border_scale;
                    if edge_a > 0.001 {
                        super::stroke(p, &bubble, &paint(s.ink, edge_a), border_w);
                    }
                } else {
                    let tint = if s.material.is_some() {
                        mix(s.surface, s.blue, 0.25)
                    } else {
                        mix(s.surface, s.ink, 0.14)
                    };
                    fill(p, &bubble, &paint(tint, a));
                    let edge_a = a * ALPHA_WASH * border_scale;
                    if edge_a > 0.001 {
                        super::stroke(p, &bubble, &paint(s.ink, edge_a), border_w);
                    }
                }
            }
        }
        let tone = match block.kind {
            Kind::Question => s.ink,
            Kind::Details | Kind::Waiting => s.muted(),
            Kind::Error => s.danger(),
            Kind::Answer | Kind::CodeBlock | Kind::CopyButton | Kind::Steps => s.ink,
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
            let is_quote_row = block.row_quotes.get(i).copied().unwrap_or(false);
            if is_quote_row && question {
                let bar = round(x, base - 13.5, 2.2, 18., 1.1);
                let bar_color = mix(s.info(), [255, 255, 255], if liquid { 0.16 } else { 0. });
                fill(p, &bar, &paint(bar_color, a * 0.95));
            } else if is_quote_row {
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
            if block.kind != Kind::Waiting {
                geometry.start_row(block_idx, i, base - 15., TRANSCRIPT_ROW_H, vp_clip);
            }
            for piece in row {
                let px = x + piece.x;
                let (face, size) = if is_quote_row && question {
                    (FaceKind::Mono, code_sz)
                } else {
                    span_face(piece.style)
                };
                if block.kind != Kind::Waiting {
                    geometry.span(f, px, &piece.text, face, size);
                }
                if is_quote_row && question {
                    let quote_ink = paint(
                        if liquid {
                            s.muted()
                        } else {
                            mix(s.info(), [255, 255, 255], 0.08)
                        },
                        a,
                    );
                    label_kind_clipped(
                        p,
                        f,
                        &piece.text,
                        (px, base),
                        size,
                        face,
                        &quote_ink,
                        vp_clip,
                    );
                    continue;
                }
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
                        if liquid {
                            let chip = round(
                                px - CODE_PAD - 0.5,
                                base - inline_ascent - 0.5,
                                piece.w + (CODE_PAD + 0.5) * 2.,
                                inline_h + 1.0,
                                5.5,
                            );
                            fill(p, &chip, &liquid_inline_bg);
                            if border_scale > 0.01 {
                                super::stroke(
                                    p,
                                    &chip,
                                    &liquid_inline_rim,
                                    (border_w * 0.8).max(0.5),
                                );
                            }
                        } else {
                            fill(
                                p,
                                &round(
                                    px - CODE_PAD,
                                    base - inline_ascent,
                                    piece.w + CODE_PAD * 2.,
                                    inline_h,
                                    RADIUS_SM,
                                ),
                                &inline_bg,
                            );
                        }
                        label_kind_clipped(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            size,
                            face,
                            &paint(
                                if liquid {
                                    s.ink
                                } else {
                                    mix(s.surface, s.ink, 0.94)
                                },
                                a,
                            ),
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
    geometry.highlight(p, ui, a, vp_clip);
    if overflow > 0. {
        let h = (view * view / (overflow + view)).max(14.);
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
    let (mut pixels, mut copy_targets, mut link_targets, mut steps_targets) = ctx
        .cache
        .take()
        .map(|old| {
            (
                old.pixels,
                old.copy_targets,
                old.link_targets,
                old.steps_targets,
            )
        })
        .unwrap_or_default();
    pixels.clear();
    pixels.reserve(rw * rh);
    copy_targets.clone_from(ctx.copy_targets);
    link_targets.clone_from(ctx.link_targets);
    steps_targets.clone_from(ctx.steps_targets);
    for dy in 0..rh {
        pixels.extend_from_slice(&rows[clip_rect.y as usize + dy][rx..rx + rw]);
    }
    *ctx.cache = Some(TranscriptCache {
        geometry,
        key: cache_key,
        rect: clip_rect,
        details: b.details,
        waiting_at,
        spinner_at,
        copy_targets,
        link_targets,
        steps_targets,
        pixels,
    });
    draw_waiting(p, f, ui, a, right, &ctx);
    true
}

fn draw_waiting(p: &mut Pixmap, f: &mut Font, ui: &Ui, a: f32, right: f32, ctx: &DrawContext<'_>) {
    let s = &ui.style;
    if let Some((sx, sy)) = ctx.cache.as_ref().and_then(|c| c.spinner_at) {
        if let Some(ring) = PathBuilder::from_circle(sx, sy, 5.5) {
            super::stroke(p, &ring, &paint(s.ink, a * 0.22), 1.4);
        }
        let mut arc = PathBuilder::new();
        // `ctx.phase` wraps modulo TAU, so keep an integer multiplier to avoid jumps.
        let start = ctx.phase as f64;
        for step in 0..=24 {
            let ang = start + (step as f64 / 24.) * std::f64::consts::PI * 0.9;
            let px = sx + (ang.cos() as f32) * 5.5;
            let py = sy + (ang.sin() as f32) * 5.5;
            if step == 0 {
                arc.move_to(px, py);
            } else {
                arc.line_to(px, py);
            }
        }
        if let Some(path) = arc.finish() {
            super::stroke(p, &path, &paint(s.ink, a * 0.92), 1.5);
        }
    }
    let Some((x, base)) = ctx.cache.as_ref().and_then(|c| c.waiting_at) else {
        return;
    };
    if ctx.cache.as_ref().and_then(|c| c.spinner_at).is_none() {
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
    }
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
                    steps_targets: &mut Vec::new(),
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
