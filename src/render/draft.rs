use super::tokens::{
    ALPHA_HAIRLINE, ALPHA_SELECTION, DRAFT_ROW_H, FIELD_H, FIELD_LEFT, FIELD_RADIUS, FIELD_RIGHT,
    HEADER_CY, PANEL_INSET, SCROLLBAR_W,
    motion::{DRAFT_HANDOFF, FIELD_READY},
};
use super::*;
use unicode_segmentation::UnicodeSegmentation;

// Keep the same text bounds for wrapping, cursor positions, and glyph clipping.
// The camera and send controls reserve 56 and 66 px on their respective sides.
fn expanded_text_width(panel_width: f32) -> f32 {
    panel_width - FIELD_LEFT - FIELD_RIGHT
}

// Split at header fade-in (0.44) so the collapsed pill disappears as the
// header arrives and the expanded composer fades in continuously to 0.88.
fn draft_state(e: f32) -> (bool, f32) {
    let open = e > DRAFT_HANDOFF;
    let raw = if open {
        ((e - DRAFT_HANDOFF) / (FIELD_READY - DRAFT_HANDOFF)).clamp(0., 1.)
    } else {
        ((DRAFT_HANDOFF - e) / DRAFT_HANDOFF).clamp(0., 1.)
    };
    (open, crate::motion::Ease::Smoothstep.apply(raw))
}

type PlaceholderState = (usize, u8, &'static str, &'static str, Option<Instant>);

thread_local! {
    // (ui_ptr, current_key, current_text, prev_text, transition_start)
    static PH_STATE: std::cell::RefCell<Option<PlaceholderState>> =
        const { std::cell::RefCell::new(None) };
}

fn placeholder_for(ui: &Ui) -> (u8, &'static str) {
    if ui.retry() {
        (4, "Enter to review failed question…")
    } else if ui.quote.is_some() {
        (3, "Ask about the selection…")
    } else if ui.chat.waiting {
        (2, "Draft a follow-up…")
    } else if ui.chat.stopped {
        (5, "Ask a follow-up…")
    } else if ui.carried {
        (1, "New chat · context carried over")
    } else if !ui.chat.answer.is_empty() {
        (5, "Ask a follow-up…")
    } else {
        (0, "Ask anything…")
    }
}

pub(super) fn draw_well(p: &mut Pixmap, b: Bounds, s: &Style, alpha: f32) {
    let x = b.x + PANEL_INSET;
    let y = TOP + b.h - PANEL_INSET - b.field_h;
    let w = b.w - 2. * PANEL_INSET;
    let h = b.field_h;
    let r = FIELD_RADIUS.min(h / 2.);
    let well = round(x, y, w, h, r);
    let fill_a = alpha * 0.11 * s.composer_fill.clamp(0., 1.);
    if fill_a > 0.001 {
        fill(p, &well, &paint(s.ink, fill_a));
    }
    if s.is_liquid() && !s.contrast && s.optical_intensity > 0. {
        let depth = alpha * s.optical_intensity * (s.inner_border_opacity / 0.32).min(1.);
        // A shallow inset shade and reflected lower edge follow multiline growth.
        let stops = vec![
            GradientStop::new(0., col([0; 3], 0.24 * depth)),
            GradientStop::new(5. / h, col([0; 3], 0.)),
            GradientStop::new(1. - 2. / h, col([255; 3], 0.)),
            GradientStop::new(1., col([255; 3], 0.23 * depth)),
        ];
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(x, y),
            Point::from_xy(x, y + h),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            fill(
                p,
                &well,
                &Paint {
                    shader,
                    ..Paint::default()
                },
            );
        }
    }
    let edge_base = if s.is_liquid() && !s.contrast {
        0.16
    } else {
        ALPHA_HAIRLINE
    };
    let edge_a = alpha * edge_base * s.inner_border_opacity.clamp(0., 1.);
    if edge_a > 0.001 {
        stroke(
            p,
            &well,
            &paint(s.ink, edge_a),
            s.border_width.clamp(0.5, 2.0),
        );
    }
}

// The caret is the last layer. Save the pixels beneath it so a blink
// doesn't have to redraw the shell, transcript, buttons or draft text.
pub(super) struct Caret {
    x: usize,
    y: f32,
    h: f32,
    ink: Rgb,
    alpha: f32,
    background: [[PremultipliedColorU8; 2]; 21],
}

impl Layout {
    pub fn blink(&mut self, canvas: &mut Pixmap, visible: bool) -> bool {
        let Some(caret) = &self.caret else {
            return false;
        };
        let y = caret.y.floor() as usize;
        if y + 21 > HEIGHT as usize || caret.x + 2 > WIDTH as usize {
            return false;
        }
        for (i, row) in caret.background.iter().enumerate() {
            let at = (y + i) * WIDTH as usize + caret.x;
            canvas.pixels_mut()[at..at + 2].copy_from_slice(row);
        }
        if visible && caret.h > 0. {
            rect(
                canvas,
                caret.x as f32,
                caret.y,
                1.6,
                caret.h,
                &paint(caret.ink, caret.alpha),
            );
        }
        self.last_damage = Damage {
            x: caret.x as u32,
            y: y as u32,
            w: 2,
            h: 21,
        };
        true
    }
}

fn grapheme_width(f: &mut Font, g: &str, scale: f32) -> f32 {
    g.chars().map(|ch| f.advance(ch) * scale).sum()
}

fn is_space_only(g: &str) -> bool {
    !g.is_empty() && g.chars().all(|c| c == ' ')
}

/// Lay out draft text onto a single horizontal line for compact-pill display,
/// preserving exact byte indices for cursor and selection operations.
fn compact_stops(f: &mut Font, text: &str, scale: f32) -> Vec<(usize, f32, f32)> {
    let mut stops = Vec::with_capacity(text.len() + 1);
    let mut x = 0_f32;
    for (i, ch) in text.char_indices() {
        stops.push((i, x, 0.));
        if ch == '\n' {
            x += f.advance(' ') * scale;
        } else {
            x += f.advance(ch) * scale;
        }
    }
    stops.push((text.len(), x, 0.));
    stops
}

impl Layout {
    pub(super) fn prepare(&mut self, f: &mut Font, d: &Draft, panel_width: f32) -> usize {
        let width = expanded_text_width(panel_width) - 2.; // leave room for the caret
        let fs_key = (super::font_scale() * 100.).round() as u16;
        if self.stops_width == width
            && self.stops_scale == fs_key
            && self.stops_text == d.text
            && !self.stops_base.is_empty()
        {
            return self.stops_rows;
        }
        self.stops_width = width;
        self.stops_scale = fs_key;
        self.stops_text.clone_from(&d.text);
        self.stops_base.clear();
        let composer_sz = super::scaled_composer();
        let scale = composer_sz / f.em;
        let mut row = 0usize;
        let mut x = 0_f32;
        let mut para_start = 0usize;

        for para in d.text.split('\n') {
            let mut word_offset = 0usize;
            for word in para.split_inclusive(' ') {
                let word_byte_base = para_start + word_offset;
                let trimmed = word.trim_end_matches(' ');
                let trimmed_w: f32 = trimmed.chars().map(|c| f.advance(c) * scale).sum();

                // Wrap whole words before splitting them, ignoring trailing spaces so
                // spaces at the end of a full line do not push the caret onto a blank row.
                if !trimmed.is_empty() && x > 0. && trimmed_w <= width && x + trimmed_w > width {
                    row += 1;
                    x = 0.;
                }

                for (gi, g) in word.grapheme_indices(true) {
                    let g_byte_base = word_byte_base + gi;
                    let gw = grapheme_width(f, g, scale);
                    let space = is_space_only(g);

                    // Only break mid-grapheme-sequence when a single unbroken token overflows,
                    // and keep trailing spaces clamped on the current line instead of creating
                    // a phantom blank line with a floating caret.
                    if !space && x > 0. && x + gw > width {
                        row += 1;
                        x = 0.;
                    }

                    let mut inner_x = x;
                    for (ci, ch) in g.char_indices() {
                        self.stops_base
                            .push((g_byte_base + ci, inner_x, row as f32 * DRAFT_ROW_H));
                        let cw = f.advance(ch) * scale;
                        if space {
                            // Keep trailing spaces anchored inside width so caret stays visible.
                            inner_x = (inner_x + cw).min(width);
                        } else {
                            inner_x += cw;
                        }
                    }
                    x = inner_x;
                }
                word_offset += word.len();
            }

            // Record the stop at the paragraph boundary (`\n` or end of string).
            let end_idx = para_start + para.len();
            self.stops_base.push((end_idx, x, row as f32 * DRAFT_ROW_H));
            para_start = end_idx + 1;
            if end_idx < d.text.len() {
                row += 1;
                x = 0.;
            }
        }
        if self.stops_base.is_empty() {
            self.stops_base.push((0, 0., 0.));
        }
        self.stops_total_rows = row + 1;
        self.stops_rows = self.stops_total_rows.min(3);
        self.stops_rows
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draft(
        &mut self,
        p: &mut Pixmap,
        f: &mut Font,
        ui: &Ui,
        b: Bounds,
        a: f32,
        e: f32,
        now: Instant,
    ) {
        let d = &ui.draft;
        let s = &ui.style;
        let (open, fade) = draft_state(e);
        let alpha = a * fade;
        let typing = if s.speed <= 0. {
            0.
        } else {
            ui.motion
                .typing_pulse
                .decay(now, crate::motion::Ease::OutCubic)
        };
        let (x, y, limit, lines, well_top, well_h) = if open {
            let wt = TOP + b.h - PANEL_INSET - b.field_h;
            if !self
                .shell_cache
                .as_ref()
                .is_some_and(shell::ShellCache::includes_well)
            {
                draw_well(p, b, s, alpha);
            }
            // #13 Input focus glow & #14 Typing pulse — drawn even when the shell cache owns the base well.
            let focus_g = if s.speed <= 0. {
                1.
            } else {
                ui.motion.focus_glow.at(now).clamp(0., 1.)
            };
            let focus_soft =
                if ui.approval_focus != Hit::None || ui.picker.open || ui.quick_picker_open {
                    0.22
                } else {
                    1.
                };
            let fg = focus_g * focus_soft;
            let liquid_clean = s.is_liquid() && !s.contrast;
            let rim_boost = if liquid_clean {
                // Keep Liquid Glass neutral with zero blue/violet cast.
                0.045 * fg + 0.14 * typing
            } else {
                0.06 * fg + 0.16 * typing
            };
            let border_scale = s.inner_border_opacity.clamp(0., 1.);
            if (fg > 0.01 || typing > 0.01) && rim_boost * border_scale > 0.004 && alpha > 0.01 {
                let wx = b.x + PANEL_INSET;
                let ww = b.w - 2. * PANEL_INSET;
                let wh = b.field_h;
                let wr = FIELD_RADIUS.min(wh / 2.);
                let rim_color = if liquid_clean {
                    s.ink
                } else if typing > 0.01 {
                    mix(s.ink, s.info(), (0.35 + 0.45 * typing).clamp(0., 1.))
                } else {
                    mix(s.ink, s.info(), 0.28)
                };
                stroke(
                    p,
                    &round(wx, wt, ww, wh, wr),
                    &paint(rim_color, alpha * rim_boost * border_scale),
                    s.border_width.clamp(0.5, 2.0),
                );
            }
            // #17 Message handoff — subtle upward-drifting luminous sweep from composer well top.
            if s.speed > 0.
                && let Some(t) = ui.motion.handoff_pulse.progress(now)
            {
                let eased = crate::motion::Ease::OutCubic.apply(t);
                let handoff_a = alpha * 0.16 * (1. - eased);
                if handoff_a > 0.003 {
                    let inset = 8. + 18. * eased;
                    let hw = (b.w - 2. * PANEL_INSET - 2. * inset).max(24.);
                    let hh = (10. * (1. - 0.55 * eased)).max(3.);
                    let hx = b.x + PANEL_INSET + inset;
                    let hy = wt - 26. * eased;
                    if hy >= TOP + crate::render::tokens::HEADER_H + 2. {
                        let sweep_rgb = if liquid_clean { s.ink } else { s.info() };
                        fill(
                            p,
                            &round(hx, hy, hw, hh, hh / 2.),
                            &paint(sweep_rgb, handoff_a),
                        );
                    }
                }
            }
            let cy = wt + FIELD_RADIUS;
            widgets::capture_button(p, ui, b, cy, alpha, now, &self.controls);
            widgets::send(p, ui, b, alpha, now, &self.controls);
            (
                b.x + FIELD_LEFT,
                cy,
                expanded_text_width(b.w),
                ((b.field_h - FIELD_H) / DRAFT_ROW_H).round().max(0.),
                wt,
                b.field_h,
            )
        } else {
            (
                b.x + 57.,
                TOP + HEADER_CY,
                (b.w - 148.).max(0.),
                0.,
                TOP + 8.,
                FIELD_H,
            )
        };

        let scale = super::scaled_composer() / f.em;
        let compact_line;
        let active_stops: &[(usize, f32, f32)] = if open {
            &self.stops_base
        } else {
            compact_line = compact_stops(f, &d.text, scale);
            &compact_line
        };

        let (_, cx, caret_y_base) = active_stops
            .iter()
            .copied()
            .find(|s| s.0 == d.cursor)
            .or_else(|| active_stops.last().copied())
            .unwrap_or((0, 0., 0.));

        let lookahead = 16_f32.min(limit * 0.25);
        let h_scroll = if open {
            // Keep expanded lines anchored while animating width; pixel clipping
            // prevents glyphs and the caret from overflowing or popping.
            0.
        } else {
            (cx - (limit - lookahead)).max(0.)
        };
        let dx = x - h_scroll;
        let max_v_scroll = if open {
            ((self.stops_total_rows.saturating_sub(1) as f32) * DRAFT_ROW_H - lines * DRAFT_ROW_H)
                .max(0.)
        } else {
            0.
        };
        let v_scroll = if open {
            (caret_y_base - lines * DRAFT_ROW_H).clamp(0., max_v_scroll)
        } else {
            0.
        };
        let dy = y - v_scroll;

        self.stops.clear();
        self.stops.extend(
            active_stops
                .iter()
                .map(|&(i, px, py)| (i, px + dx, py + dy)),
        );
        if alpha <= f32::EPSILON || limit <= 2. {
            return;
        }

        // True pixel clip rect bound to both the text lane and the live panel interior.
        let clip_x0 = x.max(b.x + PANEL_INSET);
        let clip_x1 = (x + limit).min(b.x + b.w - 12.);
        let clip_y0 = (y - 12.).max(well_top + 4.).max(TOP + 8.);
        let clip_y1 = (y + lines * DRAFT_ROW_H + 12.)
            .min(well_top + well_h - 4.)
            .min(TOP + b.h - 4.);
        let clip = Clip::from_f32(
            clip_x0,
            clip_y0,
            (clip_x1 - clip_x0).max(0.),
            (clip_y1 - clip_y0).max(0.),
        );
        if clip.x1 <= clip.x0 || clip.y1 <= clip.y0 {
            return;
        }

        // Paint continuous, seam-free selection highlights (one rect per row).
        let sel = d.range();
        if !sel.is_empty() {
            let selection = paint(s.blue, alpha * ALPHA_SELECTION);
            let mut run: Option<(f32, f32, f32)> = None; // (x0, x1, py)
            for ((i, ch), &(_, px, py)) in d.text.char_indices().zip(&self.stops) {
                if py < y - DRAFT_ROW_H || py > y + (lines + 1.) * DRAFT_ROW_H {
                    continue;
                }
                if !sel.contains(&i) {
                    if let Some((rx0, rx1, rpy)) = run.take() {
                        rect_clipped(p, rx0, rpy - 10., rx1 - rx0, 21., &selection, clip);
                    }
                    continue;
                }
                let adv = if ch == '\n' {
                    if open { 6. } else { f.advance(' ') * scale }
                } else {
                    f.advance(ch) * scale
                };
                match &mut run {
                    Some((rx0, rx1, rpy)) if (*rpy - py).abs() < 0.01 => {
                        *rx0 = (*rx0).min(px);
                        *rx1 = (*rx1).max(px + adv);
                    }
                    Some((rx0, rx1, rpy)) => {
                        rect_clipped(p, *rx0, *rpy - 10., *rx1 - *rx0, 21., &selection, clip);
                        *rx0 = px;
                        *rx1 = px + adv;
                        *rpy = py;
                    }
                    None => {
                        run = Some((px, px + adv, py));
                    }
                }
            }
            if let Some((rx0, rx1, rpy)) = run {
                rect_clipped(p, rx0, rpy - 10., rx1 - rx0, 21., &selection, clip);
            }
        }

        let ink_a = (alpha * 255.) as u32;
        let mut last_base: Option<(f32, f32, f32)> = None; // (x_start, adv, py)
        for ((_, ch), &(_, px, py)) in d.text.char_indices().zip(&self.stops) {
            if py < y - DRAFT_ROW_H || py > y + (lines + 1.) * DRAFT_ROW_H {
                last_base = None;
                continue;
            }
            if ch == '\n' {
                if !open {
                    last_base = Some((px, f.advance(' ') * scale, py));
                } else {
                    last_base = None;
                }
                continue;
            }
            if crate::font::is_zero_width(ch) {
                continue;
            }
            let adv = f.advance(ch) * scale;
            // Skip only glyphs fully outside the horizontal clip margin (keeps partial
            // glyphs and wide overhangs pixel-clipped cleanly at both edges).
            if px > clip.x1 as f32 + 24. || px + adv < clip.x0 as f32 - 24. {
                if adv > 0.01 {
                    last_base = Some((px, adv, py));
                }
                continue;
            }
            let (ix, sub) = subpixel_x(px);
            let bm = f.bitmap(ch, super::scaled_composer(), sub, FaceKind::Regular);
            if bm.w > 0 {
                let draw_x = if adv <= 0.01
                    && let Some((bx, badv, bpy)) = last_base
                    && (bpy - py).abs() < 0.01
                {
                    combining_mark_x(bx, badv, bm)
                } else {
                    ix
                };
                blit_glyph_clipped(p, bm, draw_x, (py + 6.).round() as i32, s.ink, ink_a, clip);
            }
            if adv > 0.01 {
                last_base = Some((px, adv, py));
            }
        }

        if d.text.is_empty() {
            // #24 Placeholder crossfade transition.
            let (ph_key, placeholder) = placeholder_for(ui);
            let mut draw_ph = |text: &str, ph_alpha: f32, dy_off: f32| {
                if ph_alpha > 0.005 {
                    label_kind_clipped(
                        p,
                        f,
                        text,
                        (x, y + 5.5 + dy_off),
                        super::scaled_composer(),
                        FaceKind::Regular,
                        &paint(s.muted(), ph_alpha),
                        clip,
                    );
                }
            };
            if s.speed > 0.
                && !ui.motion.placeholder_prev.is_empty()
                && let Some(t) = ui.motion.placeholder_fade.progress(now)
            {
                let eased = crate::motion::Ease::OutCubic.apply(t);
                draw_ph(
                    ui.motion.placeholder_prev,
                    alpha * (1. - eased),
                    -2. * eased,
                );
                draw_ph(placeholder, alpha * eased, 2. * (1. - eased));
            } else if s.speed > 0. {
                let ui_id = ui as *const Ui as usize;
                let dur_ms = crate::motion::durations::PLACEHOLDER_FADE * s.speed;
                let xfade = PH_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    match *st {
                        Some((id, key, cur, prev, start)) if id == ui_id => {
                            if key != ph_key {
                                *st = Some((ui_id, ph_key, placeholder, cur, Some(now)));
                                Some((cur, 0_f32))
                            } else if let Some(s_time) = start {
                                let elapsed_ms =
                                    now.saturating_duration_since(s_time).as_secs_f32() * 1000.;
                                if dur_ms > 0. && elapsed_ms < dur_ms {
                                    Some((prev, (elapsed_ms / dur_ms).clamp(0., 1.)))
                                } else {
                                    *st = Some((ui_id, ph_key, placeholder, "", None));
                                    None
                                }
                            } else {
                                None
                            }
                        }
                        _ => {
                            *st = Some((ui_id, ph_key, placeholder, "", None));
                            None
                        }
                    }
                });
                if let Some((prev_text, t)) = xfade {
                    let eased = crate::motion::Ease::OutCubic.apply(t);
                    draw_ph(prev_text, alpha * (1. - eased), -2. * eased);
                    draw_ph(placeholder, alpha * eased, 2. * (1. - eased));
                } else {
                    draw_ph(placeholder, alpha, 0.);
                }
            } else {
                let ui_id = ui as *const Ui as usize;
                PH_STATE.with(|cell| {
                    *cell.borrow_mut() = Some((ui_id, ph_key, placeholder, "", None));
                });
                draw_ph(placeholder, alpha, 0.);
            }
        }

        // Subtle vertical scrollbar inside expanded well when content overflows 3 lines.
        if open && max_v_scroll > 0.5 && well_h >= 60. {
            let visible_rows = (lines + 1.).max(1.);
            let total_rows = self.stops_total_rows as f32;
            let track_y = well_top + 14.;
            let track_h = (well_h - 28.).max(16.);
            let thumb_h = (track_h * (visible_rows / total_rows)).max(12.);
            let thumb_y = track_y + (v_scroll / max_v_scroll).clamp(0., 1.) * (track_h - thumb_h);
            let bar_x = (b.x + b.w - 60.).min(b.x + b.w - 16.);
            fill(
                p,
                &round(bar_x, thumb_y, SCROLLBAR_W, thumb_h, SCROLLBAR_W / 2.),
                &paint(s.ink, alpha * 0.28),
            );
        }

        if sel.is_empty() && ui.approval_focus == Hit::None {
            let raw_cx = (dx + cx).round();
            let raw_cy = dy + caret_y_base - 9.5;
            // Clamp visible caret strictly within the text viewport clip rect.
            let cy0 = raw_cy.max(clip.y0 as f32);
            let cy1 = (raw_cy + 19.5).min(clip.y1 as f32);
            let ch = (cy1 - cy0).max(0.);
            let inside_x = raw_cx >= clip.x0 as f32 - 1. && raw_cx + 1.6 <= clip.x1 as f32 + 2.;
            if inside_x && ch >= 4. {
                let ink = s.info();
                let caret_x =
                    raw_cx.clamp(clip.x0 as f32, (clip.x1 as f32 - 1.6).max(clip.x0 as f32));
                // #14 subtle brief caret glow pulse as characters are typed.
                if typing > 0.02 {
                    let glow_rgb = if s.is_liquid() && !s.contrast {
                        s.ink
                    } else {
                        ink
                    };
                    rect_clipped(
                        p,
                        caret_x - 1.7,
                        cy0 - 1.,
                        5.0,
                        ch + 2.,
                        &paint(glow_rgb, alpha * 0.12 * typing),
                        clip,
                    );
                }
                let sy = cy0.floor() as usize;
                if caret_x >= 0. && caret_x + 2. <= WIDTH as f32 && sy + 21 <= HEIGHT as usize {
                    let sx = caret_x as usize;
                    let background = std::array::from_fn(|i| {
                        let at = (sy + i) * WIDTH as usize + sx;
                        [p.pixels()[at], p.pixels()[at + 1]]
                    });
                    self.caret = Some(Caret {
                        x: sx,
                        y: cy0,
                        h: ch,
                        ink,
                        alpha,
                        background,
                    });
                }
                if ui.caret_visible() {
                    rect(p, caret_x, cy0, 1.6, ch, &paint(ink, alpha));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tokens::{DRAFT_ROW_H, FONT_COMPOSER};
    use super::*;

    fn first_ink_diff_x(a: &Pixmap, b: &Pixmap, x0: u32, x1: u32, y0: u32, y1: u32) -> Option<u32> {
        let pa = a.pixels();
        let pb = b.pixels();
        (x0..x1).find(|&x| {
            (y0..y1).any(|y| {
                let i = y as usize * WIDTH as usize + x as usize;
                pa[i] != pb[i]
            })
        })
    }

    #[test]
    fn expanded_multiline_draft_keeps_lines_anchored_when_cursor_moves() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::load();
        style.panel_width = 420.;
        let mut ui = Ui::new(style, now);
        let fill_line = "m"
            .repeat((expanded_text_width(420.) / (f.advance('m') * FONT_COMPOSER / f.em)) as usize);
        ui.insert(now, &format!("{fill_line}\nsecond"));
        let rows = layout.prepare(&mut f, &ui.draft, 420.);
        assert!(rows >= 2);
        for e in [0.6_f32, 1.0_f32] {
            let mut b = Bounds::with_panel_width(1., e, 420.);
            b.field_h = 44. + (rows - 1) as f32 * DRAFT_ROW_H;
            let expected_x = b.x + 56.;
            let mut baseline = None;
            for cursor in [0, fill_line.len(), ui.draft.text.len()] {
                ui.draft.cursor = cursor;
                layout.draft(&mut p, &mut f, &ui, b, 1., e, now);
                assert_eq!(layout.stops[0].1, expected_x);
                if let Some(prev) = &baseline {
                    assert_eq!(&layout.stops, prev);
                } else {
                    baseline = Some(layout.stops.clone());
                }
            }
        }
    }

    #[test]
    fn word_wrap_avoids_splitting_words_and_leading_spaces() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.panel_width = 520.;
        let mut ui = Ui::new(style, now);
        ui.insert(
            now,
            "The quick brown fox jumps over the lazy dog near the corner",
        );
        let rows = layout.prepare(&mut f, &ui.draft, 520.);
        assert_eq!(rows, 2);
        // "near the corner": "the" wraps cleanly as a whole word to row 1 at x == 0.
        let the_idx = ui.draft.text.rfind("the ").unwrap();
        let the_stop = layout.stops_base.iter().find(|s| s.0 == the_idx).unwrap();
        assert_eq!(the_stop.1, 0.);
        assert_eq!(the_stop.2, DRAFT_ROW_H);
        let corner_idx = ui.draft.text.find("corner").unwrap();
        let corner_stop = layout
            .stops_base
            .iter()
            .find(|s| s.0 == corner_idx)
            .unwrap();
        assert_eq!(corner_stop.2, DRAFT_ROW_H);
    }

    #[test]
    fn trailing_spaces_stay_on_same_row_without_phantom_blank_line() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.panel_width = 520.;
        let mut ui = Ui::new(style, now);
        let fill = "a".repeat((370. / (f.advance('a') * FONT_COMPOSER / f.em)).floor() as usize);
        ui.insert(now, &format!("{fill}{}", " ".repeat(35)));
        let rows = layout.prepare(&mut f, &ui.draft, 520.);
        assert_eq!(rows, 1);
        assert_eq!(layout.stops_total_rows, 1);
    }

    #[test]
    fn compact_mode_keeps_single_line_and_scrolls_smoothly_past_wrap_boundary() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.panel_width = 520.;
        let mut ui = Ui::new(style, now);
        ui.draft.text = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".into();
        ui.draft.cursor = ui.draft.text.len();
        ui.draft.anchor = ui.draft.cursor;
        let b = Bounds::with_panel_width(1., 0., 520.);
        layout.prepare(&mut f, &ui.draft, 520.);
        layout.draft(&mut p, &mut f, &ui, b, 1., 0., now);
        // All stops must remain on row y == TOP + 30.
        assert!(
            layout
                .stops
                .iter()
                .all(|s| (s.2 - (TOP + 30.)).abs() < 0.01)
        );
        // Caret must sit inside the compact text lane.
        let caret = layout.caret.as_ref().unwrap();
        assert!(caret.x as f32 >= b.x + 56. && (caret.x as f32) <= b.x + b.w - 90.);
    }

    #[test]
    fn mid_expand_never_lets_caret_escape_panel_bounds() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut style = Style::test_default();
        style.speed = 1.;
        style.panel_width = 520.;
        let mut ui = Ui::new(style, now);
        ui.show.go(now, 1., 0.);
        ui.set_expanded(now, true);
        ui.insert(
            now,
            "The quick brown fox jumps over the lazy dog near the corner AND MORE TEXT AT THE RIGHT EDGE",
        );
        for ms in [0, 50, 100, 140, 180, 220, 260, 360] {
            let b = layout.draw(
                &mut p,
                &mut f,
                &ui,
                now + std::time::Duration::from_millis(ms),
            );
            if let Some(caret) = &layout.caret {
                assert!(
                    caret.x as f32 >= b.x + PANEL_INSET && (caret.x as f32 + 2.) <= b.x + b.w - 12.,
                    "caret escaped panel at t={ms}ms: caret.x={} panel=[{}, {}]",
                    caret.x,
                    b.x,
                    b.x + b.w
                );
            }
            if b.h >= 68. {
                assert!(
                    b.field_h <= b.h - 24.,
                    "field_h={} exceeded b.h={} at t={ms}ms",
                    b.field_h,
                    b.h
                );
            }
        }
    }

    #[test]
    fn placeholder_matches_first_typed_glyph_origin() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut layout = Layout::default();
        let now = Instant::now();
        let mut ui = Ui::new(Style::load(), now);
        ui.caret_on = false;
        for (e, expected_x) in [(0.0_f32, 57.), (1.0_f32, 56.)] {
            let b = Bounds::with_panel_width(1., e, ui.style.panel_width);
            let x0 = (b.x + expected_x - 8.).max(0.) as u32;
            let x1 = (b.x + expected_x + 40.).min(WIDTH as f32) as u32;
            let y0 = TOP as u32;
            let y1 = (TOP + b.h).min(HEIGHT as f32) as u32;
            let mut render = |text: &str| {
                let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
                ui.draft.text = text.into();
                ui.draft.cursor = text.len();
                layout.prepare(&mut f, &ui.draft, ui.style.panel_width);
                layout.draft(&mut p, &mut f, &ui, b, 1., e, now);
                p
            };
            let bg = render(" ");
            let empty = render("");
            let typed = render("Ask");
            let left_empty = first_ink_diff_x(&bg, &empty, x0, x1, y0, y1);
            let left_typed = first_ink_diff_x(&bg, &typed, x0, x1, y0, y1);
            assert!(left_empty.is_some());
            assert_eq!(left_empty, left_typed);
        }
    }

    #[test]
    fn draft_transition_has_no_dead_gap_and_is_continuous() {
        assert_eq!(draft_state(0.), (false, 1.));
        assert_eq!(draft_state(DRAFT_HANDOFF).1, 0.);
        assert_eq!(draft_state(0.88), (true, 1.));
        assert_eq!(draft_state(1.), (true, 1.));
        let mut prev = draft_state(0.).1;
        for step in 1..=100 {
            let e = step as f32 / 100.;
            let (open, alpha) = draft_state(e);
            assert!((0.0..=1.0).contains(&alpha));
            assert!((alpha - prev).abs() < 0.05);
            if (e - DRAFT_HANDOFF).abs() > 0.005 {
                assert!(alpha > 0.);
            }
            assert_eq!(open, e > DRAFT_HANDOFF);
            prev = alpha;
        }
    }
}
