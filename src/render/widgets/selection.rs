use super::*;

pub(super) fn selection_controls(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    now: Instant,
) {
    if a <= 0. || b.w < 300. {
        return;
    }
    let s = &ui.style;
    let field_top = TOP + b.h - PANEL_INSET - b.field_h - b.approval_h;
    if let Some(quote) = &ui.quote {
        // #22 Quoted text arrival: slide subtly up/in and fade via quote_spring.
        let k = if ui.style.speed <= 0. {
            1.
        } else if ui.motion.quote_spring.active(now) || ui.motion.quote_spring.to > 0.5 {
            ui.motion.quote_spring.clamped_at(now)
        } else {
            1.
        };
        let eff_a = a * k;
        let left = b.x + 14.;
        let y = field_top
            - 10.
            - CHIP_H
            - if ui.attachment.visible() {
                ATTACHMENT_SLOT
            } else {
                0.
            };
        if eff_a > 0.01 && y >= TOP + crate::render::tokens::HEADER_H + 2. {
            let draw_y = y + (1. - k) * 10.;
            let w = b.w - 28.;
            let chip = round(left, draw_y, w, CHIP_H, RADIUS_MD);
            fill(p, &chip, &paint(s.blue, eff_a * ALPHA_WASH));
            let accent = paint(s.info(), eff_a);
            fill(
                p,
                &round(left + SPACE_MD, draw_y + 6., 2., 14., 1.),
                &accent,
            );
            let (text, _) = fitted(f, &crate::ui::quote_preview(quote), FONT_SMALL, w - 52.);
            label(
                p,
                f,
                &text,
                left + SPACE_XL,
                draw_y + 17.5,
                FONT_SMALL,
                &paint(s.ink, eff_a),
            );
            let x = left + w - CHIP_H / 2.;
            let cy = draw_y + CHIP_H / 2.;
            let feedback = Feedback::for_hit(ui, Hit::ClearQuote);
            fill(
                p,
                &round(x - 10., cy - 10., 20., 20., 10.),
                &paint(s.ink, eff_a * feedback.alpha(0., ALPHA_WASH, ALPHA_PRESSED)),
            );
            for sign in [-1., 1.] {
                line(
                    p,
                    &[(x - 3.4, cy - 3.4 * sign), (x + 3.4, cy + 3.4 * sign)],
                    ICON_FINE,
                    &paint(s.ink, eff_a * feedback.alpha(ALPHA_DIM, 1., 1.)),
                );
            }
            if k > 0.8 {
                b.quote_clear = Some((left + w - CHIP_H, y, CHIP_H, CHIP_H));
            }
        }
    } else if ui.motion.quote_exiting && ui.style.speed > 0. {
        // #23 Quote removal: blank folding accent-edged pill (zero quote text retained, no hit target).
        let k = ui.motion.quote_spring.clamped_at(now);
        let y = field_top
            - 10.
            - CHIP_H
            - if ui.attachment.visible() {
                ATTACHMENT_SLOT
            } else {
                0.
            };
        if k > 0.02 && y >= TOP + crate::render::tokens::HEADER_H + 2. {
            let left = b.x + 14.;
            let w = b.w - 28.;
            let h = (CHIP_H * k).max(2.);
            let gy = y + (CHIP_H - h) * 0.5;
            let ga = a * k;
            let chip = round(left, gy, w, h, RADIUS_MD.min(h / 2.));
            fill(p, &chip, &paint(s.blue, ga * ALPHA_WASH));
            let bar_h = (14. * k).max(2.);
            fill(
                p,
                &round(left + SPACE_MD, gy + (h - bar_h) * 0.5, 2., bar_h, 1.),
                &paint(s.info(), ga),
            );
        }
    }
}
pub(in crate::render) fn selection_popup(
    p: &mut Pixmap,
    f: &mut Font,
    ui: &Ui,
    b: &mut Bounds,
    a: f32,
    progress: f32,
) {
    let Some((px, py)) = ui.selection_menu else {
        return;
    };
    if a <= 0. || b.w < 300. {
        return;
    }
    let s = &ui.style;
    let field_top = TOP + b.h - PANEL_INSET - b.field_h - b.approval_h;
    let top = TOP + HEADER_H + 4.;
    let bottom = field_top - b.chip_h - SPACE_SM;
    let h = CHIP_H + SPACE_SM;
    let w = 108.;
    if bottom - top < h || ui.chat.approval.is_some() {
        return;
    }
    let x = (px - w / 2.)
        .clamp(b.x + PANEL_INSET, b.x + b.w - PANEL_INSET - w)
        .round();
    let y = if py - top >= h + 14. {
        py - h - 14.
    } else {
        py + 14.
    }
    .clamp(top, bottom - h)
    .round();
    // Draw and hit-test the same rectangle, with the pivot nearest the release point.
    let scale = 0.84 + 0.16 * progress;
    let x = x + (px - x).clamp(0., w) * (1. - scale);
    let y = y + (py - y).clamp(0., h) * (1. - scale);
    let (w, h) = (w * scale, h * scale);
    let a = a * (0.45 + 0.55 * progress);
    let bg = round(x, y, w, h, RADIUS_LG);
    fill(
        p,
        &round(x, y + 2., w, h, RADIUS_LG),
        &paint([0; 3], a * 0.22),
    );
    fill(p, &bg, &paint(mix(s.surface, s.ink, 0.07), a));
    stroke(p, &bg, &paint(s.ink, a * 0.24), RULE);
    for (action, text, left, color) in [
        (Hit::AskSelection, "Ask", x, s.info()),
        (Hit::CopySelection, "Copy", x + w / 2., s.ink),
    ] {
        let feedback = Feedback::for_hit(ui, action);
        let alpha = feedback.alpha(0., ALPHA_WASH, ALPHA_PRESSED);
        fill(
            p,
            &round(left + 2., y + 2., w / 2. - 4., h - 4., RADIUS_MD),
            &paint(color, alpha * a),
        );
        let (_, width) = fitted_weight(f, text, FONT_SMALL * scale, Weight::Bold, w / 2.);
        label_weight(
            p,
            f,
            text,
            ((left + w / 4. - width / 2.).round(), y + 19.5 * scale),
            FONT_SMALL * scale,
            Weight::Bold,
            &paint(color, a),
        );
    }
    line(
        p,
        &[(x + w / 2., y + 8.), (x + w / 2., y + h - 8.)],
        RULE,
        &paint(s.ink, a * 0.18),
    );
    b.selection_bar = Some((x, y, w, h));
}
