//! Text for on-screen menus, subtitles and the clock, rasterised with
//! ab_glyph from a system font, or from the dot-matrix Doto font that is
//! built into the binary (clock card). Variable fonts can be drawn at any
//! weight, which the clock animates.
//!
//! ab_glyph keeps only the font file in memory and reads each glyph on
//! demand (fontdue parsed all ~6 000 DejaVu glyphs up front: ~20 MB).
//! Rasterised glyphs are cached per size, since subtitles are redrawn on
//! every animation frame while BMO talks.

use std::collections::HashMap;
use std::path::Path;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, VariableFont, point};
use anyhow::Context as _;
use bmo_face::Color;
use tiny_skia::Pixmap;

/// Default font: bold DejaVu, present on Raspberry Pi OS.
pub const DEFAULT_FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";

/// Doto (OFL 1.1, see `fonts/README.md`): dot-matrix, variable weight.
const DOTS_FONT: &[u8] = include_bytes!("../fonts/Doto.ttf");

/// Roundness of Doto's dots (`ROND` axis, 0 = square .. 100 = round).
const DOTS_ROUNDNESS: f32 = 100.0;

/// Most glyphs kept in the cache before it is cleared.
const CACHE_MAX: usize = 1_024;

/// One rasterised glyph: coverage bitmap and where it sits relative to the
/// pen position on the baseline.
struct Glyph {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    coverage: Vec<u8>,
    advance: f32,
}

/// A loaded font plus a cache of rasterised glyphs.
pub struct Text {
    font: FontVec,
    /// Cache key: character, size and weight (bit patterns; weight 0 means
    /// the font's default instance).
    glyphs: HashMap<(char, u32, u32), Glyph>,
    /// Weight the font is currently set to, for variable fonts.
    weight: Option<f32>,
}

impl Text {
    /// Load a TrueType/OpenType font file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read font {}", path.display()))?;
        let font = FontVec::try_from_vec(bytes)
            .map_err(|e| anyhow::anyhow!("parse font {}: {e}", path.display()))?;
        Ok(Self::new(font))
    }

    /// The built-in dot-matrix font (Doto), with round dots.
    pub fn dots() -> anyhow::Result<Self> {
        let mut font = FontVec::try_from_vec(DOTS_FONT.to_vec())
            .map_err(|e| anyhow::anyhow!("parse the built-in Doto font: {e}"))?;
        if !font.set_variation(b"ROND", DOTS_ROUNDNESS) {
            tracing::warn!("the Doto font has no ROND axis");
        }
        Ok(Self::new(font))
    }

    fn new(font: FontVec) -> Self {
        Self {
            font,
            glyphs: HashMap::new(),
            weight: None,
        }
    }

    fn glyph(&mut self, ch: char, px: f32) -> &Glyph {
        self.glyph_at(ch, px, None)
    }

    /// `ch` at `px`, at `weight` (`wght` axis) when given and the font is
    /// variable (`None` keeps whatever weight the font was last set to, so
    /// a variable font should always be drawn with a weight). Weights are rounded to steps of 10 so animations reuse
    /// the cache.
    fn glyph_at(&mut self, ch: char, px: f32, weight: Option<f32>) -> &Glyph {
        if self.glyphs.len() >= CACHE_MAX {
            self.glyphs.clear();
        }
        let weight = weight.map(|w| (w / 10.0).round() * 10.0);
        let key = (ch, px.to_bits(), weight.map_or(0, f32::to_bits));
        if let Some(w) = weight
            && self.weight != Some(w)
            && !self.glyphs.contains_key(&key)
            && self.font.set_variation(b"wght", w)
        {
            self.weight = Some(w);
        }
        let font = &self.font;
        // `px` is the em size (as in CSS); ab_glyph scales by the font's
        // full height (ascent − descent), which is larger than an em.
        let em_to_height = font
            .units_per_em()
            .map_or(1.0, |em| font.height_unscaled() / em);
        let scale = PxScale::from(px * em_to_height);
        self.glyphs.entry(key).or_insert_with(|| {
            let id = font.glyph_id(ch);
            let advance = font.as_scaled(scale).h_advance(id);
            let positioned = id.with_scale_and_position(scale, point(0.0, 0.0));
            let Some(outline) = font.outline_glyph(positioned) else {
                return Glyph {
                    left: 0,
                    top: 0,
                    width: 0,
                    height: 0,
                    coverage: Vec::new(),
                    advance,
                };
            };
            let bounds = outline.px_bounds();
            let (width, height) = (bounds.width() as usize, bounds.height() as usize);
            let mut coverage = vec![0u8; width * height];
            outline.draw(|x, y, c| {
                if let Some(cell) = coverage.get_mut(y as usize * width + x as usize) {
                    *cell = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            });
            Glyph {
                left: bounds.min.x as i32,
                top: bounds.min.y as i32,
                width,
                height,
                coverage,
                advance,
            }
        })
    }

    /// Width in pixels of `s` at `px` pixels per em.
    pub fn width(&mut self, s: &str, px: f32) -> f32 {
        s.chars().map(|ch| self.glyph(ch, px).advance).sum()
    }

    /// Advance of `ch` at `px` and `weight`.
    pub fn advance_at(&mut self, ch: char, px: f32, weight: f32) -> f32 {
        self.glyph_at(ch, px, Some(weight)).advance
    }

    /// Draw one character at `weight`, with its pen at `at` = `(x,
    /// baseline)` in pixels.
    pub fn draw_char(
        &mut self,
        pixmap: &mut Pixmap,
        ch: char,
        px: f32,
        weight: f32,
        at: (f32, f32),
        color: Color,
    ) {
        let glyph = self.glyph_at(ch, px, Some(weight));
        blit(pixmap, glyph, at.0, at.1, color);
    }

    /// Draw `s` centred on `cx`, with its baseline at `baseline` (pixels).
    /// The pixmap must be opaque, which it always is here.
    pub fn draw_centered(
        &mut self,
        pixmap: &mut Pixmap,
        s: &str,
        px: f32,
        cx: f32,
        baseline: f32,
        color: Color,
    ) {
        let mut pen = cx - self.width(s, px) / 2.0;
        for ch in s.chars() {
            let glyph = self.glyph(ch, px);
            blit(pixmap, glyph, pen, baseline, color);
            pen += glyph.advance;
        }
    }
}

/// Blend `glyph` in `color` with its pen at `pen` on `baseline` (pixels).
/// The pixmap must be opaque, which it always is here.
fn blit(pixmap: &mut Pixmap, glyph: &Glyph, pen: f32, baseline: f32, color: Color) {
    let (width, height) = (pixmap.width() as i32, pixmap.height() as i32);
    let left = pen.round() as i32 + glyph.left;
    let top = baseline.round() as i32 + glyph.top;
    let data = pixmap.data_mut();
    for row in 0..glyph.height {
        let y = top + row as i32;
        if !(0..height).contains(&y) {
            continue;
        }
        for col in 0..glyph.width {
            let x = left + col as i32;
            let a = u16::from(glyph.coverage[row * glyph.width + col]);
            if a == 0 || !(0..width).contains(&x) {
                continue;
            }
            let i = ((y * width + x) * 4) as usize;
            for (channel, value) in [color.r, color.g, color.b].into_iter().enumerate() {
                let dst = u16::from(data[i + channel]);
                data[i + channel] = ((u16::from(value) * a + dst * (255 - a)) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_and_draws_accented_text() {
        let Ok(mut text) = Text::load(Path::new(DEFAULT_FONT)) else {
            return; // No system font on this machine.
        };
        let narrow = text.width("i", 30.0);
        let wide = text.width("Señal: miércoles", 30.0);
        assert!(wide > narrow * 5.0);
        let mut pixmap = Pixmap::new(200, 60).unwrap_or_else(|| panic!("pixmap"));
        pixmap.fill(tiny_skia::Color::WHITE);
        text.draw_centered(&mut pixmap, "Ñandú", 30.0, 100.0, 40.0, Color::INK);
        assert!(
            pixmap.data().chunks_exact(4).any(|p| p[0] < 50),
            "some ink was drawn"
        );
    }

    #[test]
    fn the_dot_font_is_built_in_and_bolder_dots_cover_more() {
        let mut dots = Text::dots().unwrap_or_else(|e| panic!("{e}"));
        let ink = |text: &mut Text, weight: f32| {
            let mut pixmap = Pixmap::new(200, 120).unwrap_or_else(|| panic!("pixmap"));
            pixmap.fill(tiny_skia::Color::BLACK);
            text.draw_char(
                &mut pixmap,
                '8',
                100.0,
                weight,
                (50.0, 100.0),
                Color::hex(0xFFFFFF),
            );
            pixmap
                .data()
                .chunks_exact(4)
                .map(|p| u32::from(p[0]))
                .sum::<u32>()
        };
        let thin = ink(&mut dots, 100.0);
        let black = ink(&mut dots, 900.0);
        assert!(thin > 0, "thin dots still show");
        assert!(black > thin * 2, "{black} vs {thin}");
        assert!(dots.width("miércoles 19°", 40.0) > 0.0);
    }
}
