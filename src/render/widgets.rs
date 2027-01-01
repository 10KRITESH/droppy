mod approval;
mod selection;
#[cfg(test)]
mod tests;

pub use approval::*;

use super::tokens::*;
use super::{
    Weight, fill, fitted, fitted_weight, label, label_weight, line, mix, paint, rect, round, stroke,
};
use crate::{
    font::Font,
    ui::{Bounds, Hit, QUICK_VISIBLE, TOP, Ui},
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

/// A drag outside an armed target cancels its pressed appearance. Selection
/// (persisted value) and keyboard focus (next action) remain independent.
#[derive(Clone, Copy)]
struct Feedback {
    hot: bool,
    down: bool,
}

impl Feedback {
    fn for_hit(ui: &Ui, hit: Hit) -> Self {
        let hot = ui.hover == hit;
        Self {
            hot,
            down: hot && ui.pressed == hit,
        }
    }

    fn alpha(self, rest: f32, hover: f32, pressed: f32) -> f32 {
        if self.down {
            pressed
        } else if self.hot {
            hover
        } else {
            rest
        }
    }
}

fn picker_row(
    p: &mut Pixmap,
    ui: &Ui,
    hit: Hit,
    rect: (f32, f32, f32),
    selected: bool,
    focused: bool,
    a: f32,
) {
    let (x, y, w) = rect;
    let pointer = Feedback::for_hit(ui, hit);
    if !selected && !focused && !pointer.hot {
        return;
    }
    let s = &ui.style;
    let shape = round(x, y, w, MENU_ITEM_H, RADIUS_LG);
    let (color, alpha) = if selected {
        (s.selected_surface(), 1.)
    } else {
        (
            s.ink,
            pointer.alpha(
                if focused { ALPHA_HOVER } else { 0. },
                ALPHA_HOVER,
                ALPHA_PRESSED,
            ),
        )
    };
    fill(p, &shape, &paint(color, a * alpha));
    if focused || (selected && pointer.hot) {
        let opacity = if focused || pointer.down { 1. } else { 0.5 };
        stroke(p, &shape, &paint(s.info(), a * opacity), FOCUS_STROKE);
    }
}

pub fn menu(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: Bounds, a: f32) {
    let m = &ui.picker;
    let s = &ui.style;
    let x = b.x;
    let left = x + SPACE_XL;
    let right = x + b.w - SPACE_XL;
    let divider = x + b.picker_divider();
    let family_end = divider - 11.;
    let level_start = divider + 11.;
    let t = TOP + MENU_TOP;
    let dim = paint(s.muted(), a);
    let ink = paint(s.ink, a);
    let accent = paint(s.info(), a);
    label_weight(
        p,
        f,
        "Model",
        (left + 9., t - 10.),
        FONT_SMALL,
        Weight::Bold,
        &dim,
    );
    let refresh = if ui.refreshing {
        "Refreshing…"
    } else {
        "Refresh"
    };
    let refresh_x = right - text_width(f, refresh, FONT_SMALL);
    let heading = fitted_weight(
        f,
        "Reasoning",
        FONT_SMALL,
        Weight::Bold,
        refresh_x - level_start - 15.,
    )
    .0;
    label_weight(
        p,
        f,
        &heading,
        (level_start + 7., t - 10.),
        FONT_SMALL,
        Weight::Bold,
        &dim,
    );
    label(
        p,
        f,
        refresh,
        refresh_x,
        t - 10.,
        FONT_SMALL,
        if ui.refreshing {
            &dim
        } else if ui.hover == Hit::Refresh {
            &ink
        } else {
            &accent
        },
    );
    if !ui.refreshing && Feedback::for_hit(ui, Hit::Refresh).down {
        rect(p, refresh_x, t - 7., right - refresh_x, RULE, &accent);
    }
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
            FONT_LABEL,
            &paint(if m.failed { s.danger() } else { s.muted() }, a),
        );
        return;
    };
    let bottom = TOP + b.h - MENU_BOTTOM;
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
        let y = t + MENU_ROW_H * i as f32;
        if y + MENU_ITEM_H - RULE > bottom {
            break;
        }
        let selected = i + m.first == m.family;
        picker_row(
            p,
            ui,
            Hit::Family(i),
            (left, y, family_end - left),
            selected,
            false,
            a,
        );
        let name = fitted(f, &g[0].family, FONT_MENU, family_end - left - 38.).0;
        label(
            p,
            f,
            &name,
            left + 10.,
            y + MENU_BASELINE,
            FONT_MENU,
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
            SCROLLBAR_W,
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
        let y = t + MENU_ROW_H * i as f32;
        if y + MENU_ITEM_H - RULE > bottom {
            break;
        }
        let checked = choice.id == m.active.id
            || (choice.family == m.active.family && choice.effort == m.active.effort);
        let focused = m.right && i + m.first_level() == m.level;
        picker_row(
            p,
            ui,
            Hit::Level(i),
            (level_start, y, right - level_start),
            checked,
            focused,
            a,
        );
        let effort = if choice.effort.is_empty() {
            "Default"
        } else {
            &choice.effort
        };
        let limit = right - level_start - if checked { 42. } else { 24. };
        let (effort, _) = fitted(f, effort, FONT_MENU, limit);
        label(
            p,
            f,
            &effort,
            level_start + 10.,
            y + MENU_BASELINE,
            FONT_MENU,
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
    if current.len() > crate::models::VISIBLE {
        let h = 212. * crate::models::VISIBLE as f32 / current.len() as f32;
        let pos = m.first_level() as f32 / (current.len() - crate::models::VISIBLE) as f32;
        rect(
            p,
            right - 4.,
            t + (212. - h) * pos,
            SCROLLBAR_W,
            h,
            &paint(s.ink, a * 0.32),
        );
    }
}

pub fn quick_picker(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
    use crate::config::PromptAttach;
    if ui.quick_prompts.is_empty() || a <= 0. {
        return;
    }
    let s = &ui.style;
    let x = b.x;
    let left = x + SPACE_XL;
    let right = x + b.w - SPACE_XL;
    let t = TOP + MENU_TOP;
    let bottom = TOP + b.h - MENU_BOTTOM;
    let footer_y = bottom - 3.;
    let rows_bottom = bottom - 18.;
    let dim = paint(s.muted(), a);
    let ink = paint(s.ink, a);
    let accent = paint(s.info(), a);
    label_weight(
        p,
        f,
        "Quick Prompts",
        (left + 9., t - 10.),
        FONT_SMALL,
        Weight::Bold,
        &dim,
    );

    let len = ui.quick_prompts.len();
    let idx = ui.quick_picker_idx.min(len - 1);
    let first = if idx >= QUICK_VISIBLE {
        (idx + 1 - QUICK_VISIBLE).min(len.saturating_sub(QUICK_VISIBLE))
    } else {
        0
    };
    let has_scroll = len > QUICK_VISIBLE;
    let row_w = (b.w - 2. * SPACE_XL - if has_scroll { SPACE_MD } else { 0. }).max(120.);
    let mut name_buf = String::new();
    let mut body_buf = String::new();

    for (slot, (i, qp)) in ui
        .quick_prompts
        .iter()
        .enumerate()
        .skip(first)
        .take(QUICK_VISIBLE)
        .enumerate()
    {
        let y = t + MENU_ROW_H * slot as f32;
        if y + MENU_ITEM_H - RULE > rows_bottom {
            break;
        }
        b.quick_rows[slot] = Some((i, y, row_w));
        let selected = i == idx;
        picker_row(
            p,
            ui,
            Hit::QuickPrompt(i),
            (left, y, row_w),
            selected,
            false,
            a,
        );
        let badge = match qp.attach {
            PromptAttach::None => None,
            PromptAttach::Full => Some("Full"),
            PromptAttach::Region => Some("Region"),
        };
        let row_end = left + row_w - 8.;
        let text_end = if let Some(lbl) = badge {
            let bw = text_width(f, lbl, FONT_BADGE) + 12.;
            let bx = row_end - bw;
            let by = y + 8.;
            fill(
                p,
                &round(bx, by, bw, 18., 6.),
                &paint(s.ink, a * ALPHA_HOVER),
            );
            label(p, f, lbl, bx + 6., by + 13., FONT_BADGE, &ink);
            bx - 10.
        } else {
            row_end - 2.
        };
        let text_x = left + 10.;
        let limit = (text_end - text_x).max(40.);
        let name_budget = (limit * 0.42).clamp(60., 160.);
        let name_src = if qp.name.chars().any(char::is_control) {
            name_buf.clear();
            name_buf.extend(qp.name.chars().filter(|c| !c.is_control()));
            name_buf.as_str()
        } else {
            qp.name.as_str()
        };
        let (clean_name, name_w) = fitted_weight(f, name_src, FONT_CODE, Weight::Bold, name_budget);
        label_weight(
            p,
            f,
            &clean_name,
            (text_x, y + MENU_BASELINE),
            FONT_CODE,
            Weight::Bold,
            if selected { &accent } else { &ink },
        );
        let preview_budget = (limit - name_w - 10.).max(0.);
        if preview_budget > 24. {
            body_buf.clear();
            body_buf.extend(
                qp.prompt
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .take(120),
            );
            let (preview, _) = fitted(f, body_buf.trim(), FONT_SMALL, preview_budget);
            label(
                p,
                f,
                &preview,
                text_x + name_w + 10.,
                y + MENU_BASELINE,
                FONT_SMALL,
                &dim,
            );
        }
    }

    if has_scroll {
        let track_h = (rows_bottom - t).max(MENU_ROW_H);
        let thumb_h = (track_h * QUICK_VISIBLE as f32 / len as f32).max(20.);
        let pos = first as f32 / (len - QUICK_VISIBLE) as f32;
        rect(
            p,
            right - 3.,
            t + (track_h - thumb_h) * pos,
            SCROLLBAR_W,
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
        FONT_BADGE,
        &dim,
    );
}

// Keep the consequence visible even in the narrow header. Disabled actions
// can still be explained by their owner without changing permission policy.
fn sandbox_hint(ui: &Ui, width: f32) -> &'static str {
    match (ui.auto_approve, ui.sandbox(), width < 205.) {
        (true, _, true) => "Auto keeps it on",
        (true, _, false) => "Turn off auto-approve first",
        (false, true, true) => "Off = no isolation",
        (false, true, false) => "Turn off sandbox · no OS isolation",
        (false, false, true) => "Sandbox off",
        (false, false, false) => "Sandbox off · no OS isolation",
    }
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
    let cy = TOP + HEADER_CY;
    let right = b.x + b.w;
    b.model_end = Some(0.);
    let target_w = panel_width(s.panel_width);
    let w_start = COMPACT_W + (target_w - COMPACT_W) * 0.38;
    let w_span = ((target_w - COMPACT_W) * 0.48).max(1.);
    let t = a
        * ((e - motion::HEADER_START) / (1. - motion::HEADER_START)).clamp(0., 1.)
        * ((b.w - w_start) / w_span).clamp(0., 1.);
    if ui.chat.approval.is_some() && e < motion::HEADER_START {
        let dot_a = a * ((motion::HEADER_START - e) / motion::HEADER_START).clamp(0., 1.);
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
        let (pill_x, pill_w, sandbox_x) = b.safety_geometry();
        let badge_x = pill_x + SPACE_MD;
        let local_pill_w = if !supports_approvals && ui.provider_local {
            text_width(f, "Local", FONT_BADGE) + 14.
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
            let (text, _) = fitted(f, message, FONT_NOTICE, notice_w);
            label(p, f, &text, x, cy + 4., FONT_NOTICE, &paint(s.info(), t));
        } else if ui.chat.approval.is_some() {
            let hint = if ui.hover == Hit::ApproveAlways || ui.approval_focus == Hit::ApproveAlways
            {
                if notice_w < 210. {
                    "This session only"
                } else {
                    "Exact command · this session only"
                }
            } else if ui.approval_focus == Hit::ApprovalDetail {
                if ui.approval_expanded {
                    "Enter to collapse"
                } else {
                    "Enter to review"
                }
            } else if ui.approval_focus != Hit::None {
                if notice_w < 185. {
                    "Enter to confirm"
                } else {
                    "Enter to confirm · Esc to edit"
                }
            } else if notice_w < 185. {
                "Approval · Tab"
            } else if b.approval_pages > 1 && !ui.approval_expanded && notice_w >= 240. {
                "Approval · Tab · PgUp/PgDn"
            } else {
                "Approval · Tab to choose"
            };
            let (text, _) = fitted(f, hint, FONT_SMALL, notice_w);
            label(p, f, &text, x, cy + 4., FONT_SMALL, &paint(s.warning(), t));
        } else if ui.hover == Hit::Sandbox && ui.sandbox_available() {
            let msg = sandbox_hint(ui, notice_w);
            let color = if ui.sandbox() && !ui.auto_approve {
                s.info()
            } else {
                s.warning()
            };
            let (text, _) = fitted(f, msg, FONT_SMALL, notice_w);
            label(p, f, &text, x, cy + 4., FONT_SMALL, &paint(color, t));
        } else if ui.hover == Hit::AutoApprove && ui.approval_available() {
            let (msg, color) = if ui.auto_approve {
                ("Ask before commands", s.warning())
            } else {
                ("Auto + sandbox", s.warning())
            };
            let (text, _) = fitted(f, msg, FONT_SMALL, notice_w);
            label(p, f, &text, x, cy + 4., FONT_SMALL, &paint(color, t));
        } else if ui.hover == Hit::AutoApprove && supports_approvals && !ui.approval_available() {
            let msg = if ui.chat.waiting {
                "Unavailable while responding"
            } else if ui.turn > 0 && !ui.auto_approve {
                "Ask first locked · Ctrl+N for new chat"
            } else if matches!(ui.attachment, crate::ui::Attachment::Ready(_)) {
                "Unavailable with screenshot attached"
            } else {
                "Ask first unavailable"
            };
            let (text, _) = fitted(f, msg, FONT_SMALL, notice_w);
            label(p, f, &text, x, cy + 4., FONT_SMALL, &paint(s.warning(), t));
        } else if let Some(url) = &ui.hovered_url {
            let (text, _) = fitted(f, url, FONT_SMALL, notice_w);
            label(p, f, &text, x, cy + 4., FONT_SMALL, &paint(s.info(), t));
        } else if ui.provider_kind == crate::config::ProviderKind::Agy {
            // Reserve the chevron and the end of the hover background before fitting text.
            let text_budget = (right_edge - x - 31.).max(0.);
            let cached = cache.as_ref().is_some_and(|c| {
                c.text_budget == text_budget
                    && c.id == m.id
                    && c.family == m.family
                    && c.effort == m.effort
            });
            if !cached {
                let effort_src = if m.effort.is_empty() {
                    String::new()
                } else {
                    format!("  {}", m.effort)
                };
                let (effort_label, effort_w) =
                    fitted(f, &effort_src, FONT_LABEL, 62_f32.min(text_budget * 0.5));
                let (name, name_w) = fitted_weight(
                    f,
                    m.title(),
                    FONT_HEADER,
                    Weight::Bold,
                    text_budget - effort_w,
                );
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
            }
            let Some(hc) = cache.as_ref() else {
                return;
            };
            let (w, ew) = (hc.name_w, hc.effort_w);
            b.model_end = Some((56. + w + ew + 31.).min(right_edge - b.x));
            if ui.hover == Hit::Model || ui.picker.open {
                fill(
                    p,
                    &round(x - 7., cy - 15., w + ew + 38., 30., RADIUS_LG),
                    &paint(
                        s.ink,
                        t * Feedback::for_hit(ui, Hit::Model).alpha(
                            ALPHA_HOVER,
                            ALPHA_HOVER,
                            ALPHA_PRESSED,
                        ),
                    ),
                );
            }
            label_weight(
                p,
                f,
                &hc.name,
                (x, cy + 5.),
                FONT_HEADER,
                Weight::Bold,
                &paint(s.ink, t),
            );
            label(
                p,
                f,
                &hc.effort_label,
                x + w,
                cy + 5.,
                FONT_LABEL,
                &paint(s.muted(), t),
            );
            let chevron = x + w + ew + 13.;
            let d = if ui.picker.open { -1.65 } else { 1.65 };
            if !ui.chat.waiting {
                if s.is_liquid() {
                    let mut tri = PathBuilder::new();
                    let td = if ui.picker.open { -2.4 } else { 2.4 };
                    tri.move_to(chevron - 3.6, cy - td * 0.7);
                    tri.line_to(chevron + 3.6, cy - td * 0.7);
                    tri.line_to(chevron, cy + td * 1.1);
                    tri.close();
                    if let Some(path) = tri.finish() {
                        fill(p, &path, &paint(s.muted(), t * 0.92));
                    }
                } else {
                    line(
                        p,
                        &[
                            (chevron - 3.5, cy - d),
                            (chevron, cy + d),
                            (chevron + 3.5, cy - d),
                        ],
                        1.5,
                        &paint(s.muted(), t),
                    );
                }
            }
        } else {
            let max_w = (right_edge - x).max(60.);
            let (provider_name, name_w) = fitted_weight(
                f,
                ui.provider_kind.label(),
                FONT_HEADER,
                Weight::Bold,
                max_w,
            );
            label_weight(
                p,
                f,
                &provider_name,
                (x, cy + 5.),
                FONT_HEADER,
                Weight::Bold,
                &paint(s.ink, t),
            );
            let mut end = 56. + name_w;
            if let Some(model) = ui.provider_model.as_deref() {
                let model_budget = (max_w - name_w).max(0.);
                if model_budget > 28. {
                    let suffix = format!("  {model}");
                    let (model_label, model_w) = fitted(f, &suffix, FONT_CODE, model_budget);
                    label(
                        p,
                        f,
                        &model_label,
                        x + name_w,
                        cy + 5.,
                        FONT_CODE,
                        &paint(s.muted(), t),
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
                let r = round(rect_x, cy - CHIP_H / 2., rect_w, CHIP_H, RADIUS_PILL);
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
                        ALPHA_PRESSED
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
                        &paint(s.warning(), t * if hot { ALPHA_WASH } else { 0.05 }),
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

            let sb_enabled = ui.sandbox_available() && !ui.auto_approve;
            let sb_hot = ui.hover == Hit::Sandbox && sb_enabled;
            let sb_down = sb_hot && ui.pressed == Hit::Sandbox;
            let ap_enabled = ui.approval_available();
            let ap_hot = ui.hover == Hit::AutoApprove && ap_enabled;
            let ap_down = ap_hot && ui.pressed == Hit::AutoApprove;
            let liquid_capsule = s.is_liquid() && !s.contrast;

            if liquid_capsule {
                // Single unified Apple Liquid Glass capsule holding both lock and approval mode.
                // Keep the shared frame neutral frosted glass unless auto-approve is active;
                // an unlocked sandbox highlights only the lock compartment so the capsule
                // stays calm and unmistakably legible.
                let cap_x = sandbox_x - 4.;
                let cap_h = CHIP_H + 2.;
                let cap_w = (pill_x + pill_w) - cap_x;
                let cap_y = cy - cap_h / 2.;
                let cap_r = cap_h / 2.;
                let cap = round(cap_x, cap_y, cap_w, cap_h, cap_r);
                let frame_warn = ui.auto_approve;
                let border_scale = s.inner_border_opacity.clamp(0., 1.);
                let rim_w = s.border_width.clamp(0.5, 2.0);
                fill(
                    p,
                    &cap,
                    &paint(
                        if frame_warn { s.warning() } else { s.ink },
                        t * if frame_warn { 0.12 } else { 0.06 },
                    ),
                );
                // Per-segment hover/press wash inside the unified capsule.
                if sb_hot {
                    let seg = round(
                        sandbox_x - 2.,
                        cap_y + 2.,
                        CHIP_H + 3.,
                        cap_h - 4.,
                        cap_r - 2.,
                    );
                    fill(
                        p,
                        &seg,
                        &paint(
                            if ui.sandbox() { s.ink } else { s.warning() },
                            t * if sb_down { ALPHA_PRESSED } else { ALPHA_WASH },
                        ),
                    );
                }
                if ap_hot {
                    let seg = round(pill_x, cap_y + 2., pill_w - 2., cap_h - 4., cap_r - 2.);
                    fill(
                        p,
                        &seg,
                        &paint(
                            if ui.auto_approve { s.warning() } else { s.ink },
                            t * if ap_down { ALPHA_PRESSED } else { ALPHA_WASH },
                        ),
                    );
                }
                if border_scale > 0.005 || frame_warn {
                    stroke(
                        p,
                        &cap,
                        &paint(
                            if frame_warn { s.warning() } else { s.ink },
                            t * if frame_warn {
                                0.48
                            } else {
                                0.16 * border_scale
                            },
                        ),
                        RULE.max(rim_w * 0.9),
                    );
                }
                // Fine vertical hairline divider separating lock and approval mode.
                let div_x = (sandbox_x + CHIP_H + 2.).round();
                rect(p, div_x, cy - 7., RULE, 14., &paint(s.ink, t * 0.14));
            } else {
                // Compact sandbox padlock capsule sits immediately left of the approval pill.
                draw_chip(
                    p,
                    sandbox_x,
                    CHIP_H,
                    !ui.sandbox(),
                    sb_enabled,
                    sb_hot,
                    sb_down,
                );
            }
            let lock_alpha = if !sb_enabled {
                ALPHA_DISABLED
            } else if sb_down || sb_hot {
                0.98
            } else if ui.sandbox() {
                if s.material.is_some() { 0.88 } else { 0.68 }
            } else {
                0.96
            };
            let lock_paint = if ui.sandbox() {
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
                    if ui.sandbox() { s.ink } else { s.warning() },
                    t * lock_alpha
                        * if ui.sandbox() {
                            ALPHA_SELECTED_FILL
                        } else {
                            0.22
                        },
                ),
            );
            stroke(p, &body, &lock_paint, 1.35);
            let mut shackle = PathBuilder::new();
            if ui.sandbox() {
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

            // Approval mode capsule ("Ask first" / "Auto-approve").
            if !liquid_capsule {
                draw_chip(
                    p,
                    pill_x,
                    pill_w,
                    ui.auto_approve,
                    ap_enabled,
                    ap_hot,
                    ap_down,
                );
            }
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
                let (_, lw) = fitted(f, "Auto-approve", FONT_PILL, badge_w - 22.);
                if !ui.style.compact_safety_pill {
                    let tx = badge_x + 15. + ((badge_w - 22. - lw).max(0.) * 0.5);
                    label(
                        p,
                        f,
                        "Auto-approve",
                        tx,
                        cy + 4.2 + ap_shift,
                        FONT_PILL,
                        &auto,
                    );
                }
            } else {
                let sa = if !ap_enabled {
                    if liquid_capsule { 0.72 } else { ALPHA_DISABLED }
                } else if ap_down || ap_hot {
                    0.96
                } else if s.material.is_some() {
                    0.90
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
                let (_, lw) = fitted(f, "Ask first", FONT_PILL, badge_w - 22.);
                if !ui.style.compact_safety_pill {
                    let tx = badge_x + 16. + ((badge_w - 22. - lw).max(0.) * 0.5);
                    label(p, f, "Ask first", tx, cy + 4.2 + ap_shift, FONT_PILL, &safe);
                }
            }
        } else if ui.provider_local {
            let pill_x = right - 92. - local_pill_w;
            let pill = round(pill_x, cy - 11., local_pill_w, 22., 9.);
            fill(p, &pill, &paint(s.ink, t * ALPHA_HOVER));
            stroke(p, &pill, &paint(s.ink, t * 0.14), 1.);
            label(
                p,
                f,
                "Local",
                pill_x + 7.,
                cy + 4.,
                FONT_BADGE,
                &paint(s.muted(), t),
            );
        }
        // Subtle hairline divider separating the header from the transcript.
        if e > motion::CONTENT_START && s.show_header_divider {
            let ca = motion::content_alpha(e);
            if s.is_liquid() && !s.contrast {
                rect(
                    p,
                    b.x + 12.,
                    TOP + 56.,
                    b.w - 24.,
                    1.,
                    &paint(s.ink, t * 0.08 * ca),
                );
            } else {
                rect(
                    p,
                    b.x + 18.,
                    TOP + 56.,
                    b.w - 36.,
                    1.,
                    &paint(s.ink, t * ALPHA_HAIRLINE * ca),
                );
            }
        }
    }
    for (hit, x) in [
        (Hit::Expand, right - EXPAND_RIGHT),
        (Hit::Close, right - CLOSE_RIGHT),
    ] {
        let pointer = Feedback::for_hit(ui, hit);
        let hot = pointer.hot;
        let v = pointer.alpha(0., ALPHA_ICON_HOVER, ALPHA_PRESSED);
        if v > 0.
            && let Some(circle) = PathBuilder::from_circle(x, cy, 14.)
        {
            fill(p, &circle, &paint(s.ink, a * v));
        }
        let fg = paint(s.ink, a * if hot { 0.95 } else { ALPHA_DIM });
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
    let cx = b.x + CAMERA_LEFT;
    let pointer = Feedback::for_hit(ui, Hit::Capture);
    let hot = pointer.hot;
    let active = ui.attachment.visible();
    let v = pointer.alpha(
        if active { 0.09 } else { 0. },
        ALPHA_ICON_HOVER,
        ALPHA_PRESSED,
    );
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
        paint(s.ink, a * if hot { 0.95 } else { ALPHA_DIM })
    };
    let body = round(cx - 7.5, cy - 4., 15., 10.5, 2.8);
    stroke(p, &body, &fg, ICON_FINE);
    line(
        p,
        &[
            (cx - 3.2, cy - 4.),
            (cx - 2.4, cy - 6.4),
            (cx + 2.4, cy - 6.4),
            (cx + 3.2, cy - 4.),
        ],
        ICON_FINE,
        &fg,
    );
    if let Some(lens) = PathBuilder::from_circle(cx, cy + 1.1, 2.5) {
        stroke(p, &lens, &fg, ICON_FINE);
    }
}

pub(super) fn accent_button(accent: [u8; 3], hot: bool, hover_mix: f32) -> ([u8; 3], [u8; 3]) {
    const DARK_FG: [u8; 3] = [14, 16, 20];
    const LIGHT_FG: [u8; 3] = [255; 3];
    let bright =
        crate::ui::contrast_ratio(accent, DARK_FG) >= crate::ui::contrast_ratio(accent, LIGHT_FG);
    let mut bg = if hot {
        mix(accent, if bright { [0; 3] } else { [255; 3] }, hover_mix)
    } else {
        accent
    };
    let fg = if bright { DARK_FG } else { LIGHT_FG };
    // Never let hover washout push the accent button below WCAG AA 4.5:1.
    if hot && crate::ui::contrast_ratio(bg, fg) < 4.5 {
        bg = mix(accent, if bright { [255; 3] } else { [0; 3] }, hover_mix);
    }
    let final_fg =
        if crate::ui::contrast_ratio(bg, DARK_FG) >= crate::ui::contrast_ratio(bg, LIGHT_FG) {
            DARK_FG
        } else {
            LIGHT_FG
        };
    // A narrow band of mid-tone accents fails against both charcoal and
    // white. Pure black closes that gap without modifying the chosen color.
    let ink = if crate::ui::contrast_ratio(bg, final_fg) < 4.5 {
        [0; 3]
    } else {
        final_fg
    };
    (bg, ink)
}

pub(super) fn text_width(f: &mut Font, text: &str, size: f32) -> f32 {
    let scale = size / f.em;
    text.chars().map(|c| f.advance(c) * scale).sum()
}

pub fn send(p: &mut Pixmap, ui: &Ui, b: Bounds, a: f32) {
    let x = b.x + b.w - SEND_INSET;
    let y = TOP + b.h - SEND_INSET;
    let active = ui.send_enabled();
    let hot = active && ui.hover == Hit::Send;
    let down = hot && ui.pressed == Hit::Send;
    let (shade, fg_rgb) = if active {
        accent_button(ui.style.blue, hot, 0.16)
    } else {
        (ui.style.ink, ui.style.ink)
    };
    if let Some(circle) = PathBuilder::from_circle(x, y, if down { 14. } else { 16. }) {
        if ui.style.is_liquid() && !ui.style.contrast {
            let border_scale = ui.style.inner_border_opacity.clamp(0., 1.);
            fill(
                p,
                &circle,
                &paint(
                    if active { shade } else { ui.style.ink },
                    a * if active { 0.94 } else { 0.10 },
                ),
            );
            if border_scale > 0.005 {
                stroke(
                    p,
                    &circle,
                    &paint(ui.style.ink, a * 0.14 * border_scale),
                    ui.style.border_width.clamp(0.5, 2.0),
                );
            }
        } else {
            fill(
                p,
                &circle,
                &paint(shade, a * if active { 1. } else { 0.12 }),
            );
        }
    }
    let ink = paint(
        fg_rgb,
        a * if active {
            1.
        } else if ui.style.is_liquid() && !ui.style.contrast {
            0.76
        } else {
            0.55
        },
    );
    if ui.chat.waiting {
        fill(p, &round(x - 5., y - 5., 10., 10., 2.3), &ink);
    } else if ui.retry() {
        // Restore-to-draft icon (downward arrow into a composer bar) rather than
        // a circular auto-retry glyph, since Enter restores the draft for review.
        line(p, &[(x, y - 6.), (x, y + 1.5)], 1.9, &ink);
        line(
            p,
            &[(x - 4.2, y - 2.2), (x, y + 2.), (x + 4.2, y - 2.2)],
            1.9,
            &ink,
        );
        line(p, &[(x - 5.5, y + 5.5), (x + 5.5, y + 5.5)], 1.9, &ink);
    } else {
        line(p, &[(x, y + 6.), (x, y - 6.)], ICON_ACTION, &ink);
        line(
            p,
            &[(x - 5.5, y - 0.5), (x, y - 6.), (x + 5.5, y - 0.5)],
            ICON_ACTION,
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

    selection::selection_controls(p, f, ui, b, a);
    b.chip_rect = None;
    b.chip_clear_rect = None;
    if !ui.attachment.visible() || a <= 0. {
        return;
    }
    let chip_x = b.x + 14.;
    let chip_h = CHIP_H;
    // Keep a clear 10px gap above the composer input well (and approval bar).
    let chip_y = TOP + b.h - PANEL_INSET - b.field_h - b.approval_h - 10. - chip_h;
    if chip_y < TOP + 58. {
        return;
    }
    const CHIP_TEXT_INSET: f32 = 10.;
    let max_chip_w = (b.w - 28.).clamp(112., 360.);
    let (chip_w, text, meta, show_thumb) = match &ui.attachment {
        Attachment::None => return,
        Attachment::Ready(shot) => {
            let base = shot.window_label.as_deref().unwrap_or("Screen");
            if ui.show_attachment_size && shot.dims.0 > 0 {
                let meta = format!(" · {}", format_attachment_size(shot.dims, shot.jpeg_bytes));
                let needed = THUMB_W as f32
                    + 12.
                    + text_width(f, base, FONT_SMALL)
                    + text_width(f, &meta, FONT_META)
                    + MIN_TARGET;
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
        Attachment::SkippedPrivate | Attachment::Failed => {
            let text = if matches!(ui.attachment, Attachment::SkippedPrivate) {
                "Skipped · private window"
            } else {
                "Capture unavailable"
            };
            // Preserve the explanation and the full dismiss target together.
            let needed =
                CHIP_TEXT_INSET + text_width(f, text, FONT_SMALL).ceil() + MIN_TARGET + SPACE_SM;
            (needed.min(max_chip_w), text, None, false)
        }
    };
    let pill = round(chip_x, chip_y, chip_w, chip_h, RADIUS_MD);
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
    let mut text_x = chip_x + CHIP_TEXT_INSET;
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
    let max_text_w = (chip_x + chip_w - MIN_TARGET - text_x).max(20.);
    if let Some(meta) = meta {
        let meta_w = text_width(f, &meta, FONT_META);
        let base_budget = (max_text_w - meta_w).max(24.);
        let (short, short_w) = fitted(f, text, FONT_SMALL, base_budget);
        label(
            p,
            f,
            &short,
            text_x,
            chip_y + 18.,
            FONT_SMALL,
            &paint(s.ink, a * 0.86),
        );
        let meta_x = text_x + short_w;
        let meta_budget = (max_text_w - short_w).max(0.);
        if meta_budget > 8. {
            let (short_meta, _) = fitted(f, &meta, FONT_META, meta_budget);
            label(
                p,
                f,
                &short_meta,
                meta_x,
                chip_y + 18.,
                FONT_META,
                &paint(s.muted(), a),
            );
        }
    } else {
        let (short, _) = fitted(f, text, FONT_SMALL, max_text_w);
        label(
            p,
            f,
            &short,
            text_x,
            chip_y + 18.,
            FONT_SMALL,
            &paint(s.ink, a * 0.86),
        );
    }
    let xx = chip_x + chip_w - 13.;
    let xy = chip_y + chip_h / 2.;
    if Feedback::for_hit(ui, Hit::ClearAttachment).down {
        fill(
            p,
            &round(xx - 9., xy - 9., 18., 18., 9.),
            &paint(s.ink, a * ALPHA_PRESSED),
        );
    }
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
            ICON_FINE,
            &x_ink,
        );
    }
    b.chip_rect = Some((chip_x, chip_y, chip_w, chip_h));
    b.chip_clear_rect = Some((chip_x + chip_w - MIN_TARGET, chip_y, MIN_TARGET, chip_h));
}
