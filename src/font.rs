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
    heavy: HashMap<char, Glyph>,
}
impl<'a> Font<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let face = Face::parse(data, 0).context("Invalid system font")?;
        let mut bold = face.clone();
        let _ = bold.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 600.);
        Ok(Self {
            bold,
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
        let (face, cache) = if strong {
            (&self.bold, &mut self.heavy)
        } else {
            (&self.face, &mut self.cache)
        };
        cache.entry(ch).or_insert_with(|| {
            let id = face.glyph_index(ch).unwrap_or(ttf_parser::GlyphId(0));
            let mut outline = Outline(PathBuilder::new());
            face.outline_glyph(id, &mut outline);
            Glyph {
                path: outline.0.finish(),
                advance: face.glyph_hor_advance(id).unwrap_or(0) as f32,
            }
        })
    }
}
