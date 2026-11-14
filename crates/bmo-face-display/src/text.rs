//! Text for on-screen menus, rasterised with fontdue from a system font.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context as _;
use bmo_face::Color;
use fontdue::{Font, FontSettings, Metrics};
use tiny_skia::Pixmap;

/// Default font: bold DejaVu, present on Raspberry Pi OS.
pub const DEFAULT_FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";

/// A loaded font plus a cache of rasterised glyphs.
pub struct Text {
    font: Font,
    glyphs: HashMap<(char, u32), (Metrics, Vec<u8>)>,
}

impl Text {
    /// Load a TrueType/OpenType font file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read font {}", path.display()))?;
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("parse font {}: {e}", path.display()))?;
        Ok(Self { font, glyphs: HashMap::new() })
    }

    fn glyph(&mut self, ch: char, px: f32) -> &(Metrics, Vec<u8>) {
        let font = &self.font;
        self.glyphs.entry((ch, px.to_bits())).or_insert_with(|| font.rasterize(ch, px))
    }

    /// Width in pixels of `s` at `px` pixels per em.
    pub fn width(&mut self, s: &str, px: f32) -> f32 {
        s.chars().map(|ch| self.glyph(ch, px).0.advance_width).sum()
    }

    /// Draw `s` centred on `cx`, with its baseline at `baseline` (pixels).
    /// The pixmap must be opaque, which it always is here.
    pub fn draw_centered(&mut self, pixmap: &mut Pixmap, s: &str, px: f32, cx: f32, baseline: f32, color: Color) {
        let mut pen = cx - self.width(s, px) / 2.0;
        let (width, height) = (pixmap.width() as i32, pixmap.height() as i32);
        for ch in s.chars() {
            let (metrics, coverage) = self.glyph(ch, px).clone();
            let left = pen.round() as i32 + metrics.xmin;
            let top = baseline.round() as i32 - (metrics.height as i32 + metrics.ymin);
            let data = pixmap.data_mut();
            for row in 0..metrics.height {
                let y = top + row as i32;
                if !(0..height).contains(&y) {
                    continue;
                }
                for col in 0..metrics.width {
                    let x = left + col as i32;
                    let a = u16::from(coverage[row * metrics.width + col]);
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
            pen += metrics.advance_width;
        }
    }
}
