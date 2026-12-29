use super::{accent_button, text_width};
use crate::{
    font::Font,
    render::{
        fill, fitted, label, mix, paint, round, stroke,
        tokens::{
            ALPHA_HOVER, ALPHA_PRESSED, APPROVAL_BAR_MIN_W_ALWAYS, APPROVAL_ROW_H, FONT_BADGE,
            FONT_SMALL, RADIUS_BAR, RADIUS_LG, RADIUS_MD,
        },
    },
    ui::{Approval, Bounds, Hit, Style, TOP, Ui},
};
use tiny_skia::Pixmap;

const APPROVAL_ALLOW_W: f32 = 58.;
const APPROVAL_ALWAYS_W: f32 = 96.;
const APPROVAL_DENY_W: f32 = 54.;

pub(super) const COMPACT_APPROVAL_LINES: usize = 2;
// Leave the sixth row for page position and any upstream truncation warning.
pub(super) const EXPANDED_APPROVAL_LINES: usize = 5;

pub(super) fn approval_text_limit(bar_w: f32) -> f32 {
    let w = bar_w - 24.;
    let show_always = w >= APPROVAL_BAR_MIN_W_ALWAYS;
    let allow_x = w - 8. - APPROVAL_ALLOW_W;
    let always_x = allow_x - 6. - APPROVAL_ALWAYS_W;
    let deny_x = if show_always {
        always_x - 6. - APPROVAL_DENY_W
    } else {
        allow_x - 6. - APPROVAL_DENY_W
    };
    (deny_x - 10. - 12.).max(40.)
}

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
    let scale = size / f.em;
    let prefix_limit = (limit - suffix_w - sep_w).max(0.);
    let mut prefix = String::new();
    let mut used = 0.;
    for c in text.chars() {
        let w = f.advance(c) * scale;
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
    let scale = size / f.em;
    let mut used = 0.;
    let mut fit_end = 0;
    let mut last_space = None;
    for (i, c) in text.char_indices() {
        let w = f.advance(c) * scale;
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
    let raw_marker = truncation_marker(req.truncated_chars);
    let marker = if text_width(f, &raw_marker, FONT_SMALL) <= limit * 0.65 {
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
                let (line, next) = take_line(f, rest, FONT_SMALL, limit);
                review.push(line.trim_end().to_owned());
                rest = next.trim_start();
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

fn draw_approval_line(
    p: &mut Pixmap,
    f: &mut Font,
    text: &str,
    marker: Option<&str>,
    pos: (f32, f32),
    a: f32,
    style: &Style,
) {
    let (x, y) = pos;
    let ink_rgb = style.ink;
    if let Some(m) = marker {
        if let Some(prefix) = text.strip_suffix(m) {
            label(p, f, prefix, x, y, FONT_SMALL, &paint(ink_rgb, a * 0.9));
            let px = x + text_width(f, prefix, FONT_SMALL);
            label(
                p,
                f,
                m,
                px,
                y,
                FONT_SMALL,
                &paint(style.warning(), a * 0.95),
            );
        } else {
            label(
                p,
                f,
                text,
                x,
                y,
                FONT_SMALL,
                &paint(style.warning(), a * 0.95),
            );
        }
    } else {
        label(p, f, text, x, y, FONT_SMALL, &paint(ink_rgb, a * 0.9));
    }
}

pub fn approval(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    layout: &ApprovalLayout,
) {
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
    let pill = round(x, bar_y, w, bar_h, RADIUS_BAR);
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
    let content_h = if reviewing {
        bar_h - APPROVAL_ROW_H
    } else {
        bar_h
    };
    let btn_y = bar_y + (content_h - btn_h) / 2.;
    let show_always = w >= APPROVAL_BAR_MIN_W_ALWAYS;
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
            &paint(s.warning(), a),
        );
        (&layout.review[start..end], None)
    } else {
        (
            layout.compact.lines.as_slice(),
            layout.compact.marker.as_deref(),
        )
    };
    for (i, text) in lines.iter().enumerate() {
        let line_marker = (i + 1 == lines.len()).then_some(marker).flatten();
        let baseline = if bar_h < 46. {
            21.
        } else {
            APPROVAL_ROW_H + i as f32 * APPROVAL_ROW_H
        };
        draw_approval_line(p, f, text, line_marker, (text_x, bar_y + baseline), a, s);
    }
    b.approval_text_rect = Some((text_x - 4., bar_y + 2., limit + 8., bar_h - 4.));
    if b.approval_pages > 0 && ui.hover == Hit::ApprovalDetail {
        fill(
            p,
            &round(text_x - 4., bar_y + 3., limit + 8., bar_h - 6., RADIUS_MD),
            &paint(s.ink, a * 0.055),
        );
    }
    let deny_path = round(deny_x, btn_y, deny_w, btn_h, RADIUS_MD);
    fill(
        p,
        &deny_path,
        &paint(
            s.ink,
            a * if ui.pressed == Hit::Deny {
                0.20
            } else if ui.hover == Hit::Deny {
                0.14
            } else {
                ALPHA_HOVER
            },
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
        &paint(s.ink, a * 0.86),
    );
    if show_always {
        let always_path = round(always_x, btn_y, always_w, btn_h, RADIUS_MD);
        let pill_bg = mix(s.surface, s.ink, 0.085);
        let (always_bg, always_tint) = if ui.pressed == Hit::ApproveAlways {
            (mix(pill_bg, s.blue, 0.28), paint(s.blue, a * 0.28))
        } else if ui.hover == Hit::ApproveAlways {
            (
                mix(pill_bg, s.blue, ALPHA_PRESSED),
                paint(s.blue, a * ALPHA_PRESSED),
            )
        } else {
            (
                mix(pill_bg, s.ink, ALPHA_HOVER),
                paint(s.ink, a * ALPHA_HOVER),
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
            &paint(always_fg, a * 0.95),
        );
        b.approve_always_rect = Some((always_x, btn_y, always_w, btn_h));
    }
    let (allow_bg, allow_fg) = accent_button(s.blue, ui.hover == Hit::Approve, 0.14);
    let allow_path = round(allow_x, btn_y, allow_w, btn_h, RADIUS_MD);
    fill(p, &allow_path, &paint(allow_bg, a));
    let (allow_label, allow_w_text) = fitted(f, "Allow", FONT_SMALL, allow_w - 10.);
    label(
        p,
        f,
        &allow_label,
        allow_x + (allow_w - allow_w_text) / 2.,
        btn_y + 16.5,
        FONT_SMALL,
        &paint(allow_fg, a),
    );
    b.approve_rect = Some((allow_x, btn_y, allow_w, btn_h));
    b.deny_rect = Some((deny_x, btn_y, deny_w, btn_h));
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
            &paint(s.ink, a),
            1.5,
        );
    }
}
