//! Transient, layout-local picker feedback. Only paint positions move. The
//! keyboard index, persisted model and pointer hit boxes always belong to Ui.
use super::{Bounds, QUICK_VISIBLE, Ui};
use crate::motion::{Ease, Motion, Pulse, Sequence};
use std::time::Instant;

const REVEAL: Sequence = Sequence::new(14., 165., 80.);

#[derive(Default, PartialEq, Eq)]
enum Layer {
    #[default]
    Closed,
    Models,
    Prompts,
}

#[derive(Default)]
pub struct PickerMotion {
    layer: Layer,
    reveal: Pulse,
    reveal_ms: f32,
    selection: Option<Motion>,
    level: Option<Motion>,
    pub(super) row: f32,
    pub(super) focus: f32,
}

impl PickerMotion {
    pub fn update(&mut self, ui: &Ui, b: &Bounds, now: Instant) {
        let (layer, count, index, level) = if b.menu {
            let picker = &ui.picker;
            let levels = picker.groups.get(picker.family).map_or(0, Vec::len);
            (
                Layer::Models,
                picker
                    .groups
                    .len()
                    .max(levels)
                    .clamp(1, crate::models::VISIBLE),
                picker.family.saturating_sub(picker.first),
                picker.level.saturating_sub(picker.first_level()),
            )
        } else if b.quick_menu {
            (
                Layer::Prompts,
                ui.menu_rows().len().clamp(1, QUICK_VISIBLE),
                ui.quick_picker_idx
                    .min(ui.menu_rows().len().clamp(1, QUICK_VISIBLE) - 1),
                0,
            )
        } else {
            *self = Self::default();
            return;
        };
        let speed = ui.style.speed;
        let duration = REVEAL.total_ms(count);
        if self.layer != layer {
            self.layer = layer;
            self.reveal.trigger(now, duration, speed);
            self.selection = None;
            self.level = None;
        }
        if speed <= 0. {
            self.reveal.clear();
        }
        self.reveal_ms = self
            .reveal
            .progress(now)
            .map_or(f32::INFINITY, |t| t * duration);
        self.row = glide(&mut self.selection, index, now, speed);
        self.focus = glide(&mut self.level, level, now, speed);
    }

    pub fn active(&self, now: Instant) -> bool {
        self.reveal.active(now)
            || self.selection.is_some_and(|m| m.active(now))
            || self.level.is_some_and(|m| m.active(now))
    }

    pub(super) fn reveal(&self, rank: usize) -> f32 {
        REVEAL.at(rank, self.reveal_ms, Ease::OutCubic)
    }
}

fn glide(track: &mut Option<Motion>, index: usize, now: Instant, speed: f32) -> f32 {
    let target = index as f32;
    let m = track.get_or_insert_with(|| Motion::settled(now, target));
    if speed <= 0. {
        *m = Motion::settled(now, target);
    } else {
        m.go(now, target, 185. * speed);
    }
    m.at(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn glides_reverse_without_jumping_and_snap_with_reduced_motion() {
        let mut track = None;
        let start = Instant::now();
        let mid = start + Duration::from_millis(50);
        assert_eq!(glide(&mut track, 2, start, 1.), 2.);
        assert_eq!(glide(&mut track, 0, start, 1.), 2.);
        let position = glide(&mut track, 0, mid, 1.);
        assert!((0.01..1.99).contains(&position));
        assert!((glide(&mut track, 3, mid, 1.) - position).abs() < 1e-5);
        assert_eq!(glide(&mut track, 3, mid, 0.), 3.);
        assert!(!track.unwrap().active(mid));
    }

    #[test]
    fn picker_reveals_in_order_then_sleeps_and_clears_on_close() {
        let start = Instant::now();
        let mut ui = Ui::new(crate::ui::Style::load(), start);
        ui.style.speed = 1.;
        ui.picker.groups = crate::models::parse("one One\ntwo Two");
        let mut bounds = Bounds::new(1., 1.);
        bounds.menu = true;
        let mut motion = PickerMotion::default();
        motion.update(&ui, &bounds, start);
        let mid = start + Duration::from_millis(50);
        motion.update(&ui, &bounds, mid);
        assert!(motion.reveal(0) > motion.reveal(1));
        assert!(motion.active(mid));
        assert!(!motion.active(start + Duration::from_secs(1)));
        bounds.menu = false;
        motion.update(&ui, &bounds, mid);
        assert!(!motion.active(mid));
        bounds.quick_menu = true;
        ui.style.speed = 0.;
        motion.update(&ui, &bounds, mid);
        assert_eq!(motion.reveal(5), 1.);
        assert!(!motion.active(mid));
    }

    #[test]
    fn header_crossfades_only_on_model_and_reasoning_changes() {
        use crate::ui::{HEIGHT, WIDTH};
        let data = crate::font::load().unwrap();
        let mut font = crate::font::Font::new(&data).unwrap();
        let mut p = tiny_skia::Pixmap::new(WIDTH, HEIGHT).unwrap();
        let mut cache = None;
        let mut draw = |ui: &Ui, now: Instant, width: f32| {
            let mut b = Bounds::with_panel_width(1., 1., width);
            super::super::header(
                &mut p,
                &mut font,
                ui,
                &mut b,
                1.,
                1.,
                &mut cache,
                now,
                &Default::default(),
            );
            cache.as_ref().unwrap().active(now)
        };
        let now = Instant::now();
        let mut ui = Ui::new(crate::ui::Style::load(), now);
        ui.style.speed = 1.;
        assert!(!draw(&ui, now, 520.));
        ui.picker.active.family = "New model".into();
        assert!(draw(&ui, now, 520.));
        ui.style.panel_width = 420.;
        assert!(!draw(&ui, now, 420.));
        ui.picker.active.effort = "High".into();
        assert!(draw(&ui, now, 420.));
        assert!(!draw(&ui, now + Duration::from_millis(200), 420.));
        ui.style.speed = 0.;
        ui.picker.active.family = "Other".into();
        assert!(!draw(&ui, now + Duration::from_millis(210), 420.));
    }
}
