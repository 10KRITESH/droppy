//! Layout-owned visual state. None of these tracks participate in hit testing.
use super::{Hit, Ui};
use crate::motion::{Motion, Spring, SpringParams, lerp};
use std::time::Instant;

const BUTTONS: [Hit; 7] = [
    Hit::Model,
    Hit::Sandbox,
    Hit::AutoApprove,
    Hit::Expand,
    Hit::Close,
    Hit::Capture,
    Hit::Send,
];

struct Tracks {
    hover: [Motion; BUTTONS.len()],
    press: [Spring; BUTTONS.len()],
    waiting: Motion,
    unlocked: Motion,
    auto: Motion,
}

#[derive(Default)]
pub struct ControlMotion(Option<Tracks>);

pub struct Button {
    pub hot: f32,
    pub down: f32,
}

impl Button {
    pub fn alpha(&self, rest: f32, hover: f32, pressed: f32) -> f32 {
        lerp(
            lerp(rest, hover, self.hot),
            pressed,
            self.down.clamp(0., 1.),
        )
    }
    pub fn scale(&self) -> f32 {
        1. - self.down * 0.12
    }
}

impl ControlMotion {
    pub fn update(&mut self, ui: &Ui, now: Instant) {
        let speed = ui.style.speed;
        if speed <= 0. {
            self.0 = None;
            return;
        }
        let tracks = self.0.get_or_insert_with(|| Tracks {
            hover: [Motion::zero(now); BUTTONS.len()],
            press: [Spring::zero(SpringParams::PRESS, now); BUTTONS.len()],
            waiting: Motion::settled(now, ui.chat.waiting.into()),
            unlocked: Motion::settled(now, (!ui.sandbox()).into()),
            auto: Motion::settled(now, ui.auto_approve.into()),
        });
        for (i, hit) in BUTTONS.into_iter().enumerate() {
            let hot = ui.hover == hit;
            tracks.hover[i].go(now, hot.into(), 170. * speed);
            tracks.press[i].set_target(now, (hot && ui.pressed == hit).into(), speed);
        }
        tracks.waiting.go(now, ui.chat.waiting.into(), 235. * speed);
        tracks
            .unlocked
            .go(now, (!ui.sandbox()).into(), 225. * speed);
        tracks.auto.go(now, ui.auto_approve.into(), 200. * speed);
    }

    pub fn active(&self, now: Instant) -> bool {
        self.0.as_ref().is_some_and(|t| {
            t.hover.iter().any(|v| v.active(now))
                || t.press.iter().any(|v| v.active(now))
                || t.waiting.active(now)
                || t.unlocked.active(now)
                || t.auto.active(now)
        })
    }

    pub fn button(&self, ui: &Ui, hit: Hit, now: Instant) -> Button {
        if let Some(t) = &self.0
            && let Some(i) = BUTTONS.iter().position(|v| *v == hit)
        {
            return Button {
                hot: t.hover[i].at(now),
                down: t.press[i].at(now),
            };
        }
        Button {
            hot: (ui.hover == hit).into(),
            down: (ui.hover == hit && ui.pressed == hit).into(),
        }
    }

    pub fn waiting(&self, ui: &Ui, now: Instant) -> f32 {
        self.0
            .as_ref()
            .map_or_else(|| ui.chat.waiting.into(), |t| t.waiting.at(now))
    }
    pub fn unlocked(&self, ui: &Ui, now: Instant) -> f32 {
        self.0
            .as_ref()
            .map_or_else(|| (!ui.sandbox()).into(), |t| t.unlocked.at(now))
    }
    pub fn auto(&self, ui: &Ui, now: Instant) -> f32 {
        self.0
            .as_ref()
            .map_or_else(|| ui.auto_approve.into(), |t| t.auto.at(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn controls_reverse_in_place_and_stop_on_reduced_motion() {
        let now = Instant::now();
        let mut ui = Ui::new(crate::ui::Style::load(), now);
        ui.style.speed = 1.;
        let mut tracks = ControlMotion::default();
        tracks.update(&ui, now);
        assert!(!tracks.active(now));
        ui.chat.waiting = true;
        ui.pressed = Hit::Capture;
        ui.hover = Hit::Capture;
        ui.auto_approve = true;
        tracks.update(&ui, now);
        let mid = now + Duration::from_millis(42);
        let amount = tracks.waiting(&ui, mid);
        assert!(amount > 0. && amount < 1.);
        assert!(tracks.button(&ui, Hit::Capture, mid).scale() < 1.);
        assert!(tracks.auto(&ui, mid) > 0.);
        ui.chat.waiting = false;
        ui.hover = Hit::None;
        tracks.update(&ui, mid);
        assert!((tracks.waiting(&ui, mid) - amount).abs() < 0.0001);
        assert!(!tracks.active(now + Duration::from_secs(3)));
        ui.style.speed = 0.;
        tracks.update(&ui, mid);
        assert_eq!(tracks.waiting(&ui, mid), 0.);
        assert!(!tracks.active(mid));
    }
}
