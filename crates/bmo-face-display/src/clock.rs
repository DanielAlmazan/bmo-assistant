//! Clock card (swipe up): the time in big digits, the date and the
//! weather from `/api/weather`.

use bmo_face::Color;
use chrono::{Datelike, Timelike};
use serde_json::Value;
use tiny_skia::{Rect, Transform};

use crate::painter::{Painter, solid};
use crate::text::Text;

/// How long the card stays up.
pub const CLOCK_MS: f64 = 6_000.0;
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

/// Draw the card over whatever is on screen.
pub fn draw(
    painter: &mut Painter,
    text: &mut Text,
    now: chrono::DateTime<chrono::Local>,
    weather: Option<&Weather>,
) {
    let view = painter.view();
    let pixmap = painter.pixmap_mut();
    if let Some(all) = Rect::from_xywh(0.0, 0.0, pixmap.width() as f32, pixmap.height() as f32) {
        pixmap.fill_rect(
            all,
            &solid(Color::hex(0x121815), 1.0),
            Transform::identity(),
            None,
        );
    }
    let px = |size: f64| (size * view.scale) as f32;
    let (cx, y) = view.to_px(640.0, 330.0);
    text.draw_centered(
        pixmap,
        &format!("{:02}:{:02}", now.hour(), now.minute()),
        px(200.0),
        cx,
        y,
        WHITE,
    );
    let (cx, y) = view.to_px(640.0, 420.0);
    text.draw_centered(pixmap, &date_line(now.date_naive()), px(46.0), cx, y, SOFT);
    match weather {
        Some(weather) => {
            let (first, second) = weather.lines();
            let (cx, y) = view.to_px(640.0, 520.0);
            text.draw_centered(pixmap, &first, px(42.0), cx, y, WHITE);
            if !second.is_empty() {
                let (cx, y) = view.to_px(640.0, 580.0);
                text.draw_centered(pixmap, &second, px(36.0), cx, y, SOFT);
            }
        }
        None => {
            let (cx, y) = view.to_px(640.0, 520.0);
            text.draw_centered(pixmap, "…", px(42.0), cx, y, SOFT);
        }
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
    fn weather_lines_skip_unlikely_rain() {
        let w = Weather::from_api(
            &serde_json::json!({"now": 19, "sky": "Hay algunas nubes", "max": 22, "min": 12, "rain": 10}),
        );
        let (first, second) = w.map(|w| w.lines()).unwrap_or_default();
        assert_eq!(first, "19° · Hay algunas nubes");
        assert_eq!(second, "máx 22° · mín 12°");
    }
}
