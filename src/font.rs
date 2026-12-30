use anyhow::{Context, Result};
use memmap2::Mmap;
use std::{
    cell::OnceCell,
    collections::{HashMap, VecDeque, hash_map::Entry},
    fs::File,
    hash::Hash,
    sync::OnceLock,
};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, PixmapMut, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder, RasterImageFormat};

// Bound memory by area so wide, shallow glyphs can exceed 256px without clipping.
const MAX_SCRATCH_PIXELS: usize = 256 * 256;
// Square logical advance (in em units) for color emoji bitmaps.
const EMOJI_ADVANCE_EM: f32 = 1.18;

#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug)]
pub enum FaceKind {
    Regular,
    Bold,
    Italic,
    Mono,
}

impl FaceKind {
    pub const ALL: [Self; 4] = [Self::Regular, Self::Bold, Self::Italic, Self::Mono];
}

pub fn is_zero_width(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{200B}'
            | '\u{200C}'
            | '\u{200D}'
            | '\u{2060}'
            | '\u{FE0E}'
            | '\u{FE0F}'
            | '\u{FEFF}'
    )
}

/// Returns true for characters whose default Unicode presentation is emoji
/// rather than monochrome text symbol (keeps arrows, bullets, dashes, checks crisp).
pub fn is_emoji_preferred(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1F000..=0x1FAFF
            | 0x231A..=0x231B
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x2614..=0x2615
            | 0x2648..=0x2653
            | 0x267F
            | 0x2693
            | 0x26A0
            | 0x26AA..=0x26AB
            | 0x26BD..=0x26BE
            | 0x26C4..=0x26C5
            | 0x26CE
            | 0x26D4
            | 0x26EA
            | 0x26F2..=0x26F3
            | 0x26F5
            | 0x26FA
            | 0x26FD
            | 0x2705
            | 0x270A..=0x270B
            | 0x2728
            | 0x274C
            | 0x274E
            | 0x2753..=0x2755
            | 0x2757
            | 0x2795..=0x2797
            | 0x27B0
            | 0x27BF
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
    )
}

fn is_cjk(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x2E80..=0x2FFF
            | 0x3000..=0x30FF
            | 0x3130..=0x318F
            | 0x31C0..=0x31EF
            | 0x3200..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    )
}

fn system_font(pattern: &str) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new("fc-match");
    cmd.args(["-f", "%{file}", pattern]);
    let bytes =
        crate::agy::run_stdout_bounded(cmd, 4096, std::time::Duration::from_millis(500)).ok()?;
    std::fs::read(std::str::from_utf8(&bytes).ok()?).ok()
}

fn system_font_path(pattern: &str) -> Option<String> {
    let mut cmd = std::process::Command::new("fc-match");
    cmd.args(["-f", "%{file}", pattern]);
    let bytes =
        crate::agy::run_stdout_bounded(cmd, 4096, std::time::Duration::from_millis(500)).ok()?;
    let s = std::str::from_utf8(&bytes).ok()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

fn mmap_font(path: &str) -> Option<Mmap> {
    let file = File::open(path).ok()?;
    // SAFETY: system font files are immutable in normal use; mapping avoids copying
    // 10–20 MB CJK/emoji font files into heap memory at startup.
    unsafe { Mmap::map(&file).ok() }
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

fn italic_fallback_bytes() -> Option<&'static [u8]> {
    static BYTES: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            [
                "/usr/share/fonts/inter/InterVariable-Italic.ttf",
                "/usr/share/fonts/inter/Inter-Italic.ttf",
                "/usr/share/fonts/noto/NotoSans-Italic.ttf",
                "/usr/share/fonts/TTF/OpenSans-Italic.ttf",
                "/usr/share/fonts/TTF/DejaVuSans-Oblique.ttf",
                "/usr/share/fonts/liberation/LiberationSans-Italic.ttf",
            ]
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .or_else(|| system_font("sans-serif:style=Italic"))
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

fn cjk_mmap() -> Option<&'static Mmap> {
    static MAP: OnceLock<Option<Mmap>> = OnceLock::new();
    MAP.get_or_init(|| {
        let static_paths = [
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
            "/usr/share/fonts/TTF/wqy-zenhei.ttc",
        ];
        static_paths
            .iter()
            .find_map(|p| mmap_font(p))
            .or_else(|| system_font_path("sans-serif:lang=ja").and_then(|p| mmap_font(&p)))
            .or_else(|| system_font_path("sans-serif:lang=zh-cn").and_then(|p| mmap_font(&p)))
    })
    .as_ref()
}

fn cjk_face() -> Option<&'static Face<'static>> {
    static FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
        let map = cjk_mmap()?;
        // In NotoSansCJK-Regular.ttc index 0 is JP (full Unified CJK + Kana + Hangul).
        Face::parse(map.as_ref(), 0).ok()
    })
    .as_ref()
}

fn cjk_mono_face() -> Option<&'static Face<'static>> {
    static FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
        let map = cjk_mmap()?;
        let count = ttf_parser::fonts_in_collection(map.as_ref()).unwrap_or(1);
        // NotoSansCJK-Regular.ttc stores Mono faces at index 5..9; fall back to 0.
        let idx = if count > 5 { 5 } else { 0 };
        Face::parse(map.as_ref(), idx).ok()
    })
    .as_ref()
}

fn emoji_face() -> Option<&'static Face<'static>> {
    static MAP: OnceLock<Option<Mmap>> = OnceLock::new();
    static FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
        let map = MAP
            .get_or_init(|| {
                [
                    "/usr/share/fonts/noto/NotoColorEmoji.ttf",
                    "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
                    "/usr/share/fonts/google-noto-emoji-color-fonts/NotoColorEmoji.ttf",
                ]
                .iter()
                .find_map(|p| mmap_font(p))
                .or_else(|| system_font_path("emoji").and_then(|p| mmap_font(&p)))
            })
            .as_ref()?;
        Face::parse(map.as_ref(), 0).ok()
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
    /// Premultiplied RGBA pixels when this glyph is a color emoji bitmap.
    pub rgba: Option<Box<[u8]>>,
    pub advance: f32,
}

struct Faces<'a> {
    face: Face<'a>,
    bold: Face<'a>,
    italic: Option<Face<'a>>,
    mono: Option<&'static Face<'static>>,
    fallback: Option<&'static Face<'static>>,
    cjk: Option<&'static Face<'static>>,
    cjk_mono: Option<&'static Face<'static>>,
    emoji: Option<&'static Face<'static>>,
}

impl Faces<'_> {
    fn resolve(&self, ch: char, kind: FaceKind) -> (&Face<'_>, GlyphId, bool) {
        let primary = match kind {
            FaceKind::Regular => &self.face,
            FaceKind::Bold => &self.bold,
            FaceKind::Italic => self.italic.as_ref().unwrap_or(&self.face),
            FaceKind::Mono => self.mono.unwrap_or(&self.face),
        };
        if let Some(id) = primary.glyph_index(ch) {
            return (primary, id, false);
        }
        if kind != FaceKind::Regular
            && let Some(id) = self.face.glyph_index(ch)
        {
            return (&self.face, id, false);
        }
        if is_emoji_preferred(ch)
            && let Some(emoji) = self.emoji
            && let Some(id) = emoji.glyph_index(ch)
        {
            return (emoji, id, true);
        }
        if is_cjk(ch) {
            let cjk_primary = if kind == FaceKind::Mono {
                self.cjk_mono.or(self.cjk)
            } else {
                self.cjk
            };
            if let Some(cjk) = cjk_primary
                && let Some(id) = cjk.glyph_index(ch)
            {
                return (cjk, id, false);
            }
        }
        if let Some(fallback) = self.fallback
            && let Some(id) = fallback.glyph_index(ch)
        {
            return (fallback, id, false);
        }
        if let Some(cjk) = self.cjk
            && let Some(id) = cjk.glyph_index(ch)
        {
            return (cjk, id, false);
        }
        if let Some(emoji) = self.emoji
            && let Some(id) = emoji.glyph_index(ch)
        {
            return (emoji, id, true);
        }
        (primary, GlyphId(0), false)
    }

    fn advance(&self, ch: char, kind: FaceKind, em: f32) -> f32 {
        if is_zero_width(ch) {
            return 0.;
        }
        let (face, id, is_emoji) = self.resolve(ch, kind);
        if is_emoji {
            return EMOJI_ADVANCE_EM * em;
        }
        face.glyph_hor_advance(id).unwrap_or(0) as f32 * (em / face.units_per_em() as f32)
    }

    fn metrics(&self, ch: char, kind: FaceKind, em: f32) -> Glyph {
        Glyph {
            advance: self.advance(ch, kind, em),
            path: OnceCell::new(),
        }
    }

    fn outline(&self, ch: char, kind: FaceKind, em: f32) -> Option<Path> {
        if is_zero_width(ch) {
            return None;
        }
        let (face, id, is_emoji) = self.resolve(ch, kind);
        if is_emoji {
            return None;
        }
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

    fn color_emoji(
        &self,
        ch: char,
        kind: FaceKind,
        size: f32,
        advance: f32,
    ) -> Option<GlyphBitmap> {
        let (face, id, is_emoji) = self.resolve(ch, kind);
        if !is_emoji {
            return None;
        }
        let target_px = (size * 1.08).round().clamp(8., 96.) as usize;
        let img = face.glyph_raster_image(id, target_px as u16)?;
        if img.format != RasterImageFormat::PNG {
            return None;
        }
        let mut decoder = png::Decoder::new(std::io::Cursor::new(img.data));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0u8; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let sw = info.width as usize;
        let sh = info.height as usize;
        if sw == 0 || sh == 0 {
            return None;
        }
        let raw = &buf[..info.buffer_size()];
        let rgba_src = match info.color_type {
            png::ColorType::Rgba => raw.to_vec(),
            png::ColorType::Rgb => {
                let mut out = Vec::with_capacity(sw * sh * 4);
                for px in raw.as_chunks::<3>().0 {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                out
            }
            _ => return None,
        };
        let aspect = sw as f32 / sh as f32;
        let (dw, dh) = if aspect >= 1. {
            (
                target_px,
                ((target_px as f32 / aspect).round() as usize).max(1),
            )
        } else {
            (
                ((target_px as f32 * aspect).round() as usize).max(1),
                target_px,
            )
        };
        let scaled = downsample_premul_rgba(&rgba_src, sw, sh, dw, dh);
        let ox = ((size * EMOJI_ADVANCE_EM - dw as f32) * 0.5).round() as i32;
        let oy = -(dh as i32) + (size * 0.18).round() as i32;
        Some(GlyphBitmap {
            ox,
            oy,
            w: dw,
            h: dh,
            alpha: Box::new([]),
            rgba: Some(scaled.into_boxed_slice()),
            advance,
        })
    }
}

/// Area-averaging box downsample producing premultiplied RGBA bytes.
fn downsample_premul_rgba(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut dst = vec![0u8; dw * dh * 4];
    for dy in 0..dh {
        let y0 = (dy as f32 * sh as f32 / dh as f32).floor() as usize;
        let y1 = (((dy + 1) as f32 * sh as f32 / dh as f32).ceil() as usize).clamp(y0 + 1, sh);
        for dx in 0..dw {
            let x0 = (dx as f32 * sw as f32 / dw as f32).floor() as usize;
            let x1 = (((dx + 1) as f32 * sw as f32 / dw as f32).ceil() as usize).clamp(x0 + 1, sw);
            let mut r = 0u64;
            let mut g = 0u64;
            let mut b = 0u64;
            let mut a = 0u64;
            let mut count = 0u64;
            for sy in y0..y1 {
                let row = sy * sw;
                for sx in x0..x1 {
                    let i = (row + sx) * 4;
                    let pa = src[i + 3] as u64;
                    r += src[i] as u64 * pa;
                    g += src[i + 1] as u64 * pa;
                    b += src[i + 2] as u64 * pa;
                    a += pa;
                    count += 1;
                }
            }
            let out_i = (dy * dw + dx) * 4;
            if count > 0 {
                let denom = count * 255;
                dst[out_i] = ((r + denom / 2) / denom).min(255) as u8;
                dst[out_i + 1] = ((g + denom / 2) / denom).min(255) as u8;
                dst[out_i + 2] = ((b + denom / 2) / denom).min(255) as u8;
                dst[out_i + 3] = ((a + count / 2) / count).min(255) as u8;
            }
        }
    }
    dst
}

pub struct Font<'a> {
    faces: Faces<'a>,
    ascii_adv: [[f32; 128]; 4],
    glyphs: ClockCache<(char, FaceKind), Glyph>,
    bitmaps: ClockCache<BitmapKey, GlyphBitmap>,
    scratch: Vec<u8>,
    pub em: f32,
}

impl<'a> Font<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        // Resolve fontconfig fallbacks and mmaps during setup, never on a key or draw event.
        let mono = mono_face();
        let fallback = symbol_fallback_face();
        let cjk = cjk_face();
        let cjk_mono = cjk_mono_face();
        let emoji = emoji_face();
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
        // Prefer a genuine Italic font face over relying on variable-font axis stubs
        // (e.g. InterVariable.ttf reports no true italic instance on Linux).
        let italic = italic_fallback_bytes().and_then(|bytes| Face::parse(bytes, 0).ok());
        let em = face.units_per_em() as f32;
        let faces = Faces {
            face,
            bold,
            italic,
            mono,
            fallback,
            cjk,
            cjk_mono,
            emoji,
        };
        // Indexed by FaceKind. Use the same fallback selection as the actual bitmap.
        let ascii_adv = FaceKind::ALL.map(|kind| {
            let mut advances = std::array::from_fn(|b| faces.advance(b as u8 as char, kind, em));
            advances[b'\t' as usize] = advances[b' ' as usize] * 4.;
            advances
        });
        Ok(Self {
            faces,
            glyphs: ClockCache::new(4 * 1024),
            bitmaps: ClockCache::new(2048),
            scratch: Vec::new(),
            ascii_adv,
            em,
        })
    }

    #[cfg(test)]
    #[inline]
    pub fn has_italic_face(&self) -> bool {
        self.faces.italic.is_some()
    }

    #[inline]
    pub fn advance(&mut self, ch: char) -> f32 {
        self.advance_kind(ch, FaceKind::Regular)
    }

    #[inline]
    pub fn advance_kind(&mut self, ch: char, kind: FaceKind) -> f32 {
        if is_zero_width(ch) {
            return 0.;
        }
        if ch.is_ascii() {
            return self.ascii_adv[kind as usize][ch as usize];
        }
        self.glyphs
            .get_or_insert_with((ch, kind), || self.faces.metrics(ch, kind, self.em))
            .advance
    }

    pub fn bitmap(&mut self, ch: char, size: f32, sub_x: u8, kind: FaceKind) -> &GlyphBitmap {
        let size_tenths = (size.abs() * 10.).round().clamp(1., 1920.) as u16;
        let is_emoji = is_emoji_preferred(ch);
        let key = BitmapKey {
            ch,
            size_tenths,
            sub_x: if is_emoji { 0 } else { sub_x.min(3) },
            kind: if is_emoji { FaceKind::Regular } else { kind },
        };
        self.bitmaps.get_or_insert_with(key, || {
            if is_zero_width(ch) {
                return empty_bitmap(0.);
            }
            if ch == '\t' {
                return empty_bitmap(self.ascii_adv[kind as usize][ch as usize]);
            }
            let glyph = self
                .glyphs
                .get_or_insert_with((ch, kind), || self.faces.metrics(ch, kind, self.em));
            let advance = glyph.advance;
            let resolved_size = size_tenths as f32 * 0.1;
            if let Some(bm) = self.faces.color_emoji(ch, kind, resolved_size, advance) {
                return bm;
            }
            let Some(path) = glyph
                .path
                .get_or_init(|| self.faces.outline(ch, kind, self.em))
            else {
                return empty_bitmap(advance);
            };
            let scale = resolved_size / self.em;
            rasterize(&mut self.scratch, path, scale, key.sub_x, advance)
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
            rgba: None,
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
        rgba: None,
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
        for kind in FaceKind::ALL {
            let expected = f.advance_kind(' ', kind) * 4.;
            assert_eq!(f.advance_kind('\t', kind), expected);
            let bm = f.bitmap('\t', 15., 0, kind);
            assert_eq!(bm.w, 0);
            assert_eq!(bm.h, 0);
            assert!(bm.alpha.is_empty());
            assert!(bm.rgba.is_none());
            assert_eq!(bm.advance, expected);
        }
    }

    #[test]
    fn measurement_does_not_outline_glyphs() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        for kind in FaceKind::ALL {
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
    fn variation_selectors_and_zwj_have_zero_width_and_no_ink() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        for ch in ['\u{FE0E}', '\u{FE0F}', '\u{200B}', '\u{200D}', '\u{2060}'] {
            assert_eq!(f.advance(ch), 0.);
            let bm = f.bitmap(ch, 15., 0, FaceKind::Regular);
            assert_eq!(bm.w, 0);
            assert_eq!(bm.h, 0);
            assert_eq!(bm.advance, 0.);
        }
    }

    #[test]
    fn cjk_and_emoji_resolve_beyond_tofu_when_installed() {
        let data = load().unwrap();
        let mut f = Font::new(&data).unwrap();
        if cjk_face().is_some() {
            let (face, id, is_emoji) = f.faces.resolve('日', FaceKind::Regular);
            assert!(!is_emoji);
            assert_ne!(id, GlyphId(0), "CJK glyph should resolve to real glyph");
            assert!(face.glyph_hor_advance(id).unwrap_or(0) > 0);
            let bm = f.bitmap('日', 16., 0, FaceKind::Regular);
            assert!(bm.w > 8, "CJK bitmap should be full width, got {}", bm.w);
        }
        if emoji_face().is_some() {
            let (_, id, is_emoji) = f.faces.resolve('🚀', FaceKind::Regular);
            assert!(is_emoji);
            assert_ne!(id, GlyphId(0), "emoji glyph should resolve");
            let em = f.em;
            let expected_adv = f.advance('🚀') * 16. / em;
            let bm = f.bitmap('🚀', 16., 0, FaceKind::Regular);
            assert!(bm.rgba.is_some(), "color emoji should carry RGBA pixels");
            assert!(bm.w >= 12 && bm.h >= 12);
            assert_eq!(expected_adv, bm.advance * 16. / em);
        }
        assert!(f.has_italic_face(), "italic face should load from system");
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
