use anyhow::{Context, Result};
use std::collections::HashMap;
use tiny_skia::{Path, PathBuilder};
use ttf_parser::{Face, OutlineBuilder};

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

pub fn load_fallback() -> Option<Vec<u8>> {
    [
        "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ]
    .iter()
    .find_map(|p| std::fs::read(p).ok())
}

pub fn load_bold_fallback() -> Option<Vec<u8>> {
    [
        "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/OpenSans-Bold.ttf",
    ]
    .iter()
    .find_map(|p| std::fs::read(p).ok())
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
pub struct Font<'a> {
    face: Face<'a>,
    cache: HashMap<char, Glyph>,
    pub em: f32,
    bold: Face<'a>,
    fallback: Option<Face<'a>>,
    heavy: HashMap<char, Glyph>,
}
impl<'a> Font<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        Self::with_fallbacks(data, None, None)
    }
    pub fn with_fallbacks(
        data: &'a [u8],
        bold_data: Option<&'a [u8]>,
        fallback_data: Option<&'a [u8]>,
    ) -> Result<Self> {
        let face = Face::parse(data, 0).context("Invalid system font")?;
        let mut bold = face.clone();
        if bold
            .set_variation(ttf_parser::Tag::from_bytes(b"wght"), 600.)
            .is_none()
            && let Some(bytes) = bold_data
            && let Ok(parsed) = Face::parse(bytes, 0)
        {
            bold = parsed;
        }
        let fallback = fallback_data.and_then(|bytes| Face::parse(bytes, 0).ok());
        Ok(Self {
            bold,
            fallback,
            heavy: HashMap::new(),
            em: face.units_per_em() as f32,
            face,
            cache: HashMap::new(),
        })
    }
    pub fn get(&mut self, ch: char) -> &Glyph {
        self.weight(ch, false)
    }
    pub fn weight(&mut self, ch: char, strong: bool) -> &Glyph {
        let em = self.em;
        let fallback = self.fallback.as_ref();
        let (face, cache) = if strong {
            (&self.bold, &mut self.heavy)
        } else {
            (&self.face, &mut self.cache)
        };
        cache.entry(ch).or_insert_with(|| {
            let (chosen, id, scale) = if let Some(id) = face.glyph_index(ch) {
                let s = em / face.units_per_em() as f32;
                (face, id, s)
            } else if let Some(fb) = fallback
                && let Some(id) = fb.glyph_index(ch)
            {
                let s = em / fb.units_per_em() as f32;
                (fb, id, s)
            } else {
                (
                    face,
                    ttf_parser::GlyphId(0),
                    em / face.units_per_em() as f32,
                )
            };
            let mut outline = Outline(PathBuilder::new());
            chosen.outline_glyph(id, &mut outline);
            let mut path = outline.0.finish();
            if (scale - 1.).abs() > 1e-4 {
                path =
                    path.and_then(|p| p.transform(tiny_skia::Transform::from_scale(scale, scale)));
            }
            Glyph {
                path,
                advance: chosen.glyph_hor_advance(id).unwrap_or(0) as f32 * scale,
            }
        })
    }
}
