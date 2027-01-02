use super::blocks::{Block, Kind, metrics::*, span_face};
use super::tokens::{
    ALPHA_COPIED, ALPHA_DIM, ALPHA_PRESSED, ALPHA_WASH, CODE_HEADER_TINT, CODE_PAD, CODE_ROW_H,
    FONT_CODE, FONT_META, FONT_NOTICE, MIN_TARGET, RADIUS_LG, RADIUS_PILL, RADIUS_SM, RULE,
    SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS,
};
use super::{
    Clip, Damage, Rgb, fill, fitted_kind, format_secs, label, label_kind_clipped, mix, paint,
    rect_clipped, round,
};
use crate::{
    font::{FaceKind, Font},
    format::SpanStyle,
    motion::{Ease, durations, error_shake_x},
    ui::{Bounds, GLASS_TEXT_OPACITY, HEIGHT, Hit, TOP, Ui, WIDTH},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tiny_skia::{
    FillRule, Mask, Path, PathBuilder, Pixmap, PremultipliedColorU8, Stroke, Transform,
};

#[derive(Clone, Copy)]
struct DrawerAnim {
    expanded: bool,
    start: Instant,
    until: Instant,
}

thread_local! {
    static STEP_DRAWERS: RefCell<HashMap<(usize, usize), DrawerAnim>> =
        RefCell::new(HashMap::new());
    static CODE_ARRIVALS: RefCell<HashMap<(u64, usize), (Instant, Instant)>> =
        RefCell::new(HashMap::new());
    static LAST_CHAT_MARKER: RefCell<ChatMarker> = const { RefCell::new(ChatMarker::new()) };
}

struct ChatMarker {
    turn: u64,
    history_len: usize,
    first_question: String,
    has_first: bool,
}

impl ChatMarker {
    const fn new() -> Self {
        Self {
            turn: 0,
            history_len: 0,
            first_question: String::new(),
            has_first: false,
        }
    }

    fn update_and_reset(&mut self, ui: &Ui) -> bool {
        let first_q = ui
            .history
            .first()
            .map(|c| c.question.as_str())
            .or_else(|| (!ui.chat.question.is_empty()).then_some(ui.chat.question.as_str()));
        let reset = ui.turn < self.turn
            || ui.history.len() < self.history_len
            || match (self.has_first, first_q) {
                (true, Some(q)) => q != self.first_question.as_str(),
                (true, None) => true,
                (false, _) => false,
            };
        self.turn = ui.turn;
        self.history_len = ui.history.len();
        match first_q {
            Some(q) => {
                if !self.has_first || self.first_question != q {
                    self.first_question.clear();
                    self.first_question.push_str(q);
                    self.has_first = true;
                }
            }
            None => {
                self.first_question.clear();
                self.has_first = false;
            }
        }
        reset
    }
}

fn reset_anim_caches_if_needed(ui: &Ui) {
    let reset = LAST_CHAT_MARKER.with(|m| m.borrow_mut().update_and_reset(ui));
    if reset {
        STEP_DRAWERS.with(|m| m.borrow_mut().clear());
        CODE_ARRIVALS.with(|m| m.borrow_mut().clear());
    }
}

pub(super) fn drawer_animating(now: Instant) -> bool {
    STEP_DRAWERS.with(|m| m.borrow().values().any(|s| now < s.until))
}

fn step_drawer_progress(
    turn_index: usize,
    step_index: usize,
    expanded: bool,
    now: Instant,
    speed: f32,
) -> (f32, Option<Instant>) {
    if !expanded || !speed.is_finite() || speed <= 0. {
        STEP_DRAWERS.with(|m| {
            m.borrow_mut().insert(
                (turn_index, step_index),
                DrawerAnim {
                    expanded,
                    start: now,
                    until: now,
                },
            );
        });
        return (if expanded { 1. } else { 0. }, None);
    }
    let dur_ms = 240. * speed;
    let dur = Duration::from_secs_f32(dur_ms / 1000.);
    STEP_DRAWERS.with(|m| {
        let mut map = m.borrow_mut();
        let entry = map.entry((turn_index, step_index)).or_insert(DrawerAnim {
            expanded,
            start: now,
            until: now,
        });
        if entry.expanded != expanded {
            entry.expanded = expanded;
            entry.start = now;
            entry.until = now + dur;
        }
        if now >= entry.until {
            (1., None)
        } else {
            let elapsed_ms = now.saturating_duration_since(entry.start).as_secs_f32() * 1000.;
            let t = Ease::OutCubic.apply((elapsed_ms / dur_ms).clamp(0., 1.));
            (t, Some(entry.until))
        }
    })
}

fn code_reveal_progress(
    turn: u64,
    block_idx: usize,
    now: Instant,
    speed: f32,
) -> (f32, Option<Instant>) {
    if !speed.is_finite() || speed <= 0. {
        return (1., None);
    }
    let dur_ms = durations::CODE_REVEAL * speed;
    let dur = Duration::from_secs_f32(dur_ms / 1000.);
    CODE_ARRIVALS.with(|m| {
        let mut map = m.borrow_mut();
        if map.len() > 64 {
            map.retain(|&(t, _), _| t == turn);
        }
        let (start, until) = *map
            .entry((turn, block_idx))
            .or_insert_with(|| (now, now + dur));
        if now >= until {
            (1., None)
        } else {
            let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.;
            let t = Ease::OutCubic.apply((elapsed_ms / dur_ms).clamp(0., 1.));
            (0.28 + 0.72 * t, Some(until))
        }
    })
}

#[inline]
fn note_anim(until_out: &mut Option<Instant>, end: Instant) {
    *until_out = Some(match *until_out {
        Some(prev) => prev.max(end),
        None => end,
    });
}

#[inline]
fn fill_m(p: &mut Pixmap, path: &Path, brush: &tiny_skia::Paint, mask: Option<&Mask>) {
    if mask.is_none() {
        fill(p, path, brush);
    } else {
        p.fill_path(path, brush, FillRule::Winding, Transform::identity(), mask);
    }
}

#[inline]
fn stroke_m(p: &mut Pixmap, path: &Path, brush: &tiny_skia::Paint, w: f32, mask: Option<&Mask>) {
    if mask.is_none() {
        super::stroke(p, path, brush, w);
    } else {
        p.stroke_path(
            path,
            brush,
            &Stroke {
                width: w,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            },
            Transform::identity(),
            mask,
        );
    }
}

#[inline]
fn line_m(
    p: &mut Pixmap,
    points: &[(f32, f32)],
    w: f32,
    brush: &tiny_skia::Paint,
    mask: Option<&Mask>,
) {
    let Some(&(x0, y0)) = points.first() else {
        return;
    };
    let mut b = PathBuilder::new();
    b.move_to(x0, y0);
    for &(x, y) in &points[1..] {
        b.line_to(x, y);
    }
    if let Some(path) = b.finish() {
        stroke_m(p, &path, brush, w, mask);
    }
}

fn make_clip_mask(x: f32, y: f32, w: f32, h: f32) -> Option<Mask> {
    let r = tiny_skia::Rect::from_xywh(
        x.max(0.),
        y.max(0.),
        w.max(0.).min(WIDTH as f32),
        h.max(0.).min(HEIGHT as f32),
    )?;
    let mut mask = Mask::new(WIDTH, HEIGHT)?;
    let path = PathBuilder::from_rect(r);
    mask.fill_path(&path, FillRule::Winding, false, Transform::identity());
    Some(mask)
}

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
    pub step_index: Option<usize>,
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
    optical_intensity: u8,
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
    pub scroll_offset_px: Option<f32>,
    pub seconds: u64,
    pub phase: f32,
    pub now: Instant,
    pub cache: &'a mut Option<TranscriptCache>,
    pub copy_targets: &'a mut Vec<CopyTarget>,
    pub link_targets: &'a mut Vec<LinkTarget>,
    pub steps_targets: &'a mut Vec<StepsTarget>,
    pub anim_until: &'a mut Option<Instant>,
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
        && !c.pixels.is_empty()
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
    reset_anim_caches_if_needed(ui);
    if ctx.blocks.is_empty() || a <= 0. {
        if ui.history.is_empty() && ui.chat.steps.is_empty() {
            STEP_DRAWERS.with(|m| m.borrow_mut().clear());
            CODE_ARRIVALS.with(|m| m.borrow_mut().clear());
        }
        return false;
    }
    let top = TOP + super::tokens::TRANSCRIPT_TOP;
    let view = (b.h - b.field_h - b.chip_h - b.approval_h - super::tokens::TRANSCRIPT_RESERVED)
        .min(ctx.total);
    if view < CODE_ROW_H {
        return false;
    }
    let s = &ui.style;
    let speed = if s.speed.is_finite() && s.speed > 0. {
        s.speed
    } else {
        0.
    };
    let reduced = speed <= 0.;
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
            && matches!(
                ui.hover,
                Hit::Details | Hit::Link(_) | Hit::CopyBlock(_) | Hit::ToggleSteps(_)
            ),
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
        optical_intensity: (s.optical_intensity * 100.).round() as u8,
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
    let pulse_anim = !reduced
        && (ctx.scroll_offset_px.is_some()
            || ui.motion.reopen_pulse.active(ctx.now)
            || ui.motion.stream_reveal.active(ctx.now)
            || ui.motion.complete_pulse.active(ctx.now)
            || ui.motion.stop_pulse.active(ctx.now)
            || ui.motion.regenerate_pulse.active(ctx.now)
            || ui.motion.error_pulse.active(ctx.now)
            || ui.motion.retry_pulse.active(ctx.now));
    let copy_t = if !reduced && cache_key.copied_block.is_some() {
        ui.copy_pulse.progress(ctx.now)
    } else {
        None
    };
    let mut anim_active = pulse_anim || copy_t.is_some();
    let active_start: usize = ctx.history_groups.iter().map(Vec::len).sum();
    if !reduced {
        for pulse in [
            ui.motion.reopen_pulse,
            ui.motion.stream_reveal,
            ui.motion.complete_pulse,
            ui.motion.stop_pulse,
            ui.motion.regenerate_pulse,
            ui.motion.error_pulse,
            ui.motion.retry_pulse,
        ] {
            if let Some(d) = pulse.deadline(ctx.now) {
                note_anim(ctx.anim_until, d);
            }
        }
        // Check if any active block has an in-flight timestamp-driven transition.
        let check_steps = |meta: &super::blocks::StepsMeta| -> bool {
            let mut active = false;
            if let Some(arr) = meta.arrived_at {
                let end = arr + Duration::from_secs_f32((durations::STEPS_ARRIVE * speed) / 1000.);
                if ctx.now < end {
                    active = true;
                }
            }
            if let Some(col) = meta.collapsed_at {
                let end =
                    col + Duration::from_secs_f32((durations::STEPS_COLLAPSE * speed) / 1000.);
                if ctx.now < end {
                    active = true;
                }
            }
            for sr in &meta.rows {
                if let Some(done) = sr.completed_at {
                    let end = done
                        + Duration::from_secs_f32((durations::STEP_CHECK_DRAW * speed) / 1000.);
                    if ctx.now < end {
                        active = true;
                    }
                }
                if let Some(fail) = sr.failed_at {
                    let end = fail
                        + Duration::from_secs_f32((durations::STEP_FAIL_PULSE * speed) / 1000.);
                    if ctx.now < end {
                        active = true;
                    }
                }
            }
            active
        };
        if drawer_animating(ctx.now) {
            anim_active = true;
        }
        for blk in ctx.history_groups.iter().flatten().chain(ctx.blocks) {
            if let Some(sub) = blk.submitted_at {
                let end = sub + Duration::from_secs_f32((durations::USER_MSG * speed) / 1000.);
                if ctx.now < end {
                    anim_active = true;
                }
            }
            if let Some(meta) = &blk.steps
                && check_steps(meta)
            {
                anim_active = true;
            }
        }
        if !anim_active {
            // Also check active code-block reveal timers so newly arrived code blocks don't hit cache prematurely.
            CODE_ARRIVALS.with(|m| {
                let map = m.borrow();
                if map
                    .iter()
                    .any(|(&(t, _), &(_, until))| t == ui.turn && ctx.now < until)
                {
                    anim_active = true;
                }
            });
        }
    }
    if !anim_active && restore_cached(p, b, &mut ctx, &cache_key, clip_rect) {
        let (waiting_at, spinner_at) = ctx
            .cache
            .as_ref()
            .map_or((None, None), |c| (c.waiting_at, c.spinner_at));
        draw_waiting(p, f, ui, a, right, &ctx, waiting_at, spinner_at);
        return true;
    }

    // Reopening conversation (#11): gentle alpha & rise modulation.
    let (reopen_a, reopen_dy) =
        if !reduced && let Some(t) = ui.motion.reopen_pulse.progress(ctx.now) {
            let rp = Ease::OutCubic.apply(t);
            (0.35 + 0.65 * rp, ((1. - rp) * 8.).round())
        } else {
            (1., 0.)
        };
    let eff_a = a * reopen_a;
    // Regenerate (#33) / Retry (#35) cross-fade modulation on active turn.
    let turn_swap_a = if !reduced {
        let regen = ui
            .motion
            .regenerate_pulse
            .progress(ctx.now)
            .map_or(1., |t| 0.45 + 0.55 * Ease::OutCubic.apply(t));
        let retry = ui
            .motion
            .retry_pulse
            .progress(ctx.now)
            .map_or(1., |t| 0.45 + 0.55 * Ease::OutCubic.apply(t));
        let stop = ui
            .motion
            .stop_pulse
            .progress(ctx.now)
            .map_or(1., |t| 0.85 + 0.15 * Ease::OutCubic.apply(t));
        regen.min(retry).min(stop)
    } else {
        1.
    };

    let row_h = super::scaled_row_h();
    let code_row_h = super::scaled_code_row_h();
    let code_sz = super::scaled_code();
    let inline_h = (INLINE_HEIGHT * super::font_scale()).round();
    let inline_ascent = INLINE_ASCENT * super::font_scale();
    let overflow = (ctx.total - view).max(ctx.latest);
    let discrete_offset =
        (ctx.latest.min(overflow) + ctx.scroll as f32 * row_h).clamp(0., overflow);
    let offset = ctx
        .scroll_offset_px
        .unwrap_or(discrete_offset)
        .clamp(0., overflow);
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
    let code_bg = paint(code_bg_rgb, eff_a);
    let code_header_rgb = mix(s.surface, s.ink, CODE_HEADER_TINT);
    let code_header_bg = paint(code_header_rgb, eff_a);
    let inline_bg = paint(mix(s.surface, s.ink, 0.14), eff_a);
    let liquid = s.is_liquid() && !s.contrast;
    let border_scale = s.inner_border_opacity.clamp(0., 1.);
    let border_w = s.border_width.clamp(0.5, 2.0);
    let liquid_inline_bg = paint(s.ink, eff_a * 0.085);
    let liquid_inline_rim = paint(s.ink, eff_a * 0.11 * border_scale);
    let table_head_bg = paint(mix(s.surface, s.ink, 0.08), eff_a);
    let table_rule = paint(s.ink, eff_a * 0.12);
    let quote_rail = paint(s.ink, eff_a * 0.28);
    let link_ink = paint(s.info(), eff_a);

    let hot_link_ink = paint(
        if cache_key.pressed {
            s.ink
        } else {
            mix(s.info(), s.ink, 0.25)
        },
        eff_a,
    );
    for (block_idx, block) in ctx
        .history_groups
        .iter()
        .flatten()
        .chain(ctx.blocks)
        .enumerate()
    {
        let is_active_turn = block_idx >= active_start;
        let mut y = top + block.top - offset + reopen_dy;
        let mut block_a = eff_a * if is_active_turn { turn_swap_a } else { 1. };
        if y + block.height() < top || y > top + view {
            continue;
        }
        // User message entrance (#25): rise +10px -> 0 and fade 0 -> 1.
        if block.kind == Kind::Question
            && !reduced
            && let Some(sub) = block.submitted_at
        {
            let dur_ms = durations::USER_MSG * speed;
            let elapsed_ms = ctx.now.saturating_duration_since(sub).as_secs_f32() * 1000.;
            if elapsed_ms < dur_ms {
                let t = Ease::OutCubic.apply((elapsed_ms / dur_ms).clamp(0., 1.));
                y += (1. - t) * 10.;
                block_a *= t;
                anim_active = true;
                note_anim(
                    ctx.anim_until,
                    sub + Duration::from_secs_f32(dur_ms / 1000.),
                );
            }
        }
        // Error message entrance (#34): horizontal damped shake + smooth fade.
        let error_dx = if block.kind == Kind::Error
            && !reduced
            && let Some(et) = ui.motion.error_pulse.progress(ctx.now)
        {
            block_a *= 0.25 + 0.75 * Ease::OutCubic.apply((et / 0.45).min(1.));
            error_shake_x(et, 5.0)
        } else {
            0.
        };
        if matches!(block.kind, Kind::Steps)
            && let Some(meta) = &block.steps
        {
            let bw = (right - left).max(120.);
            let hdr_target_idx = ctx.steps_targets.len();
            let hot = ui.hover == Hit::ToggleSteps(hdr_target_idx);
            let border_scale_inner = s.inner_border_opacity.clamp(0., 1.);
            let border_w_inner = s.border_width.clamp(0.5, 1.5);
            let light_glass = crate::ui::contrast_ratio(s.surface, [0; 3])
                > crate::ui::contrast_ratio(s.surface, [255; 3]);
            // Polarity-aware recessed surface well: denser when glass opacity is low.
            let op_frac = s.opacity as f32 / 100.;
            let well_rgb = if light_glass {
                [255, 255, 255]
            } else {
                [0, 0, 0]
            };
            let well_alpha = if light_glass {
                (0.30 - op_frac * 0.12).clamp(0.12, 0.30)
            } else {
                (0.28 - op_frac * 0.14).clamp(0.10, 0.28)
            };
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
            // Tool group arrival (#36): unfold & fade in cleanly.
            let (arrive_p, arriving) = if !reduced && let Some(arr) = meta.arrived_at {
                let dur_ms = durations::STEPS_ARRIVE * speed;
                let elapsed_ms = ctx.now.saturating_duration_since(arr).as_secs_f32() * 1000.;
                if elapsed_ms < dur_ms {
                    anim_active = true;
                    note_anim(
                        ctx.anim_until,
                        arr + Duration::from_secs_f32(dur_ms / 1000.),
                    );
                    (
                        Ease::OutCubic.apply((elapsed_ms / dur_ms).clamp(0., 1.)),
                        true,
                    )
                } else {
                    (1., false)
                }
            } else {
                (1., false)
            };
            let steps_a = block_a * arrive_p;
            let full_bh = block.height();
            let anim_bh = if arriving {
                (full_bh * (0.35 + 0.65 * arrive_p)).max(24.)
            } else {
                full_bh
            };
            let needs_mask = y < top || y + anim_bh > top + view || arriving;
            let steps_mask_storage = if needs_mask {
                let clip_top = top.max(y);
                let clip_bottom = (top + view).min(y + anim_bh);
                make_clip_mask(
                    left - 6.,
                    clip_top,
                    bw + 12.,
                    (clip_bottom - clip_top).max(0.),
                )
            } else {
                None
            };
            let smask = steps_mask_storage.as_ref();
            let steps_clip = Clip::from_f32(
                vp_clip.x0 as f32,
                top.max(y),
                (vp_clip.x1 - vp_clip.x0) as f32,
                ((top + view).min(y + anim_bh) - top.max(y)).max(0.),
            );
            let ix = left + 16.;
            let desc_x = left + 32.;
            if meta.expanded {
                let card = round(left - 2., y, bw + 4., anim_bh, RADIUS_LG + 1.);
                fill_m(p, &card, &paint(well_rgb, steps_a * well_alpha), smask);
                // Subtle edge hairline only (no heavy stacked card outline or inner shadow).
                if border_scale_inner > 0.005 {
                    stroke_m(
                        p,
                        &card,
                        &paint(s.ink, steps_a * 0.065 * border_scale_inner),
                        border_w_inner.min(1.),
                        smask,
                    );
                }
                let count = meta.rows.len();
                let hdr_text = if meta.awaiting_approval {
                    "Waiting for approval".to_owned()
                } else if meta.running {
                    "Hide steps".to_owned()
                } else if meta.has_cancelled {
                    format!("Execution cancelled · {}", format_dur(meta.total_ms))
                } else {
                    format!(
                        "{count} {} · {}",
                        if count == 1 { "step" } else { "steps" },
                        format_dur(meta.total_ms)
                    )
                };
                let hdr_col = paint(
                    if meta.awaiting_approval {
                        s.warning()
                    } else if !meta.running && meta.has_failed {
                        s.danger()
                    } else {
                        s.ink
                    },
                    steps_a
                        * if hot {
                            0.96
                        } else if !meta.running && meta.has_failed {
                            0.90
                        } else {
                            ALPHA_DIM
                        },
                );
                let hdr_x = if meta.running && !meta.awaiting_approval {
                    right - super::widgets::text_width(f, &hdr_text, FONT_META) - 18.
                } else {
                    let iy = y + Block::STEPS_HEADER_H * 0.5;
                    if meta.awaiting_approval {
                        let wc = paint(s.warning(), steps_a * 0.90);
                        if let Some(dot) = PathBuilder::from_circle(ix, iy, 3.2) {
                            fill_m(p, &dot, &wc, smask);
                        }
                    } else if meta.has_failed {
                        let fc = paint(s.danger(), steps_a * 0.92);
                        line_m(
                            p,
                            &[(ix - 3., iy - 3.), (ix + 3., iy + 3.)],
                            1.4,
                            &fc,
                            smask,
                        );
                        line_m(
                            p,
                            &[(ix + 3., iy - 3.), (ix - 3., iy + 3.)],
                            1.4,
                            &fc,
                            smask,
                        );
                    } else if meta.has_cancelled {
                        let cc = paint(s.muted(), steps_a * 0.85);
                        line_m(p, &[(ix - 3.5, iy), (ix + 3.5, iy)], 1.4, &cc, smask);
                    } else {
                        let sc = paint(s.success(), steps_a * 0.78);
                        line_m(
                            p,
                            &[(ix - 3.5, iy), (ix - 1., iy + 2.5), (ix + 3.5, iy - 2.5)],
                            1.4,
                            &sc,
                            smask,
                        );
                    }
                    desc_x
                };
                label_kind_clipped(
                    p,
                    f,
                    &hdr_text,
                    (hdr_x, y + 19.),
                    FONT_META,
                    FaceKind::Regular,
                    &hdr_col,
                    steps_clip,
                );
                let cx = hdr_x + super::widgets::text_width(f, &hdr_text, FONT_META) + 9.;
                if !meta.awaiting_approval {
                    line_m(
                        p,
                        &[(cx - 3., y + 13.5), (cx, y + 16.5), (cx + 3., y + 13.5)],
                        1.3,
                        &hdr_col,
                        smask,
                    );
                } else {
                    let rt = "Review";
                    let rw = super::widgets::text_width(f, rt, FONT_META);
                    label_kind_clipped(
                        p,
                        f,
                        rt,
                        (right - 12. - rw, y + 19.),
                        FONT_META,
                        FaceKind::Regular,
                        &paint(s.warning(), steps_a * 0.90),
                        steps_clip,
                    );
                }
                ctx.steps_targets.push(StepsTarget {
                    x: left - 2.,
                    y,
                    w: bw + 4.,
                    h: Block::STEPS_HEADER_H,
                    turn_index: meta.turn_index,
                    step_index: None,
                });
                let mut cur_y = y + Block::STEPS_HEADER_H;
                for (ri, sr) in meta.rows.iter().enumerate() {
                    let row_target_idx = ctx.steps_targets.len();
                    let row_hot = ui.hover == Hit::ToggleSteps(row_target_idx);
                    let ry = cur_y;
                    let row_cy = ry + Block::STEPS_ROW_H * 0.5;
                    let row_h = Block::STEPS_ROW_H
                        + if sr.expanded {
                            Block::STEPS_DETAIL_H
                        } else {
                            0.
                        };
                    // Tool failure pulse (#44): danger wash pulse + subtle ±2px horizontal nudge.
                    let (fail_wash_extra, fail_dx) = if sr.failed
                        && !reduced
                        && let Some(fail_at) = sr.failed_at
                    {
                        let dur_ms = durations::STEP_FAIL_PULSE * speed;
                        let elapsed_ms =
                            ctx.now.saturating_duration_since(fail_at).as_secs_f32() * 1000.;
                        if elapsed_ms < dur_ms {
                            anim_active = true;
                            note_anim(
                                ctx.anim_until,
                                fail_at + Duration::from_secs_f32(dur_ms / 1000.),
                            );
                            let ft = (elapsed_ms / dur_ms).clamp(0., 1.);
                            (
                                0.16 * (1. - Ease::OutCubic.apply(ft)),
                                error_shake_x(ft, 2.0),
                            )
                        } else {
                            (0., 0.)
                        }
                    } else {
                        (0., 0.)
                    };
                    // Vertical connector segment to the next row.
                    if ri + 1 < meta.rows.len() {
                        let next_cy = ry + row_h + Block::STEPS_ROW_H * 0.5;
                        rect_clipped(
                            p,
                            ix - 0.5,
                            row_cy + 7.,
                            RULE,
                            (next_cy - row_cy - 14.).max(0.),
                            &paint(s.ink, steps_a * 0.10),
                            steps_clip,
                        );
                    }
                    if sr.running {
                        let hl = round(
                            left + 4. + fail_dx,
                            ry + 1.,
                            bw - 8.,
                            Block::STEPS_ROW_H - 2.,
                            7.,
                        );
                        fill_m(p, &hl, &paint(s.ink, steps_a * 0.065), smask);
                    } else if sr.failed {
                        let hl = round(
                            left + 4. + fail_dx,
                            ry + 1.,
                            bw - 8.,
                            Block::STEPS_ROW_H - 2.,
                            7.,
                        );
                        fill_m(
                            p,
                            &hl,
                            &paint(s.danger(), steps_a * (0.13 + fail_wash_extra)),
                            smask,
                        );
                    } else if row_hot || sr.expanded {
                        let hl = round(left + 4., ry + 1., bw - 8., Block::STEPS_ROW_H - 2., 7.);
                        fill_m(p, &hl, &paint(s.ink, steps_a * 0.045), smask);
                    }
                    if sr.failed {
                        let fc = paint(s.danger(), steps_a * 0.92);
                        let fix = ix + fail_dx;
                        line_m(
                            p,
                            &[(fix - 3.5, row_cy - 3.5), (fix + 3.5, row_cy + 3.5)],
                            1.5,
                            &fc,
                            smask,
                        );
                        line_m(
                            p,
                            &[(fix + 3.5, row_cy - 3.5), (fix - 3.5, row_cy + 3.5)],
                            1.5,
                            &fc,
                            smask,
                        );
                    } else if sr.cancelled {
                        let cc = paint(s.muted(), steps_a * 0.85);
                        line_m(
                            p,
                            &[(ix - 3.5, row_cy), (ix + 3.5, row_cy)],
                            1.5,
                            &cc,
                            smask,
                        );
                    } else if sr.running {
                        if row_cy >= top + 6. && row_cy <= top + view - 8. {
                            spinner_at = Some((ix, row_cy));
                        }
                    } else {
                        // Tool completion (#38): progressive checkmark polyline draw.
                        let check_p = if !reduced && let Some(done_at) = sr.completed_at {
                            let dur_ms = durations::STEP_CHECK_DRAW * speed;
                            let elapsed_ms =
                                ctx.now.saturating_duration_since(done_at).as_secs_f32() * 1000.;
                            if elapsed_ms < dur_ms {
                                anim_active = true;
                                note_anim(
                                    ctx.anim_until,
                                    done_at + Duration::from_secs_f32(dur_ms / 1000.),
                                );
                                Ease::OutCubic.apply((elapsed_ms / dur_ms).clamp(0., 1.))
                            } else {
                                1.
                            }
                        } else {
                            1.
                        };
                        let sc = paint(s.success(), steps_a * (0.55 + 0.23 * check_p));
                        let (p0, p1, p2) = (
                            (ix - 4., row_cy),
                            (ix - 1.2, row_cy + 2.8),
                            (ix + 4., row_cy - 3.),
                        );
                        if check_p >= 0.999 {
                            line_m(p, &[p0, p1, p2], 1.5, &sc, smask);
                        } else if check_p <= 0.42 {
                            let t = (check_p / 0.42).clamp(0., 1.);
                            let mid = (p0.0 + (p1.0 - p0.0) * t, p0.1 + (p1.1 - p0.1) * t);
                            line_m(p, &[p0, mid], 1.5, &sc, smask);
                        } else {
                            let t = ((check_p - 0.42) / 0.58).clamp(0., 1.);
                            let tip = (p1.0 + (p2.0 - p1.0) * t, p1.1 + (p2.1 - p1.1) * t);
                            line_m(p, &[p0, p1, tip], 1.5, &sc, smask);
                        }
                    }
                    let dur_text = format_dur(sr.elapsed_ms);
                    let dur_w = super::widgets::text_width(f, &dur_text, FONT_META);
                    let dur_x = right - 12. - dur_w;
                    let desc_text = if sr.failed && sr.verb == "Ran" {
                        "Command failed".to_owned()
                    } else if sr.target.is_empty() {
                        sr.verb.clone()
                    } else {
                        format!("{} {}", sr.verb, sr.target)
                    };
                    let desc_w = (dur_x - desc_x - 10.).max(24.);
                    let (fitted_d, _) =
                        fitted_kind(f, &desc_text, FONT_NOTICE, FaceKind::Regular, desc_w);
                    label_kind_clipped(
                        p,
                        f,
                        &fitted_d,
                        (desc_x + fail_dx, row_cy + 4.5),
                        FONT_NOTICE,
                        FaceKind::Regular,
                        &paint(
                            if sr.failed { s.danger() } else { s.ink },
                            steps_a * if sr.running { 0.96 } else { 0.88 },
                        ),
                        steps_clip,
                    );
                    label_kind_clipped(
                        p,
                        f,
                        &dur_text,
                        (dur_x, row_cy + 4.),
                        FONT_META,
                        FaceKind::Regular,
                        &paint(s.muted(), steps_a * 0.85),
                        steps_clip,
                    );
                    ctx.steps_targets.push(StepsTarget {
                        x: left + 4.,
                        y: ry,
                        w: bw - 8.,
                        h: Block::STEPS_ROW_H,
                        turn_index: meta.turn_index,
                        step_index: Some(ri),
                    });
                    // Tool expansion (#39): smooth slide-open height & alpha.
                    let (drawer_p, drawer_until) =
                        step_drawer_progress(meta.turn_index, ri, sr.expanded, ctx.now, speed);
                    if let Some(d_end) = drawer_until {
                        anim_active = true;
                        note_anim(ctx.anim_until, d_end);
                    }
                    if sr.expanded && drawer_p > 0.02 {
                        let dy = ry + Block::STEPS_ROW_H + 2.;
                        let full_dh = Block::STEPS_DETAIL_H - 6.;
                        let anim_dh = full_dh * drawer_p;
                        let drawer_a = steps_a * drawer_p;
                        let drawer_clip = Clip::from_f32(
                            desc_x,
                            dy.max(steps_clip.y0 as f32),
                            (right - 12. - desc_x).max(0.),
                            ((dy + anim_dh).min(steps_clip.y1 as f32)
                                - dy.max(steps_clip.y0 as f32))
                            .max(0.),
                        );
                        let drawer =
                            round(desc_x, dy, (right - 12. - desc_x).max(40.), anim_dh, 6.);
                        fill_m(
                            p,
                            &drawer,
                            &paint(well_rgb, drawer_a * (well_alpha * 0.55)),
                            smask,
                        );
                        let inner_w = (right - 22. - desc_x).max(30.);
                        let cmd_src = if !sr.raw_command.is_empty() {
                            sr.raw_command.as_str()
                        } else {
                            desc_text.as_str()
                        };
                        let (cmd_fit, _) =
                            fitted_kind(f, cmd_src, FONT_META, FaceKind::Mono, inner_w);
                        label_kind_clipped(
                            p,
                            f,
                            &cmd_fit,
                            (desc_x + 8., dy + 17.),
                            FONT_META,
                            FaceKind::Mono,
                            &paint(s.ink, drawer_a * 0.86),
                            drawer_clip,
                        );
                        let status_line = {
                            let status = sr.exit_status.as_deref().unwrap_or(if sr.running {
                                "running"
                            } else {
                                "done"
                            });
                            if !sr.output_preview.is_empty() {
                                format!(
                                    "{status} · {} · {}",
                                    format_dur(sr.elapsed_ms),
                                    sr.output_preview
                                )
                            } else if !sr.args_preview.is_empty() {
                                format!(
                                    "{status} · {} · {}",
                                    format_dur(sr.elapsed_ms),
                                    sr.args_preview
                                )
                            } else {
                                format!("{status} · {}", format_dur(sr.elapsed_ms))
                            }
                        };
                        let (st_fit, _) =
                            fitted_kind(f, &status_line, FONT_META, FaceKind::Mono, inner_w);
                        label_kind_clipped(
                            p,
                            f,
                            &st_fit,
                            (desc_x + 8., dy + 35.),
                            FONT_META,
                            FaceKind::Mono,
                            &paint(
                                if sr.failed { s.danger() } else { s.muted() },
                                drawer_a * 0.82,
                            ),
                            drawer_clip,
                        );
                    }
                    cur_y += row_h;
                }
            } else if meta.running {
                // Compact 1-line live activity ticker + clickable step count sub-line.
                let active = meta
                    .rows
                    .iter()
                    .rev()
                    .find(|r| r.running)
                    .or_else(|| meta.rows.last());
                let row_cy = y + 12.;
                if !meta.awaiting_approval {
                    spinner_at = Some((left + 8., row_cy));
                }
                if let Some(sr) = active {
                    let dur_text = format_dur(sr.elapsed_ms);
                    let dur_w = super::widgets::text_width(f, &dur_text, FONT_META);
                    let dur_x = right - 24. - dur_w;
                    let desc_text = if meta.awaiting_approval {
                        "Waiting for approval".to_owned()
                    } else if sr.target.is_empty() {
                        sr.verb.clone()
                    } else {
                        format!("{} {}", sr.verb, sr.target)
                    };
                    let tw = (dur_x - (left + 22.) - 10.).max(20.);
                    let (ft, _) = fitted_kind(f, &desc_text, FONT_NOTICE, FaceKind::Regular, tw);
                    label_kind_clipped(
                        p,
                        f,
                        &ft,
                        (left + 22., row_cy + 4.5),
                        FONT_NOTICE,
                        FaceKind::Regular,
                        &paint(
                            if meta.awaiting_approval {
                                s.warning()
                            } else {
                                s.ink
                            },
                            steps_a * 0.94,
                        ),
                        steps_clip,
                    );
                    label_kind_clipped(
                        p,
                        f,
                        &dur_text,
                        (dur_x, row_cy + 4.),
                        FONT_META,
                        FaceKind::Regular,
                        &paint(s.muted(), steps_a * 0.88),
                        steps_clip,
                    );
                    if !meta.awaiting_approval {
                        waiting_at = Some((right - 14., row_cy + 4.));
                    }
                }
                let total = meta.rows.len();
                let done = meta.rows.iter().filter(|r| !r.running).count();
                let sub = if total <= 1 {
                    "Step 1 · Show details".to_owned()
                } else {
                    format!("Step {total} · {done} completed")
                };
                let sub_col = paint(s.ink, steps_a * if hot { 0.92 } else { 0.56 });
                let sub_w = super::widgets::text_width(f, &sub, FONT_META);
                label_kind_clipped(
                    p,
                    f,
                    &sub,
                    (left + 22., y + 34.),
                    FONT_META,
                    FaceKind::Regular,
                    &sub_col,
                    steps_clip,
                );
                let ax = left + 22. + sub_w + 7.;
                line_m(
                    p,
                    &[(ax, y + 27.5), (ax + 3.2, y + 30.2), (ax, y + 32.9)],
                    1.3,
                    &sub_col,
                    smask,
                );
                ctx.steps_targets.push(StepsTarget {
                    x: left,
                    y,
                    w: bw,
                    h: Block::STEPS_COMPACT_H,
                    turn_index: meta.turn_index,
                    step_index: None,
                });
            } else {
                // Tool summary (#40): smooth collapse pill morph/fade into place.
                let collapse_p = if !reduced && let Some(col_at) = meta.collapsed_at {
                    let dur_ms = durations::STEPS_COLLAPSE * speed;
                    let elapsed_ms =
                        ctx.now.saturating_duration_since(col_at).as_secs_f32() * 1000.;
                    if elapsed_ms < dur_ms {
                        anim_active = true;
                        note_anim(
                            ctx.anim_until,
                            col_at + Duration::from_secs_f32(dur_ms / 1000.),
                        );
                        Ease::OutCubic.apply((elapsed_ms / dur_ms).clamp(0., 1.))
                    } else {
                        1.
                    }
                } else {
                    1.
                };
                let pill_a = steps_a * (0.3 + 0.7 * collapse_p);
                let pill_y = y - 4. * (1. - collapse_p);
                // Finished collapsed summary pill (`✓ 3 steps · 6s ▸`).
                let count = meta.rows.len();
                let pill_text = if meta.has_cancelled {
                    format!("Execution cancelled · {}", format_dur(meta.total_ms))
                } else {
                    format!(
                        "{count} {} · {}",
                        if count == 1 { "step" } else { "steps" },
                        format_dur(meta.total_ms)
                    )
                };
                let tw = super::widgets::text_width(f, &pill_text, FONT_META);
                let pw = (24. + tw + 16.) * (0.88 + 0.12 * collapse_p);
                let ph = Block::STEPS_PILL_H;
                let pill = round(left, pill_y, pw, ph, ph / 2.);
                if meta.has_failed {
                    fill_m(p, &pill, &paint(s.danger(), pill_a * 0.14), smask);
                } else {
                    fill_m(
                        p,
                        &pill,
                        &paint(
                            well_rgb,
                            pill_a * (well_alpha + if hot { 0.05 } else { 0. }),
                        ),
                        smask,
                    );
                }
                if border_scale_inner > 0.005 || meta.has_failed {
                    stroke_m(
                        p,
                        &pill,
                        &paint(
                            if meta.has_failed { s.danger() } else { s.ink },
                            pill_a
                                * if meta.has_failed {
                                    0.30
                                } else {
                                    0.075 * border_scale_inner
                                },
                        ),
                        border_w_inner.min(1.),
                        smask,
                    );
                }
                let iy = pill_y + ph / 2.;
                let pix = left + 12.;
                if meta.has_failed {
                    let fc = paint(s.danger(), pill_a * 0.92);
                    line_m(
                        p,
                        &[(pix - 3., iy - 3.), (pix + 3., iy + 3.)],
                        1.4,
                        &fc,
                        smask,
                    );
                    line_m(
                        p,
                        &[(pix + 3., iy - 3.), (pix - 3., iy + 3.)],
                        1.4,
                        &fc,
                        smask,
                    );
                } else if meta.has_cancelled {
                    let cc = paint(s.muted(), pill_a * 0.85);
                    line_m(p, &[(pix - 3.5, iy), (pix + 3.5, iy)], 1.4, &cc, smask);
                } else {
                    let sc = paint(s.success(), pill_a * 0.78);
                    line_m(
                        p,
                        &[(pix - 3.5, iy), (pix - 1., iy + 2.5), (pix + 3.5, iy - 2.5)],
                        1.4,
                        &sc,
                        smask,
                    );
                }
                let tc = paint(s.ink, pill_a * if hot { 0.96 } else { ALPHA_DIM });
                label_kind_clipped(
                    p,
                    f,
                    &pill_text,
                    (left + 22., iy + 4.),
                    FONT_META,
                    FaceKind::Regular,
                    &tc,
                    steps_clip,
                );
                let ax = left + 22. + tw + 6.;
                line_m(
                    p,
                    &[(ax, iy - 2.5), (ax + 2.8, iy), (ax, iy + 2.5)],
                    1.3,
                    &tc,
                    smask,
                );
                ctx.steps_targets.push(StepsTarget {
                    x: left,
                    y: pill_y,
                    w: pw,
                    h: ph,
                    turn_index: meta.turn_index,
                    step_index: None,
                });
            }
            continue;
        }
        if matches!(block.kind, Kind::CopyButton | Kind::Error) {
            let inline = block.kind == Kind::Error;
            let x = if inline { right - 96. } else { left - 4. };
            let size = Block::COPY_SIZE;
            let inline_pad = (size - row_h).max(0.) / 2.;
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
                if copied && let Some(t) = copy_t {
                    // Unfold the lower edges of the front page into a check.
                    let t = Ease::Smoothstep.apply(t);
                    let ink = mix(s.ink, s.success(), t);
                    let point = |x, y, tx, ty| {
                        (
                            ix + crate::motion::lerp(x, tx, t),
                            iy + crate::motion::lerp(y, ty, t),
                        )
                    };
                    super::line(
                        p,
                        &[
                            point(7., 7., 4.5, 9.),
                            point(7., 14., 7.5, 12.),
                            point(14., 14., 13.5, 6.),
                        ],
                        1.2 + 0.3 * t,
                        &paint(ink, a),
                    );
                    let fade = paint(s.ink, a * (1. - t));
                    super::line(
                        p,
                        &[
                            (ix + 7., iy + 7.),
                            (ix + 14., iy + 7.),
                            (ix + 14., iy + 14.),
                        ],
                        1.2,
                        &fade,
                    );
                    super::line(
                        p,
                        &[(ix + 4., iy + 11.), (ix + 4., iy + 4.), (ix + 11., iy + 4.)],
                        1.2,
                        &fade,
                    );
                } else if copied {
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
            // Code block reveal (#28): unfold only once the block is settled,
            // so actively streaming code lines never get clipped or jump height.
            let full_bh = block.height();
            let code_p = if is_active_turn && !reduced && !ui.chat.waiting {
                let (cp, c_until) = code_reveal_progress(ui.turn, block_idx, ctx.now, speed);
                if let Some(end) = c_until {
                    anim_active = true;
                    note_anim(ctx.anim_until, end);
                }
                cp
            } else {
                if is_active_turn && ui.chat.waiting {
                    CODE_ARRIVALS.with(|m| {
                        m.borrow_mut()
                            .entry((ui.turn, block_idx))
                            .or_insert((ctx.now, ctx.now));
                    });
                }
                1.
            };
            let eff_bh = if code_p < 0.999 {
                (Block::CODE_HEADER_H + (full_bh - Block::CODE_HEADER_H) * code_p)
                    .max(Block::CODE_HEADER_H)
            } else {
                full_bh
            };
            let start = y.max(top);
            let h = (y + eff_bh).min(top + view) - start;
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
            let block_bottom = y + eff_bh;
            let header_y = y.max(top);
            let header_h =
                Block::CODE_HEADER_H.min((block_bottom.min(top + view) - header_y).max(0.));
            let code_clip = Clip::from_f32(
                left - CODE_OUTSET,
                (header_y + Block::CODE_HEADER_H).max(top),
                right - left + 2. * CODE_OUTSET,
                (block_bottom.min(top + view) - (header_y + Block::CODE_HEADER_H).max(top)).max(0.),
            );
            let code_ink = paint(mix(s.surface, s.ink, 0.92), block_a);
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
            left + error_dx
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
                    fill(p, &bubble, &paint(s.ink, block_a * 0.075));
                    let edge_a = block_a * 0.12 * border_scale;
                    if edge_a > 0.001 {
                        super::stroke(p, &bubble, &paint(s.ink, edge_a), border_w);
                    }
                } else {
                    let tint = if s.material.is_some() {
                        mix(s.surface, s.blue, 0.25)
                    } else {
                        mix(s.surface, s.ink, 0.14)
                    };
                    fill(p, &bubble, &paint(tint, block_a));
                    let edge_a = block_a * ALPHA_WASH * border_scale;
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
        let base_ink_a = block_a * if soften_prose { 0.90 } else { 1. };
        let ink = paint(tone, base_ink_a);
        if let Some(ref tbl) = block.table {
            if !tbl.stacked && tbl.header_rows > 0 {
                let hy0 = (y + SPACE_XS).max(top);
                let hy1 = (y + tbl.header_rows as f32 * row_h + TABLE_RULE_Y).min(top + view);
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
                let rule_y = y + tbl.header_rows as f32 * row_h + TABLE_RULE_Y;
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
                let ry = y + sep_row as f32 * row_h + TABLE_RULE_Y;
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
            let row_ink = ink.clone();
            if is_quote_row && question {
                let bar = round(x, base - 13.5, 2.2, 18., 1.1);
                let bar_color = mix(s.info(), [255, 255, 255], if liquid { 0.16 } else { 0. });
                fill(p, &bar, &paint(bar_color, block_a * 0.95));
            } else if is_quote_row {
                rect_clipped(p, left, base - 13., SPACE_XS, row_h, &quote_rail, vp_clip);
            }
            if block.kind != Kind::Waiting {
                geometry.start_row(block_idx, i, base - 15., row_h, vp_clip);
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
                        block_a,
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
                            &row_ink,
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
                                block_a,
                            ),
                            vp_clip,
                        );
                    }
                    SpanStyle::Link => {
                        let link_idx = ctx.link_targets.len();
                        let hot = ui.hover == Hit::Link(link_idx);
                        let link_brush = paint(
                            if hot {
                                if cache_key.pressed {
                                    s.ink
                                } else {
                                    mix(s.info(), s.ink, 0.25)
                                }
                            } else {
                                s.info()
                            },
                            block_a,
                        );
                        label_kind_clipped(
                            p,
                            f,
                            &piece.text,
                            (px, base),
                            size,
                            face,
                            &link_brush,
                            vp_clip,
                        );
                        rect_clipped(
                            p,
                            px,
                            base + SPACE_XS,
                            piece.w,
                            RULE,
                            &paint(s.info(), block_a * if hot { 0.9 } else { 0.5 }),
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
    geometry.highlight(p, ui, eff_a, vp_clip);
    // Response completion settle (#31): softly fade a centered feathered glow out.
    if !reduced && let Some(ct) = ui.motion.complete_pulse.progress(ctx.now) {
        let e = Ease::OutCubic.apply(ct);
        let peak_a = eff_a * 0.14 * (1. - e);
        if peak_a > 0.002 {
            let span = (right - left).max(24.);
            let half = span * 0.5;
            let cx = left + half;
            let glow_rgb = if s.is_liquid() && !s.contrast {
                s.ink
            } else {
                s.info()
            };
            let steps = 8usize;
            for i in 0..steps {
                let f = (i as f32 + 0.5) / steps as f32;
                let falloff = (1. - f * f).max(0.);
                let seg_w = half / steps as f32;
                let x_l = cx - (i as f32 + 1.) * seg_w;
                let x_r = cx + i as f32 * seg_w;
                let brush = paint(glow_rgb, peak_a * falloff * (0.4 + 0.6 * e));
                rect_clipped(p, x_l, top, seg_w, 1., &brush, vp_clip);
                rect_clipped(p, x_r, top, seg_w, 1., &brush, vp_clip);
            }
        }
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
    if !anim_active {
        pixels.reserve(rw * rh);
        for dy in 0..rh {
            pixels.extend_from_slice(&rows[clip_rect.y as usize + dy][rx..rx + rw]);
        }
    }
    copy_targets.clone_from(ctx.copy_targets);
    link_targets.clone_from(ctx.link_targets);
    steps_targets.clone_from(ctx.steps_targets);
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
    draw_waiting(p, f, ui, eff_a, right, &ctx, waiting_at, spinner_at);
    true
}

#[allow(clippy::too_many_arguments)]
fn draw_waiting(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    a: f32,
    right: f32,
    ctx: &DrawContext<'_>,
    waiting_at: Option<(f32, f32)>,
    spinner_at: Option<(f32, f32)>,
) {
    let s = &ui.style;
    let live = s.speed > 0.;
    if let Some((sx, sy)) = spinner_at {
        if let Some(ring) = PathBuilder::from_circle(sx, sy, 5.5) {
            super::stroke(p, &ring, &paint(s.ink, a * 0.22), 1.4);
        }
        // Subtle breathing halo dot for tool execution (#37).
        if live {
            let breath = 0.5 + 0.5 * (ctx.phase * 1.5).sin();
            if let Some(halo) = PathBuilder::from_circle(sx, sy, 2.0 + 0.9 * breath) {
                fill(p, &halo, &paint(s.info(), a * (0.10 + 0.12 * breath)));
            }
            // Luminous comet tail trailing behind the rotating arc (#26 / #37).
            let tail_base = ctx.phase as f64;
            for seg in 1..=3 {
                let seg_start = tail_base - seg as f64 * 0.36;
                let mut tail = PathBuilder::new();
                for step in 0..=8 {
                    let ang = seg_start + (step as f64 / 8.) * 0.36;
                    let px = sx + (ang.cos() as f32) * 5.5;
                    let py = sy + (ang.sin() as f32) * 5.5;
                    if step == 0 {
                        tail.move_to(px, py);
                    } else {
                        tail.line_to(px, py);
                    }
                }
                if let Some(path) = tail.finish() {
                    let tail_a = (0.42 - seg as f32 * 0.12).max(0.06);
                    super::stroke(p, &path, &paint(s.info(), a * tail_a), 1.4);
                }
            }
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
    let Some((x, base)) = waiting_at else {
        return;
    };
    if spinner_at.is_none() {
        // Subtle traveling shimmer bar across the thinking row (#26).
        if live && ui.chat.answer.is_empty() && ui.chat.approval.is_none() {
            let lane_x = (x - 84.).max(24.);
            let lane_w = (right - 44. - lane_x).max(0.);
            if lane_w > 18. {
                let prog = (ctx.phase / std::f32::consts::TAU).rem_euclid(1.);
                let bar_w = (lane_w * 0.36).min(38.);
                let bx = lane_x + (lane_w - bar_w) * prog;
                let shimmer = round(bx, base + 3.5, bar_w, 1.5, 0.75);
                fill(
                    p,
                    &shimmer,
                    &paint(s.info(), a * (0.28 * (prog * std::f32::consts::PI).sin())),
                );
            }
        }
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
                    scroll_offset_px: None,
                    seconds: 0,
                    phase: 0.,
                    now: Instant::now(),
                    cache: &mut None,
                    copy_targets: &mut Vec::new(),
                    link_targets: &mut Vec::new(),
                    steps_targets: &mut Vec::new(),
                    anim_until: &mut None,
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

    #[test]
    fn compact_steps_ticker_hides_spinner_and_dots_while_awaiting_approval() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let ui = Ui::new(Style::test_default(), now);
        let mut canvas = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut bounds = Bounds::new(1., 1.);
        bounds.h = bounds.field_h + 160.;

        let make_block = |awaiting_approval: bool| Block {
            kind: Kind::Steps,
            rows: Vec::new(),
            row_quotes: Vec::new(),
            table: None,
            steps: Some(super::super::blocks::StepsMeta {
                turn_index: 0,
                expanded: false,
                running: true,
                awaiting_approval,
                total_ms: 1000,
                has_failed: false,
                has_cancelled: false,
                arrived_at: None,
                collapsed_at: None,
                rows: vec![super::super::blocks::StepRow {
                    verb: "Run".to_owned(),
                    target: "ls".to_owned(),
                    raw_command: "ls".to_owned(),
                    args_preview: String::new(),
                    output_preview: String::new(),
                    exit_status: None,
                    expanded: false,
                    running: true,
                    failed: false,
                    cancelled: false,
                    elapsed_ms: 1000,
                    completed_at: None,
                    failed_at: None,
                }],
            }),
            code_lines: Vec::new(),
            code_lang: None,
            raw_text: None,
            submitted_at: None,
            width: 240.,
            top: 0.,
        };

        let mut cache = None;
        let running = make_block(false);
        draw_grouped(
            &mut canvas,
            &mut f,
            &ui,
            &mut bounds,
            1.,
            DrawContext {
                history_groups: &[],
                blocks: &[running],
                total: Block::STEPS_COMPACT_H,
                latest: 0.,
                revision: 1,
                scroll: 0,
                scroll_offset_px: None,
                seconds: 1,
                phase: 0.,
                now,
                cache: &mut cache,
                copy_targets: &mut Vec::new(),
                link_targets: &mut Vec::new(),
                steps_targets: &mut Vec::new(),
                anim_until: &mut None,
            },
        );
        let c = cache.as_ref().unwrap();
        assert!(c.spinner_at.is_some());
        assert!(c.waiting_at.is_some());

        let awaiting = make_block(true);
        draw_grouped(
            &mut canvas,
            &mut f,
            &ui,
            &mut bounds,
            1.,
            DrawContext {
                history_groups: &[],
                blocks: &[awaiting],
                total: Block::STEPS_COMPACT_H,
                latest: 0.,
                revision: 2,
                scroll: 0,
                scroll_offset_px: None,
                seconds: 1,
                phase: 0.,
                now,
                cache: &mut cache,
                copy_targets: &mut Vec::new(),
                link_targets: &mut Vec::new(),
                steps_targets: &mut Vec::new(),
                anim_until: &mut None,
            },
        );
        let c = cache.as_ref().unwrap();
        assert!(c.spinner_at.is_none());
        assert!(c.waiting_at.is_none());
    }

    #[test]
    fn anim_caches_clear_when_chat_resets() {
        let now = Instant::now();
        let seed_caches = || {
            STEP_DRAWERS.with(|m| {
                m.borrow_mut().insert(
                    (0, 0),
                    DrawerAnim {
                        expanded: true,
                        start: now,
                        until: now,
                    },
                );
            });
            CODE_ARRIVALS.with(|m| {
                m.borrow_mut().insert((1, 0), (now, now));
            });
        };
        let caches_empty = || {
            STEP_DRAWERS.with(|m| m.borrow().is_empty())
                && CODE_ARRIVALS.with(|m| m.borrow().is_empty())
        };

        // Turn decrease clears both caches even with identical first question.
        let mut ui = Ui::new(Style::test_default(), now);
        ui.turn = 2;
        ui.chat.question = "same".to_owned();
        reset_anim_caches_if_needed(&ui);
        seed_caches();
        reset_anim_caches_if_needed(&ui);
        assert!(!caches_empty());

        ui.turn = 1;
        reset_anim_caches_if_needed(&ui);
        assert!(caches_empty());

        // History shrink clears both caches.
        ui.history.push(crate::ui::Chat {
            question: "first".to_owned(),
            ..Default::default()
        });
        ui.turn = 1;
        reset_anim_caches_if_needed(&ui);
        seed_caches();
        ui.history.clear();
        ui.chat.question = "first".to_owned();
        reset_anim_caches_if_needed(&ui);
        assert!(caches_empty());

        // First question replacement clears both caches even if turn/history match.
        ui.chat.question = "second".to_owned();
        reset_anim_caches_if_needed(&ui);
        seed_caches();
        ui.chat.question = "third".to_owned();
        reset_anim_caches_if_needed(&ui);
        assert!(caches_empty());
    }

    #[test]
    fn step_drawer_collapse_settles_without_dead_timer() {
        STEP_DRAWERS.with(|m| m.borrow_mut().clear());
        let now = Instant::now();

        // Seed collapsed, then expand: opening animates over 240ms.
        let (p0, u0) = step_drawer_progress(0, 0, false, now, 1.);
        assert_eq!(p0, 0.);
        assert!(u0.is_none());
        assert!(!drawer_animating(now));

        let (p1, u1) = step_drawer_progress(0, 0, true, now, 1.);
        assert!(p1 < 1.);
        assert!(u1.is_some());
        assert!(drawer_animating(now));

        // Collapse settles immediately with no redraw deadline.
        let t_collapse = now + Duration::from_millis(50);
        let (p2, u2) = step_drawer_progress(0, 0, false, t_collapse, 1.);
        assert_eq!(p2, 0.);
        assert!(u2.is_none());
        assert!(!drawer_animating(t_collapse));

        // Re-expanding still animates open cleanly.
        let (p3, u3) = step_drawer_progress(0, 0, true, t_collapse, 1.);
        assert!(p3 < 1.);
        assert!(u3.is_some());
        assert!(drawer_animating(t_collapse));
    }

    #[test]
    fn streaming_answer_renders_stably_with_motion_enabled() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = Instant::now();
        let mut style = crate::ui::Style::test_default();
        style.speed = 1.;
        let mut ui = Ui::new(style, now);
        ui.insert(now, "list");
        ui.submitted(now);
        ui.chat.answer = "- one\n- two\n- three\n\n```rust\nlet x = 1;\nlet y = 2;\nlet z = 3;\n```"
            .to_owned();
        ui.motion
            .stream_reveal
            .trigger(now, durations::STREAM_REVEAL, 1.);

        let mut layout = crate::render::Layout::default();
        layout.measure(&mut f, &ui, now);
        let mut bounds = Bounds::with_panel_width(1., 1., 520.);
        bounds.h = 340.;
        bounds.field_h = 44.;

        let mut first = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache1 = None;
        draw_grouped(
            &mut first,
            &mut f,
            &ui,
            &mut bounds.clone(),
            1.,
            DrawContext {
                history_groups: &[],
                blocks: &layout.blocks,
                total: layout.total,
                latest: 0.,
                revision: 1,
                scroll: 0,
                scroll_offset_px: None,
                seconds: 1,
                phase: 0.,
                now,
                cache: &mut cache1,
                copy_targets: &mut Vec::new(),
                link_targets: &mut Vec::new(),
                steps_targets: &mut Vec::new(),
                anim_until: &mut None,
            },
        );

        assert!(CODE_ARRIVALS.with(|m| {
            let map = m.borrow();
            map.get(&(ui.turn, 1))
                .is_none_or(|&(start, until)| start == until)
        }));

        ui.motion.stream_reveal.clear();
        let mut second = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache2 = None;
        draw_grouped(
            &mut second,
            &mut f,
            &ui,
            &mut bounds,
            1.,
            DrawContext {
                history_groups: &[],
                blocks: &layout.blocks,
                total: layout.total,
                latest: 0.,
                revision: 1,
                scroll: 0,
                scroll_offset_px: None,
                seconds: 1,
                phase: 0.,
                now,
                cache: &mut cache2,
                copy_targets: &mut Vec::new(),
                link_targets: &mut Vec::new(),
                steps_targets: &mut Vec::new(),
                anim_until: &mut None,
            },
        );
        assert_eq!(first.pixels(), second.pixels());
    }
}
