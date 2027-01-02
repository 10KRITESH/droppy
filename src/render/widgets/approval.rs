use super::{Feedback, accent_button, text_width};
use crate::{
    font::Font,
    render::{
        Clip, fill, fitted, label, label_kind_clipped, line, mix, paint, round, stroke,
        tokens::{
            ALPHA_HOVER, ALPHA_PRESSED, APPROVAL_BAR_MIN_W_ALWAYS, APPROVAL_ROW_H, FOCUS_STROKE,
            FONT_BADGE, FONT_SMALL, MIN_TARGET, PANEL_INSET, RADIUS_BAR, RADIUS_LG, RADIUS_MD,
            RULE, SPACE_LG, SPACE_MD,
        },
    },
    ui::{Approval, Bounds, Hit, TOP, Ui},
};
use std::time::Instant;
use tiny_skia::Pixmap;
use unicode_segmentation::UnicodeSegmentation;

const APPROVAL_ALLOW_W: f32 = 58.;
const APPROVAL_ALWAYS_W: f32 = 96.;
const APPROVAL_DENY_W: f32 = 54.;

pub(super) const COMPACT_APPROVAL_LINES: usize = 2;
// Leave the sixth row for page position and any upstream truncation warning.
pub(super) const EXPANDED_APPROVAL_LINES: usize = 5;

/// Relative to the inner bar. Recompute at the live width for hit testing and
/// clipping, while review lines stay wrapped at the settled width.
struct Actions {
    allow: f32,
    always: Option<f32>,
    deny: f32,
    text_limit: f32,
}
impl Actions {
    fn new(panel_w: f32) -> Self {
        let w = panel_w - 2. * PANEL_INSET;
        let allow = w - SPACE_MD - APPROVAL_ALLOW_W;
        let always = (w >= APPROVAL_BAR_MIN_W_ALWAYS).then_some(allow - 6. - APPROVAL_ALWAYS_W);
        let deny = always.unwrap_or(allow) - 6. - APPROVAL_DENY_W;
        Self {
            allow,
            always,
            deny,
            text_limit: (deny - 10. - SPACE_LG).max(40.),
        }
    }
}

pub(super) fn approval_text_limit(panel_w: f32) -> f32 {
    Actions::new(panel_w).text_limit
}

fn compact_truncation_marker(overflowed: bool, truncated_chars: Option<usize>) -> String {
    match (overflowed, truncated_chars) {
        (_, Some(n)) => format!("… [truncated {n} chars]"),
        (true, None) => "… [more]".to_string(),
        (false, None) => String::new(),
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
    let scale = size / f.em;
    let prefix_limit = (limit - suffix_w - sep_w).max(0.);
    let mut prefix = String::new();
    let mut used = 0.;
    for g in text.graphemes(true) {
        let w: f32 = g.chars().map(|c| f.advance(c) * scale).sum();
        if used + w > prefix_limit {
            break;
        }
        prefix.push_str(g);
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
    let scale = size / f.em;
    let mut used = 0.;
    let mut fit_end = 0;
    let mut last_space = None;
    for (i, g) in text.grapheme_indices(true) {
        let w: f32 = g.chars().map(|c| f.advance(c) * scale).sum();
        if used + w > limit && i > 0 {
            break;
        }
        used += w;
        fit_end = i + g.len();
        if g == " " {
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
    let raw_full = if req.detail.is_empty() {
        req.title.clone()
    } else {
        format!("{} · {}", req.title, req.detail)
    };
    let full = raw_full.replace('\n', " ↵ ");
    let mut lines = Vec::new();
    let mut rest = full.as_str();
    let mut overflowed = false;
    while !rest.is_empty() && lines.len() < max_lines {
        let (line, next) = take_line(f, rest, FONT_SMALL, limit);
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
    let raw_marker = compact_truncation_marker(overflowed, req.truncated_chars);
    let marker = if text_width(f, &raw_marker, FONT_SMALL) <= limit * 0.65 {
        raw_marker
    } else if let Some(n) = req.truncated_chars {
        format!("… [+{n}]")
    } else {
        "… [more]".to_string()
    };
    if !overflowed {
        let last = lines.last().map(String::as_str).unwrap_or("");
        let combined = if last.is_empty() {
            marker.clone()
        } else {
            format!("{last} {marker}")
        };
        if text_width(f, &combined, FONT_SMALL) <= limit {
            if let Some(slot) = lines.last_mut() {
                *slot = combined;
            }
        } else if lines.len() < max_lines {
            lines.push(fitted(f, &marker, FONT_SMALL, limit).0);
        } else if let Some(slot) = lines.last_mut() {
            *slot = fit_with_suffix(f, slot, FONT_SMALL, limit, &marker);
        }
    } else if let Some(slot) = lines.last_mut() {
        *slot = fit_with_suffix(f, slot, FONT_SMALL, limit, &marker);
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
    #[cfg(test)]
    pub(super) review: Vec<String>,
    #[cfg(not(test))]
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
        if compact.marker.is_some() || req.detail.contains('\n') {
            let full = if req.detail.is_empty() {
                req.title.clone()
            } else {
                format!("{} · {}", req.title, req.detail)
            };
            // Preserve explicit command line boundaries in expanded review.
            for raw_line in full.split('\n') {
                let trimmed = raw_line.trim();
                if trimmed.is_empty() {
                    review.push(String::new());
                    continue;
                }
                let mut rest = trimmed;
                while !rest.is_empty() {
                    let (line, next) = take_line(f, rest, FONT_SMALL, limit);
                    review.push(line.trim_end().to_owned());
                    rest = next.trim_start();
                }
            }
        }
        Self {
            id: req.id,
            width,
            compact,
            review,
        }
    }

    pub fn height(&self, expanded: bool) -> f32 {
        let count = if expanded && !self.review.is_empty() {
            self.review.len().min(EXPANDED_APPROVAL_LINES) + 1
        } else {
            self.compact.lines.len()
        };
        if count <= 1 {
            42.
        } else {
            20. + count as f32 * APPROVAL_ROW_H
        }
    }
}

pub fn approval(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    layout: &ApprovalLayout,
    now: Instant,
) {
    b.approval_text_rect = None;
    b.approve_rect = None;
    b.approve_always_rect = None;
    b.deny_rect = None;
    let Some(req) = ui.chat.approval.as_ref() else {
        // #42 Permission granted & #43 Permission denied resolving feedback pill (no hit targets).
        if ui.style.speed > 0.
            && a > 0.
            && let Some(t) = ui.motion.approval_resolve.progress(now)
        {
            let s = &ui.style;
            let eased = crate::motion::Ease::OutCubic.apply(t);
            let fade = a * (1. - eased);
            if fade > 0.01 {
                let field_top = TOP + b.h - PANEL_INSET - b.field_h;
                let pill_h = 30.;
                let w = (b.w - 2. * PANEL_INSET).min(180.);
                let x = b.x + PANEL_INSET + ((b.w - 2. * PANEL_INSET - w) * 0.5).max(0.);
                let base_y = field_top - SPACE_MD - pill_h;
                let y = if ui.motion.approval_granted {
                    base_y - 4. * eased
                } else {
                    base_y + 10. * eased
                };
                if w >= 96. && y >= TOP + crate::render::tokens::HEADER_H + 2. {
                    let pill = round(x, y, w, pill_h, RADIUS_BAR);
                    let tint = if ui.motion.approval_granted {
                        s.success()
                    } else {
                        s.ink
                    };
                    let bg = mix(
                        s.surface,
                        tint,
                        if ui.motion.approval_granted {
                            0.16
                        } else {
                            0.08
                        },
                    );
                    fill(p, &pill, &paint(bg, fade));
                    stroke(
                        p,
                        &pill,
                        &paint(
                            tint,
                            fade * if ui.motion.approval_granted {
                                0.42
                            } else {
                                0.18
                            },
                        ),
                        RULE,
                    );
                    let cy = y + pill_h / 2.;
                    let cx = x + 16.;
                    if ui.motion.approval_granted {
                        let fg = s.success();
                        line(
                            p,
                            &[
                                (cx - 4.2, cy + 0.2),
                                (cx - 1.2, cy + 3.4),
                                (cx + 4.8, cy - 3.2),
                            ],
                            1.7,
                            &paint(fg, fade),
                        );
                        let (txt, _) = fitted(f, "Allowed", FONT_SMALL, w - 34.);
                        label(p, f, &txt, x + 28., cy + 4.2, FONT_SMALL, &paint(fg, fade));
                    } else {
                        let fg_paint = paint(s.ink, fade * 0.72);
                        for sign in [-1., 1.] {
                            line(
                                p,
                                &[(cx - 3.4 * sign, cy - 3.4), (cx + 3.4 * sign, cy + 3.4)],
                                1.5,
                                &fg_paint,
                            );
                        }
                        let (txt, _) = fitted(f, "Denied", FONT_SMALL, w - 34.);
                        label(p, f, &txt, x + 28., cy + 4.2, FONT_SMALL, &fg_paint);
                    }
                }
            }
        }
        return;
    };
    if a <= 0. {
        return;
    }
    // #41 Permission request: spring rise above composer, strictly below header.
    let k = if ui.style.speed <= 0. {
        1.
    } else if ui.motion.approval_spring.active(now) || ui.motion.approval_spring.to > 0.5 {
        ui.motion.approval_spring.at(now)
    } else {
        1.
    };
    let eff_a = a * k.clamp(0., 1.);
    if eff_a <= 0.01 {
        return;
    }
    let s = &ui.style;
    let field_top = TOP + b.h - PANEL_INSET - b.field_h;
    let bar_h = (b.approval_h - SPACE_MD).max(34.);
    let rest_bar_y = field_top - SPACE_MD - bar_h;
    let bar_y = rest_bar_y + ((1. - k) * 14.).max(-6.);
    let x = b.x + PANEL_INSET;
    let w = b.w - 2. * PANEL_INSET;
    if w < 200.
        || rest_bar_y < TOP + crate::render::tokens::HEADER_H + 2.
        || bar_y < TOP + crate::render::tokens::HEADER_H + 2.
    {
        return;
    }
    let pill = round(x, bar_y, w, bar_h, RADIUS_BAR);
    // Keep windows behind the overlay from showing through the decision itself.
    fill(p, &pill, &paint(mix(s.surface, s.ink, 0.085), eff_a));
    stroke(p, &pill, &paint(s.warning(), eff_a * 0.30), RULE);
    let allow_w = APPROVAL_ALLOW_W;
    let always_w = APPROVAL_ALWAYS_W;
    let deny_w = APPROVAL_DENY_W;
    let btn_h = MIN_TARGET;
    b.approval_id = Some(req.id);
    b.approval_focus = ui.approval_focus;
    b.approval_pages = layout.review.len().div_ceil(EXPANDED_APPROVAL_LINES);
    let reviewing = ui.approval_expanded && b.approval_pages > 0;
    let content_h = if reviewing {
        bar_h - APPROVAL_ROW_H
    } else {
        bar_h
    };
    let btn_y = bar_y + (content_h - btn_h) / 2.;
    let mut actions = Actions::new(b.w);
    if ui.provider_kind == crate::config::ProviderKind::Pi {
        actions.always = None;
        actions.deny = actions.allow - 6. - APPROVAL_DENY_W;
    }
    let allow_x = x + actions.allow;
    let deny_x = x + actions.deny;
    let text_x = x + SPACE_LG;
    let limit = actions.text_limit;
    let (lines, marker) = if reviewing {
        let page = ui.approval_page.min(b.approval_pages - 1);
        let start = page * EXPANDED_APPROVAL_LINES;
        let end = (start + EXPANDED_APPROVAL_LINES).min(layout.review.len());
        let mut hint = if b.approval_pages > 1 {
            format!("Page {}/{} · PgUp/PgDn", page + 1, b.approval_pages)
        } else {
            format!("Page {}/{}", page + 1, b.approval_pages)
        };
        if let Some(count) = req.truncated_chars {
            hint.push_str(&format!(" · [truncated {count} chars]"));
        }
        let (hint, _) = fitted(f, &hint, FONT_BADGE, w - 24.);
        label(
            p,
            f,
            &hint,
            text_x,
            bar_y + bar_h - 7.,
            FONT_BADGE,
            &paint(s.warning(), eff_a),
        );
        (&layout.review[start..end], None)
    } else {
        (
            layout.compact.lines.as_slice(),
            layout.compact.marker.as_deref(),
        )
    };
    // Reuse the glyph clip from the composer. No full-canvas mask or
    // temporary RGBA layer is needed for a single rectangular text lane.
    let clip = Clip::from_f32(text_x - 2., bar_y, limit + 4., bar_h);
    for (i, text) in lines.iter().enumerate() {
        let y = bar_y
            + if bar_h < 46. {
                21.
            } else {
                (i + 1) as f32 * APPROVAL_ROW_H
            };
        let mut draw = |x, text: &str, color, alpha| {
            label_kind_clipped(
                p,
                f,
                text,
                (x, y),
                FONT_SMALL,
                crate::font::FaceKind::Regular,
                &paint(color, alpha),
                clip,
            );
        };
        if i + 1 == lines.len()
            && let Some(m) = marker
        {
            if let Some(prefix) = text.strip_suffix(m) {
                draw(text_x, prefix, s.ink, eff_a * 0.9);
                let suffix_x = text_x + text_width(f, prefix, FONT_SMALL);
                label_kind_clipped(
                    p,
                    f,
                    m,
                    (suffix_x, y),
                    FONT_SMALL,
                    crate::font::FaceKind::Regular,
                    &paint(s.warning(), eff_a),
                    clip,
                );
            } else {
                draw(text_x, text, s.warning(), eff_a);
            }
        } else {
            draw(text_x, text, s.ink, eff_a * 0.9);
        }
    }
    let interactive = k > 0.5;
    if interactive && b.approval_pages > 0 {
        b.approval_text_rect = Some((text_x - 4., bar_y + 2., limit + 8., bar_h - 4.));
    }
    if b.approval_pages > 0 && ui.hover == Hit::ApprovalDetail {
        fill(
            p,
            &round(text_x - 4., bar_y + 3., limit + 8., bar_h - 6., RADIUS_MD),
            &paint(s.ink, eff_a * 0.055),
        );
    }
    let deny_path = round(deny_x, btn_y, deny_w, btn_h, RADIUS_MD);
    fill(
        p,
        &deny_path,
        &paint(
            s.ink,
            eff_a * Feedback::for_hit(ui, Hit::Deny).alpha(ALPHA_HOVER, 0.14, 0.20),
        ),
    );
    let (deny_label, deny_w_text) = fitted(f, "Deny", FONT_SMALL, deny_w - 10.);
    label(
        p,
        f,
        &deny_label,
        deny_x + (deny_w - deny_w_text) / 2.,
        btn_y + 16.5,
        FONT_SMALL,
        &paint(s.ink, eff_a * 0.86),
    );
    if let Some(always) = actions.always {
        let always_x = x + always;
        let always_path = round(always_x, btn_y, always_w, btn_h, RADIUS_MD);
        let pill_bg = mix(s.surface, s.ink, 0.085);
        let (always_bg, always_tint) = if Feedback::for_hit(ui, Hit::ApproveAlways).down {
            (mix(pill_bg, s.blue, 0.28), paint(s.blue, eff_a * 0.28))
        } else if ui.hover == Hit::ApproveAlways {
            (
                mix(pill_bg, s.blue, ALPHA_PRESSED),
                paint(s.blue, eff_a * ALPHA_PRESSED),
            )
        } else {
            (
                mix(pill_bg, s.ink, ALPHA_HOVER),
                paint(s.ink, eff_a * ALPHA_HOVER),
            )
        };
        fill(p, &always_path, &always_tint);
        let always_fg = crate::ui::ensure_contrast(s.blue, always_bg, s.ink, 4.5);
        let (always_label, always_w_text) = fitted(f, "Always allow", FONT_SMALL, always_w - 10.);
        label(
            p,
            f,
            &always_label,
            always_x + (always_w - always_w_text) / 2.,
            btn_y + 16.5,
            FONT_SMALL,
            &paint(always_fg, eff_a),
        );
        if interactive {
            b.approve_always_rect = Some((always_x, btn_y, always_w, btn_h));
        }
    }
    let Feedback {
        hot: allow_hot,
        down: allow_pressed,
    } = Feedback::for_hit(ui, Hit::Approve);
    let (allow_bg, allow_fg) =
        accent_button(s.blue, allow_hot, if allow_pressed { 0.24 } else { 0.14 });
    let allow_path = round(allow_x, btn_y, allow_w, btn_h, RADIUS_MD);
    fill(p, &allow_path, &paint(allow_bg, eff_a));
    let (allow_label, allow_w_text) = fitted(f, "Allow", FONT_SMALL, allow_w - 10.);
    label(
        p,
        f,
        &allow_label,
        allow_x + (allow_w - allow_w_text) / 2.,
        btn_y + 16.5,
        FONT_SMALL,
        &paint(allow_fg, eff_a),
    );
    if interactive {
        b.approve_rect = Some((allow_x, btn_y, allow_w, btn_h));
        b.deny_rect = Some((deny_x, btn_y, deny_w, btn_h));
    }
    let focus = match ui.approval_focus {
        Hit::ApprovalDetail if b.approval_pages > 0 => b.approval_text_rect,
        Hit::Approve => b.approve_rect,
        Hit::ApproveAlways => b.approve_always_rect,
        Hit::Deny => b.deny_rect,
        _ => None,
    };
    if let Some((x, y, w, h)) = focus {
        stroke(
            p,
            &round(x - 2., y - 2., w + 4., h + 4., RADIUS_LG),
            &paint(s.ink, eff_a),
            FOCUS_STROKE,
        );
    }
}
