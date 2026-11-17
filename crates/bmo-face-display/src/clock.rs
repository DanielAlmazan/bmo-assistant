//! Clock card (swipe up): the time in big digits, the date and the
//! weather from `/api/weather`, in the dot-matrix Doto font.
//!
//! The card looks like an LED panel switching on: while it slides in,
//! every character shows as faint unlit dots; once open, the digits light
//! up one by one while their dots swell (Doto's weight axis is the dot
//! size), then the date and the weather light up letter by letter. The
//! colon blinks every second, like a bedside clock.

use bmo_face::Color;
use chrono::{Datelike, Timelike};
use serde_json::Value;
use tiny_skia::{Rect, Transform};

use crate::painter::{Painter, solid};
use crate::text::Text;

/// How long the card stays up.
pub const CLOCK_MS: f64 = 10_000.0;
/// Weather older than this is fetched again.
pub const WEATHER_MAX_AGE_MS: f64 = 10.0 * 60_000.0;

const DAYS: [&str; 7] = [
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
    "domingo",
];
const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];
const WHITE: Color = Color::hex(0xFFFFFF);
const SOFT: Color = Color::hex(0xC9E4C3);
const BG: Color = Color::hex(0x121815);
/// Unlit dots: barely above the background.
const GHOST: Color = Color::hex(0x26332C);
/// Dot size of unlit characters (Doto `wght`, 100..=900).
const GHOST_WEIGHT: f32 = 250.0;

/// One line of the card and how it lights up.
struct Line {
    text: String,
    /// Em size in view units, and baseline (view units).
    size: f64,
    y: f64,
    color: Color,
    weight: f32,
    /// When it starts lighting up, ms after the card opened; `None` keeps
    /// it unlit.
    start: Option<f64>,
    /// Delay between characters and how long each takes, ms.
    stagger: f64,
    duration: f64,
}

impl Line {
    fn end(&self) -> f64 {
        self.start.map_or(0.0, |start| {
            start
                + self.stagger * self.text.chars().count().saturating_sub(1) as f64
                + self.duration
        })
    }

    /// How lit character `i` is (`0..=1`) at `t` ms after opening.
    fn lit(&self, i: usize, t: Option<f64>) -> f64 {
        match (self.start, t) {
            (Some(start), Some(t)) => {
                ((t - start - self.stagger * i as f64) / self.duration).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }
}

/// The card's animation clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reveal {
    /// When the card finished sliding in (ms); `None` while it slides.
    pub opened: Option<f64>,
    /// When the weather arrived (ms), if it has.
    pub weather_at: Option<f64>,
    /// The current time (ms).
    pub now: f64,
}

/// Ease out with a little overshoot, so dots «pop» as they light.
fn pop(p: f64) -> f64 {
    let (c1, c3) = (1.4, 2.4);
    let q = p - 1.0;
    1.0 + c3 * q * q * q + c1 * q * q
}

fn mix(a: Color, b: Color, p: f64) -> Color {
    let p = p.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * p).round() as u8;
    Color {
        r: ch(a.r, b.r),
        g: ch(a.g, b.g),
        b: ch(a.b, b.b),
    }
}

/// Whether the colon is lit at `millis` into the current second.
fn colon_on(millis: u32) -> bool {
    millis < 500
}

/// Milliseconds until the colon next blinks.
pub fn next_blink(millis: u32) -> f64 {
    let millis = millis.min(999);
    f64::from(if millis < 500 {
        500 - millis
    } else {
        1000 - millis
    })
}

/// Weather at a glance (`GET /api/weather`).
#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    now: i64,
    sky: String,
    max: Option<i64>,
    min: Option<i64>,
    rain: Option<i64>,
}

impl Weather {
    /// Parse the API reply.
    pub fn from_api(value: &Value) -> Option<Self> {
        Some(Self {
            now: value.get("now")?.as_i64()?,
            sky: value.get("sky")?.as_str()?.to_string(),
            max: value.get("max").and_then(Value::as_i64),
            min: value.get("min").and_then(Value::as_i64),
            rain: value.get("rain").and_then(Value::as_i64),
        })
    }

    fn lines(&self) -> (String, String) {
        let first = format!("{}° · {}", self.now, self.sky);
        let mut parts = Vec::new();
        if let (Some(max), Some(min)) = (self.max, self.min) {
            parts.push(format!("máx {max}° · mín {min}°"));
        }
        if let Some(rain) = self.rain.filter(|r| *r >= 20) {
            parts.push(format!("lluvia {rain} %"));
        }
        (first, parts.join(" · "))
    }
}

/// «sábado, 14 de noviembre».
pub fn date_line(date: impl Datelike) -> String {
    let day = DAYS[date.weekday().num_days_from_monday() as usize];
    let month = MONTHS[(date.month0() as usize).min(11)];
    format!("{day}, {} de {month}", date.day())
}

fn lines(
    now: chrono::DateTime<chrono::Local>,
    weather: Option<&Weather>,
    reveal: &Reveal,
) -> Vec<Line> {
    let opened = reveal.opened;
    let after = |ms: f64| opened.map(|_| ms);
    let mut out = vec![
        Line {
            text: format!("{:02}:{:02}", now.hour(), now.minute()),
            size: 230.0,
            y: 330.0,
            color: WHITE,
            weight: 800.0,
            start: after(0.0),
            stagger: 45.0,
            duration: 240.0,
        },
        Line {
            text: date_line(now.date_naive()),
            size: 54.0,
            y: 425.0,
            color: SOFT,
            weight: 900.0,
            start: after(210.0),
            stagger: 8.0,
            duration: 160.0,
        },
    ];
    match weather {
        Some(weather) => {
            let (first, second) = weather.lines();
            // Weather that arrives late lights up when it arrives.
            let start = match (opened, reveal.weather_at) {
                (Some(open), Some(at)) => Some((at - open).max(310.0)),
                (Some(_), None) => Some(310.0),
                (None, _) => None,
            };
            out.push(Line {
                text: first,
                size: 50.0,
                y: 525.0,
                color: WHITE,
                weight: 900.0,
                start,
                stagger: 8.0,
                duration: 160.0,
            });
            if !second.is_empty() {
                out.push(Line {
                    text: second,
                    size: 42.0,
                    y: 590.0,
                    color: SOFT,
                    weight: 900.0,
                    start: start.map(|s| s + 90.0),
                    stagger: 7.0,
                    duration: 160.0,
                });
            }
        }
        None => out.push(Line {
            text: "…".to_string(),
            size: 50.0,
            y: 525.0,
            color: SOFT,
            weight: 700.0,
            start: None,
            stagger: 0.0,
            duration: 1.0,
        }),
    }
    out
}

/// Draw the card over whatever is on screen with the dot-matrix font.
/// Returns true while it is still lighting up (draw again next frame).
pub fn draw(
    painter: &mut Painter,
    dots: &mut Text,
    now: chrono::DateTime<chrono::Local>,
    weather: Option<&Weather>,
    reveal: &Reveal,
) -> bool {
    let view = painter.view();
    let pixmap = painter.pixmap_mut();
    if let Some(all) = Rect::from_xywh(0.0, 0.0, pixmap.width() as f32, pixmap.height() as f32) {
        pixmap.fill_rect(all, &solid(BG, 1.0), Transform::identity(), None);
    }
    let t = reveal.opened.map(|open| reveal.now - open);
    let blink_on = colon_on(now.timestamp_subsec_millis());
    let lines = lines(now, weather, reveal);
    for (index, line) in lines.iter().enumerate() {
        let px = (line.size * view.scale) as f32;
        let (cx, baseline) = view.to_px(640.0, line.y);
        let width: f32 = line
            .text
            .chars()
            .map(|ch| dots.advance_at(ch, px, line.weight))
            .sum();
        let mut pen = cx - width / 2.0;
        for (i, ch) in line.text.chars().enumerate() {
            let lit = line.lit(i, t);
            let mut weight = GHOST_WEIGHT + (line.weight - GHOST_WEIGHT) * pop(lit) as f32;
            let mut color = mix(GHOST, line.color, lit);
            // The time's colon blinks once the digits are lit.
            if index == 0 && ch == ':' && lit >= 1.0 && !blink_on {
                (weight, color) = (GHOST_WEIGHT, GHOST);
            }
            let weight = weight.clamp(100.0, 900.0);
            // Keep the layout of the lit line: centre each glyph in its
            // final advance.
            let cell = dots.advance_at(ch, px, line.weight);
            let own = dots.advance_at(ch, px, weight);
            dots.draw_char(
                pixmap,
                ch,
                px,
                weight,
                (pen + (cell - own) / 2.0, baseline),
                color,
            );
            pen += cell;
        }
    }
    match t {
        Some(t) => lines.iter().any(|line| t < line.end()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_in_spanish() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 14).unwrap_or_default();
        assert_eq!(date_line(date), "sábado, 14 de noviembre");
    }

    #[test]
    fn characters_light_up_in_turn_and_the_colon_blinks() {
        let line = Line {
            text: "12:34".into(),
            size: 10.0,
            y: 0.0,
            color: WHITE,
            weight: 800.0,
            start: Some(100.0),
            stagger: 50.0,
            duration: 200.0,
        };
        assert_eq!(line.lit(0, None), 0.0, "sliding in: unlit");
        assert_eq!(line.lit(0, Some(50.0)), 0.0);
        assert_eq!(line.lit(0, Some(200.0)), 0.5);
        assert_eq!(line.lit(1, Some(200.0)), 0.25);
        assert_eq!(line.lit(4, Some(10_000.0)), 1.0);
        assert_eq!(line.end(), 100.0 + 4.0 * 50.0 + 200.0);
        assert!(pop(0.0).abs() < 1e-9 && (pop(1.0) - 1.0).abs() < 1e-9);
        assert!(pop(0.8) > 1.0, "overshoots a little");
        assert!(colon_on(0) && !colon_on(500));
        assert_eq!(next_blink(0), 500.0);
        assert_eq!(next_blink(700), 300.0);
    }

    #[test]
    fn draws_and_reports_when_it_is_done() {
        let Ok(mut dots) = Text::dots() else {
            panic!("built-in font");
        };
        let mut painter = Painter::new(320, 180).unwrap_or_else(|| panic!("pixmap"));
        let now = chrono::Local::now();
        let sliding = Reveal {
            opened: None,
            weather_at: None,
            now: 0.0,
        };
        assert!(!draw(&mut painter, &mut dots, now, None, &sliding));
        let opening = Reveal {
            opened: Some(0.0),
            weather_at: None,
            now: 100.0,
        };
        assert!(draw(&mut painter, &mut dots, now, None, &opening));
        let done = Reveal {
            opened: Some(0.0),
            weather_at: None,
            now: 10_000.0,
        };
        assert!(!draw(&mut painter, &mut dots, now, None, &done));
    }

    #[test]
    fn weather_lines_skip_unlikely_rain() {
        let w = Weather::from_api(
            &serde_json::json!({"now": 19, "sky": "Hay algunas nubes", "max": 22, "min": 12, "rain": 10}),
        );
        let (first, second) = w.map(|w| w.lines()).unwrap_or_default();
        assert_eq!(first, "19° · Hay algunas nubes");
        assert_eq!(second, "máx 22° · mín 12°");
    }
}
