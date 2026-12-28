use super::*;

impl Layout {
    pub(super) fn prepare(&mut self, f: &mut Font, d: &Draft) -> usize {
        if self.stops_text == d.text && !self.stops_base.is_empty() {
            return self.stops_rows;
        }
        self.stops_text.clone_from(&d.text);
        self.stops_base.clear();
        let mut row = 0;
        let mut x = 0.;
        for (i, ch) in d.text.char_indices() {
            let w = f.advance(ch) * 16. / f.em;
            if ch != '\n' && x + w > 424. {
                row += 1;
                x = 0.;
            }
            self.stops_base.push((i, x, row as f32 * ROW));
            if ch == '\n' {
                row += 1;
                x = 0.;
            } else {
                x += w
            }
        }
        self.stops_base.push((d.text.len(), x, row as f32 * ROW));
        self.stops_rows = (row + 1).min(3);
        self.stops_rows
    }
    pub(super) fn draft(
        &mut self,
        p: &mut Pixmap,
        f: &mut Font,
        ui: &Ui,
        b: Bounds,
        a: f32,
        e: f32,
    ) {
        let d = &ui.draft;
        let s = &ui.style;
        let open = e > 0.55;
        let cy = TOP + b.h - 12. - b.field_h + 22.;
        let alpha = a * if open {
            ((e - 0.55) / 0.33).min(1.)
        } else {
            (1. - e * 3.).max(0.)
        };
        let (x, y, limit, lines) = if open {
            let well = round(b.x + 12., cy - 22., b.w - 24., b.field_h, 22.);
            fill(p, &well, &paint(s.ink, alpha * 0.055));
            stroke(p, &well, &paint(s.ink, alpha * 0.065), 1.);
            widgets::capture_button(p, ui, b, cy, alpha);
            widgets::send(p, ui, b, alpha);
            (b.x + 56., cy, b.w - 122., ((b.field_h - 44.) / ROW).round())
        } else {
            (b.x + 57., TOP + 30., b.w - 148., 0.)
        };
        let (_, cx, caret) = self
            .stops_base
            .iter()
            .copied()
            .find(|s| s.0 == d.cursor)
            .or_else(|| self.stops_base.last().copied())
            .unwrap_or((0, 0., 0.));
        let lookahead = 16_f32.min(limit * 0.25);
        let dx = x - (cx - (limit - lookahead)).max(0.);
        let dy = y - (caret - lines * ROW).max(0.);
        self.stops.clear();
        self.stops.extend(
            self.stops_base
                .iter()
                .map(|&(i, px, py)| (i, px + dx, py + dy)),
        );
        if alpha <= f32::EPSILON {
            return;
        }
        let ink_a = (alpha * 255.) as u32;
        let selection = paint(s.blue, alpha * 0.28);
        let scale = 16. / f.em;
        for ((i, ch), &(_, px, py)) in d.text.char_indices().zip(&self.stops) {
            if py < y - 0.01 || py > y + lines * ROW + 0.01 || ch == '\n' || px < x {
                continue;
            }
            let adv = f.advance(ch) * scale;
            if px + adv > x + limit {
                continue;
            }
            if d.range().contains(&i) {
                rect(p, px, py - 10., adv, 21., &selection)
            }
            let mut ix = px.floor() as i32;
            let mut sub = ((px - ix as f32) * 4.).round() as u8;
            if sub == 4 {
                ix += 1;
                sub = 0;
            }
            let bm = f.bitmap(ch, 16., sub, FaceKind::Regular);
            if bm.w > 0 {
                blit_glyph(p, bm, ix, (py + 6.).round() as i32, s.ink, ink_a);
            }
        }
        if d.text.is_empty() {
            let placeholder = if ui.retry() {
                "Enter to review failed question…"
            } else if ui.chat.waiting {
                "Draft a follow-up…"
            } else if ui.carried {
                "New chat · context carried over"
            } else if !ui.chat.answer.is_empty() {
                "Ask a follow-up…"
            } else {
                "Ask anything…"
            };
            label(
                p,
                f,
                placeholder,
                x + 6.,
                y + 5.5,
                16.,
                &paint(
                    s.ink,
                    alpha
                        * if s.contrast {
                            0.85
                        } else if s.material.is_some() {
                            0.72
                        } else {
                            0.42
                        },
                ),
            );
        }
        if d.range().is_empty() && ui.caret_on {
            rect(
                p,
                (dx + cx).round(),
                dy + caret - 9.5,
                1.6,
                19.5,
                &paint(
                    if s.material.is_some() {
                        s.blue
                    } else {
                        [82, 165, 255]
                    },
                    alpha,
                ),
            )
        }
    }
}
