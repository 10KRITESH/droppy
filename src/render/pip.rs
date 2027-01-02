//! Pip's two eye-free SVG bodies are rasterized at 2x. All poses share the
//! same 44px local coordinates and transform, including the two animated eyes.
use super::{fill, line, paint, round, stroke};
use crate::config::IconStyle;
use crate::ui::{PipClick, PipCue, Ui};
use std::f32::consts::TAU;
use std::time::{Duration, Instant};
use tiny_skia::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Activity {
    Idle,
    Thinking,
    Tools,
    Replying,
    Approval,
}

impl Activity {
    fn current(ui: &Ui) -> Self {
        if ui.chat.approval.is_some() {
            Self::Approval
        } else if !ui.chat.waiting {
            Self::Idle
        } else if ui.tool && ui.show_tool_activity {
            Self::Tools
        } else if ui.chat.answer.is_empty() {
            Self::Thinking
        } else {
            Self::Replying
        }
    }
}

pub(super) struct Pip {
    classic: Pixmap,
    glass: Pixmap,
    pub pointer: Option<(f32, f32)>,
    pub next: Option<Instant>,
    last: Option<Instant>,
    activity: Activity,
    since: Option<Instant>,
    nod: Option<Instant>,
    hovering: bool,
    gaze: (f32, f32),
    lean: (f32, f32),
}

impl Default for Pip {
    fn default() -> Self {
        Self {
            classic: Pixmap::decode_png(include_bytes!("../../assets/droppy-body.png"))
                .expect("embedded Pip"),
            glass: Pixmap::decode_png(include_bytes!("../../assets/droppy-glass-body.png"))
                .expect("embedded glass Pip"),
            pointer: None,
            next: None,
            last: None,
            activity: Activity::Idle,
            since: None,
            nod: None,
            hovering: false,
            gaze: (0., 0.),
            lean: (0., 0.),
        }
    }
}

#[derive(Default)]
struct Pose {
    dx: f32,
    dy: f32,
    angle: f32,
    stretch: f32,
    look: (f32, f32),
    blink: f32,
    smile: f32,
    widen: f32,
    worry: f32,
    flash: f32,
    sparkle: f32,
    click: Option<(PipClick, f32)>,
    wink: f32,
    extra_width: f32,
}

fn pulse(t: f32, mid: f32, width: f32) -> f32 {
    (-((t - mid) / width).powi(2)).exp()
}
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

impl Pose {
    fn clicked(action: PipClick, t: f32) -> Self {
        let mut pose = Self::default();
        let window = |start: f32, end: f32| smooth((t - start) / (end - start));
        match action {
            PipClick::Boop => pose = Self::boop(t),
            PipClick::Spin => {
                // Wind up against the turn, tuck, then overshoot the landing.
                let turn = window(0.14, 0.74);
                let tuck = window(0.12, 0.29) * (1. - window(0.56, 0.73));
                pose.angle =
                    -16. * pulse(t, 0.14, 0.075) + 360. * turn + 11. * pulse(t, 0.76, 0.06)
                        - 4. * pulse(t, 0.86, 0.05);
                pose.dy = 2. * pulse(t, 0.12, 0.06) - 5. * (turn * TAU * 0.5).sin()
                    + 1.6 * pulse(t, 0.75, 0.06);
                pose.extra_width = -0.12 * tuck;
                pose.stretch = -0.12 * tuck - 0.11 * pulse(t, 0.75, 0.05);
                pose.blink = 0.93 * tuck;
            }
            PipClick::DoubleHop => {
                let arc = |a: f32, b: f32| {
                    let u = ((t - a) / (b - a)).clamp(0., 1.);
                    4. * u * (1. - u)
                };
                let first = arc(0.12, 0.51);
                let second = arc(0.53, 0.83);
                let land =
                    pulse(t, 0.10, 0.05) + pulse(t, 0.52, 0.045) + 0.6 * pulse(t, 0.84, 0.05);
                pose.dy = 2.7 * land - 8. * first - 5.5 * second;
                pose.dx = -3.4 * first + 3.4 * second;
                pose.angle = -13. * first + 13. * second;
                pose.stretch = 0.10 * (first + second) - 0.22 * land;
                pose.smile = window(0.12, 0.24) * (1. - window(0.76, 0.91));
            }
            PipClick::Peek => {
                let hide = window(0., 0.16) * (1. - window(0.56, 0.71));
                let peek = window(0.20, 0.34) * (1. - window(0.52, 0.64));
                let pop = pulse(t, 0.73, 0.084);
                pose.dy = 5. * hide - 4. * pop;
                pose.angle = -16. * peek + 7. * pop;
                pose.stretch = -0.28 * hide + 0.12 * pop;
                pose.extra_width = 0.045 * hide;
                pose.blink = hide * (0.98 - 0.95 * peek);
                pose.wink = peek;
                pose.look = (-2. * peek, -2.6 * peek);
                pose.widen = 0.46 * pop;
            }
            PipClick::Heart => {
                let happy = window(0.06, 0.26) * (1. - window(0.67, 0.93));
                pose.smile = happy;
                pose.angle = 11. * happy;
                pose.dy = -2.3 * happy + 1.4 * pulse(t, 0.1, 0.06);
                pose.stretch = 0.06 * happy * (t * TAU * 2.5).sin();
            }
        }
        pose.click = Some((action, t));
        pose
    }

    // Normalized time, vertical travel (44px units), rotation, width and height.
    fn boop(t: f32) -> Self {
        const KEYS: [[f32; 5]; 9] = [
            [0., 0., 0., 1., 1.],
            [0.105, 0.07, -5., 1.16, 0.79],
            [0.21, -0.09, 4., 0.91, 1.14],
            [0.35, -0.15, 13., 1., 1.],
            [0.48, -0.10, 10., 1.04, 0.98],
            [0.61, 0.03, -4., 1.09, 0.89],
            [0.74, -0.03, -5., 0.97, 1.045],
            [0.87, 0.01, 2., 1.02, 0.98],
            [1., 0., 0., 1., 1.],
        ];
        let i = KEYS.partition_point(|k| k[0] <= t).clamp(1, KEYS.len() - 1);
        let (a, b) = (KEYS[i - 1], KEYS[i]);
        let k = smooth((t - a[0]) / (b[0] - a[0]));
        let value = |i: usize| crate::motion::lerp(a[i], b[i], k);
        let stretch = value(4) - 1.;
        let angle = value(2);
        // Pivot below the eyes, so the upper tip swings over the planted base.
        let pivot = 44. * 0.19;
        Self {
            angle,
            stretch,
            extra_width: value(3) - 1. + stretch * 0.5,
            dx: pivot * angle.to_radians().sin() * (1. + stretch),
            dy: 44. * value(1) + pivot * (1. - angle.to_radians().cos() * (1. + stretch)),
            blink: 0.96 * pulse(t, 0.10, 0.051) + 0.3 * pulse(t, 0.62, 0.055),
            wink: smooth((t - 0.22) / 0.09) * (1. - smooth((t - 0.48) / 0.09)),
            widen: 0.16 * pulse(t, 0.32, 0.14),
            ..Default::default()
        }
    }

    fn react(&mut self, cue: PipCue, t: f32, cursor: usize) -> bool {
        match cue {
            PipCue::Wake if t < 0.62 => {
                self.blink = 1. - smooth((t - 0.16) / 0.2);
                self.dy = 1.8 * self.blink - 1.6 * pulse(t, 0.33, 0.1);
                self.stretch = -0.1 * self.blink + 0.05 * pulse(t, 0.33, 0.1);
            }
            PipCue::Typing if t < 0.48 => {
                let k = 1. - smooth((t - 0.28) / 0.2);
                self.look = (((cursor % 14) as f32 - 6.) * 0.32 * k, 2.8 * k);
                self.angle = 3. * k;
                self.widen = -0.12 * k;
                self.dy = 0.9 * pulse(t, 0.06, 0.045);
                self.stretch = -0.035 * pulse(t, 0.06, 0.045);
            }
            PipCue::Capture if t < 0.82 => {
                self.blink = pulse(t, 0.36, 0.09);
                self.flash = self.blink;
                self.stretch = -0.07 * self.blink;
                self.widen = 0.18 * pulse(t, 0.54, 0.13);
            }
            PipCue::Done if t < 1.45 => {
                self.smile = smooth(t / 0.23) * (1. - smooth((t - 1.05) / 0.38));
                self.dy =
                    pulse(t, 0.09, 0.08) - 3.2 * pulse(t, 0.32, 0.14) + 0.75 * pulse(t, 0.56, 0.1);
                self.angle = 5. * self.smile;
                self.stretch = -0.065 * pulse(t, 0.11, 0.08) + 0.055 * pulse(t, 0.32, 0.1);
                self.sparkle = pulse(t, 0.55, 0.26);
            }
            PipCue::Error if t < 1.3 => {
                self.dx = 2.3 * (TAU * 4. * t).sin() * (-3.7 * t).exp();
                self.blink = 0.87 * pulse(t, 0.19, 0.085);
                self.worry = pulse(t, 0.64, 0.34);
                self.angle = -6. * self.worry;
                self.look.1 = 1.6 * self.worry;
                self.widen = -0.2 * self.worry;
            }
            _ => return false,
        }
        true
    }
}

impl Pip {
    // Coalesce high-rate pointer input into the same cadence as the animations.
    pub fn request_gaze_frame(&mut self) {
        if let Some(last) = self.last {
            let due = last + Duration::from_millis(16);
            self.next = Some(self.next.map_or(due, |at| at.min(due)));
        }
    }

    fn pose(&mut self, ui: &Ui, now: Instant, x: f32, y: f32) -> (Pose, f32) {
        let mut pose = Pose::default();
        let active = Activity::current(ui);
        if active != self.activity {
            self.activity = active;
            self.since = Some(now);
        }
        let speed = ui.style.speed;
        self.next = None;
        if speed <= 0. {
            self.gaze = (0., 0.);
            self.lean = (0., 0.);
            self.nod = None;
            self.last = None;
            return (pose, 0.);
        }
        let age = |at: Instant| now.saturating_duration_since(at).as_secs_f32() / speed;
        if let Some((PipCue::Click(action), at)) = ui.pip_cue
            && active != Activity::Approval
            && !ui.closing()
            && age(at) < 0.94
        {
            self.nod = None;
            self.hovering = self
                .pointer
                .is_some_and(|(px, py)| (px - x).hypot(py - y) < 18.);
            self.last = Some(now);
            self.gaze = (0., 0.);
            self.lean = (0., 0.);
            self.next = Some(now + Duration::from_millis(16));
            return (Pose::clicked(action, age(at) / 0.94), 0.);
        }
        let t = age(*self.since.get_or_insert(now));
        let wave = TAU * t;
        let (u, v) = self.pointer.map_or((0., 0.), |(px, py)| (px - x, py - y));
        let distance = u.hypot(v);
        let direction = (u / (distance + 12.), v / (distance + 12.));
        let mut follow = if self.pointer.is_some() { 0.45 } else { 0. };
        let hover = self.pointer.is_some() && distance < 18.;
        if hover && !self.hovering && active == Activity::Idle {
            self.nod = Some(now)
        }
        self.hovering = hover;
        let mut moving = true;
        match active {
            Activity::Thinking => {
                pose.look = (2.2 * (wave * 0.38).cos(), -2.2 + 0.5 * (wave * 0.38).sin());
                pose.angle = 5. * (wave * 0.38).cos();
                pose.dy = -0.92 * (wave * 0.5).sin();
            }
            Activity::Replying => {
                let beat = (0.5 + 0.5 * (wave * 2.4).sin()) * (0.65 + 0.35 * (wave * 0.7).cos());
                pose.dy = -1.3 * beat;
                pose.look.0 = 1.25 * (wave * 0.85).sin();
                pose.widen = 0.24 * beat - 0.12;
                pose.stretch = 0.04 * beat;
            }
            Activity::Tools => {
                pose.look = (3.2 * (4. * (wave * 0.78).sin()).tanh(), 0.5);
                pose.angle = pose.look.0 * 1.3;
                pose.widen = -0.25;
                pose.dy = 0.55 * (wave * 1.56).cos();
                pose.blink = pulse(t % 1.28, 0.64, 0.055);
            }
            Activity::Approval => {
                pose.angle = -10. + 2. * (wave * 0.5).sin();
                pose.look = (1.6, -1.);
                pose.widen = 0.14;
                pose.dy = -0.55 - 0.9 * pulse(t % 3.1, 0.24, 0.13);
                pose.blink = pulse(t % 3.1, 1.74, 0.07);
            }
            Activity::Idle => {
                if !ui
                    .pip_cue
                    .is_some_and(|(cue, at)| pose.react(cue, age(at), ui.draft.cursor))
                {
                    follow = 1.;
                    if let Some(n) = self.nod.map(age).filter(|n| *n < 0.8) {
                        let tap = pulse(n, 0.21, 0.115);
                        pose.dy = 2.1 * tap - 1.1 * pulse(n, 0.43, 0.14);
                        pose.stretch = -0.075 * tap;
                        pose.blink = 0.72 * tap;
                        pose.angle = 7. * pulse(n, 0.36, 0.2);
                    } else {
                        // Sleep between blinks. A single gentle inhale leads into each one.
                        let cycle = t % 5.1;
                        if cycle < 4.35 {
                            moving = false;
                            self.next = Some(now + Duration::from_secs_f32((4.35 - cycle) * speed));
                        } else {
                            pose.blink = pulse(cycle, 4.82, 0.069);
                            pose.dy = -0.6 * pulse(cycle, 4.66, 0.14);
                        }
                    }
                }
            }
        }
        if ui.closing() {
            follow = 0.;
            pose.blink = 1. - smooth((ui.show.at(now) - 0.90) / 0.10);
            pose.stretch = -0.12 * pose.blink;
            pose.angle = -7. * pose.blink;
        }
        let dt = self.last.replace(now).map_or(0., age).min(0.04);
        // Lead with the eyes, then let the body catch up as the cursor settles.
        let ease = 1. - (-21. * dt).exp();
        let head = 1. - (-10. * dt).exp();
        let target = (direction.0 * follow, direction.1 * follow);
        for (value, goal) in [(&mut self.lean.0, target.0), (&mut self.lean.1, target.1)] {
            if (*value - goal).abs() > 0.012 {
                *value += (goal - *value) * head;
                moving = true;
            } else {
                *value = goal;
            }
        }
        pose.dx += 2.35 * self.lean.0;
        pose.dy += 1.65 * self.lean.1;
        pose.angle += 8. * self.lean.0;
        pose.stretch -= 0.042 * self.lean.1;
        pose.look.0 = pose.look.0 * (1. - follow) + 3.85 * target.0;
        pose.look.1 = pose.look.1 * (1. - follow) + 3.15 * target.1;
        for (val, target) in [
            (&mut self.gaze.0, pose.look.0),
            (&mut self.gaze.1, pose.look.1),
        ] {
            if (*val - target).abs() > 0.04 {
                *val += (target - *val) * ease;
                moving = true;
            } else {
                *val = target;
            }
        }
        pose.look = self.gaze;
        if moving {
            self.next = Some(now + Duration::from_millis(16))
        }
        (pose, wave)
    }

    pub fn draw(&mut self, p: &mut Pixmap, ui: &Ui, now: Instant, x: f32, y: f32, a: f32) {
        let (pose, wave) = self.pose(ui, now, x, y);
        let s = &ui.style;
        let glass = s.icon_style == IconStyle::Glass;
        let body = if glass { &self.glass } else { &self.classic };
        let tr = Transform::from_scale(
            1. - pose.stretch * 0.5 + pose.extra_width,
            1. + pose.stretch,
        )
        .post_rotate(pose.angle)
        .post_translate(x + pose.dx, y + pose.dy);
        if s.is_liquid() && !s.contrast && s.show_mascot_glow {
            for (radius, alpha) in [(16., 0.08), (13., 0.06)] {
                if let Some(halo) = PathBuilder::from_circle(x, y, radius) {
                    fill(p, &halo, &paint([255; 3], a * alpha));
                }
            }
        }
        let body_tr = Transform::from_scale(0.5, 0.5)
            .post_translate(-22., -22.)
            .post_concat(tr);
        p.draw_pixmap(
            0,
            0,
            body.as_ref(),
            &PixmapPaint {
                opacity: a,
                quality: FilterQuality::Bilinear,
                ..Default::default()
            },
            body_tr,
            None,
        );
        if pose.flash > 0.01 {
            p.fill_path(
                &round(-15., -14., 30., 30., 15.),
                &paint([255; 3], a * pose.flash * 0.42),
                FillRule::Winding,
                tr,
                None,
            );
        }
        let ink = if glass { [241, 244, 252] } else { [20, 27, 69] };
        let center = 0.86 + pose.look.1;
        for side in [-1., 1.] {
            let cx = 0.86 + side * 5.33 + pose.look.0;
            let wink = if side > 0. { pose.wink } else { 0. };
            let width = 5.5 - 3.2 * pose.smile + 1.9 * wink;
            let half = 2.57 * (1. - pose.smile) * (1. + pose.widen) * (1. - pose.blink);
            let bend = pose.smile * 2.6;
            let mut path = PathBuilder::new();
            path.move_to(cx - bend, center + half + bend * 0.48);
            path.quad_to(
                cx,
                center - 1.9 * bend,
                cx + bend,
                center - half + bend * 0.48,
            );
            let Some(path) = path.finish() else { continue };
            let tr = Transform::from_rotate_at(side * 12. * pose.worry - 12. * wink, cx, center)
                .post_concat(tr);
            // A hairline keeps the glass eyes readable on pale wallpaper.
            let rim = if glass { [22, 28, 46] } else { [188, 250, 255] };
            for (c, w, opacity) in [(rim, width + 0.85, 0.36), (ink, width, 1.)] {
                let brush = paint(c, a * opacity);
                if (pose.blink > 0.0 || wink > 0.) && pose.smile == 0. {
                    let h = crate::motion::lerp(
                        (w + 2. * half - 4.15 * pose.blink).max(1.3),
                        1.65,
                        wink,
                    );
                    p.fill_path(
                        &round(cx - w * 0.5, center - h * 0.5, w, h, w * 0.5),
                        &brush,
                        FillRule::Winding,
                        tr,
                        None,
                    );
                } else {
                    p.stroke_path(
                        &path,
                        &brush,
                        &Stroke {
                            width: w,
                            line_cap: LineCap::Round,
                            ..Default::default()
                        },
                        tr,
                        None,
                    );
                }
            }
        }
        if let Some((action, t)) = pose.click {
            if action == PipClick::Heart {
                let k = smooth((t - 0.12) / 0.20) * (1. - smooth((t - 0.68) / 0.24));
                if k > 0.01 {
                    let mut heart = PathBuilder::new();
                    heart.move_to(0., 4.);
                    heart.cubic_to(-10., -2.5, -3., -7., 0., -3.);
                    heart.cubic_to(3., -7., 10., -2.5, 0., 4.);
                    heart.close();
                    if let Some(path) = heart.finish() {
                        let size = k * (1. + 0.22 * pulse(t, 0.43, 0.06));
                        p.fill_path(
                            &path,
                            &paint([255, 151, 186], a * k),
                            FillRule::Winding,
                            Transform::from_scale(size, size)
                                .post_rotate(-13.)
                                .post_translate(x - 14. - 2. * t, y - 11. - 10. * t),
                            None,
                        );
                    }
                }
            }
            if action != PipClick::Boop {
                return;
            }

            for (i, (dx, dy)) in [(2.8, -3.15), (3.25, -1.68), (-3.6, -2.2), (-2.8, -3.6)]
                .into_iter()
                .enumerate()
            {
                let u = (t - 0.2 - i as f32 * 0.042) / 0.37;
                if !(0. ..1.).contains(&u) {
                    continue;
                }
                let glow = smooth(u / 0.26) * (1. - smooth((u - 0.26) / 0.74));
                let distance = 7.48 * (0.48 + 0.68 * (1. - (1. - u).powi(2)));
                let r = glow * if i == 0 { 4.1 } else { 2.5 };
                let mut star = PathBuilder::new();
                star.move_to(0., -r);
                for (sx, sy) in [
                    (0.24, -0.24),
                    (1., 0.),
                    (0.24, 0.24),
                    (0., 1.),
                    (-0.24, 0.24),
                    (-1., 0.),
                    (-0.24, -0.24),
                ] {
                    star.line_to(sx * r, sy * r);
                }
                star.close();
                if let Some(path) = star.finish() {
                    p.fill_path(
                        &path,
                        &paint([229, 250, 255], a * glow),
                        FillRule::Winding,
                        Transform::from_rotate(-25. * (1. - u))
                            .post_translate(x + dx * distance, y + dy * distance),
                        None,
                    );
                }
            }
            return;
        }
        let dot = |p: &mut Pixmap, x, y, r, c, alpha| {
            if let Some(path) = PathBuilder::from_circle(x, y, r) {
                fill(p, &path, &paint(c, a * alpha))
            }
        };
        let mark = if s.contrast {
            s.ink
        } else {
            super::mix(s.ink, s.lilac, 0.22)
        };
        match self.activity {
            Activity::Thinking => {
                for i in 0..3 {
                    let k = 0.5 + 0.5 * (wave * 0.95 - i as f32 * 1.1).sin();
                    dot(
                        p,
                        x - 9. + i as f32 * 4.3,
                        y - 19. - k,
                        1. + 0.38 * k,
                        mark,
                        0.45 + 0.55 * k,
                    )
                }
            }
            Activity::Replying => {
                for i in 0..5 {
                    let h = 1. + 1.4 * (0.5 + 0.5 * (wave * 2. - i as f32 * 1.28).sin());
                    let u = x - 10. + i as f32 * 3.;
                    line(
                        p,
                        &[(u, y - 19.5 - h), (u, y - 19.5 + h)],
                        1.45,
                        &paint(mark, a * 0.9),
                    )
                }
            }
            Activity::Approval => {
                let u = x - 13.;
                let v = y - 15. + 0.65 * (wave * 0.65).sin();
                let mut q = PathBuilder::new();
                q.move_to(u - 2.5, v - 2.);
                q.cubic_to(u - 2.5, v - 6., u + 2.5, v - 6., u + 2.5, v - 2.5);
                q.cubic_to(u + 2.5, v, u, v - 1., u, v + 1.);
                if let Some(q) = q.finish() {
                    stroke(p, &q, &paint(s.warning(), a), 1.75)
                }
                dot(p, u, v + 4., 1., s.warning(), 1.);
            }
            _ => {}
        }
        if pose.sparkle > 0.03 {
            for (dx, dy, r) in [(-15., -14., 2.7), (-9., -19., 1.7)] {
                let r = r * pose.sparkle;
                let brush = paint(s.success(), a * pose.sparkle);
                line(
                    p,
                    &[(x + dx - r, y + dy), (x + dx + r, y + dy)],
                    1.3,
                    &brush,
                );
                line(
                    p,
                    &[(x + dx, y + dy - r), (x + dx, y + dy + r)],
                    1.3,
                    &brush,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Style;

    #[test]
    fn boop_winks_then_settles_and_respects_reduced_motion() {
        let start = Instant::now();
        let mut ui = Ui::new(Style::test_default(), start);
        let mut pip = Pip::default();
        ui.pip_cue = Some((PipCue::Click(PipClick::Boop), start));
        let at = |ms| start + Duration::from_millis(ms);
        let squash = pip.pose(&ui, at(100), 30., 30.).0;
        assert!(squash.stretch < -0.19 && squash.blink > 0.9);
        let wink = pip.pose(&ui, at(340), 30., 30.).0;
        assert!(wink.wink > 0.99 && wink.dy < -5. && wink.angle > 12.);
        assert!(pip.pose(&ui, at(950), 30., 30.).0.click.is_none());
        ui.style.speed = 0.;
        ui.pip_cue = Some((PipCue::Click(PipClick::Boop), at(1000)));
        assert!(pip.pose(&ui, at(1340), 30., 30.).0.click.is_none());
        assert!(pip.next.is_none());
    }

    #[test]
    fn turn_priority_and_reactions() {
        let now = Instant::now();
        let mut ui = Ui::new(Style::test_default(), now);
        ui.insert(now, "hello");
        assert_eq!(ui.pip_cue.unwrap().0, PipCue::Typing);
        ui.submitted(now);
        assert_eq!(Activity::current(&ui), Activity::Thinking);
        ui.chat.answer.push('a');
        assert_eq!(Activity::current(&ui), Activity::Replying);
        ui.tool = true;
        assert_eq!(Activity::current(&ui), Activity::Tools);
        ui.show_tool_activity = false;
        assert_eq!(Activity::current(&ui), Activity::Replying);
        ui.set_approval_prompt("Review".into(), "test".into(), None);
        assert_eq!(Activity::current(&ui), Activity::Approval);
        ui.answered("ok".into(), false);
        assert_eq!(Activity::current(&ui), Activity::Idle);
        assert_eq!(ui.pip_cue.unwrap().0, PipCue::Done);
        ui.answered_uncertain("stopped".into());
        assert_eq!(ui.pip_cue.unwrap().0, PipCue::Error);
    }

    #[test]
    fn gaze_settles_and_idle_waits_for_blink() {
        let mut pip = Pip::default();
        let start = Instant::now();
        let mut ui = Ui::new(Style::test_default(), start);
        ui.pip_cue = None;
        let mut at = |ms| pip.pose(&ui, start + Duration::from_millis(ms), 40., 40.).0;
        assert_eq!(at(0).look, (0., 0.));
        assert!(pip.next.unwrap() > start + Duration::from_secs(4));
        pip.request_gaze_frame();
        assert_eq!(pip.next, Some(start + Duration::from_millis(16)));
        pip.pointer = Some((230., 80.));
        for ms in (16..512).step_by(16) {
            pip.pose(&ui, start + Duration::from_millis(ms), 40., 40.);
        }
        assert!(pip.gaze.0 > 3. && pip.gaze.1 > 0.);
        assert!(pip.next.unwrap() > start + Duration::from_secs(4));
        pip.pointer = Some((40., 40.));
        pip.pose(&ui, start + Duration::from_millis(600), 40., 40.);
        assert!(
            pip.pose(&ui, start + Duration::from_millis(810), 40., 40.)
                .0
                .dy
                > 1.
        );
        assert!(
            pip.pose(&ui, start + Duration::from_millis(4820), 40., 40.)
                .0
                .blink
                > 0.99
        );
        ui.style.speed = 0.;
        ui.chat.waiting = true;
        let (pose, phase) = pip.pose(&ui, start + Duration::from_secs(5), 40., 40.);
        assert!(pip.next.is_none());
        assert_eq!((pose.look, phase), ((0., 0.), 0.));
    }

    #[test]
    fn eyes_lead_the_tilt_beyond_the_left_edge() {
        let start = Instant::now();
        let mut ui = Ui::new(Style::test_default(), start);
        ui.pip_cue = None;
        let mut pip = Pip::default();
        pip.pose(&ui, start, 40., 40.);
        pip.pointer = Some((-560., 220.));
        let first = pip.pose(&ui, start + Duration::from_millis(32), 40., 40.).0;
        assert!(first.look.0 < -1. && first.dx.abs() < first.look.0.abs());
        for n in 2..24 {
            pip.pose(&ui, start + Duration::from_millis(n * 32), 40., 40.);
        }
        let settled = pip
            .pose(&ui, start + Duration::from_millis(800), 40., 40.)
            .0;
        assert!(settled.dx < -2. && settled.angle < -7. && settled.dy > 0.);
    }

    #[test]
    fn sleep_wake_and_capture_are_brief() {
        let mut pip = Pip::default();
        let now = Instant::now();
        let mut ui = Ui::new(Style::test_default(), now);
        assert!(
            pip.pose(&ui, now + Duration::from_millis(120), 40., 40.)
                .0
                .blink
                > 0.9
        );
        let close = now + Duration::from_secs(1);
        ui.close(close);
        let sleep = close + Duration::from_millis(55);
        assert!(ui.show.at(sleep) > 0.8 && pip.pose(&ui, sleep, 40., 40.).0.blink > 0.95);
        ui.reopen(close + Duration::from_secs(1));
        let mut pose = Pose::default();
        assert!(pose.react(PipCue::Capture, 0.36, 0));
        assert!(pose.flash > 0.9);
        assert!(!Pose::default().react(PipCue::Done, 2., 0));
    }

    #[test]
    fn click_frames_are_distinct_and_settle() {
        let start = Instant::now();
        let mut ui = Ui::new(crate::ui::Style::test_default(), start);
        for icon in [IconStyle::Glass, IconStyle::Classic] {
            ui.style.icon_style = icon;
            let mut frames = Vec::new();
            for action in PipClick::ALL {
                let mut pip = Pip::default();
                ui.pip_cue = Some((PipCue::Click(action), start));
                let mut frame = Pixmap::new(64, 64).unwrap();
                pip.draw(
                    &mut frame,
                    &ui,
                    start + Duration::from_millis(370),
                    32.,
                    32.,
                    1.,
                );
                assert!(!frames.contains(&frame));
                frames.push(frame);
                assert!(
                    pip.pose(&ui, start + Duration::from_millis(950), 32., 32.)
                        .0
                        .click
                        .is_none()
                );
            }
        }
    }
}
