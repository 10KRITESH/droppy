use anyhow::{Context, Result};
use std::{
    cell::OnceCell,
    collections::{HashMap, VecDeque, hash_map::Entry},
    hash::Hash,
    sync::OnceLock,
};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, PixmapMut, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

// Bound memory by area so wide, shallow glyphs can exceed 256px without clipping.
const MAX_SCRATCH_PIXELS: usize = 256 * 256;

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

fn mono_face() -> Option<&'static Face<'static>> {
    static BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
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
    })
    .as_ref()
}

fn symbol_fallback_face() -> Option<&'static Face<'static>> {
    static BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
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
    })
    .as_ref()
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

// A second chance for recently used entries, independent of hash order or script.
struct ClockCache<K, V> {
    entries: HashMap<K, (V, bool)>,
    queue: VecDeque<K>,
    limit: usize,
}

impl<K: Hash + Eq + Copy, V> ClockCache<K, V> {
    fn new(limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            queue: VecDeque::new(),
            limit,
        }
    }

    fn get_or_insert_with(&mut self, key: K, create: impl FnOnce() -> V) -> &V {
        if self.entries.len() == self.limit && !self.entries.contains_key(&key) {
            while let Some(oldest) = self.queue.pop_front() {
                let entry = self.entries.get_mut(&oldest).expect("queued cache key");
                if !std::mem::take(&mut entry.1) {
                    self.entries.remove(&oldest);
                    break;
                }
                self.queue.push_back(oldest);
            }
        }
        match self.entries.entry(key) {
            Entry::Occupied(entry) => {
                let (value, used) = entry.into_mut();
                *used = true;
                value
            }
            Entry::Vacant(entry) => {
                self.queue.push_back(key);
                &entry.insert((create(), false)).0
            }
        }
    }
}

struct Glyph {
    advance: f32,
    path: OnceCell<Option<Path>>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct BitmapKey {
    ch: char,
    size_tenths: u16,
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

struct Faces<'a> {
    face: Face<'a>,
    bold: Face<'a>,
    mono: Option<&'static Face<'static>>,
    fallback: Option<&'static Face<'static>>,
}

impl Faces<'_> {
    fn resolve(&self, ch: char, kind: FaceKind) -> (&Face<'_>, GlyphId) {
        let primary = match kind {
            FaceKind::Regular => &self.face,
            FaceKind::Bold => &self.bold,
            FaceKind::Mono => self.mono.unwrap_or(&self.face),
        };
        if let Some(id) = primary.glyph_index(ch) {
            (primary, id)
        } else if kind != FaceKind::Regular
            && let Some(id) = self.face.glyph_index(ch)
        {
            (&self.face, id)
        } else if let Some(fallback) = self.fallback
            && let Some(id) = fallback.glyph_index(ch)
        {
            (fallback, id)
        } else {
            (primary, GlyphId(0))
        }
    }

    fn advance(&self, ch: char, kind: FaceKind, em: f32) -> f32 {
        let (face, id) = self.resolve(ch, kind);
        face.glyph_hor_advance(id).unwrap_or(0) as f32 * (em / face.units_per_em() as f32)
    }

    fn metrics(&self, ch: char, kind: FaceKind, em: f32) -> Glyph {
        Glyph {
            advance: self.advance(ch, kind, em),
            path: OnceCell::new(),
        }
    }

    fn outline(&self, ch: char, kind: FaceKind, em: f32) -> Option<Path> {
        let (face, id) = self.resolve(ch, kind);
        let scale = em / face.units_per_em() as f32;
        let mut outline = Outline(PathBuilder::new());
        face.outline_glyph(id, &mut outline);
        let path = outline.0.finish()?;
        if (scale - 1.).abs() > 1e-4 {
            path.transform(Transform::from_scale(scale, scale))
        } else {
            Some(path)
        }
    }
}

pub struct Font<'a> {
    faces: Faces<'a>,
    ascii_adv: [[f32; 128]; 3],
    glyphs: ClockCache<(char, FaceKind), Glyph>,
    bitmaps: ClockCache<BitmapKey, GlyphBitmap>,
    scratch: Vec<u8>,
    pub em: f32,
}

impl<'a> Font<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        // Resolve fontconfig fallbacks during setup, never on a key or draw event.
        let mono = mono_face();
        let fallback = symbol_fallback_face();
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
        let faces = Faces {
            face,
            bold,
            mono,
            fallback,
        };
        // Indexed by FaceKind. Use the same fallback selection as the actual bitmap.
        let ascii_adv = [FaceKind::Regular, FaceKind::Bold, FaceKind::Mono].map(|kind| {
            let mut advances = std::array::from_fn(|b| faces.advance(b as u8 as char, kind, em));
            advances[b'\t' as usize] = advances[b' ' as usize] * 4.;
            advances
        });
        Ok(Self {
            faces,
            glyphs: ClockCache::new(3 * 1024),
            bitmaps: ClockCache::new(2048),
            scratch: Vec::new(),
            ascii_adv,
            em,
        })
    }

    #[inline]
    pub fn advance(&mut self, ch: char) -> f32 {
        self.advance_kind(ch, FaceKind::Regular)
    }

    #[inline]
    pub fn advance_kind(&mut self, ch: char, kind: FaceKind) -> f32 {
        if ch.is_ascii() {
            return self.ascii_adv[kind as usize][ch as usize];
        }
        self.glyphs
            .get_or_insert_with((ch, kind), || self.faces.metrics(ch, kind, self.em))
            .advance
    }

    pub fn bitmap(&mut self, ch: char, size: f32, sub_x: u8, kind: FaceKind) -> &GlyphBitmap {
        let size_tenths = (size.abs() * 10.).round().clamp(1., 1920.) as u16;
        let key = BitmapKey {
            ch,
            size_tenths,
            sub_x: sub_x.min(3),
            kind,
        };
        self.bitmaps.get_or_insert_with(key, || {
            if ch == '\t' {
                return empty_bitmap(self.ascii_adv[kind as usize][ch as usize]);
            }
            let glyph = self
                .glyphs
                .get_or_insert_with((ch, kind), || self.faces.metrics(ch, kind, self.em));
            let Some(path) = glyph
                .path
                .get_or_init(|| self.faces.outline(ch, kind, self.em))
            else {
                return empty_bitmap(glyph.advance);
            };
            let scale = size_tenths as f32 * 0.1 / self.em;
            rasterize(&mut self.scratch, path, scale, key.sub_x, glyph.advance)
        })
    }
}

fn rasterize(
    scratch: &mut Vec<u8>,
    path: &Path,
    scale: f32,
    sub_x: u8,
    advance: f32,
) -> GlyphBitmap {
    let b = path.bounds();
    let sub = sub_x as f32 * 0.25;
    let min_px_x = (b.left() * scale + sub).floor() as i32 - 2;
    let max_px_x = (b.right() * scale + sub).ceil() as i32 + 2;
    let min_px_y = (b.top() * scale).floor() as i32 - 2;
    let max_px_y = (b.bottom() * scale).ceil() as i32 + 2;
    // Keep the established raster origin for normal glyphs. Moving the path
    // before antialiasing can change edge coverage even by whole pixels.
    let (ox, oy) = if min_px_x >= -12 && max_px_x <= 52 && min_px_y >= -44 && max_px_y <= 20 {
        (12, 44)
    } else {
        (-min_px_x, -min_px_y)
    };
    let sw = max_px_x.saturating_add(ox).max(1) as usize;
    let sh = max_px_y.saturating_add(oy).max(1) as usize;
    if sw.saturating_mul(sh) > MAX_SCRATCH_PIXELS {
        return empty_bitmap(advance);
    }
    // Reuse capacity, but clear and scan only this glyph's bounds.
    scratch.clear();
    scratch.resize(sw * sh * 4, 0);
    let mut canvas =
        PixmapMut::from_bytes(scratch, sw as u32, sh as u32).expect("bounded glyph scratch");
    let mut white = Paint::default();
    white.set_color_rgba8(255, 255, 255, 255);
    canvas.fill_path(
        path,
        &white,
        FillRule::Winding,
        Transform::from_row(scale, 0., 0., scale, ox as f32 + sub, oy as f32),
        None,
    );
    let pixels = canvas.pixels_mut();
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
        }
    }

    #[test]
    fn measurement_does_not_outline_glyphs() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        for kind in [FaceKind::Regular, FaceKind::Bold, FaceKind::Mono] {
            for ch in ['A', '…', 'Ω', '界'] {
                let advance = f.advance_kind(ch, kind);
                if ch.is_ascii() {
                    assert!(!f.glyphs.entries.contains_key(&(ch, kind)));
                } else {
                    assert!(f.glyphs.entries[&(ch, kind)].0.path.get().is_none());
                }
                assert_eq!(advance, f.bitmap(ch, 15., 0, kind).advance);
            }
        }
    }

    #[test]
    fn clock_keeps_frequently_used_non_ascii_glyphs() {
        let mut cache = ClockCache::new(3);
        for ch in ['…', 'a', 'b', '…', 'c'] {
            cache.get_or_insert_with(ch, || ());
        }
        assert!(cache.entries.contains_key(&'…'));
        assert!(!cache.entries.contains_key(&'a'));
        assert_eq!(cache.queue.len(), 3);
        assert_eq!(cache.entries.len(), 3);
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
        f.bitmap('W', 144., 0, FaceKind::Regular);
        let wide = f.scratch.len();
        assert!(wide <= MAX_SCRATCH_PIXELS * 4);
        f.bitmap('B', 12., 0, FaceKind::Regular);
        assert!(f.scratch.len() < wide);
    }

    #[test]
    fn scratch_handles_wide_paths_within_its_pixel_budget() {
        let mut scratch = Vec::new();
        let path = PathBuilder::from_rect(tiny_skia::Rect::from_xywh(-3., -10., 400., 6.).unwrap());
        let bm = rasterize(&mut scratch, &path, 1., 0, 401.);
        assert_eq!((bm.ox, bm.oy, bm.w, bm.h), (-3, -10, 400, 6));
        let oversized = rasterize(&mut scratch, &path, 10., 0, 4010.);
        assert!(oversized.alpha.is_empty());
        assert_eq!(oversized.advance, 4010.);
        assert!(scratch.len() <= MAX_SCRATCH_PIXELS * 4);
    }

    #[test]
    fn fractional_bitmap_sizes_are_not_quantized_to_half_points() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        let raster12 = {
            let bm = f.bitmap('M', 12.0, 0, FaceKind::Regular);
            (bm.w, bm.h, bm.alpha.clone())
        };
        let raster122 = {
            let bm = f.bitmap('M', 12.2, 0, FaceKind::Regular);
            (bm.w, bm.h, bm.alpha.clone())
        };
        assert_eq!(f.bitmaps.entries.len(), 2);
        assert!(
            f.bitmaps
                .entries
                .keys()
                .any(|k| k.ch == 'M' && k.size_tenths == 120)
        );
        assert!(
            f.bitmaps
                .entries
                .keys()
                .any(|k| k.ch == 'M' && k.size_tenths == 122)
        );
        assert_ne!(raster12, raster122);
        // 12.24 rounds to the same tenth-pixel bucket as 12.2.
        let _ = f.bitmap('M', 12.24, 0, FaceKind::Regular);
        assert_eq!(f.bitmaps.entries.len(), 2);
    }
}
