use anyhow::{Context, Result};
use std::{collections::HashMap, sync::OnceLock};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, PremultipliedColorU8, Transform};
use ttf_parser::{Face, OutlineBuilder};

const SCRATCH: u32 = 64;
const SCRATCH_OX: i32 = 12;
const SCRATCH_OY: i32 = 44;

pub fn load() -> Result<Vec<u8>> {
    [
        "/usr/share/fonts/inter/InterVariable.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/OpenSans-Regular.ttf",
    ]
    .iter()
    .find_map(|p| std::fs::read(p).ok())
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
        })
        .as_deref()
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
    strong: bool,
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
    fallback: Option<Face<'static>>,
    fallback_loaded: bool,
    cache: HashMap<char, Glyph>,
    heavy: HashMap<char, Glyph>,
    bitmaps: HashMap<BitmapKey, GlyphBitmap>,
    scratch: Pixmap,
    ascii_adv: [f32; 128],
    pub em: f32,
}
impl<'a> Font<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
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
        let ascii_adv = std::array::from_fn(|b| {
            let id = face
                .glyph_index(b as u8 as char)
                .unwrap_or(ttf_parser::GlyphId(0));
            face.glyph_hor_advance(id).unwrap_or(0) as f32
        });
        let scratch = Pixmap::new(SCRATCH, SCRATCH).context("Allocate glyph scratch")?;
        Ok(Self {
            bold,
            fallback: None,
            fallback_loaded: false,
            heavy: HashMap::new(),
            bitmaps: HashMap::new(),
            scratch,
            ascii_adv,
            em,
            face,
            cache: HashMap::new(),
        })
    }
    #[inline]
    pub fn advance(&mut self, ch: char) -> f32 {
        if ch.is_ascii() {
            self.ascii_adv[ch as usize]
        } else {
            self.get(ch).advance
        }
    }
    pub fn get(&mut self, ch: char) -> &Glyph {
        self.weight(ch, false)
    }
    pub fn bitmap(&mut self, ch: char, size: f32, sub_x: u8, strong: bool) -> &GlyphBitmap {
        let size_half = (size.abs() * 2.).round().clamp(2., 96.) as u16;
        let key = BitmapKey {
            ch,
            size_half,
            sub_x: sub_x.min(3),
            strong,
        };
        if !self.bitmaps.contains_key(&key) {
            let scale = (size_half as f32 * 0.5) / self.em;
            let (advance, has_path) = {
                let g = self.weight(ch, strong);
                (g.advance, g.path.is_some())
            };
            let bm = if has_path && advance * scale <= (SCRATCH as f32 - SCRATCH_OX as f32 - 2.) {
                let g = if strong {
                    self.heavy.get(&ch)
                } else {
                    self.cache.get(&ch)
                };
                if let Some(path) = g.and_then(|g| g.path.as_ref()) {
                    self.scratch
                        .pixels_mut()
                        .fill(PremultipliedColorU8::TRANSPARENT);
                    let mut white = Paint::default();
                    white.set_color_rgba8(255, 255, 255, 255);
                    self.scratch.fill_path(
                        path,
                        &white,
                        FillRule::Winding,
                        Transform::from_row(
                            scale,
                            0.,
                            0.,
                            scale,
                            SCRATCH_OX as f32 + key.sub_x as f32 * 0.25,
                            SCRATCH_OY as f32,
                        ),
                        None,
                    );
                    let side = SCRATCH as usize;
                    let pixels = self.scratch.pixels();
                    let (mut min_x, mut max_x, mut min_y, mut max_y) = (side, 0, side, 0);
                    for y in 0..side {
                        let row = &pixels[y * side..(y + 1) * side];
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
                            let row = &pixels[y * side + min_x..y * side + max_x + 1];
                            alpha.extend(row.iter().map(|px| px.alpha()));
                        }
                        GlyphBitmap {
                            ox: min_x as i32 - SCRATCH_OX,
                            oy: min_y as i32 - SCRATCH_OY,
                            w,
                            h,
                            alpha: alpha.into_boxed_slice(),
                            advance,
                        }
                    } else {
                        GlyphBitmap {
                            ox: 0,
                            oy: 0,
                            w: 0,
                            h: 0,
                            alpha: Box::new([]),
                            advance,
                        }
                    }
                } else {
                    GlyphBitmap {
                        ox: 0,
                        oy: 0,
                        w: 0,
                        h: 0,
                        alpha: Box::new([]),
                        advance,
                    }
                }
            } else {
                GlyphBitmap {
                    ox: 0,
                    oy: 0,
                    w: 0,
                    h: 0,
                    alpha: Box::new([]),
                    advance,
                }
            };
            self.bitmaps.insert(key, bm);
        }
        self.bitmaps.get(&key).expect("bitmap just inserted")
    }
    pub fn weight(&mut self, ch: char, strong: bool) -> &Glyph {
        let em = self.em;
        let (face, cache) = if strong {
            (&self.bold, &mut self.heavy)
        } else {
            (&self.face, &mut self.cache)
        };
        match cache.entry(ch) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let primary_id = face.glyph_index(ch);
                let (chosen, id, scale) = if let Some(id) = primary_id {
                    (face, id, em / face.units_per_em() as f32)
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
                            face,
                            ttf_parser::GlyphId(0),
                            em / face.units_per_em() as f32,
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
