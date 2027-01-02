//! Shared motion engine for Droppy (Phases 1 & 2, extensible for Phases 3 & 4).
//!
//! Design goals:
//! - Frame-rate independent closed-form damped springs (`Spring`) that evaluate
//!   purely from `(&self, now)` so rendering stays immutable and deterministic.
//! - Seamless mid-flight interruption: redirecting a spring or motion snapshots
//!   both position and velocity so rapid toggles never jump.
//! - Zero allocations and zero idle wakeups once transitions settle.
//! - Strict reduced-motion support: `speed <= 0.` snaps immediately to target.

use std::time::{Duration, Instant};

/// Priority tiers so future phases (3–4) can coordinate or shed competing effects.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Ambient = 0,
    Content = 1,
    Interactive = 2,
    Critical = 3,
}

/// Shared easing curves for deterministic, non-spring transitions.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ease {
    Linear,
    OutQuad,
    OutCubic,
    OutQuart,
    OutQuint,
    InQuad,
    InCubic,
    InOutCubic,
    OutExpo,
    OutBack,
    Smoothstep,
}

impl Ease {
    #[inline]
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0., 1.);
        match self {
            Self::Linear => t,
            Self::OutQuad => {
                let u = 1. - t;
                1. - u * u
            }
            Self::OutCubic => {
                let u = 1. - t;
                1. - u * u * u
            }
            Self::OutQuart => {
                let u = 1. - t;
                1. - u * u * u * u
            }
            Self::OutQuint => {
                let u = 1. - t;
                1. - u * u * u * u * u
            }
            Self::InQuad => t * t,
            Self::InCubic => t * t * t,
            Self::InOutCubic => {
                if t < 0.5 {
                    4. * t * t * t
                } else {
                    1. - (-2. * t + 2.).powi(3) / 2.
                }
            }
            Self::OutExpo => {
                if t >= 1. {
                    1.
                } else {
                    1. - 2_f32.powf(-10. * t)
                }
            }
            Self::OutBack => {
                const C1: f32 = 1.70158;
                const C3: f32 = C1 + 1.;
                let u = t - 1.;
                1. + C3 * u * u * u + C1 * u * u
            }
            Self::Smoothstep => t * t * (3. - 2. * t),
        }
    }
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[allow(dead_code)]
#[inline]
pub fn remap(v: f32, in_min: f32, in_max: f32, out_min: f32, out_max: f32) -> f32 {
    let span = in_max - in_min;
    if span.abs() <= f32::EPSILON {
        return out_max;
    }
    let t = ((v - in_min) / span).clamp(0., 1.);
    lerp(out_min, out_max, t)
}

#[allow(dead_code)]
#[inline]
pub fn pulse_curve(t: f32, center: f32, width: f32) -> f32 {
    if width <= f32::EPSILON {
        return 0.;
    }
    let d = (t - center) / width;
    (-d * d).exp()
}

/// Damped harmonic oscillator parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringParams {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
    pub pos_eps: f32,
    pub vel_eps: f32,
}

impl SpringParams {
    /// Window summon (#01): quick emergence with a tiny tactile settle.
    pub const WINDOW: Self = Self {
        stiffness: 380.,
        damping: 33.,
        mass: 1.,
        pos_eps: 0.001,
        vel_eps: 0.005,
    };
    /// Window dismiss (#02): critically-damped snappy exit with zero overshoot.
    pub const DISMISS: Self = Self {
        stiffness: 520.,
        damping: 46.,
        mass: 1.,
        pos_eps: 0.001,
        vel_eps: 0.008,
    };
    /// Pill ↔ panel morph (#03, #04, #05, #07): crisp with ~1.5% organic settle.
    pub const EXPAND: Self = Self {
        stiffness: 310.,
        damping: 29.,
        mass: 1.,
        pos_eps: 0.001,
        vel_eps: 0.004,
    };
    /// Dynamic window resizing (#06): smooth and composed as content changes.
    pub const RESIZE: Self = Self {
        stiffness: 260.,
        damping: 28.,
        mass: 1.,
        pos_eps: 0.0008,
        vel_eps: 0.003,
    };
    /// Multiline composer growth (#18): tight and immediate while typing.
    pub const FIELD: Self = Self {
        stiffness: 420.,
        damping: 36.,
        mass: 1.,
        pos_eps: 0.25,
        vel_eps: 0.5,
    };
    /// Chips / attachment / quote arrival (#20–#23): playful micro-spring.
    pub const CHIP: Self = Self {
        stiffness: 400.,
        damping: 29.,
        mass: 1.,
        pos_eps: 0.001,
        vel_eps: 0.005,
    };
    /// Send press rebound (#16): snappy physical compression and rebound.
    pub const PRESS: Self = Self {
        stiffness: 620.,
        damping: 30.,
        mass: 1.,
        pos_eps: 0.002,
        vel_eps: 0.01,
    };
    /// Permission request bar (#41): firm, composed rise above the composer.
    pub const APPROVAL: Self = Self {
        stiffness: 360.,
        damping: 32.,
        mass: 1.,
        pos_eps: 0.001,
        vel_eps: 0.005,
    };
    /// Smooth auto-scroll follower (#30): buttery damped scroll interpolation.
    pub const SCROLL: Self = Self {
        stiffness: 210.,
        damping: 29.,
        mass: 1.,
        pos_eps: 0.25,
        vel_eps: 0.5,
    };
    /// Tool detail drawer expansion (#39): clean slide open/close.
    #[allow(dead_code)]
    pub const DRAWER: Self = Self {
        stiffness: 340.,
        damping: 33.,
        mass: 1.,
        pos_eps: 0.001,
        vel_eps: 0.005,
    };
}

/// Closed-form damped harmonic spring that is immutable during rendering and
/// preserves position + velocity when redirected mid-flight.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub from: f32,
    pub v0: f32,
    pub to: f32,
    pub start: Instant,
    pub params: SpringParams,
    /// Duration scale (`<= 0.` snaps instantaneously; `1.` is nominal speed).
    pub speed: f32,
    /// Cached hard upper bound so pathological parameters cannot spin forever.
    max_s: f32,
}

impl Spring {
    pub fn settled(value: f32, params: SpringParams, now: Instant) -> Self {
        Self {
            from: value,
            v0: 0.,
            to: value,
            start: now,
            params,
            speed: 0.,
            max_s: 0.,
        }
    }

    pub fn zero(params: SpringParams, now: Instant) -> Self {
        Self::settled(0., params, now)
    }

    /// Snap immediately without animation.
    pub fn snap(&mut self, value: f32, now: Instant) {
        let v = if value.is_finite() { value } else { 0. };
        self.from = v;
        self.v0 = 0.;
        self.to = v;
        self.start = now;
        self.speed = 0.;
        self.max_s = 0.;
    }

    /// Redirect smoothly from the live `(position, velocity)` at `now`.
    /// Passing `speed <= 0.` snaps instantaneously (reduced motion).
    pub fn set_target(&mut self, now: Instant, target: f32, speed: f32) {
        self.set_target_with(now, target, self.params, speed);
    }

    /// Redirect with new spring parameters (e.g. `WINDOW` on open, `DISMISS` on close).
    pub fn set_target_with(&mut self, now: Instant, target: f32, params: SpringParams, speed: f32) {
        let target = if target.is_finite() { target } else { 0. };
        if !speed.is_finite() || speed <= 0. {
            self.params = params;
            self.snap(target, now);
            return;
        }
        if (self.to - target).abs() <= params.pos_eps && self.params == params && self.speed > 0. {
            return;
        }
        let (pos, vel) = self.eval(now);
        self.from = if pos.is_finite() { pos } else { target };
        self.v0 = if vel.is_finite() { vel } else { 0. };
        self.to = target;
        self.start = now;
        self.params = params;
        self.speed = speed.max(0.05);
        // Upper bound after which any reasonable spring has settled cleanly.
        self.max_s = (1.6 * self.speed).clamp(0.4, 3.0);
    }

    /// Inject a velocity impulse (e.g. tactile tap or shake kick).
    pub fn impulse(&mut self, now: Instant, delta_vel: f32, speed: f32) {
        if !speed.is_finite() || speed <= 0. || !delta_vel.is_finite() {
            return;
        }
        let (pos, vel) = self.eval(now);
        self.from = pos;
        self.v0 = vel + delta_vel;
        self.start = now;
        self.speed = speed.max(0.05);
        self.max_s = (1.6 * self.speed).clamp(0.4, 3.0);
    }

    /// Evaluate `(position, velocity)` at `now`.
    pub fn eval(&self, now: Instant) -> (f32, f32) {
        if self.speed <= 0. {
            return (self.to, 0.);
        }
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        if elapsed >= self.max_s {
            return (self.to, 0.);
        }
        let t = elapsed / self.speed;
        let p = self.params;
        let m = p.mass.max(0.05);
        let k = p.stiffness.max(1.);
        let c = p.damping.max(0.5);
        let w0 = (k / m).sqrt();
        let zeta = c / (2. * (k * m).sqrt());
        let x0 = self.from - self.to;
        let v0 = self.v0;

        let (disp, vel) = if zeta < 0.9999 {
            // Underdamped: smooth organic settle with controlled overshoot.
            let wd = w0 * (1. - zeta * zeta).sqrt();
            let env = (-zeta * w0 * t).exp();
            let a = x0;
            let b = (v0 + zeta * w0 * x0) / wd;
            let cos_t = (wd * t).cos();
            let sin_t = (wd * t).sin();
            let disp = env * (a * cos_t + b * sin_t);
            let vel = env * ((b * wd - zeta * w0 * a) * cos_t - (a * wd + zeta * w0 * b) * sin_t);
            (disp, vel)
        } else if zeta <= 1.0001 {
            // Critically damped: fastest non-overshooting settle.
            let env = (-w0 * t).exp();
            let a = x0;
            let b = v0 + w0 * x0;
            let disp = env * (a + b * t);
            let vel = env * (b - w0 * (a + b * t));
            (disp, vel)
        } else {
            // Overdamped: gentle exponential approach.
            let s = (zeta * zeta - 1.).sqrt();
            let r1 = -w0 * (zeta - s);
            let r2 = -w0 * (zeta + s);
            let denom = r1 - r2;
            let c2 = (r1 * x0 - v0) / denom;
            let c1 = x0 - c2;
            let e1 = (r1 * t).exp();
            let e2 = (r2 * t).exp();
            let disp = c1 * e1 + c2 * e2;
            let vel = c1 * r1 * e1 + c2 * r2 * e2;
            (disp, vel)
        };

        if !disp.is_finite() || !vel.is_finite() {
            return (self.to, 0.);
        }
        if disp.abs() <= p.pos_eps && vel.abs() <= p.vel_eps {
            (self.to, 0.)
        } else {
            (self.to + disp, vel)
        }
    }

    #[inline]
    pub fn at(&self, now: Instant) -> f32 {
        self.eval(now).0
    }

    #[inline]
    pub fn clamped_at(&self, now: Instant) -> f32 {
        self.eval(now).0.clamp(0., 1.)
    }

    #[inline]
    pub fn active(&self, now: Instant) -> bool {
        if self.speed <= 0. {
            return false;
        }
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        if elapsed >= self.max_s {
            return false;
        }
        let (pos, vel) = self.eval(now);
        (pos - self.to).abs() > self.params.pos_eps || vel.abs() > self.params.vel_eps
    }
}

/// Deterministic eased transition (preserves full API compatibility with prior `ui::Motion`).
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub ease_in: bool,
    pub start: Instant,
    pub from: f32,
    pub to: f32,
    pub ms: f32,
}

impl Motion {
    pub fn zero(now: Instant) -> Self {
        Self {
            ease_in: false,
            start: now,
            from: 0.,
            to: 0.,
            ms: 0.,
        }
    }

    pub fn settled(now: Instant, value: f32) -> Self {
        Self {
            ease_in: false,
            start: now,
            from: value,
            to: value,
            ms: 0.,
        }
    }

    pub fn at(&self, now: Instant) -> f32 {
        if self.ms <= 0. {
            return self.to;
        }
        let t = (now.saturating_duration_since(self.start).as_secs_f32() * 1000. / self.ms)
            .clamp(0., 1.);
        if self.ease_in {
            self.from + (self.to - self.from) * t * t
        } else {
            self.to + (self.from - self.to) * (1. - t).powi(4)
        }
    }

    pub fn go(&mut self, now: Instant, to: f32, ms: f32) {
        if self.to == to {
            return;
        }
        let from = self.at(now);
        self.ease_in = false;
        self.start = now;
        self.from = from;
        self.to = to;
        self.ms = if ms <= 0. {
            0.
        } else {
            ms * (to - from).abs().clamp(0., 1.).sqrt()
        };
    }

    pub fn active(&self, now: Instant) -> bool {
        self.at(now) != self.to
    }
}

/// One-shot timed pulse (`0 -> 1` progress over `duration`, then inactive).
#[derive(Clone, Copy, Debug)]
pub struct Pulse {
    start: Option<Instant>,
    ms: f32,
}

impl Default for Pulse {
    fn default() -> Self {
        Self::idle()
    }
}

impl Pulse {
    pub const fn idle() -> Self {
        Self {
            start: None,
            ms: 0.,
        }
    }

    pub fn trigger(&mut self, now: Instant, base_ms: f32, speed: f32) {
        if !speed.is_finite() || speed <= 0. || base_ms <= 0. {
            self.clear();
            return;
        }
        self.start = Some(now);
        self.ms = base_ms * speed;
    }

    pub fn clear(&mut self) {
        self.start = None;
        self.ms = 0.;
    }

    /// Returns normalized progress `[0., 1.]` while running, or `None` once finished/idle.
    pub fn progress(&self, now: Instant) -> Option<f32> {
        let start = self.start?;
        if self.ms <= 0. {
            return None;
        }
        let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.;
        if elapsed_ms >= self.ms {
            None
        } else {
            Some((elapsed_ms / self.ms).clamp(0., 1.))
        }
    }

    /// Returns smoothed decay `1. -> 0.` while active, or `0.` when idle.
    pub fn decay(&self, now: Instant, ease: Ease) -> f32 {
        match self.progress(now) {
            Some(t) => 1. - ease.apply(t),
            None => 0.,
        }
    }

    #[inline]
    pub fn active(&self, now: Instant) -> bool {
        self.progress(now).is_some()
    }

    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        let start = self.start?;
        if self.ms <= 0. {
            return None;
        }
        let end = start + Duration::from_secs_f32(self.ms / 1000.);
        (end > now).then_some(end)
    }
}

/// Coordination helper for staggered reveals (#08 content, #29 lists, #36 tool groups).
#[derive(Clone, Copy, Debug)]
pub struct Sequence {
    pub step_ms: f32,
    pub duration_ms: f32,
    pub max_delay_ms: f32,
}

impl Sequence {
    pub const fn new(step_ms: f32, duration_ms: f32, max_delay_ms: f32) -> Self {
        Self {
            step_ms,
            duration_ms,
            max_delay_ms,
        }
    }

    /// Evaluate item `index`'s eased progress `[0., 1.]` at `elapsed_ms`.
    pub fn at(&self, index: usize, elapsed_ms: f32, ease: Ease) -> f32 {
        if self.duration_ms <= 0. {
            return 1.;
        }
        let delay = (index as f32 * self.step_ms).min(self.max_delay_ms);
        let t = ((elapsed_ms - delay) / self.duration_ms).clamp(0., 1.);
        ease.apply(t)
    }

    pub fn total_ms(&self, count: usize) -> f32 {
        if count == 0 {
            return 0.;
        }
        let last_delay = ((count - 1) as f32 * self.step_ms).min(self.max_delay_ms);
        last_delay + self.duration_ms
    }
}

/// Canonical durations (ms) for Phases 1 & 2 animations.
#[allow(dead_code)]
pub mod durations {
    pub const SHOW: f32 = 340.;
    pub const HIDE: f32 = 160.;
    pub const EXPAND: f32 = 360.;
    pub const RESIZE: f32 = 375.;
    pub const REOPEN: f32 = 300.;
    pub const RESET_DISSOLVE: f32 = 220.;
    pub const FOCUS_GLOW: f32 = 220.;
    pub const TYPING_PULSE: f32 = 190.;
    pub const SEND_FILL: f32 = 200.;
    pub const HANDOFF: f32 = 340.;
    pub const SHUTTER: f32 = 280.;
    pub const PLACEHOLDER_FADE: f32 = 190.;
    pub const USER_MSG: f32 = 300.;
    pub const STREAM_REVEAL: f32 = 180.;
    pub const CODE_REVEAL: f32 = 280.;
    pub const LIST_ITEM: f32 = 220.;
    pub const LIST_STEP: f32 = 38.;
    pub const COMPLETE_SETTLE: f32 = 320.;
    pub const STOP_DECEL: f32 = 160.;
    pub const REGENERATE: f32 = 260.;
    pub const ERROR_SHAKE: f32 = 380.;
    pub const RETRY: f32 = 240.;
    pub const STEPS_ARRIVE: f32 = 260.;
    pub const STEP_CHECK_DRAW: f32 = 260.;
    pub const STEP_FAIL_PULSE: f32 = 420.;
    pub const STEPS_COLLAPSE: f32 = 260.;
    pub const APPROVAL_GRANTED: f32 = 300.;
    pub const APPROVAL_DENIED: f32 = 220.;
}

/// Per-`Ui` container for all Phase 1 & Phase 2 motion channels.
/// Phase 3 (glass/microinteractions) and Phase 4 (motion settings) can extend
/// this struct without changing `Ui`'s layout or call sites.
#[derive(Clone, Debug)]
pub struct UiMotion {
    // Phase 1 — Window & transformations
    pub show_spring: Spring,
    pub expand_spring: Spring,
    pub reopen_pulse: Pulse,
    pub reset_pulse: Pulse,

    // Phase 2 — Composer
    pub focus_glow: Motion,
    pub typing_pulse: Pulse,
    pub send_fill: Motion,
    pub send_press: Spring,
    pub handoff_pulse: Pulse,
    pub shutter_pulse: Pulse,
    pub attachment_spring: Spring,
    pub attachment_exiting: bool,
    pub quote_spring: Spring,
    pub quote_exiting: bool,
    #[allow(dead_code)]
    pub placeholder_key: u8,
    pub placeholder_prev: &'static str,
    pub placeholder_fade: Pulse,

    // Phase 2 — Conversation
    pub complete_pulse: Pulse,
    pub stop_pulse: Pulse,
    pub regenerate_pulse: Pulse,
    pub error_pulse: Pulse,
    pub retry_pulse: Pulse,
    pub stream_reveal: Pulse,
    pub stream_prev_len: usize,

    // Phase 2 — Permissions
    pub approval_spring: Spring,
    pub approval_resolve: Pulse,
    pub approval_granted: bool,
}

impl UiMotion {
    pub fn new(now: Instant, show_target: f32, speed: f32) -> Self {
        let mut show_spring = Spring::zero(SpringParams::WINDOW, now);
        show_spring.set_target_with(now, show_target, SpringParams::WINDOW, speed);
        Self {
            show_spring,
            expand_spring: Spring::zero(SpringParams::EXPAND, now),
            reopen_pulse: Pulse::idle(),
            reset_pulse: Pulse::idle(),
            focus_glow: Motion::settled(now, 1.),
            typing_pulse: Pulse::idle(),
            send_fill: Motion::zero(now),
            send_press: Spring::zero(SpringParams::PRESS, now),
            handoff_pulse: Pulse::idle(),
            shutter_pulse: Pulse::idle(),
            attachment_spring: Spring::zero(SpringParams::CHIP, now),
            attachment_exiting: false,
            quote_spring: Spring::zero(SpringParams::CHIP, now),
            quote_exiting: false,
            placeholder_key: 0,
            placeholder_prev: "",
            placeholder_fade: Pulse::idle(),
            complete_pulse: Pulse::idle(),
            stop_pulse: Pulse::idle(),
            regenerate_pulse: Pulse::idle(),
            error_pulse: Pulse::idle(),
            retry_pulse: Pulse::idle(),
            stream_reveal: Pulse::idle(),
            stream_prev_len: 0,
            approval_spring: Spring::zero(SpringParams::APPROVAL, now),
            approval_resolve: Pulse::idle(),
            approval_granted: false,
        }
    }

    /// Returns `true` if any Phase 1 or Phase 2 motion channel is currently animating.
    /// When `false`, the Wayland loop stops scheduling frame callbacks (0% idle CPU).
    pub fn active(&self, now: Instant) -> bool {
        self.show_spring.active(now)
            || self.expand_spring.active(now)
            || self.reopen_pulse.active(now)
            || self.reset_pulse.active(now)
            || self.focus_glow.active(now)
            || self.typing_pulse.active(now)
            || self.send_fill.active(now)
            || self.send_press.active(now)
            || self.handoff_pulse.active(now)
            || self.shutter_pulse.active(now)
            || self.attachment_spring.active(now)
            || self.quote_spring.active(now)
            || self.placeholder_fade.active(now)
            || self.complete_pulse.active(now)
            || self.stop_pulse.active(now)
            || self.regenerate_pulse.active(now)
            || self.error_pulse.active(now)
            || self.retry_pulse.active(now)
            || self.stream_reveal.active(now)
            || self.approval_spring.active(now)
            || self.approval_resolve.active(now)
    }

    /// Cleanly clear any exit ghosts once their springs have settled.
    pub fn reap_settled(&mut self, now: Instant) {
        if self.attachment_exiting && !self.attachment_spring.active(now) {
            self.attachment_exiting = false;
        }
        if self.quote_exiting && !self.quote_spring.active(now) {
            self.quote_exiting = false;
        }
    }

    /// Cancel all in-flight pulses/springs (used for reduced motion reloads).
    #[allow(clippy::too_many_arguments)]
    pub fn snap_all(
        &mut self,
        now: Instant,
        show: f32,
        expand: f32,
        send_on: f32,
        att: f32,
        quote: f32,
        approval: f32,
    ) {
        self.show_spring.snap(show, now);
        self.expand_spring.snap(expand, now);
        self.reopen_pulse.clear();
        self.reset_pulse.clear();
        self.focus_glow = Motion::settled(now, 1.);
        self.typing_pulse.clear();
        self.send_fill = Motion::settled(now, send_on);
        self.send_press.snap(0., now);
        self.handoff_pulse.clear();
        self.shutter_pulse.clear();
        self.attachment_spring.snap(att, now);
        self.attachment_exiting = false;
        self.quote_spring.snap(quote, now);
        self.quote_exiting = false;
        self.placeholder_fade.clear();
        self.complete_pulse.clear();
        self.stop_pulse.clear();
        self.regenerate_pulse.clear();
        self.error_pulse.clear();
        self.retry_pulse.clear();
        self.stream_reveal.clear();
        self.approval_spring.snap(approval, now);
        self.approval_resolve.clear();
    }
}

/// Horizontal damped shake curve (#34 error message): `±amp` decaying to 0.
#[inline]
pub fn error_shake_x(progress: f32, amp: f32) -> f32 {
    let t = progress.clamp(0., 1.);
    let env = (1. - t).powi(2);
    (t * std::f32::consts::TAU * 3.5).sin() * env * amp
}

/// Shutter blade closure amount `[0., 1.]` (#19 screenshot capture): closes fast, reopens smoothly.
#[inline]
pub fn shutter_amount(progress: f32) -> f32 {
    let t = progress.clamp(0., 1.);
    if t < 0.32 {
        Ease::OutQuad.apply(t / 0.32)
    } else {
        1. - Ease::OutCubic.apply((t - 0.32) / 0.68)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_settles_and_handles_reduced_motion() {
        let now = Instant::now();
        let mut s = Spring::zero(SpringParams::EXPAND, now);
        s.set_target(now, 1., 1.);
        assert!(s.active(now));
        let mid = s.at(now + Duration::from_millis(120));
        assert!(mid > 0.3 && mid < 1.15);
        let later = now + Duration::from_millis(1200);
        assert!(!s.active(later));
        assert_eq!(s.at(later), 1.);

        // Reduced motion snaps instantly.
        s.set_target(later, 0., 0.);
        assert!(!s.active(later));
        assert_eq!(s.at(later), 0.);
    }

    #[test]
    fn spring_reversal_preserves_position_without_jump() {
        let now = Instant::now();
        let mut s = Spring::zero(SpringParams::WINDOW, now);
        s.set_target(now, 1., 1.);
        let mid_t = now + Duration::from_millis(80);
        let pos_before = s.at(mid_t);
        s.set_target_with(mid_t, 0., SpringParams::DISMISS, 1.);
        let pos_after = s.at(mid_t);
        assert!((pos_before - pos_after).abs() < 0.001);
        assert!(s.active(mid_t));
    }

    #[test]
    fn spring_handles_critical_and_overdamped_and_nan() {
        let now = Instant::now();
        let crit = SpringParams {
            stiffness: 100.,
            damping: 20.,
            mass: 1.,
            pos_eps: 0.001,
            vel_eps: 0.005,
        };
        let mut sc = Spring::zero(crit, now);
        sc.set_target(now, 1., 1.);
        assert!(sc.at(now + Duration::from_millis(100)) > 0.2);
        assert!(!sc.active(now + Duration::from_secs(2)));

        let over = SpringParams {
            stiffness: 100.,
            damping: 40.,
            mass: 1.,
            pos_eps: 0.001,
            vel_eps: 0.005,
        };
        let mut so = Spring::zero(over, now);
        so.set_target(now, 1., 1.);
        let v = so.at(now + Duration::from_millis(100));
        assert!(v > 0. && v <= 1.);
        so.set_target(now, f32::NAN, 1.);
        assert_eq!(so.at(now), 0.);
    }

    #[test]
    fn ease_and_sequence_boundaries() {
        for ease in [
            Ease::Linear,
            Ease::OutQuad,
            Ease::OutCubic,
            Ease::OutQuart,
            Ease::OutQuint,
            Ease::InQuad,
            Ease::InCubic,
            Ease::InOutCubic,
            Ease::OutExpo,
            Ease::OutBack,
            Ease::Smoothstep,
        ] {
            assert!((ease.apply(0.) - 0.).abs() < 1e-5);
            assert!((ease.apply(1.) - 1.).abs() < 1e-5);
        }
        let seq = Sequence::new(40., 200., 160.);
        assert_eq!(seq.at(0, 0., Ease::Linear), 0.);
        assert_eq!(seq.at(0, 200., Ease::Linear), 1.);
        assert_eq!(seq.at(2, 60., Ease::Linear), 0.);
        assert_eq!(seq.at(2, 180., Ease::Linear), 0.5);
        assert_eq!(seq.total_ms(10), 360.);
    }

    #[test]
    fn pulse_and_ui_motion_idle_cleanly() {
        let now = Instant::now();
        let mut p = Pulse::idle();
        assert!(!p.active(now));
        p.trigger(now, 200., 1.);
        assert!(p.active(now));
        assert!(p.decay(now + Duration::from_millis(100), Ease::OutCubic) > 0.);
        assert!(!p.active(now + Duration::from_millis(250)));

        let m = UiMotion::new(now, 1., 0.);
        assert!(!m.active(now));
        assert_eq!(m.show_spring.at(now), 1.);
    }

    #[test]
    fn pixel_scale_springs_settle_before_hard_cap() {
        let now = Instant::now();
        let mut field = Spring::settled(44., SpringParams::FIELD, now);
        field.set_target(now, 92., 1.);
        assert!(field.active(now));
        let field_settled = now + Duration::from_millis(600);
        assert!(
            !field.active(field_settled),
            "field spring should settle well before 1.6s cap"
        );
        assert_eq!(field.at(field_settled), 92.);

        let mut scroll = Spring::settled(0., SpringParams::SCROLL, now);
        scroll.set_target(now, 300., 1.);
        assert!(scroll.active(now));
        let scroll_settled = now + Duration::from_millis(900);
        assert!(
            !scroll.active(scroll_settled),
            "scroll spring should settle well before 1.6s cap"
        );
        assert_eq!(scroll.at(scroll_settled), 300.);
    }
}
