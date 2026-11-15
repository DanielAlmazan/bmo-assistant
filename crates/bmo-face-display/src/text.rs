//! Text for on-screen menus, subtitles and the clock, rasterised with
//! ab_glyph from a system font.
//!
//! ab_glyph keeps only the font file in memory and reads each glyph on
//! demand (fontdue parsed all ~6 000 DejaVu glyphs up front: ~20 MB).
//! Rasterised glyphs are cached per size, since subtitles are redrawn on
//! every animation frame while BMO talks.

use std::collections::HashMap;
use std::path::Path;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use anyhow::Context as _;
use bmo_face::Color;
use tiny_skia::Pixmap;

/// Default font: bold DejaVu, present on Raspberry Pi OS.
pub const DEFAULT_FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";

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
    glyphs: HashMap<(char, u32), Glyph>,
}

impl Text {
    /// Load a TrueType/OpenType font file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read font {}", path.display()))?;
        let font = FontVec::try_from_vec(bytes)
            .map_err(|e| anyhow::anyhow!("parse font {}: {e}", path.display()))?;
        Ok(Self {
            font,
            glyphs: HashMap::new(),
        })
    }

    fn glyph(&mut self, ch: char, px: f32) -> &Glyph {
        if self.glyphs.len() >= CACHE_MAX {
            self.glyphs.clear();
        }
        let font = &self.font;
        // `px` is the em size (as in CSS); ab_glyph scales by the font's
        // full height (ascent − descent), which is larger than an em.
        let em_to_height = font
            .units_per_em()
            .map_or(1.0, |em| font.height_unscaled() / em);
        let scale = PxScale::from(px * em_to_height);
        self.glyphs.entry((ch, px.to_bits())).or_insert_with(|| {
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
        let (width, height) = (pixmap.width() as i32, pixmap.height() as i32);
        let baseline = baseline.round() as i32;
        for ch in s.chars() {
            let glyph = self.glyph(ch, px);
            let left = pen.round() as i32 + glyph.left;
            let top = baseline + glyph.top;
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
            pen += glyph.advance;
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
}
