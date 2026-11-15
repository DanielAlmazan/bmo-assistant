//! Weather from Open-Meteo (free, no API key) for the place set in
//! `config.toml` `[weather]`: "¿qué tiempo hace?", "¿va a llover
//! mañana?", "¿qué temperatura hace?".
//!
//! The forecast is cached for [`CACHE_TTL`], so repeated questions answer
//! without waiting for the network.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::config::WeatherConfig;
use crate::tools::commands::{Clause, ClauseMatch, ResolveContext};
use crate::tools::{Tool, ToolError};

/// How long a downloaded forecast is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(6);
/// Longest clause still treated as a weather question.
const MAX_WORDS: usize = 14;

/// Day asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Day {
    /// Today (and the current conditions).
    Today,
    /// Tomorrow.
    Tomorrow,
    /// The day after tomorrow.
    DayAfter,
}

/// Arguments of `get_weather`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeatherArgs {
    /// Which day.
    pub day: Day,
    /// The question is about rain ("¿va a llover?").
    pub rain: bool,
}

/// Current conditions and three daily forecasts.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Forecast {
    /// Conditions right now.
    pub current: Current,
    /// Today, tomorrow, the day after.
    pub daily: Daily,
}

/// Open-Meteo `current` block.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Current {
    /// Air temperature, °C.
    pub temperature_2m: f64,
    /// WMO weather code.
    pub weather_code: u8,
}

/// Open-Meteo `daily` block (parallel arrays, one entry per day).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Daily {
    /// WMO weather codes.
    pub weather_code: Vec<u8>,
    /// Maximum temperatures, °C.
    pub temperature_2m_max: Vec<f64>,
    /// Minimum temperatures, °C.
    pub temperature_2m_min: Vec<f64>,
    /// Highest hourly chance of precipitation, %.
    pub precipitation_probability_max: Vec<Option<f64>>,
}

/// Fetches and narrates the weather.
pub struct GetWeather {
    config: WeatherConfig,
    http: reqwest::Client,
    cache: Mutex<Option<(Instant, Forecast)>>,
}

impl GetWeather {
    /// Tool for the place in `config`.
    pub fn new(config: WeatherConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "weather: default HTTP client without timeout");
                reqwest::Client::new()
            });
        Self {
            config,
            http,
            cache: Mutex::new(None),
        }
    }

    async fn forecast(&self) -> anyhow::Result<Forecast> {
        let mut cache = self.cache.lock().await;
        if let Some((at, forecast)) = cache.as_ref() {
            if at.elapsed() < CACHE_TTL {
                return Ok(forecast.clone());
            }
        }
        let response = self
            .http
            .get("https://api.open-meteo.com/v1/forecast")
            .query(&[
                ("latitude", self.config.latitude.to_string()),
                ("longitude", self.config.longitude.to_string()),
                ("current", "temperature_2m,weather_code".to_string()),
                ("daily", "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max".to_string()),
                ("timezone", self.config.timezone.clone()),
                ("forecast_days", "3".to_string()),
            ])
            .send()
            .await?
            .error_for_status()?;
        let forecast: Forecast = response.json().await?;
        *cache = Some((Instant::now(), forecast.clone()));
        Ok(forecast)
    }
}

/// Weather at a glance, for screens (the clock on the Pi's face).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Glance {
    /// Place name from `[weather]`.
    pub place: String,
    /// Temperature now, whole °C.
    pub now: i64,
    /// Sky now, e.g. «Hay algunas nubes».
    pub sky: String,
    /// Today's maximum, whole °C.
    pub max: Option<i64>,
    /// Today's minimum, whole °C.
    pub min: Option<i64>,
    /// Today's highest chance of rain, %.
    pub rain: Option<i64>,
}

impl GetWeather {
    /// Current weather plus today's range (cached like the tool).
    pub async fn glance(&self) -> anyhow::Result<Glance> {
        let forecast = self.forecast().await?;
        Ok(glance_of(&self.config.place, &forecast))
    }
}

fn glance_of(place: &str, forecast: &Forecast) -> Glance {
    let daily = &forecast.daily;
    Glance {
        place: place.to_string(),
        now: forecast.current.temperature_2m.round() as i64,
        sky: crate::tools::builtin::domotics::capitalize(now_phrase(forecast.current.weather_code)),
        max: daily.temperature_2m_max.first().map(|t| t.round() as i64),
        min: daily.temperature_2m_min.first().map(|t| t.round() as i64),
        rain: daily
            .precipitation_probability_max
            .first()
            .copied()
            .flatten()
            .map(|p| p.round() as i64),
    }
}

const WEATHER_PHRASES: &[&str] = &[
    "que tiempo",
    "tiempo hace",
    "tiempo hara",
    "tiempo va a hacer",
    "el tiempo",
    "prevision",
    "pronostico",
    "temperatura",
    "cuantos grados",
    "que grados",
    "hace calor",
    "hace frio",
    "hara calor",
    "hara frio",
    "va a hacer calor",
    "va a hacer frio",
    "necesito paraguas",
    "coger paraguas",
    "llevar paraguas",
    "el paraguas",
];
const RAIN_WORDS: &[&str] = &[
    "llover",
    "llueve",
    "lloviendo",
    "llovera",
    "lluvia",
    "llueva",
    "paraguas",
];
/// "Tiempo" meaning duration, or temperatures that are not the weather.
const EXCLUSIONS: &[&str] = &[
    "cuanto tiempo",
    "mucho tiempo",
    "poco tiempo",
    "tiempo libre",
    "hace tiempo",
    "a tiempo",
    "al mismo tiempo",
    "tiempo de",
    "temperatura de la",
    "temperatura del",
    "cpu",
    "procesador",
];

#[async_trait::async_trait]
impl Tool for GetWeather {
    fn name(&self) -> &'static str {
        "get_weather"
    }

    fn description(&self) -> &'static str {
        "Da el tiempo de hoy, mañana o pasado mañana."
    }

    fn parameter_schema(&self) -> &'static str {
        r#"{"day":"today|tomorrow|day_after","rain":false}"#
    }

    fn intent_only(&self) -> bool {
        true
    }

    fn match_clause(&self, clause: &Clause, _ctx: &ResolveContext) -> ClauseMatch {
        if clause.words().count() > MAX_WORDS || clause.has_any(EXCLUSIONS) {
            return ClauseMatch::NoMatch;
        }
        let rain = clause.words().any(|w| RAIN_WORDS.contains(&w));
        if !rain && !clause.has_any(WEATHER_PHRASES) {
            return ClauseMatch::NoMatch;
        }
        let day = if clause.has("pasado manana") {
            Day::DayAfter
        } else if clause.has("manana") && !clause.has("por la manana") && !clause.has("esta manana")
        {
            Day::Tomorrow
        } else {
            Day::Today
        };
        match serde_json::to_string(&WeatherArgs { day, rain }) {
            Ok(json) => ClauseMatch::Call(json),
            Err(error) => {
                tracing::warn!(%error, "get_weather: could not encode arguments");
                ClauseMatch::NoMatch
            }
        }
    }

    async fn execute(&self, args: &str) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError {
            name: self.name().into(),
            source,
        };
        let args: WeatherArgs = serde_json::from_str(args).map_err(|e| fail(e.into()))?;
        let forecast = self.forecast().await.map_err(fail)?;
        weather_reply(&self.config.place, &args, &forecast)
            .ok_or_else(|| fail(anyhow::anyhow!("forecast is missing days")))
    }

    fn user_facing_summary(&self, _user_message: &str, result: &str) -> Option<String> {
        Some(result.to_string())
    }
}

/// "está despejado" — for the current conditions.
fn now_phrase(code: u8) -> &'static str {
    match code {
        0 => "está despejado",
        1 => "hay algunas nubes",
        2 => "está parcialmente nuboso",
        3 => "está nublado",
        45 | 48 => "hay niebla",
        51 | 53 | 55 | 56 | 57 => "está lloviznando",
        61 | 63 | 66 => "está lloviendo",
        65 | 67 => "llueve con fuerza",
        71 | 73 | 75 | 77 | 85 | 86 => "está nevando",
        80 | 81 | 82 => "hay chubascos",
        95 | 96 | 99 => "hay tormenta",
        _ => "hace un tiempo raro",
    }
}

/// "despejado" / "con lluvia" — for a day.
fn day_phrase(code: u8) -> &'static str {
    match code {
        0 => "despejado",
        1 => "con algunas nubes",
        2 => "parcialmente nuboso",
        3 => "nublado",
        45 | 48 => "con niebla",
        51 | 53 | 55 | 56 | 57 => "con llovizna",
        61 | 63 | 66 => "con lluvia",
        65 | 67 => "con lluvia fuerte",
        71 | 73 | 75 | 77 | 85 | 86 => "con nieve",
        80 | 81 | 82 => "con chubascos",
        95 | 96 | 99 => "con tormenta",
        _ => "variable",
    }
}

/// Whole degrees as words Piper reads well ("menos 2").
fn degrees(value: f64) -> String {
    let rounded = value.round() as i64;
    if rounded < 0 {
        format!("menos {}", -rounded)
    } else {
        rounded.to_string()
    }
}

/// Spoken weather for `args`. `None` if the forecast lacks that day.
pub fn weather_reply(place: &str, args: &WeatherArgs, forecast: &Forecast) -> Option<String> {
    let index = match args.day {
        Day::Today => 0,
        Day::Tomorrow => 1,
        Day::DayAfter => 2,
    };
    let daily = &forecast.daily;
    let code = *daily.weather_code.get(index)?;
    let max = degrees(*daily.temperature_2m_max.get(index)?);
    let min = degrees(*daily.temperature_2m_min.get(index)?);
    let rain = daily
        .precipitation_probability_max
        .get(index)
        .copied()
        .flatten()
        .map(|p| p.round() as i64);
    let when = match args.day {
        Day::Today => "hoy",
        Day::Tomorrow => "mañana",
        Day::DayAfter => "pasado mañana",
    };

    if args.rain {
        let Some(chance) = rain else {
            return Some(format!(
                "No tengo la probabilidad de lluvia de {when} en {place}."
            ));
        };
        let answer = match chance {
            0..=19 => format!("No parece que vaya a llover {when} en {place}"),
            20..=49 => format!("Puede que llueva {when} en {place}"),
            _ => format!("Sí, es probable que llueva {when} en {place}"),
        };
        return Some(format!(
            "{answer}: la probabilidad es del {chance} por ciento."
        ));
    }

    let rain_text = rain
        .filter(|chance| *chance >= 20)
        .map(|chance| format!(", con un {chance} por ciento de probabilidad de lluvia"))
        .unwrap_or_default();
    Some(match args.day {
        Day::Today => format!(
            "Ahora en {place} hay {} grados y {}. Hoy, máxima de {max} y mínima de {min}{rain_text}.",
            degrees(forecast.current.temperature_2m),
            now_phrase(forecast.current.weather_code),
        ),
        _ => format!(
            "{} en {place}: {}, entre {min} y {max} grados{rain_text}.",
            crate::tools::builtin::domotics::capitalize(when),
            day_phrase(code),
        ),
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn glance_has_now_and_today() {
        let forecast: Forecast = serde_json::from_str(
            r#"{"current":{"temperature_2m":19.4,"weather_code":1},
                "daily":{"weather_code":[1,61,0],"temperature_2m_max":[22.2,18.0,-0.4],
                "temperature_2m_min":[11.6,9.0,-3.0],"precipitation_probability_max":[10,80,null]}}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let glance = glance_of("Alicante", &forecast);
        assert_eq!(glance.now, 19);
        assert_eq!(glance.sky, "Hay algunas nubes");
        assert_eq!(
            (glance.max, glance.min, glance.rain),
            (Some(22), Some(12), Some(10))
        );
    }

    use super::*;
    use crate::tools::commands::split_clauses;

    fn forecast() -> Forecast {
        serde_json::from_str(
            r#"{"current":{"temperature_2m":19.4,"weather_code":1},
                "daily":{"weather_code":[1,61,0],"temperature_2m_max":[22.2,18.0,-0.4],
                         "temperature_2m_min":[13.6,11.0,-3.2],"precipitation_probability_max":[5,80,null]}}"#,
        )
        .expect("sample forecast")
    }

    fn matched(text: &str) -> Option<WeatherArgs> {
        let tool = GetWeather::new(WeatherConfig::default());
        match tool.match_clause(&split_clauses(text).remove(0), &ResolveContext::default()) {
            ClauseMatch::Call(json) => serde_json::from_str(&json).ok(),
            _ => None,
        }
    }

    #[test]
    fn recognizes_weather_questions_only() {
        assert_eq!(
            matched("¿Qué tiempo hace?"),
            Some(WeatherArgs {
                day: Day::Today,
                rain: false
            })
        );
        assert_eq!(
            matched("¿va a llover mañana?"),
            Some(WeatherArgs {
                day: Day::Tomorrow,
                rain: true
            })
        );
        assert_eq!(
            matched("qué tiempo hará pasado mañana"),
            Some(WeatherArgs {
                day: Day::DayAfter,
                rain: false
            })
        );
        assert_eq!(
            matched("¿lloverá esta mañana?"),
            Some(WeatherArgs {
                day: Day::Today,
                rain: true
            })
        );
        assert_eq!(matched("¿cuánto tiempo falta para Navidad?"), None);
        assert_eq!(matched("hace tiempo que no te veo"), None);
        assert_eq!(matched("cuál es la temperatura de la CPU"), None);
        assert_eq!(matched("cuéntame un chiste"), None);
    }

    #[test]
    fn replies_are_spoken_spanish() {
        let f = forecast();
        let today = weather_reply(
            "Alicante",
            &WeatherArgs {
                day: Day::Today,
                rain: false,
            },
            &f,
        )
        .expect("today");
        assert_eq!(
            today,
            "Ahora en Alicante hay 19 grados y hay algunas nubes. Hoy, máxima de 22 y mínima de 14."
        );
        let rain = weather_reply(
            "Alicante",
            &WeatherArgs {
                day: Day::Tomorrow,
                rain: true,
            },
            &f,
        )
        .expect("rain");
        assert_eq!(
            rain,
            "Sí, es probable que llueva mañana en Alicante: la probabilidad es del 80 por ciento."
        );
        let later = weather_reply(
            "Alicante",
            &WeatherArgs {
                day: Day::DayAfter,
                rain: false,
            },
            &f,
        )
        .expect("later");
        assert_eq!(
            later,
            "Pasado mañana en Alicante: despejado, entre menos 3 y 0 grados."
        );
        let tomorrow = weather_reply(
            "Alicante",
            &WeatherArgs {
                day: Day::Tomorrow,
                rain: false,
            },
            &f,
        )
        .expect("tomorrow");
        assert!(
            tomorrow.contains("con lluvia") && tomorrow.contains("80 por ciento"),
            "{tomorrow}"
        );
    }
}
