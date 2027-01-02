mod approval;
mod control_motion;
pub use control_motion::ControlMotion;
mod picker_motion;
pub use picker_motion::PickerMotion;
mod selection;
pub(super) use selection::selection_popup;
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
use std::time::Instant;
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
    transition: crate::motion::Pulse,
    previous: Option<(String, f32, String, f32)>,
}

impl HeaderCache {
    pub fn active(&self, now: Instant) -> bool {
        self.transition.active(now)
    }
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

pub fn menu(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: Bounds, a: f32, motion: &PickerMotion) {
    let reveal = motion.reveal(0);
    let a = a * (0.2 + 0.8 * reveal);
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
        if ui.provider_kind == crate::config::ProviderKind::Pi {
            "Pi · Ollama"
        } else {
            "Model"
        },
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
            if ui.provider_kind == crate::config::ProviderKind::Pi {
                if m.failed {
                    "Check Ollama and refresh."
                } else {
                    "Loading local models…"
                }
            } else if m.failed {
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
    // The selected surface moves behind the stationary labels, never over them.
    let row_y = t + MENU_ROW_H * motion.row;
    if row_y + MENU_ITEM_H - RULE <= bottom {
        picker_row(
            p,
            ui,
            Hit::Family(m.family.saturating_sub(m.first)),
            (left, row_y, family_end - left),
            true,
            false,
            a,
        );
    }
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
        let progress = motion.reveal(i);
        let y = y - (1. - progress) * 6.;
        let a = a * (0.25 + 0.75 * progress);
        let ink = paint(s.ink, a);
        let dim = paint(s.muted(), a);
        let accent = paint(s.info(), a);
        if !selected {
            picker_row(
                p,
                ui,
                Hit::Family(i),
                (left, y, family_end - left),
                selected,
                false,
                a,
            );
        }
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
        let progress = motion.reveal(i + 1);
        let y = y - (1. - progress) * 6.;
        let a = a * (0.25 + 0.75 * progress);
        let ink = paint(s.ink, a);
        let accent = paint(s.info(), a);
        let checked = choice.id == m.active.id
            || (choice.family == m.active.family && choice.effort == m.active.effort);

        picker_row(
            p,
            ui,
            Hit::Level(i),
            (level_start, y, right - level_start),
            checked,
            false,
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
    // Keyboard focus is deliberately separate from the check marking the active model.
    let focus_y = t + MENU_ROW_H * motion.focus;
    if m.right && !current.is_empty() && focus_y + MENU_ITEM_H - RULE <= bottom {
        picker_row(
            p,
            ui,
            Hit::Level(m.level.saturating_sub(m.first_level())),
            (level_start, focus_y, right - level_start),
            false,
            true,
            a,
        );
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

pub fn quick_picker(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    motion: &PickerMotion,
) {
    let a = a * (0.2 + 0.8 * motion.reveal(0));
    use crate::config::PromptAttach;
    if ui.menu_rows().is_empty() || a <= 0. {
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

    let title = ui
        .tools_menu
        .as_ref()
        .map_or("Quick Prompts", |m| m.title.as_str());
    let (title, _) = fitted_weight(f, title, FONT_SMALL, Weight::Bold, right - left - 16.);
    label_weight(
        p,
        f,
        &title,
        (left + 9., t - 10.),
        FONT_SMALL,
        Weight::Bold,
        &dim,
    );

    let len = ui.menu_rows().len();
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

    let row_y = t + MENU_ROW_H * motion.row;
    if row_y + MENU_ITEM_H - RULE <= rows_bottom {
        picker_row(
            p,
            ui,
            Hit::QuickPrompt(idx),
            (left, row_y, row_w),
            true,
            false,
            a,
        );
    }
    for (slot, (i, qp)) in ui
        .menu_rows()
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
        // Reveal from the composer upward. Hit regions stay at their final coordinates.
        let progress = motion.reveal(len.min(QUICK_VISIBLE) - 1 - slot);
        let y = y + (1. - progress) * 6.;
        let a = a * (0.25 + 0.75 * progress);
        let ink = paint(s.ink, a);
        let dim = paint(s.muted(), a);
        let accent = paint(s.info(), a);
        if !selected {
            picker_row(
                p,
                ui,
                Hit::QuickPrompt(i),
                (left, y, row_w),
                selected,
                false,
                a,
            );
        }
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
        if ui.tools_menu.is_some() {
            "↑↓ select · Enter choose · Esc close"
        } else {
            "↑↓ select · Enter insert · Esc close"
        },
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

#[allow(clippy::too_many_arguments)]
pub fn header(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    e: f32,
    cache: &mut Option<HeaderCache>,
    now: Instant,
    controls: &ControlMotion,
) {
    let s = &ui.style;
    let (_, cy) = b.header_center();
    let right = b.x + b.w;
    b.model_end = Some(0.);
    let target_w = panel_width(s.panel_width);
    let w_start = COMPACT_W + (target_w - COMPACT_W) * 0.38;
    let w_span = ((target_w - COMPACT_W) * 0.48).max(1.);
    let t = a * motion::header_alpha(e) * ((b.w - w_start) / w_span).clamp(0., 1.);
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
        let x = b.x + MODEL_LEFT;
        let supports_approvals = ui.provider_kind.supports_approvals();
        let badge_w = b.badge_width();
        let (pill_x, pill_w, sandbox_x) = b.safety_geometry();
        let badge_x = pill_x + SPACE_MD;
        let pi = ui.provider_kind == crate::config::ProviderKind::Pi;
        let pill_text = if pi {
            if ui.pi_access.auto_allow {
                "Auto · On"
            } else {
                "Auto · Off"
            }
        } else {
            "Local"
        };
        let local_pill_w = if !supports_approvals && (pi || ui.provider_local) {
            text_width(f, pill_text, FONT_BADGE) + 18.
        } else {
            0.
        };
        let right_edge = if supports_approvals {
            sandbox_x - 10.
        } else if pi || ui.provider_local {
            right - 92. - local_pill_w - 12.
        } else {
            right - 92.
        };
        let notice_w = if supports_approvals {
            (sandbox_x - 10. - x).max(60.)
        } else {
            (right_edge - x).max(80.)
        };
        if let Some((message, until)) = ui.notice {
            let (opacity, dy) = super::feedback::notice(now, until, s.speed);
            let (text, _) = fitted(f, message, FONT_NOTICE, notice_w);
            label(
                p,
                f,
                &text,
                x,
                cy + 4. + dy,
                FONT_NOTICE,
                &paint(s.info(), t * opacity),
            );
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
        } else if ui.provider_kind == crate::config::ProviderKind::Agy
            || (ui.provider_kind == crate::config::ProviderKind::Pi && ui.provider_local)
        {
            // Reserve the chevron and the end of the hover background before fitting text.
            let text_budget = (right_edge - x - MODEL_TRAILING).max(0.);
            let cached = cache.as_ref().is_some_and(|c| {
                c.text_budget == text_budget
                    && c.id == m.id
                    && c.family == m.family
                    && c.effort == m.effort
            });
            if !cached {
                let (effort_label, label_w) = fitted(
                    f,
                    &m.effort,
                    FONT_LABEL,
                    62_f32.min(text_budget * 0.5) - EFFORT_GAP,
                );
                let effort_w = if effort_label.is_empty() {
                    0.
                } else {
                    EFFORT_GAP + label_w
                };
                let (name, name_w) = fitted_weight(
                    f,
                    m.title(),
                    FONT_HEADER,
                    Weight::Bold,
                    text_budget - effort_w,
                );
                // Width-only changes refit immediately. Never paint the old name
                // beyond a newly narrowed budget or retain a chain of old labels.
                let mut transition = crate::motion::Pulse::idle();
                let previous = cache
                    .take()
                    .filter(|old| {
                        s.speed > 0.
                            && old.text_budget == text_budget
                            && (old.name != name || old.effort_label != effort_label)
                    })
                    .map(|old| {
                        transition.trigger(now, 190., s.speed);
                        (old.name, old.name_w, old.effort_label, old.effort_w)
                    });
                *cache = Some(HeaderCache {
                    previous,
                    transition,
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
            let Some(hc) = cache.as_mut() else {
                return;
            };
            let (w, ew) = (hc.name_w, hc.effort_w);
            b.model_end = Some((MODEL_LEFT + w + ew + MODEL_TRAILING).min(right_edge - b.x));
            let model_button = controls.button(ui, Hit::Model, now);
            let wash = model_button.alpha(
                if ui.picker.open { ALPHA_HOVER } else { 0. },
                ALPHA_HOVER,
                ALPHA_PRESSED,
            );
            if wash > 0. {
                let inset = model_button.down * 1.6;
                fill(
                    p,
                    &round(
                        x - 7. + inset,
                        cy - 15. + inset,
                        w + ew + MODEL_TRAILING + 7. - 2. * inset,
                        30. - 2. * inset,
                        RADIUS_LG,
                    ),
                    &paint(s.ink, t * wash),
                );
            }
            if s.speed <= 0. {
                hc.transition.clear();
            }
            let old_alpha = hc.transition.decay(now, crate::motion::Ease::Smoothstep);
            if old_alpha == 0. {
                hc.previous = None;
            }
            let mut label_end = w + ew;
            let mut name_alpha = t;
            if let Some((old_name, old_w, old_effort, old_ew)) = &hc.previous {
                if old_name != &hc.name {
                    label_weight(
                        p,
                        f,
                        old_name,
                        (x, cy + 5.),
                        FONT_HEADER,
                        Weight::Bold,
                        &paint(s.ink, t * old_alpha),
                    );
                    name_alpha *= 1. - old_alpha;
                }
                label(
                    p,
                    f,
                    old_effort,
                    x + old_w + EFFORT_GAP,
                    cy + 5. - 3. * (1. - old_alpha),
                    FONT_LABEL,
                    &paint(s.muted(), t * old_alpha),
                );
                label_end = crate::motion::lerp(label_end, old_w + old_ew, old_alpha);
            }
            label_weight(
                p,
                f,
                &hc.name,
                (x, cy + 5.),
                FONT_HEADER,
                Weight::Bold,
                &paint(s.ink, name_alpha),
            );
            label(
                p,
                f,
                &hc.effort_label,
                x + w + EFFORT_GAP,
                cy + 5. + 3. * old_alpha,
                FONT_LABEL,
                &paint(s.muted(), t * (1. - old_alpha)),
            );
            let chevron = x + label_end + 12.;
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
                    &paint(s.muted(), t),
                );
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
            let mut end = MODEL_LEFT + name_w;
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

            let lock_button = controls.button(ui, Hit::Sandbox, now);
            let mode_button = controls.button(ui, Hit::AutoApprove, now);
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
                let cap_h = 31.;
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
                if sb_enabled && (lock_button.hot > 0. || lock_button.down > 0.) {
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
                            t * lock_button.alpha(0., ALPHA_WASH, ALPHA_PRESSED),
                        ),
                    );
                }
                if ap_enabled && (mode_button.hot > 0. || mode_button.down > 0.) {
                    let seg = round(pill_x, cap_y + 2., pill_w - 2., cap_h - 4., cap_r - 2.);
                    fill(
                        p,
                        &seg,
                        &paint(
                            if ui.auto_approve { s.warning() } else { s.ink },
                            t * mode_button.alpha(0., ALPHA_WASH, ALPHA_PRESSED),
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
                                0.26 * border_scale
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
            let shift_y = if sb_enabled {
                lock_button.down * 0.8
            } else {
                0.
            };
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
            let open = controls.unlocked(ui, now);
            let neck = cy - 3.6 - 1.2 * open + shift_y;
            let crown = cy - 6.8 - 1.3 * open + shift_y;
            shackle.move_to(lx - 2.8, cy - 0.6 + shift_y);
            shackle.line_to(lx - 2.8, neck);
            shackle.cubic_to(lx - 2.8, crown, lx + 2.8, crown, lx + 2.8, neck);
            shackle.line_to(lx + 2.8, neck + 3. * (1. - open));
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
            let ap_shift = if ap_enabled {
                mode_button.down * 0.8
            } else {
                0.
            };
            // Only the symbols dissolve. The live policy label and warning color
            // must reflect the new permission immediately.
            let mode = controls.auto(ui, now);
            if mode > 0. || ui.auto_approve {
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
                    fill(p, &path, &paint(s.warning(), t * aa * mode));
                }
                let (_, lw) = fitted(f, "Auto-approve", FONT_PILL, badge_w - 22.);
                if ui.auto_approve && !ui.style.compact_safety_pill {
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
            }
            if mode < 1. || !ui.auto_approve {
                let sa = if !ap_enabled {
                    if liquid_capsule { 0.72 } else { ALPHA_DISABLED }
                } else if ap_down || ap_hot {
                    0.96
                } else if s.material.is_some() {
                    0.90
                } else {
                    0.66
                };
                let safe = paint(s.ink, t * sa * (1. - mode));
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
                    fill(p, &path, &paint(s.ink, t * sa * 0.14 * (1. - mode)));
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
                if !ui.auto_approve && !ui.style.compact_safety_pill {
                    let tx = badge_x + 16. + ((badge_w - 22. - lw).max(0.) * 0.5);
                    label(
                        p,
                        f,
                        "Ask first",
                        tx,
                        cy + 4.2 + ap_shift,
                        FONT_PILL,
                        &paint(s.ink, t * sa),
                    );
                }
            }
        } else if pi || ui.provider_local {
            let pill_x = right - 92. - local_pill_w;
            if pi && b.chrome_visible && e > 0.95 && ui.chat.approval.is_none() {
                b.pi_button = Some((pill_x, local_pill_w));
            }
            let pill = round(pill_x, cy - 13., local_pill_w, 26., 13.);
            let auto_on = pi && ui.pi_access.auto_allow;
            let pill_accent = if auto_on { s.success() } else { s.ink };
            fill(
                p,
                &pill,
                &paint(
                    pill_accent,
                    t * if pi && ui.hover == Hit::PiTools {
                        ALPHA_PRESSED
                    } else if auto_on {
                        ALPHA_WASH
                    } else {
                        ALPHA_HOVER
                    },
                ),
            );
            stroke(
                p,
                &pill,
                &paint(pill_accent, t * if auto_on { 0.34 } else { 0.14 }),
                1.,
            );
            label(
                p,
                f,
                pill_text,
                pill_x + 9.,
                cy + 4.,
                FONT_BADGE,
                &paint(if auto_on { s.success() } else { s.muted() }, t),
            );
        }
        // Subtle hairline divider separating the header from the transcript.
        if e > 0.78 && s.show_header_divider {
            let ca = motion::divider_alpha(e);
            if s.is_liquid() && !s.contrast {
                rect(
                    p,
                    b.x + 18.,
                    TOP + HEADER_H,
                    b.w - 36.,
                    1.,
                    &paint(s.ink, t * 0.08 * ca),
                );
            } else {
                rect(
                    p,
                    b.x + 18.,
                    TOP + HEADER_H,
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
        let pointer = controls.button(ui, hit, now);
        let v = pointer.alpha(0., ALPHA_ICON_HOVER, ALPHA_PRESSED);
        let scale = pointer.scale();
        if v > 0.
            && let Some(circle) = PathBuilder::from_circle(x, cy, 14. * scale)
        {
            fill(p, &circle, &paint(s.ink, a * v));
        }
        let fg = paint(s.ink, a * pointer.alpha(ALPHA_DIM, 0.95, 1.));
        if hit == Hit::Close {
            let r = 4. * scale;
            for sign in [-1., 1.] {
                line(
                    p,
                    &[(x - r * sign, cy - r), (x + r * sign, cy + r)],
                    1.6,
                    &fg,
                );
            }
        } else {
            let (sin, cos) = (e * std::f32::consts::PI).sin_cos();
            let points = [(-4.8, -1.95), (0., 1.95), (4.8, -1.95)].map(|(dx, dy)| {
                (
                    x + scale * (cos * dx - sin * dy),
                    cy + scale * (sin * dx + cos * dy),
                )
            });
            line(p, &points, 1.7, &fg);
        }
    }
}

pub fn capture_button(
    p: &mut Pixmap,
    ui: &Ui,
    b: Bounds,
    cy: f32,
    a: f32,
    now: Instant,
    controls: &ControlMotion,
) {
    let s = &ui.style;
    let cx = b.x + CAMERA_LEFT;
    let pointer = controls.button(ui, Hit::Capture, now);
    let scale = pointer.scale();
    let active = ui.attachment.visible();
    let v = pointer.alpha(
        if active { 0.09 } else { 0. },
        ALPHA_ICON_HOVER,
        ALPHA_PRESSED,
    );
    if v > 0.
        && let Some(circle) = PathBuilder::from_circle(cx, cy, 14. * scale)
    {
        fill(
            p,
            &circle,
            &paint(if active { s.blue } else { s.ink }, a * v),
        );
    }
    let fg = if active {
        paint(s.blue, a * pointer.alpha(0.88, 1., 1.))
    } else {
        paint(s.ink, a * pointer.alpha(ALPHA_DIM, 0.95, 1.))
    };
    let body = round(
        cx - 7.5 * scale,
        cy - 4. * scale,
        15. * scale,
        10.5 * scale,
        2.8,
    );
    stroke(p, &body, &fg, ICON_FINE);
    line(
        p,
        &[
            (cx - 3.2 * scale, cy - 4. * scale),
            (cx - 2.4 * scale, cy - 6.4 * scale),
            (cx + 2.4 * scale, cy - 6.4 * scale),
            (cx + 3.2 * scale, cy - 4. * scale),
        ],
        ICON_FINE,
        &fg,
    );
    let ly = cy + 1.1 * scale;
    let lens_radius = (2.5 + 0.6 * pointer.hot) * scale;
    if let Some(lens) = PathBuilder::from_circle(cx, ly, lens_radius) {
        stroke(p, &lens, &fg, ICON_FINE);
    }
    // #19 Camera shutter: two converging eyelid blades closing inside the lens circle.
    if s.speed > 0.
        && let Some(prog) = ui.motion.shutter_pulse.progress(now)
    {
        let shut = crate::motion::shutter_amount(prog);
        if shut > 0.01 {
            let lr = lens_radius - 0.1;
            let blade_rgb = if active && !(s.is_liquid() && !s.contrast) {
                s.blue
            } else {
                s.ink
            };
            let blade_paint = paint(blade_rgb, a * (0.35 + 0.60 * shut));
            let theta = (1. - shut).clamp(0., 1.) * std::f32::consts::FRAC_PI_2;
            let draw_eyelid = |p: &mut Pixmap, top: bool| {
                let sign = if top { -1. } else { 1. };
                let a0 = theta;
                let a1 = std::f32::consts::PI - theta;
                let mut pb = PathBuilder::new();
                for step in 0..=6 {
                    let ang = a0 + (a1 - a0) * (step as f32 / 6.);
                    let px = cx + lr * ang.cos();
                    let py = ly + sign * lr * ang.sin();
                    if step == 0 {
                        pb.move_to(px, py);
                    } else {
                        pb.line_to(px, py);
                    }
                }
                pb.close();
                if let Some(path) = pb.finish() {
                    fill(p, &path, &blade_paint);
                }
            };
            draw_eyelid(p, true);
            draw_eyelid(p, false);
            if let Some(ring) = PathBuilder::from_circle(cx, ly, lr + 1.6 + 3.2 * prog) {
                stroke(p, &ring, &paint(blade_rgb, a * 0.22 * (1. - prog)), 1.0);
            }
        }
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

pub fn send(p: &mut Pixmap, ui: &Ui, b: Bounds, a: f32, now: Instant, controls: &ControlMotion) {
    let x = b.x + b.w - SEND_INSET;
    let y = TOP + b.h - SEND_INSET;
    let active = ui.send_enabled();
    let pointer = controls.button(ui, Hit::Send, now);
    // #15 Send activation: interpolate smoothly between muted ink pill and accent fill.
    let fill_t = if ui.style.speed <= 0. {
        if active { 1. } else { 0. }
    } else {
        ui.motion.send_fill.at(now).clamp(0., 1.)
    };
    let (active_bg, active_fg) = accent_button(
        ui.style.blue,
        active && pointer.hot > 0.,
        0.16 * pointer.hot,
    );
    let liquid_clean = ui.style.is_liquid() && !ui.style.contrast;
    let rest_alpha = if liquid_clean { 0.10 } else { 0.12 };
    let active_alpha = if liquid_clean { 0.94 } else { 1. };
    let fill_rgb = mix(ui.style.ink, active_bg, fill_t);
    let fill_alpha = a * (rest_alpha + (active_alpha - rest_alpha) * fill_t);
    let fg_rgb = mix(ui.style.ink, active_fg, fill_t);
    let fg_rest_alpha = if liquid_clean { 0.76 } else { 0.55 };
    let fg_alpha = a * (fg_rest_alpha + (1. - fg_rest_alpha) * fill_t);
    // #16 Send press: tactile compression and spring rebound.
    let press_off = if active { 2. * pointer.down } else { 0. };
    let spring_val = if ui.style.speed <= 0. {
        0.
    } else {
        ui.motion.send_press.at(now)
    };
    let radius = (16. - press_off - 2.0 * spring_val).clamp(12.5, 17.5);
    if let Some(circle) = PathBuilder::from_circle(x, y, radius) {
        fill(p, &circle, &paint(fill_rgb, fill_alpha));
        if liquid_clean {
            let border_scale = ui.style.inner_border_opacity.clamp(0., 1.);
            if border_scale > 0.005 {
                stroke(
                    p,
                    &circle,
                    &paint(ui.style.ink, a * 0.14 * border_scale),
                    ui.style.border_width.clamp(0.5, 2.0),
                );
            }
        }
    }
    let ink = paint(fg_rgb, fg_alpha);
    let stop = controls.waiting(ui, now);
    let scale = radius / 16.;
    if stop >= 1. {
        let r = 5. * scale;
        fill(p, &round(x - r, y - r, 2. * r, 2. * r, 2.3), &ink);
    } else if !ui.chat.waiting && ui.retry() {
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
        // Interpolate corresponding points on the arrow and stop outline.
        // Keep the existing up-arrow stroke and rounded square at rest.
        if stop <= 0. {
            line(
                p,
                &[(x, y + 6. * scale), (x, y - 6. * scale)],
                ICON_ACTION,
                &ink,
            );
            let points = [(-5.5, -0.5), (0., -6.), (5.5, -0.5)]
                .map(|(dx, dy)| (x + dx * scale, y + dy * scale));
            line(p, &points, ICON_ACTION, &ink);
        } else {
            let arrow = [
                (0., -7.),
                (6.3, -0.5),
                (5., 0.4),
                (1., -3.5),
                (1., 6.5),
                (-1., 6.5),
                (-1., -3.5),
                (-5., 0.4),
                (-6.3, -0.5),
            ];
            let square = [
                (0., -5.),
                (4., -5.),
                (5., -4.),
                (5., 3.9),
                (4., 5.),
                (-4., 5.),
                (-5., 3.9),
                (-5., -4.),
                (-4., -5.),
            ];
            let mut path = PathBuilder::new();
            for (i, ((ax, ay), (bx, by))) in arrow.into_iter().zip(square).enumerate() {
                let px = x + scale * crate::motion::lerp(ax, bx, stop);
                let py = y + scale * crate::motion::lerp(ay, by, stop);
                if i == 0 {
                    path.move_to(px, py);
                } else {
                    path.line_to(px, py);
                }
            }
            path.close();
            if let Some(shape) = path.finish() {
                fill(p, &shape, &ink);
            }
        }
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

pub fn attachment_chip(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    now: Instant,
) {
    use crate::capture::{THUMB_H, THUMB_W};
    use crate::ui::{Attachment, HEIGHT, WIDTH};
    use tiny_skia::PremultipliedColorU8;

    selection::selection_controls(p, f, ui, b, a, now);
    b.chip_rect = None;
    b.chip_clear_rect = None;
    if a <= 0. {
        return;
    }
    let chip_x = b.x + 14.;
    let chip_h = CHIP_H;
    // Keep a clear 10px gap above the composer input well (and approval bar).
    let chip_y = TOP + b.h - PANEL_INSET - b.field_h - b.approval_h - 10. - chip_h;
    if !ui.attachment.visible() {
        // #21 Attachment removal: lightweight blank pill silhouette (privacy safe, no hit targets).
        if ui.motion.attachment_exiting
            && ui.style.speed > 0.
            && chip_y >= TOP + crate::render::tokens::HEADER_H + 2.
        {
            let k = ui.motion.attachment_spring.clamped_at(now);
            if k > 0.02 {
                let ghost_w = (128. * (0.45 + 0.55 * k)).max(28.);
                let ghost_h = (chip_h * (0.65 + 0.35 * k)).max(12.);
                let cam_x = b.x + CAMERA_LEFT - ghost_w * 0.25;
                let gx = cam_x + (chip_x - cam_x) * k;
                let gy = chip_y + (chip_h - ghost_h) * 0.5 + (1. - k) * 6.;
                let ga = a * k;
                let s = &ui.style;
                let pill = round(gx, gy, ghost_w, ghost_h, RADIUS_MD);
                fill(p, &pill, &paint(mix(s.surface, s.ink, 0.08), ga));
                stroke(p, &pill, &paint(s.ink, ga * 0.14), 1.);
            }
        }
        return;
    }
    if chip_y < TOP + crate::render::tokens::HEADER_H + 2. {
        return;
    }
    // #20 Attachment arrival: slide and fade in from the camera button toward resting slot.
    let k = if ui.style.speed <= 0. {
        1.
    } else if ui.motion.attachment_spring.active(now) || ui.motion.attachment_spring.to > 0.5 {
        ui.motion.attachment_spring.clamped_at(now)
    } else {
        1.
    };
    let eff_a = a * k;
    if eff_a <= 0.01 {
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
    let cam_x = b.x + CAMERA_LEFT - chip_w * 0.12;
    let draw_x = if k < 0.999 {
        cam_x + (chip_x - cam_x) * k
    } else {
        chip_x
    };
    let draw_y = if k < 0.999 {
        chip_y + (1. - k) * 8.
    } else {
        chip_y
    };
    let pill = round(draw_x, draw_y, chip_w, chip_h, RADIUS_MD);
    let s = &ui.style;
    fill(p, &pill, &paint(mix(s.surface, s.ink, 0.08), eff_a));
    stroke(
        p,
        &pill,
        &paint(
            if ui.hover == Hit::ClearAttachment {
                s.blue
            } else {
                s.ink
            },
            eff_a
                * if ui.hover == Hit::ClearAttachment {
                    0.45
                } else {
                    0.14
                },
        ),
        1.,
    );
    let mut text_x = draw_x + CHIP_TEXT_INSET;
    if show_thumb && let Attachment::Ready(shot) = &ui.attachment {
        let tx = (draw_x + 4.).round() as i32;
        let ty = (draw_y + 3.).round() as i32;
        let pixels = p.pixels_mut();
        let alpha_u8 = (eff_a.clamp(0., 1.) * 255.) as u8;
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
        text_x = draw_x + THUMB_W as f32 + 12.;
    }
    let max_text_w = (draw_x + chip_w - MIN_TARGET - text_x).max(20.);
    if let Some(meta) = meta {
        let meta_w = text_width(f, &meta, FONT_META);
        let base_budget = (max_text_w - meta_w).max(24.);
        let (short, short_w) = fitted(f, text, FONT_SMALL, base_budget);
        label(
            p,
            f,
            &short,
            text_x,
            draw_y + 18.,
            FONT_SMALL,
            &paint(s.ink, eff_a * 0.86),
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
                draw_y + 18.,
                FONT_META,
                &paint(s.muted(), eff_a),
            );
        }
    } else {
        let (short, _) = fitted(f, text, FONT_SMALL, max_text_w);
        label(
            p,
            f,
            &short,
            text_x,
            draw_y + 18.,
            FONT_SMALL,
            &paint(s.ink, eff_a * 0.86),
        );
    }
    let xx = draw_x + chip_w - 13.;
    let xy = draw_y + chip_h / 2.;
    if Feedback::for_hit(ui, Hit::ClearAttachment).down {
        fill(
            p,
            &round(xx - 9., xy - 9., 18., 18., 9.),
            &paint(s.ink, eff_a * ALPHA_PRESSED),
        );
    }
    let x_ink = paint(
        s.ink,
        eff_a
            * if ui.hover == Hit::ClearAttachment {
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
    if k > 0.8 {
        b.chip_rect = Some((chip_x, chip_y, chip_w, chip_h));
        b.chip_clear_rect = Some((chip_x + chip_w - MIN_TARGET, chip_y, MIN_TARGET, chip_h));
    }
}
