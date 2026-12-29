use super::tokens::{ALPHA_HAIRLINE, DRAFT_ROW_H, FONT_COMPOSER};
use super::*;

// Keep the same text bounds for wrapping, cursor positions, and glyph clipping.
// The camera and send controls reserve 56 and 66 px on their respective sides.
fn expanded_text_width(panel_width: f32) -> f32 {
    panel_width - 56. - 66.
}

// Split at header fade-in (0.44) so the collapsed pill disappears as the
// header arrives and the expanded composer fades in continuously to 0.88.
const DRAFT_HANDOFF: f32 = 0.45;

fn draft_state(e: f32) -> (bool, f32) {
    let open = e > DRAFT_HANDOFF;
    let alpha = if open {
        ((e - DRAFT_HANDOFF) / (0.88 - DRAFT_HANDOFF)).clamp(0., 1.)
    } else {
        ((DRAFT_HANDOFF - e) / DRAFT_HANDOFF).clamp(0., 1.)
    };
    (open, alpha)
}

pub(super) fn draw_well(p: &mut Pixmap, b: Bounds, s: &Style, alpha: f32) {
    let well = round(
        b.x + 12.,
        TOP + b.h - 12. - b.field_h,
        b.w - 24.,
        b.field_h,
        22.,
    );
    fill(p, &well, &paint(s.ink, alpha * 0.055));
    stroke(p, &well, &paint(s.ink, alpha * ALPHA_HAIRLINE), 1.);
}

// The caret is the last layer. Save the pixels beneath it so a blink
// doesn't have to redraw the shell, transcript, buttons or draft text.
pub(super) struct Caret {
    x: usize,
    y: f32,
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
        for (i, row) in caret.background.iter().enumerate() {
            let at = (y + i) * WIDTH as usize + caret.x;
            canvas.pixels_mut()[at..at + 2].copy_from_slice(row);
        }
        if visible {
            rect(
                canvas,
                caret.x as f32,
                caret.y,
                1.6,
                19.5,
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

impl Layout {
    pub(super) fn prepare(&mut self, f: &mut Font, d: &Draft, panel_width: f32) -> usize {
        let width = expanded_text_width(panel_width) - 2.; // leave room for the caret
        if self.stops_width == width && self.stops_text == d.text && !self.stops_base.is_empty() {
            return self.stops_rows;
        }
        self.stops_width = width;
        self.stops_text.clone_from(&d.text);
        self.stops_base.clear();
        let mut row = 0;
        let mut x = 0.;
        for (i, ch) in d.text.char_indices() {
            let w = f.advance(ch) * FONT_COMPOSER / f.em;
            if ch != '\n' && x + w > width {
                row += 1;
                x = 0.;
            }
            self.stops_base.push((i, x, row as f32 * DRAFT_ROW_H));
            if ch == '\n' {
                row += 1;
                x = 0.;
            } else {
                x += w
            }
        }
        self.stops_base
            .push((d.text.len(), x, row as f32 * DRAFT_ROW_H));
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
        let (open, fade) = draft_state(e);
        let cy = TOP + b.h - 12. - b.field_h + 22.;
        let alpha = a * fade;
        let (x, y, limit, lines) = if open {
            if !self
                .shell_cache
                .as_ref()
                .is_some_and(shell::ShellCache::includes_well)
            {
                draw_well(p, b, s, alpha);
            }
            widgets::capture_button(p, ui, b, cy, alpha);
            widgets::send(p, ui, b, alpha);
            (
                b.x + 56.,
                cy,
                expanded_text_width(b.w),
                ((b.field_h - 44.) / DRAFT_ROW_H).round(),
            )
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
        let dx = if open {
            x
        } else {
            let lookahead = 16_f32.min(limit * 0.25);
            x - (cx - (limit - lookahead)).max(0.)
        };
        let dy = y - (caret - lines * DRAFT_ROW_H).max(0.);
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
        let scale = FONT_COMPOSER / f.em;
        for ((i, ch), &(_, px, py)) in d.text.char_indices().zip(&self.stops) {
            if py < y - 0.01 || py > y + lines * DRAFT_ROW_H + 0.01 || ch == '\n' || px < x {
                continue;
            }
            let adv = f.advance(ch) * scale;
            if px + adv > x + limit {
                continue;
            }
            if d.range().contains(&i) {
                rect(p, px, py - 10., adv, 21., &selection)
            }
            let (ix, sub) = subpixel_x(px);
            let bm = f.bitmap(ch, FONT_COMPOSER, sub, FaceKind::Regular);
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
                x,
                y + 5.5,
                FONT_COMPOSER,
                &paint(
                    s.ink,
                    alpha
                        * if s.contrast {
                            0.85
                        } else if s.material.is_some() {
                            0.72
                        } else {
                            0.58
                        },
                ),
            );
        }
        if d.range().is_empty() {
            let x = (dx + cx).round();
            let y = dy + caret - 9.5;
            let ink = s.blue;
            if x >= 0. && x + 2. <= WIDTH as f32 && y >= 0. && y + 21. <= HEIGHT as f32 {
                let x = x as usize;
                let background = std::array::from_fn(|i| {
                    let at = (y.floor() as usize + i) * WIDTH as usize + x;
                    [p.pixels()[at], p.pixels()[at + 1]]
                });
                self.caret = Some(Caret {
                    x,
                    y,
                    ink,
                    alpha,
                    background,
                });
            }
            if ui.caret_visible() {
                rect(p, x, y, 1.6, 19.5, &paint(ink, alpha));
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
                layout.draft(&mut p, &mut f, &ui, b, 1., e);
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
                layout.draft(&mut p, &mut f, &ui, b, 1., e);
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
