use super::{fill, fitted, label, line, mix, paint, rect, round, stroke};
use crate::{
    font::Font,
    ui::{Bounds, Hit, TOP, Ui},
};
use tiny_skia::{PathBuilder, Pixmap};

pub struct HeaderCache {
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
    let t = TOP + 87.;
    let dim = paint(s.ink, a * 0.62);
    let ink = paint(s.ink, a);
    let accent = paint(s.blue, a);
    rect(p, left, TOP + 56., b.w - 32., 1., &paint(s.ink, a * 0.10));
    label(p, f, "Model", left + 9., t - 10., -12.5, &dim);
    label(p, f, "Reasoning", x + 343., t - 10., -12.5, &dim);
    label(
        p,
        f,
        if ui.refreshing {
            "Refreshing…"
        } else {
            "Refresh"
        },
        if ui.refreshing {
            right - 76.
        } else {
            right - 52.
        },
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
        x + 325.,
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
                &round(left, y, 298., 34., 10.),
                &paint(
                    if selected { s.blue } else { s.ink },
                    a * if selected { 0.16 } else { 0.075 },
                ),
            );
        }
        let name = fitted(f, &g[0].family, 14.5, 238.).0;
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
                    (x + 294., y + 13.),
                    (x + 298., y + 17.),
                    (x + 294., y + 21.),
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
            x + 318.,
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
                &round(x + 336., y, 168., 34., 10.),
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
            x + 346.,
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

pub fn header(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: Bounds,
    a: f32,
    e: f32,
    cache: &mut Option<HeaderCache>,
) {
    let s = &ui.style;
    let cy = TOP + 30.;
    let right = b.x + b.w;
    let t = a * ((e - 0.44) / 0.56).clamp(0., 1.) * ((b.w - 430.) / 70.).clamp(0., 1.);
    if t > 0. {
        let m = &ui.picker.active;
        let x = b.x + 56.;
        if let Some((message, _)) = ui.notice {
            let (text, _) = fitted(f, message, 13., 234.);
            label(p, f, &text, x, cy + 4., 13., &paint(s.blue, t));
        } else if let Some(url) = &ui.hovered_url {
            let (text, _) = fitted(f, url, 12.5, 234.);
            label(p, f, &text, x, cy + 4., 12.5, &paint(s.blue, t * 0.9));
        } else {
            let hc = match cache.as_mut() {
                Some(c) if c.id == m.id && c.family == m.family && c.effort == m.effort => c,
                _ => {
                    let (name, name_w) = fitted(
                        f,
                        m.title(),
                        -15.5,
                        if m.effort.is_empty() { 178. } else { 136. },
                    );
                    let effort_src = if m.effort.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", m.effort)
                    };
                    let (effort_label, effort_w) = fitted(f, &effort_src, 14., 62.);
                    *cache = Some(HeaderCache {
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
        }
        let badge_w = b.badge_width();
        let badge_x = right - 92. - badge_w;
        let pill = round(badge_x - 8., cy - 13., badge_w + 6., 26., 10.);
        if ui.hover == Hit::AutoApprove && ui.approval_available() {
            fill(p, &pill, &paint(s.ink, t * 0.085));
        } else if ui.auto_approve {
            stroke(p, &pill, &paint([255, 194, 113], t * 0.28), 1.);
        }
        if ui.auto_approve {
            let auto = paint([255, 194, 113], t * 0.95);
            let mut bolt = PathBuilder::new();
            bolt.move_to(badge_x + 7., cy - 7.);
            bolt.line_to(badge_x, cy + 1.);
            bolt.line_to(badge_x + 4., cy + 1.);
            bolt.line_to(badge_x + 2., cy + 7.);
            bolt.line_to(badge_x + 10., cy - 2.);
            bolt.line_to(badge_x + 6., cy - 2.);
            bolt.close();
            if let Some(path) = bolt.finish() {
                fill(p, &path, &auto);
            }
            label(p, f, "Auto-approve", badge_x + 15., cy + 4., 12.5, &auto);
        } else {
            let safe = paint(s.ink, t * 0.50);
            let mut shield = PathBuilder::new();
            let sx = badge_x + 4.;
            shield.move_to(sx + 5., cy - 6.5);
            shield.line_to(sx + 10., cy - 4.5);
            shield.line_to(sx + 9.5, cy + 1.5);
            shield.line_to(sx + 5., cy + 6.5);
            shield.line_to(sx + 0.5, cy + 1.5);
            shield.line_to(sx, cy - 4.5);
            shield.close();
            if let Some(path) = shield.finish() {
                stroke(p, &path, &safe, 1.3);
            }
            label(p, f, "Safe mode", sx + 16., cy + 4., 12.5, &safe);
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

pub fn approval(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
    let Some(req) = ui.chat.approval.as_ref() else {
        return;
    };
    if a <= 0. {
        return;
    }
    let s = &ui.style;
    let field_top = TOP + b.h - 12. - b.field_h;
    let bar_y = field_top - 8. - 34.;
    let x = b.x + 12.;
    let w = b.w - 24.;
    if w < 200. {
        return;
    }
    let pill = round(x, bar_y, w, 34., 12.);
    fill(p, &pill, &paint(mix(s.surface, s.ink, 0.085), a));
    stroke(p, &pill, &paint([255, 194, 113], a * 0.30), 1.);
    let allow_w = 58.;
    let deny_w = 54.;
    let btn_h = 24.;
    let btn_y = bar_y + 5.;
    let allow_x = x + w - 8. - allow_w;
    let deny_x = allow_x - 6. - deny_w;
    let text_x = x + 12.;
    let limit = (deny_x - 10. - text_x).max(40.);
    let line = if req.detail.is_empty() {
        req.title.clone()
    } else {
        format!("{} · {}", req.title, req.detail)
    };
    let (short, _) = fitted(f, &line, 12.5, limit);
    label(
        p,
        f,
        &short,
        text_x,
        bar_y + 21.,
        12.5,
        &paint(s.ink, a * 0.9),
    );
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
    let allow_path = round(allow_x, btn_y, allow_w, btn_h, 8.);
    fill(
        p,
        &allow_path,
        &paint(
            mix(
                [24, 134, 255],
                [255; 3],
                if ui.hover == Hit::Approve { 0.14 } else { 0. },
            ),
            a,
        ),
    );
    let (allow_label, allow_w_text) = fitted(f, "Allow", 12.5, allow_w - 10.);
    label(
        p,
        f,
        &allow_label,
        allow_x + (allow_w - allow_w_text) / 2.,
        btn_y + 16.5,
        12.5,
        &paint([255; 3], a),
    );
    b.approve_rect = Some((allow_x, btn_y, allow_w, btn_h));
    b.deny_rect = Some((deny_x, btn_y, deny_w, btn_h));
}

pub fn send(p: &mut Pixmap, ui: &Ui, b: Bounds, a: f32) {
    let x = b.x + b.w - 34.;
    let y = TOP + b.h - 34.;
    let active = !ui.draft.text.trim().is_empty() || ui.chat.waiting || ui.retry();
    let hot = ui.hover == Hit::Send;
    let down = hot && ui.pressed == Hit::Send;
    let shade = if active {
        mix([24, 134, 255], [255; 3], if hot { 0.16 } else { 0. })
    } else {
        ui.style.ink
    };
    if let Some(circle) = PathBuilder::from_circle(x, y, if down { 14. } else { 16. }) {
        fill(
            p,
            &circle,
            &paint(shade, a * if active { 1. } else { 0.12 }),
        );
    }
    let ink = paint(
        if active { [255; 3] } else { ui.style.ink },
        a * if active { 1. } else { 0.55 },
    );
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

pub fn attachment_chip(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
    use crate::capture::{THUMB_H, THUMB_W};
    use crate::ui::{Attachment, HEIGHT, WIDTH};
    use tiny_skia::PremultipliedColorU8;

    b.chip_rect = None;
    if !ui.attachment.visible() || a <= 0. {
        return;
    }
    let chip_x = b.x + 14.;
    let chip_h = 26.;
    // Keep a clear 10px gap above the composer input well (and approval bar).
    let chip_y = TOP + b.h - 12. - b.field_h - b.approval_h - 10. - chip_h;
    let (chip_w, text, show_thumb) = match &ui.attachment {
        Attachment::None => return,
        Attachment::Ready(shot) => (
            if shot.window_label.is_some() {
                232.
            } else {
                112.
            },
            shot.window_label.as_deref().unwrap_or("Screen"),
            true,
        ),
        Attachment::SkippedPrivate => (176., "Skipped · private window", false),
        Attachment::Failed => (148., "Capture unavailable", false),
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
}
