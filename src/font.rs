use anyhow::{Context, Result};
use std::{collections::HashMap, sync::OnceLock};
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
pub struct Font<'a> {
    face: Face<'a>,
    bold: Face<'a>,
    fallback: Option<Face<'static>>,
    fallback_loaded: bool,
    cache: HashMap<char, Glyph>,
    heavy: HashMap<char, Glyph>,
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
        Ok(Self {
            bold,
            fallback: None,
            fallback_loaded: false,
            heavy: HashMap::new(),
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
