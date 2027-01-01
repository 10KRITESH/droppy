use super::*;

pub(super) fn selection_controls(p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
    if a <= 0. || b.w < 300. {
        return;
    }
    let s = &ui.style;
    let field_top = TOP + b.h - PANEL_INSET - b.field_h - b.approval_h;
    if let Some(quote) = &ui.quote {
        let left = b.x + 14.;
        let y = field_top
            - 10.
            - CHIP_H
            - if ui.attachment.visible() {
                ATTACHMENT_SLOT
            } else {
                0.
            };
        if y >= TOP + 58. {
            let w = b.w - 28.;
            let chip = round(left, y, w, CHIP_H, RADIUS_MD);
            fill(p, &chip, &paint(s.blue, a * ALPHA_WASH));
            let accent = paint(s.info(), a);
            fill(p, &round(left + SPACE_MD, y + 6., 2., 14., 1.), &accent);
            let (text, _) = fitted(f, &crate::ui::quote_preview(quote), FONT_SMALL, w - 52.);
            label(
                p,
                f,
                &text,
                left + SPACE_XL,
                y + 17.5,
                FONT_SMALL,
                &paint(s.ink, a),
            );
            let x = left + w - CHIP_H / 2.;
            let cy = y + CHIP_H / 2.;
            let feedback = Feedback::for_hit(ui, Hit::ClearQuote);
            fill(
                p,
                &round(x - 10., cy - 10., 20., 20., 10.),
                &paint(s.ink, a * feedback.alpha(0., ALPHA_WASH, ALPHA_PRESSED)),
            );
            for sign in [-1., 1.] {
                line(
                    p,
                    &[(x - 3.4, cy - 3.4 * sign), (x + 3.4, cy + 3.4 * sign)],
                    ICON_FINE,
                    &paint(s.ink, a * feedback.alpha(ALPHA_DIM, 1., 1.)),
                );
            }
            b.quote_clear = Some((left + w - CHIP_H, y, CHIP_H, CHIP_H));
        }
    }
    let Some((px, py)) = ui.selection_menu else {
        return;
    };
    let top = TOP + 60.;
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
        let (_, width) = fitted_weight(f, text, FONT_SMALL, Weight::Bold, w / 2.);
        label_weight(
            p,
            f,
            text,
            ((left + w / 4. - width / 2.).round(), y + 19.5),
            FONT_SMALL,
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
