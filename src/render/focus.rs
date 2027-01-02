use super::{paint, round, stroke, tokens::*};
use crate::{
    motion::{Ease, Pulse, lerp},
    ui::{Bounds, Hit, TOP, Ui},
};
use std::time::Instant;
use tiny_skia::Pixmap;

type Ring = [f32; 4];

impl Bounds {
    fn control_ring(self, ui: &Ui, hit: Hit) -> Option<Ring> {
        if !self.chrome_visible
            || self.menu
            || self.quick_menu
            || ui.chat.approval.is_some()
            || ui.picker.open
            || ui.quick_picker_open
            || ui.closing()
        {
            return None;
        }
        let right = self.x + self.w;
        let (pip_x, y) = self.header_center();
        let bottom = TOP + self.h - PANEL_INSET;
        let (badge, w, lock) = self.safety_geometry();
        let (x, y, width, height) = match hit {
            Hit::Pip => (pip_x, y, 40., 40.),
            Hit::Model if !self.header_busy && self.h > 95. => {
                let end = self.model_end.filter(|end| *end > MODEL_HIT_LEFT)?;
                (
                    self.x + (MODEL_HIT_LEFT + end) / 2.,
                    y,
                    end - MODEL_HIT_LEFT,
                    32.,
                )
            }
            Hit::PiTools => {
                let (left, w) = self.pi_button?;
                (left + w / 2., y, w + 3., 29.)
            }
            Hit::Sandbox if self.badge_visible && ui.sandbox_available() => {
                (lock + CHIP_H / 2., y, CHIP_H + 3., CHIP_H + 3.)
            }
            Hit::AutoApprove if self.badge_visible && ui.approval_available() => {
                (badge + w / 2., y, w + 3., CHIP_H + 3.)
            }
            Hit::Expand => (right - EXPAND_RIGHT, y, 31., 31.),
            Hit::Close => (right - CLOSE_RIGHT, y, 31., 31.),
            Hit::Capture if self.composer_visible => (
                self.x + CAMERA_LEFT,
                bottom - self.field_h + FIELD_RADIUS,
                32.,
                32.,
            ),
            Hit::Send if self.composer_visible => {
                (right - SEND_INSET, bottom - FIELD_RADIUS, 36., 36.)
            }
            _ => return None,
        };
        (self.hit(x, y) == hit).then_some([x, y, width, height])
    }
    pub fn control_visible(self, ui: &Ui, hit: Hit) -> bool {
        self.control_ring(ui, hit).is_some()
    }
    pub fn step_control(self, ui: &Ui, forward: bool) -> Hit {
        // The draft is the unfocused stop at either end of the traversal.
        let order = [
            Hit::None,
            Hit::Pip,
            Hit::Model,
            Hit::PiTools,
            Hit::Sandbox,
            Hit::AutoApprove,
            Hit::Expand,
            Hit::Close,
            Hit::Capture,
            Hit::Send,
        ];
        let mut i = order
            .iter()
            .position(|h| *h == ui.keyboard_focus)
            .unwrap_or(0);
        loop {
            i = (i + if forward { 1 } else { order.len() - 1 }) % order.len();
            if i == 0 || self.control_visible(ui, order[i]) {
                return order[i];
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Glide {
    target: Hit,
    from: Ring,
    last: Ring,
    pulse: Pulse,
}
impl Glide {
    pub fn active(&self, now: Instant) -> bool {
        self.pulse.active(now)
    }
    pub fn draw(&mut self, p: &mut Pixmap, ui: &Ui, b: Bounds, now: Instant, a: f32) {
        let Some(dest) = b.control_ring(ui, ui.keyboard_focus) else {
            *self = Self::default();
            return;
        };
        if self.target != ui.keyboard_focus {
            if self.target != Hit::None {
                self.from = self.last;
                self.pulse.trigger(now, 155., ui.style.speed);
            }
            self.target = ui.keyboard_focus;
        }
        if ui.style.speed <= 0. {
            self.pulse.clear()
        }
        let t = self
            .pulse
            .progress(now)
            .map_or(1., |v| Ease::OutCubic.apply(v));
        self.last = std::array::from_fn(|i| lerp(self.from[i], dest[i], t));
        let [x, y, w, h] = self.last;
        stroke(
            p,
            &round(x - w / 2., y - h / 2., w, h, h / 2.),
            &paint(ui.style.ink, a * 0.94),
            1.5,
        );
    }
}
