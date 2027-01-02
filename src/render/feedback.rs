//! Transient overlays live outside the transcript cache so a fading thumb
//! or a delayed tooltip never forces text rasterization.
use super::{fill, fitted, label, mix, paint, round, scaled_row_h, stroke, tokens::*, widgets};
use crate::{
    font::Font,
    motion::Ease,
    ui::{Bounds, Hit, NOTICE_DURATION, TOP, Ui},
};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;

#[derive(Default)]
pub(super) struct Motion {
    pub active: bool,
    pub next: Option<Instant>,
    selection: Option<((f32, f32), Instant)>,
    scale_progress: f32,
    hover_since: Option<Instant>,
    tooltip: f32,
    scroll: Option<(f32, Instant)>,
}

fn span(ms: f32, speed: f32) -> Duration {
    Duration::from_secs_f64(f64::from(ms * speed) / 1000.)
}
fn progress(now: Instant, start: Instant, duration: Duration) -> f32 {
    if duration.is_zero() {
        return 1.;
    }
    Ease::OutCubic.apply(
        (now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32()).min(1.),
    )
}

pub(super) fn notice(now: Instant, until: Instant, speed: f32) -> (f32, f32) {
    if speed <= 0. {
        return (1., 0.);
    }
    let enter = progress(now, until - NOTICE_DURATION, span(170., speed));
    let exit = progress(until, now, span(210., speed));
    (enter * exit, ((exit - enter) * 5.).round())
}

impl Motion {
    fn wake(&mut self, deadline: Instant) {
        self.next = Some(self.next.map_or(deadline, |at| at.min(deadline)));
    }
    pub fn update(&mut self, ui: &Ui, now: Instant) {
        self.next = None;
        self.active = false;
        let speed = ui.style.speed;
        if let Some((_, until)) = ui.notice
            && speed > 0.
            && now < until
        {
            let fade_at = until - span(210., speed);
            if now < until - NOTICE_DURATION + span(170., speed) || now >= fade_at {
                self.active = true;
            } else {
                self.wake(fade_at);
            }
        }
        let available = ui.expanded() && !ui.closing() && !ui.picker.open && !ui.quick_picker_open;
        if !available {
            self.scroll = None;
        }
        if available
            && ui.chat.approval.is_none()
            && let Some(point) = ui.selection_menu
        {
            let start = match self.selection {
                Some((prev, start)) if point == prev => start,
                _ => now,
            };
            self.selection = Some((point, start));
            self.scale_progress = progress(now, start, span(155., speed));
            self.active |= self.scale_progress < 1.;
        } else {
            self.selection = None;
        }
        self.tooltip = 0.;
        if available
            && (ui.hover == Hit::Capture || ui.keyboard_focus == Hit::Capture)
            && ui.pressed == Hit::None
            && ui.chat.approval.is_none()
            && ui.selection_menu.is_none()
            && ui.notice.is_none()
        {
            let start = *self.hover_since.get_or_insert(now) + Duration::from_millis(450);
            if now < start {
                self.wake(start);
            } else {
                self.tooltip = progress(now, start, span(150., speed));
                self.active |= self.tooltip < 1.;
            }
        } else {
            self.hover_since = None;
        }
    }

    pub fn overlay(&self, p: &mut Pixmap, f: &mut Font, ui: &Ui, b: &mut Bounds, a: f32) {
        if self.selection.is_some() {
            widgets::selection_popup(p, f, ui, b, a, self.scale_progress);
        }
        if self.tooltip <= 0. || a <= 0. || !b.composer_visible || b.w < 300. {
            return;
        }
        let s = &ui.style;
        let t = self.tooltip;
        let top = TOP + b.h - PANEL_INSET - b.field_h;
        let (x, y) = if top - b.chip_h >= TOP + 96. {
            (b.x + PANEL_INSET, top - b.chip_h - 33.)
        } else {
            (b.x + FIELD_LEFT, top + FIELD_RADIUS - 13.)
        };
        let y = y + ((1. - t) * 4.).round();
        let msg = if ui.provider_kind.supports_images() {
            "Capture screenshot"
        } else {
            "Images unavailable"
        };
        let (text, width) = fitted(f, msg, FONT_SMALL, b.w - FIELD_LEFT - FIELD_RIGHT - 20.);
        let bubble = round(x, y, width + 20., 26., RADIUS_MD);
        fill(p, &bubble, &paint(mix(s.surface, s.ink, 0.07), a * t));
        stroke(p, &bubble, &paint(s.ink, 0.2 * a * t), RULE);
        label(
            p,
            f,
            &text,
            x + 10.,
            y + 17.,
            FONT_SMALL,
            &paint(s.ink, a * t),
        );
    }

    fn thumb_alpha(&mut self, offset: f32, now: Instant, speed: f32) -> f32 {
        if speed <= 0. {
            self.scroll = None;
            return 1.;
        }
        let (prev, start) = self.scroll.get_or_insert((offset, now));
        if (*prev - offset).abs() >= 0.25 {
            *prev = offset;
            *start = now;
        }
        let fade_at = *start + Duration::from_millis(700);
        if now < fade_at {
            self.wake(fade_at);
            return 1.;
        }
        let t = progress(now, fade_at, span(280., speed));
        self.active |= t < 1.;
        1. - t
    }

    pub fn scrollbar(
        &mut self,
        p: &mut Pixmap,
        ui: &Ui,
        b: Bounds,
        a: f32,
        (total, anchor, scroll, smooth): (f32, f32, isize, Option<f32>),
        now: Instant,
    ) {
        let view = (b.h - b.field_h - b.chip_h - b.approval_h - super::tokens::TRANSCRIPT_RESERVED)
            .min(total);
        let overflow = (total - view).max(anchor);
        if overflow <= 0. || view < CODE_ROW_H {
            self.scroll = None;
            return;
        }
        let offset = smooth
            .unwrap_or(anchor.min(overflow) + scroll as f32 * scaled_row_h())
            .clamp(0., overflow);
        let alpha = self.thumb_alpha(offset, now, ui.style.speed);
        if alpha <= 0. {
            return;
        }
        let h = (view * view / (overflow + view)).max(14.);
        let y = TOP + super::tokens::TRANSCRIPT_TOP + offset / overflow * (view - h);
        let thumb = round(b.x + b.w - 12., y, SCROLLBAR_W, h, SCROLLBAR_W / 2.);
        fill(p, &thumb, &paint(ui.style.ink, 0.29 * a * alpha));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Style;

    #[test]
    fn hover_delay_cancels_and_selection_takes_priority() {
        let start = Instant::now();
        let mut ui = Ui::new(Style::test_default(), start);
        ui.style.speed = 1.;
        ui.set_expanded(start, true);
        ui.hover = Hit::Capture;
        let mut m = Motion::default();
        m.update(&ui, start);
        assert_eq!(m.next, Some(start + Duration::from_millis(450)));
        assert!(!m.active);
        m.update(&ui, start + Duration::from_millis(500));
        assert!(m.active && (0.0..1.0).contains(&m.tooltip));
        ui.selection_menu = Some((140., 100.));
        m.update(&ui, start + Duration::from_millis(550));
        assert_eq!(m.tooltip, 0.);
        assert_eq!(m.scale_progress, 0.);
        ui.style.speed = 0.;
        m.update(&ui, start + Duration::from_millis(570));
        assert_eq!(m.scale_progress, 1.);
        assert!(!m.active);
        ui.hover = Hit::None;
        ui.selection_menu = None;
        m.update(&ui, start + Duration::from_millis(580));
        assert!(m.next.is_none() && m.selection.is_none());
    }

    #[test]
    fn notice_holds_without_frames_then_dissolves() {
        let start = Instant::now();
        let until = start + NOTICE_DURATION;
        let mut ui = Ui::new(Style::test_default(), start);
        ui.style.speed = 1.;
        ui.notice = Some(("Test", until));
        let mut m = Motion::default();
        m.update(&ui, start);
        assert!(m.active);
        m.update(&ui, start + Duration::from_secs(1));
        assert!(!m.active);
        assert_eq!(m.next, Some(until - Duration::from_millis(210)));
        assert_eq!(notice(start, until, 1.), (0., 5.));
        assert_eq!(notice(until, until, 1.), (0., -5.));
        assert_eq!(notice(start, until, 0.), (1., 0.));
    }

    #[test]
    fn popup_hit_targets_follow_the_painted_scale() {
        let start = Instant::now();
        let mut ui = Ui::new(Style::test_default(), start);
        ui.style.speed = 1.;
        ui.set_expanded(start, true);
        let mut m = Motion::default();
        let data = crate::font::load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let mut p = Pixmap::new(crate::ui::WIDTH, crate::ui::HEIGHT).unwrap();
        let mut b = Bounds::with_panel_width(1., 1., 420.);
        b.h = 260.;
        ui.selection_menu = Some((b.x + 19., TOP + 160.));
        let mut last_width = 0.;
        for delay in [0, 50, 160] {
            m.update(&ui, start + Duration::from_millis(delay));
            b.selection_bar = None;
            m.overlay(&mut p, &mut f, &ui, &mut b, 1.);
            let (x, y, w, h) = b.selection_bar.unwrap();
            assert!(w > last_width);
            last_width = w;
            assert_eq!(b.hit(x + w * 0.25, y + h / 2.), Hit::AskSelection);
            assert_eq!(b.hit(x + w * 0.75, y + h / 2.), Hit::CopySelection);
        }
        assert!(!m.active);
    }

    #[test]
    fn scrolling_rearms_fading_thumb() {
        let mut m = Motion::default();
        let start = Instant::now();
        assert_eq!(m.thumb_alpha(0., start, 1.), 1.);
        let fade = m.next.unwrap();
        assert!(!m.active);
        let mid = fade + Duration::from_millis(130);
        assert!((0.0..1.0).contains(&m.thumb_alpha(0., mid, 1.)));
        assert!(m.active);
        assert_eq!(m.thumb_alpha(90., mid, 1.), 1.);
        let end = mid + Duration::from_secs(1);
        assert_eq!(m.thumb_alpha(90., end, 1.), 0.);
        assert_eq!(m.thumb_alpha(90., end, 0.), 1.);
    }
}
