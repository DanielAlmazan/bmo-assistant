//! Subtitles under the face: what BMO is saying, and what it understood
//! from you (Whisper's transcription).

use bmo_face::Color;
use tiny_skia::{FillRule, PathBuilder};

use crate::painter::{Painter, solid};
use crate::text::Text;

/// What BMO said stays this long after the sentence ends.
const SAID_TAIL_MS: f64 = 1_500.0;
/// What it heard stays this long.
const HEARD_MS: f64 = 3_000.0;
/// Text size, view units.
const SIZE: f64 = 36.0;
/// Line height, view units.
const LINE: f64 = 46.0;
/// Widest line, view units.
const MAX_WIDTH: f64 = 1_000.0;
/// At most this many lines; the rest is cut with «…».
const MAX_LINES: usize = 2;

const SAID: Color = Color::hex(0xFFFFFF);
const HEARD: Color = Color::hex(0xDCEBD8);

/// Who the line belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// BMO is saying it.
    Said,
    /// BMO understood you saying it.
    Heard,
}

/// One subtitle on screen.
#[derive(Clone, Debug)]
pub struct Subtitle {
    text: String,
    kind: Kind,
    until: f64,
}

impl Subtitle {
    /// A sentence BMO starts saying now, lasting `duration_ms` of audio.
    pub fn said(text: &str, now: f64, duration_ms: f64) -> Option<Self> {
        Self::new(text, Kind::Said, now + duration_ms.max(0.0) + SAID_TAIL_MS)
    }

    /// What Whisper understood.
    pub fn heard(text: &str, now: f64) -> Option<Self> {
        Self::new(&format!("«{}»", text.trim()), Kind::Heard, now + HEARD_MS)
    }

    fn new(text: &str, kind: Kind, until: f64) -> Option<Self> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then_some(Self { text, kind, until })
    }

    /// When it disappears.
    pub fn deadline(&self) -> f64 {
        self.until
    }

    /// Draw it at the bottom of the view, on a dark band.
    pub fn draw(&self, painter: &mut Painter, text: &mut Text) {
        let view = painter.view();
        let px = (SIZE * view.scale) as f32;
        let max = (MAX_WIDTH * view.scale) as f32;
        let lines = wrap(&self.text, MAX_LINES, |s| text.width(s, px) <= max);
        if lines.is_empty() {
            return;
        }
        let height = LINE * lines.len() as f64 + 28.0;
        let top = 712.0 - height;
        let widest = lines
            .iter()
            .map(|l| f64::from(text.width(l, px)) / view.scale)
            .fold(0.0, f64::max);
        let half = widest / 2.0 + 30.0;
        let transform = view.transform();
        if let Some(band) = band(640.0 - half, top, 640.0 + half, top + height, 22.0) {
            painter.pixmap_mut().fill_path(
                &band,
                &solid(Color::INK, 0.55),
                FillRule::Winding,
                transform,
                None,
            );
        }
        let color = match self.kind {
            Kind::Said => SAID,
            Kind::Heard => HEARD,
        };
        for (i, line) in lines.iter().enumerate() {
            let (cx, baseline) = view.to_px(640.0, top + 14.0 + LINE * (i as f64 + 1.0) - 12.0);
            text.draw_centered(painter.pixmap_mut(), line, px, cx, baseline, color);
        }
    }
}

/// Break `text` into at most `max_lines` lines that `fits`, at spaces.
/// Overflow ends the last line with «…». Works on whole words (never byte
/// offsets), so accents are safe; a single word too long for a line gets a
/// line of its own.
pub fn wrap(text: &str, max_lines: usize, mut fits: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if current.is_empty() || fits(&candidate) {
            current = candidate;
            index += 1;
            continue;
        }
        lines.push(std::mem::take(&mut current));
        if lines.len() == max_lines {
            break;
        }
    }
    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
        current = String::new();
    }
    let overflow = index < words.len() || !current.is_empty();
    if overflow && let Some(last) = lines.last_mut() {
        while !last.is_empty() && !fits(&format!("{last}…")) {
            match last.rfind(' ') {
                Some(space) => last.truncate(space),
                None => break,
            }
        }
        last.push('…');
    }
    lines
}

fn band(x0: f64, y0: f64, x1: f64, y1: f64, r: f64) -> Option<tiny_skia::Path> {
    let (x0, y0, x1, y1, r) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32, r as f32);
    let mut b = PathBuilder::new();
    b.move_to(x0 + r, y0);
    b.line_to(x1 - r, y0);
    b.quad_to(x1, y0, x1, y0 + r);
    b.line_to(x1, y1 - r);
    b.quad_to(x1, y1, x1 - r, y1);
    b.line_to(x0 + r, y1);
    b.quad_to(x0, y1, x0, y1 - r);
    b.line_to(x0, y0 + r);
    b.quad_to(x0, y0, x0 + r, y0);
    b.close();
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of at most `n` characters (characters, not bytes).
    fn chars(n: usize) -> impl Fn(&str) -> bool {
        move |s: &str| s.chars().count() <= n
    }

    #[test]
    fn short_text_is_one_line() {
        assert_eq!(
            wrap("Son las tres y media.", 2, chars(30)),
            vec!["Son las tres y media."]
        );
    }

    #[test]
    fn wraps_at_spaces_with_accents_intact() {
        let lines = wrap(
            "Encendí la luz del salón y apagué la del baño",
            2,
            chars(24),
        );
        assert_eq!(
            lines,
            vec!["Encendí la luz del salón", "y apagué la del baño"]
        );
    }

    #[test]
    fn overflow_ends_with_an_ellipsis() {
        let lines = wrap(
            "uno dos tres cuatro cinco seis siete ocho nueve diez",
            2,
            chars(14),
        );
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'), "{lines:?}");
        assert!(lines.iter().all(|l| l.chars().count() <= 14), "{lines:?}");
    }

    #[test]
    fn empty_subtitles_are_not_shown() {
        assert!(Subtitle::said("   ", 0.0, 100.0).is_none());
        assert!(Subtitle::heard("hola", 0.0).is_some_and(|s| s.deadline() == HEARD_MS));
    }
}
