use anyhow::{Context, Result};
use std::{collections::HashMap, sync::OnceLock};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, PremultipliedColorU8, Transform};
use ttf_parser::{Face, OutlineBuilder};

const SCRATCH: u32 = 64;
const MAX_SCRATCH: u32 = 256;
const SCRATCH_OX: i32 = 12;
const SCRATCH_OY: i32 = 44;

#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug)]
pub enum FaceKind {
    Regular,
    Bold,
    Mono,
}

fn system_font(pattern: &str) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new("fc-match");
    cmd.args(["-f", "%{file}", pattern]);
    let bytes =
        crate::agy::run_stdout_bounded(cmd, 4096, std::time::Duration::from_millis(500)).ok()?;
    std::fs::read(std::str::from_utf8(&bytes).ok()?).ok()
}
pub fn load() -> Result<Vec<u8>> {
    [
        "/usr/share/fonts/inter/InterVariable.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/OpenSans-Regular.ttf",
    ]
    .iter()
    .find_map(|p| std::fs::read(p).ok())
    .or_else(|| system_font("sans-serif"))
    .context("Install Inter or Noto Sans")
}

fn bold_fallback_bytes() -> Option<&'static [u8]> {
    static BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            [
                "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/noto/NotoSans-Bold.ttf",
                "/usr/share/fonts/TTF/OpenSans-Bold.ttf",
            ]
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .or_else(|| system_font("sans-serif:style=Bold"))
        })
        .as_deref()
}

fn mono_face() -> Option<Face<'static>> {
    static BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let bytes = BYTES
        .get_or_init(|| {
            [
                "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
                "/usr/share/fonts/TTF/JetBrainsMonoNL-Regular.ttf",
                "/usr/share/fonts/maple-mono-nf/MapleMono-NF-Regular.ttf",
                "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
                "/usr/share/fonts/TTF/LiberationMono-Regular.ttf",
            ]
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .or_else(|| system_font("monospace"))
        })
        .as_deref()?;
    Face::parse(bytes, 0).ok()
}

fn symbol_fallback_face() -> Option<Face<'static>> {
    static BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let bytes = BYTES
        .get_or_init(|| {
            [
                "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
                "/usr/share/fonts/noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/TTF/DejaVuSans.ttf",
            ]
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .or_else(|| system_font("sans-serif"))
        })
        .as_deref()?;
    Face::parse(bytes, 0).ok()
}

struct Outline(PathBuilder);
impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, -y)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, -y)
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, -b, x, -y)
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, -b, c, -d, x, -y)
    }
    fn close(&mut self) {
        self.0.close()
    }
}

pub struct Glyph {
    pub path: Option<Path>,
    pub advance: f32,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct BitmapKey {
    ch: char,
    size_half: u16,
    sub_x: u8,
    kind: FaceKind,
}

pub struct GlyphBitmap {
    pub ox: i32,
    pub oy: i32,
    pub w: usize,
    pub h: usize,
    pub alpha: Box<[u8]>,
    pub advance: f32,
}

pub struct Font<'a> {
    face: Face<'a>,
    bold: Face<'a>,
    mono: Option<Face<'static>>,
    mono_loaded: bool,
    mono_ascii_adv: Option<[f32; 128]>,
    fallback: Option<Face<'static>>,
    fallback_loaded: bool,
    cache: HashMap<char, Glyph>,
    heavy: HashMap<char, Glyph>,
    mono_cache: HashMap<char, Glyph>,
    bitmaps: HashMap<BitmapKey, GlyphBitmap>,
    scratch: Pixmap,
    ascii_adv: [f32; 128],
    bold_ascii_adv: [f32; 128],
    pub em: f32,
}

fn ascii_table(face: &Face<'_>, target_em: f32) -> [f32; 128] {
    let scale = target_em / face.units_per_em() as f32;
    std::array::from_fn(|b| {
        let id = face
            .glyph_index(b as u8 as char)
            .unwrap_or(ttf_parser::GlyphId(0));
        face.glyph_hor_advance(id).unwrap_or(0) as f32 * scale
    })
}

impl<'a> Font<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        // Resolve fontconfig fallbacks during setup, never on a key or draw event.
        let _ = mono_face();
        let _ = symbol_fallback_face();
        let face = Face::parse(data, 0).context("Invalid system font")?;
        let mut bold = face.clone();
        if bold
            .set_variation(ttf_parser::Tag::from_bytes(b"wght"), 600.)
            .is_none()
            && let Some(bytes) = bold_fallback_bytes()
            && let Ok(parsed) = Face::parse(bytes, 0)
        {
            bold = parsed;
        }
        let em = face.units_per_em() as f32;
        let ascii_adv = ascii_table(&face, em);
        let bold_ascii_adv = ascii_table(&bold, em);
        let scratch = Pixmap::new(SCRATCH, SCRATCH).context("Allocate glyph scratch")?;
        Ok(Self {
            bold,
            mono: None,
            mono_loaded: false,
            mono_ascii_adv: None,
            fallback: None,
            fallback_loaded: false,
            heavy: HashMap::new(),
            mono_cache: HashMap::new(),
            bitmaps: HashMap::new(),
            scratch,
            ascii_adv,
            bold_ascii_adv,
            em,
            face,
            cache: HashMap::new(),
        })
    }

    fn ensure_mono(&mut self) {
        if !self.mono_loaded {
            self.mono = mono_face();
            self.mono_ascii_adv = self.mono.as_ref().map(|f| ascii_table(f, self.em));
            self.mono_loaded = true;
        }
    }

    #[inline]
    pub fn advance(&mut self, ch: char) -> f32 {
        self.advance_kind(ch, FaceKind::Regular)
    }

    #[inline]
    pub fn advance_kind(&mut self, ch: char, kind: FaceKind) -> f32 {
        if ch == '\t' {
            return self.advance_kind(' ', kind) * 4.;
        }
        if kind == FaceKind::Mono {
            self.ensure_mono();
            if ch.is_ascii()
                && let Some(ref tbl) = self.mono_ascii_adv
            {
                return tbl[ch as usize];
            }
        } else if ch.is_ascii() {
            return if kind == FaceKind::Bold {
                self.bold_ascii_adv[ch as usize]
            } else {
                self.ascii_adv[ch as usize]
            };
        }
        self.glyph_kind(ch, kind).advance
    }

    pub fn weight(&mut self, ch: char, strong: bool) -> &Glyph {
        self.glyph_kind(
            ch,
            if strong {
                FaceKind::Bold
            } else {
                FaceKind::Regular
            },
        )
    }

    pub fn bitmap(&mut self, ch: char, size: f32, sub_x: u8, kind: FaceKind) -> &GlyphBitmap {
        let size_half = (size.abs() * 2.).round().clamp(2., 96.) as u16;
        let key = BitmapKey {
            ch,
            size_half,
            sub_x: sub_x.min(3),
            kind,
        };
        if !self.bitmaps.contains_key(&key) {
            evict_cache(&mut self.bitmaps, 2048, |k| k.ch.is_ascii());
            let scale = (size_half as f32 * 0.5) / self.em;
            let (advance, has_path) = {
                let g = self.glyph_kind(ch, kind);
                (g.advance, g.path.is_some())
            };
            let bm = if has_path {
                let cache = match kind {
                    FaceKind::Regular => &self.cache,
                    FaceKind::Bold => &self.heavy,
                    FaceKind::Mono => &self.mono_cache,
                };
                if let Some(path) = cache.get(&ch).and_then(|g| g.path.as_ref()) {
                    let b = path.bounds();
                    let sub = key.sub_x as f32 * 0.25;
                    let min_px_x = (b.left() * scale + sub).floor() as i32 - 2;
                    let max_px_x = (b.right() * scale + sub).ceil() as i32 + 2;
                    let min_px_y = (b.top() * scale).floor() as i32 - 2;
                    let max_px_y = (b.bottom() * scale).ceil() as i32 + 2;
                    let (ox, oy, needed_w, needed_h) = if min_px_x >= -SCRATCH_OX
                        && max_px_x <= SCRATCH as i32 - SCRATCH_OX
                        && min_px_y >= -SCRATCH_OY
                        && max_px_y <= SCRATCH as i32 - SCRATCH_OY
                    {
                        (SCRATCH_OX, SCRATCH_OY, SCRATCH, SCRATCH)
                    } else {
                        let w = max_px_x.saturating_sub(min_px_x).saturating_add(1).max(1) as u32;
                        let h = max_px_y.saturating_sub(min_px_y).saturating_add(1).max(1) as u32;
                        (-min_px_x, -min_px_y, w, h)
                    };
                    let cur_w = self.scratch.width();
                    let cur_h = self.scratch.height();
                    let target_w = needed_w.max(cur_w).min(MAX_SCRATCH);
                    let target_h = needed_h.max(cur_h).min(MAX_SCRATCH);
                    if (target_w > cur_w || target_h > cur_h)
                        && let Some(resized) = Pixmap::new(target_w, target_h)
                    {
                        self.scratch = resized;
                    }
                    self.scratch
                        .pixels_mut()
                        .fill(PremultipliedColorU8::TRANSPARENT);
                    let mut white = Paint::default();
                    white.set_color_rgba8(255, 255, 255, 255);
                    self.scratch.fill_path(
                        path,
                        &white,
                        FillRule::Winding,
                        Transform::from_row(scale, 0., 0., scale, ox as f32 + sub, oy as f32),
                        None,
                    );
                    let sw = self.scratch.width() as usize;
                    let sh = self.scratch.height() as usize;
                    let pixels = self.scratch.pixels();
                    let (mut min_x, mut max_x, mut min_y, mut max_y) = (sw, 0, sh, 0);
                    for y in 0..sh {
                        let row = &pixels[y * sw..(y + 1) * sw];
                        for (x, px) in row.iter().enumerate() {
                            if px.alpha() > 0 {
                                min_x = min_x.min(x);
                                max_x = max_x.max(x);
                                min_y = min_y.min(y);
                                max_y = max_y.max(y);
                            }
                        }
                    }
                    if min_x <= max_x && min_y <= max_y {
                        let w = max_x - min_x + 1;
                        let h = max_y - min_y + 1;
                        let mut alpha = Vec::with_capacity(w * h);
                        for y in min_y..=max_y {
                            let row = &pixels[y * sw + min_x..y * sw + max_x + 1];
                            alpha.extend(row.iter().map(|px| px.alpha()));
                        }
                        GlyphBitmap {
                            ox: min_x as i32 - ox,
                            oy: min_y as i32 - oy,
                            w,
                            h,
                            alpha: alpha.into_boxed_slice(),
                            advance,
                        }
                    } else {
                        empty_bitmap(advance)
                    }
                } else {
                    empty_bitmap(advance)
                }
            } else {
                empty_bitmap(advance)
            };
            self.bitmaps.insert(key, bm);
        }
        self.bitmaps.get(&key).expect("bitmap just inserted")
    }

    pub fn glyph_kind(&mut self, ch: char, kind: FaceKind) -> &Glyph {
        if ch == '\t' {
            let space_adv = self.advance_kind(' ', kind) * 4.;
            let cache = match kind {
                FaceKind::Regular => &mut self.cache,
                FaceKind::Bold => &mut self.heavy,
                FaceKind::Mono => &mut self.mono_cache,
            };
            return cache.entry(ch).or_insert(Glyph {
                path: None,
                advance: space_adv,
            });
        }
        if kind == FaceKind::Mono {
            self.ensure_mono();
        }
        let em = self.em;
        let (primary, cache) = match kind {
            FaceKind::Regular => (&self.face, &mut self.cache),
            FaceKind::Bold => (&self.bold, &mut self.heavy),
            FaceKind::Mono => (
                self.mono.as_ref().unwrap_or(&self.face),
                &mut self.mono_cache,
            ),
        };
        if !cache.contains_key(&ch) {
            evict_cache(cache, 1024, |k| k.is_ascii());
        }
        match cache.entry(ch) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let (chosen, id, scale) = if let Some(id) = primary.glyph_index(ch) {
                    (primary, id, em / primary.units_per_em() as f32)
                } else if kind != FaceKind::Regular
                    && let Some(id) = self.face.glyph_index(ch)
                {
                    (&self.face, id, em / self.face.units_per_em() as f32)
                } else {
                    if !self.fallback_loaded {
                        self.fallback = symbol_fallback_face();
                        self.fallback_loaded = true;
                    }
                    if let Some(fb) = self.fallback.as_ref()
                        && let Some(id) = fb.glyph_index(ch)
                    {
                        (fb, id, em / fb.units_per_em() as f32)
                    } else {
                        (
                            primary,
                            ttf_parser::GlyphId(0),
                            em / primary.units_per_em() as f32,
                        )
                    }
                };
                let mut outline = Outline(PathBuilder::new());
                chosen.outline_glyph(id, &mut outline);
                let mut path = outline.0.finish();
                if (scale - 1.).abs() > 1e-4 {
                    path = path
                        .and_then(|p| p.transform(tiny_skia::Transform::from_scale(scale, scale)));
                }
                e.insert(Glyph {
                    path,
                    advance: chosen.glyph_hor_advance(id).unwrap_or(0) as f32 * scale,
                })
            }
        }
    }
}

fn evict_cache<K, V>(map: &mut HashMap<K, V>, max: usize, keep_ascii: impl Fn(&K) -> bool) {
    if map.len() < max {
        return;
    }
    let mut left = max / 4;
    map.retain(|k, _| {
        if left == 0 || keep_ascii(k) {
            true
        } else {
            left -= 1;
            false
        }
    });
    if left > 0 {
        map.retain(|_, _| {
            if left == 0 {
                true
            } else {
                left -= 1;
                false
            }
        });
    }
}

fn empty_bitmap(advance: f32) -> GlyphBitmap {
    GlyphBitmap {
        ox: 0,
        oy: 0,
        w: 0,
        h: 0,
        alpha: Box::new([]),
        advance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_has_zero_ink_and_matches_layout_advance() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        for kind in [FaceKind::Regular, FaceKind::Bold, FaceKind::Mono] {
            let expected = f.advance_kind(' ', kind) * 4.;
            assert_eq!(f.advance_kind('\t', kind), expected);
            let bm = f.bitmap('\t', 15., 0, kind);
            assert_eq!(bm.w, 0);
            assert_eq!(bm.h, 0);
            assert!(bm.alpha.is_empty());
            assert_eq!(bm.advance, expected);
            let g = f.glyph_kind('\t', kind);
            assert!(g.path.is_none());
            assert_eq!(g.advance, expected);
        }
        for strong in [false, true] {
            let expected = f.advance_kind(
                '\t',
                if strong {
                    FaceKind::Bold
                } else {
                    FaceKind::Regular
                },
            );
            let w = f.weight('\t', strong);
            assert!(w.path.is_none());
            assert_eq!(w.advance, expected);
        }
    }

    #[test]
    fn normal_and_wide_glyphs_rasterize_without_panicking() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let a = f.bitmap('A', 15., 0, FaceKind::Regular);
        assert!(a.w > 0 && a.h > 0);
        assert_eq!(a.alpha.len(), a.w * a.h);
        let w = f.bitmap('W', 48., 0, FaceKind::Regular);
        assert!(w.w > 0 && w.h > 0);
        assert_eq!(w.alpha.len(), w.w * w.h);
        let em_dash = f.bitmap('\u{2E3B}', 48., 0, FaceKind::Regular);
        assert_eq!(em_dash.alpha.len(), em_dash.w * em_dash.h);
        assert!(f.scratch.width() <= MAX_SCRATCH && f.scratch.height() <= MAX_SCRATCH);
    }
}
