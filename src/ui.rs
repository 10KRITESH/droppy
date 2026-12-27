use std::{fs, path::Path, time::Instant};
use unicode_segmentation::UnicodeSegmentation;

pub const WIDTH: u32 = 608;
pub const HEIGHT: u32 = 402;
pub const TOP: f32 = 13.;

pub const ROW: f32 = 23.;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Hit {
    #[default]
    None,
    Expand,
    Close,
    Draft,
    Send,
    Details,
    Transcript,
    Model,
    Family(usize),
    Level(usize),
    Refresh,
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub x: f32,
    pub w: f32,
    pub h: f32,
    pub field_h: f32,
    pub menu: bool,
    pub details: Option<(f32, f32)>,
}
impl Bounds {
    pub fn new(show: f32, expand: f32) -> Self {
        let w = ((374. + 146. * expand) * (0.25 + 0.75 * show)).round();
        let h = ((60. + 56. * expand) * (0.38 + 0.62 * show)).round();
        Self {
            x: ((WIDTH as f32 - w) / 2.).round(),
            w,
            h,
            field_h: 44.,
            menu: false,
            details: None,
        }
    }
    pub fn hit(self, x: f32, y: f32) -> Hit {
        let right = self.x + self.w - x;
        if !(0.0..self.h).contains(&(y - TOP)) || !(0.0..self.w).contains(&right) {
            return Hit::None;
        }
        if (y - TOP - 30.).abs() <= 17. {
            if (right - 29.).abs() <= 17. {
                return Hit::Close;
            }
            if (right - 67.).abs() <= 17. {
                return Hit::Expand;
            }
        }
        if y <= TOP + 54. && (x - self.x < 50. || (self.h > 95. && x - self.x < 288.)) {
            return Hit::Model;
        }
        if self.menu {
            let row = y - TOP - 87.;
            if (TOP + 57. ..TOP + 87.).contains(&y) && right < 100. {
                return Hit::Refresh;
            }
            if row >= 0. && row < crate::models::VISIBLE as f32 * 36. {
                let index = (row / 36.) as usize;
                return if x - self.x < 325. {
                    Hit::Family(index)
                } else {
                    Hit::Level(index)
                };
            }
            return Hit::Transcript;
        }
        if let Some((cx, cy)) = self.details
            && (x - cx).abs() < 32.
            && (y - cy).abs() < 14.
        {
            return Hit::Details;
        }
        if self.h > 96. {
            let bottom = TOP + self.h - 12.;
            if (right - 34.).abs() <= 19. && (y - bottom + 22.).abs() <= 19. {
                return Hit::Send;
            }
            if y < bottom - self.field_h || y > bottom {
                return Hit::Transcript;
            }
        }
        Hit::Draft
    }
}

pub struct Style {
    pub surface: [u8; 3],
    pub ink: [u8; 3],
    pub blue: [u8; 3],
    pub lilac: [u8; 3],
    pub speed: f32,
    pub contrast: bool,
}
impl Style {
    pub fn load() -> Self {
        let home = std::env::var_os("HOME").unwrap_or_default();
        let read = |name: &str| -> serde_json::Value {
            fs::read(Path::new(&home).join(name))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        };
        let palette = read(".cache/ryoku/colors.json");
        let settings = read(".config/ryoku/shell.json");
        let theme = &settings["theme"];
        let motion = &theme["motion"];
        let color = |key: &str, default: u32| {
            let num = palette[key]
                .as_str()
                .and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok())
                .unwrap_or(default);
            [(num >> 16) as u8, (num >> 8) as u8, num as u8]
        };
        Self {
            surface: color("background", 0x0a0c0f),
            ink: color("foreground", 0xe0e1e7),
            blue: color("primary", 0x9ec8fb),
            lilac: color("tertiary", 0xd4bce3),
            contrast: theme["contrast"] == "high",
            speed: if motion["reduce"] == true {
                0.
            } else {
                motion["scale"].as_f64().unwrap_or(1.).clamp(0., 3.) as f32
            },
        }
    }
}

// Monotonic, reversible travel. In-flight changes start at the current position.
pub struct Motion {
    start: Instant,
    from: f32,
    to: f32,
    ms: f32,
}
impl Motion {
    pub fn zero(now: Instant) -> Self {
        Self {
            start: now,
            from: 0.,
            to: 0.,
            ms: 0.,
        }
    }
    pub fn at(&self, now: Instant) -> f32 {
        if self.ms == 0. {
            return self.to;
        }
        let t = (now.duration_since(self.start).as_secs_f32() * 1000. / self.ms).min(1.);
        self.to + (self.from - self.to) * (1. - t).powi(4)
    }
    pub fn go(&mut self, now: Instant, to: f32, ms: f32) {
        if self.to != to {
            self.from = self.at(now);
            self.start = now;
            self.to = to;
            self.ms = ms * (self.to - self.from).abs().sqrt();
        }
    }
    pub fn active(&self, now: Instant) -> bool {
        self.at(now) != self.to
    }
}

#[derive(Default)]
pub struct Draft {
    pub text: String,
    pub cursor: usize,
    pub anchor: usize,
}
impl Draft {
    pub fn range(&self) -> std::ops::Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    pub fn move_to(&mut self, pos: usize, select: bool) {
        self.cursor = pos;
        if !select {
            self.anchor = pos
        }
    }
    pub fn step(&mut self, right: bool, select: bool) {
        let pos = if !select && self.anchor != self.cursor {
            if right {
                self.range().end
            } else {
                self.range().start
            }
        } else if right {
            self.cursor
                + self.text[self.cursor..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
        } else {
            self.text[..self.cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |p| p.0)
        };
        self.move_to(pos, select)
    }
    pub fn insert(&mut self, s: &str) {
        let range = self.range();
        let end = range.start + s.len();
        if self.text.len() - range.len() + s.len() > 8192 {
            return;
        }
        self.text.replace_range(range, s);
        self.move_to(end, false)
    }
    pub fn erase(&mut self, right: bool) {
        if self.anchor == self.cursor {
            self.step(right, true)
        }
        self.insert("")
    }
}

#[derive(Default)]
pub struct Chat {
    pub waiting: bool,
    pub question: String,
    pub answer: String,
    pub error: bool,
    pub scroll: isize,
}
pub struct Ui {
    pub picker: crate::models::Picker,
    pub tool: bool,
    pub carried: bool,
    pub started: Option<Instant>,
    pub chat: Chat,
    pub history: Vec<Chat>,
    pub details: bool,
    pub revision: u64,
    pub turn: u64,
    pub style: Style,
    pub show: Motion,
    pub expand: Motion,
    pub draft: Draft,
    pub hover: Hit,
    pub pressed: Hit,
}
impl Ui {
    pub fn new(style: Style, now: Instant) -> Self {
        let mut show = Motion::zero(now);
        show.go(now, 1., 340. * style.speed);
        Self {
            show,
            chat: Chat::default(),
            history: Vec::new(),
            picker: Default::default(),
            tool: false,
            carried: false,
            started: None,
            details: false,
            revision: 0,
            turn: 0,
            style,
            expand: Motion::zero(now),
            draft: Draft::default(),
            hover: Hit::None,
            pressed: Hit::None,
        }
    }
    pub fn reopen(&mut self, now: Instant) {
        self.hover = Hit::None;
        self.pressed = Hit::None;
        self.show.go(now, 1., 340. * self.style.speed);
    }
    pub fn close(&mut self, now: Instant) {
        self.picker.open = false;
        self.show.go(now, 0., 160. * self.style.speed)
    }
    pub fn closing(&self) -> bool {
        self.show.to == 0.
    }
    pub fn closed(&self, now: Instant) -> bool {
        self.show.to == 0. && !self.show.active(now)
    }
    pub fn expanded(&self) -> bool {
        self.expand.to == 1.
    }
    pub fn set_expanded(&mut self, now: Instant, on: bool) {
        self.expand
            .go(now, on as u8 as f32, 360. * self.style.speed)
    }
    pub fn insert(&mut self, now: Instant, s: &str) {
        self.draft.insert(s);
        self.set_expanded(now, true)
    }
    pub fn submitted(&mut self, now: Instant) {
        self.revision += 1;
        self.turn += 1;
        self.details = false;
        self.started = Some(now);
        self.tool = false;
        if !self.chat.question.is_empty() && !self.chat.error {
            self.history.push(std::mem::take(&mut self.chat));
            if self.history.len() > 12 {
                self.history.remove(0);
            }
        }
        self.chat = Chat {
            waiting: true,
            question: std::mem::take(&mut self.draft).text,
            ..Default::default()
        };
        self.set_expanded(now, true);
    }
    pub fn answered(&mut self, message: String, error: bool) {
        self.revision += 1;
        self.chat.waiting = false;
        self.started = None;
        self.chat.error = error;
        self.chat.scroll = 0;
        self.chat.answer = message
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .take(32768)
            .collect();
    }
    pub fn retry(&self) -> bool {
        self.chat.error && self.draft.text.is_empty()
    }
    pub fn toggle_details(&mut self) {
        self.details = !self.details;
        self.revision += 1;
        self.chat.scroll = 0;
    }
    pub fn moving(&self, now: Instant) -> bool {
        self.show.active(now) || self.expand.active(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn text() {
        let mut d = Draft::default();
        d.insert("Hello\ne\u{301}");
        d.erase(false);
        assert_eq!(d.text, "Hello\n");
        d.step(false, true);
        d.insert("!");
        assert_eq!(d.text, "Hello!");
        d.move_to(0, true);
        d.erase(true);
        assert!(d.text.is_empty());
    }
    #[test]
    fn interrupted() {
        let n = Instant::now();
        let mut m = Motion::zero(n);
        m.go(n, 1., 400.);
        let mid = n + Duration::from_millis(70);
        let v = m.at(mid);
        m.go(mid, 0., 200.);
        assert!((m.at(mid) - v).abs() < 1e-6);
        assert_eq!(m.at(mid + Duration::from_secs(1)), 0.);
    }
    #[test]
    fn hit_test() {
        for e in [0., 1.] {
            let b = Bounds::new(1., e);
            assert_eq!(b.hit(b.x + b.w - 29., TOP + 30.), Hit::Close);
            assert_eq!(b.hit(b.x + b.w - 67., TOP + 30.), Hit::Expand);
            assert_eq!(b.hit(0., TOP + 20.), Hit::None);
        }
    }
}
