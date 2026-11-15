//! `get_time` tool — returns the system's local current time and
//! rescopes its user-facing reply to whatever the user actually
//! asked for.
//!
//! ## Execution
//!
//! `execute()` returns a structured payload with five fields:
//!
//! - `hora`        (HH:MM:SS technical)
//! - `fecha`       (YYYY-MM-DD ISO + TZ)
//! - `día`         (Spanish weekday, e.g. "miércoles")
//! - `mes`         (Spanish month name, e.g. "julio")
//! - `día del mes` (numeric day-of-month, e.g. "8")
//! - `narración`   (pre-baked Spanish time phrase, e.g.
//!   "son las doce y tres de la noche")
//!
//! All weekday/month/day-of-month derivations are made in Rust
//! (chrono + weekday_narrate) so the LLM never invents them. The
//! payload is structured line-by-line (separated by ` — `) so
//! `extract_field` can pull any sub-field by name.
//!
//! ## User-facing summary
//!
//! `user_facing_summary(user_message, result)` inspects the user's
//! question and includes ONLY the fields that were asked for. A
//! "qué hora es?" request gets just the time narration. A
//! "qué día de la semana es?" gets just the weekday. A combined
//! question gets both, joined cleanly. Multi-tool questions stay
//! in scope: there is no "trailing weekday" the user didn't ask
//! for.
//!
//! Scope detection is plain keyword matching against the
//! lower-cased user message. The vocabulary deliberately includes
//! the colloquial variants ("qué día es", "qué hora tienes",
//! "en qué mes estamos", etc.) so the LLM doesn't have to phrase
//! the question in a specific way for the right data to come back.

use async_trait::async_trait;
use chrono::{Datelike, Local};

use super::time_narration::{month_narrate, narrate, weekday_narrate};
use crate::tools::intents::{contains_phrase, is_time_query, normalize};
use crate::tools::{Tool, ToolError};

pub struct GetTime;

/// Pull the trimmed value out of a `field: value — ...` segment.
/// All payload separators are the same ` — ` so the same routine
/// works for every field. Returns `None` if the field label is
/// not present or its value is empty.
fn extract_field(payload: &str, field_name: &str) -> Option<String> {
    let start = payload.find(field_name)? + field_name.len();
    let rest = &payload[start..];
    let end = rest.find(" — ").unwrap_or(rest.len());
    let value = rest[..end].trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}

/// Which sub-fields of a get_time reply the user actually asked for.
/// Detected by matching keywords in the user message (case-insensitive,
/// accent-insensitive at the byte level only — Spanish accents keep
/// their UTF-8 bytes and the comparison compares whole substrings,
/// which is good enough for these short phrases).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Scope {
    time: bool,
    weekday: bool,
    day_of_month: bool,
    month: bool,
    date_full: bool,
}

impl Scope {
    fn is_empty(self) -> bool {
        !self.time && !self.weekday && !self.day_of_month && !self.month && !self.date_full
    }

    /// Inspect the user message and turn on whichever fields the user
    /// mentioned. Multi-word keywords are matched as substrings
    /// because the user phrasings vary ("qué hora es", "qué hora
    /// tienes", "dame la hora"). Each branch is a logical OR of the
    /// common Spanish variants; order doesn't matter.
    fn from_user_text(text: &str) -> Self {
        // Accent- and punctuation-insensitive: "que dia es" and
        // "¿Qué día es?" must scope the same way.
        let t = normalize(text);
        let mut s = Self::default();

        // Time — "hora", "qué hora ...", "qué hora es/tienes", etc.
        if contains_any(&t, &["hora", "horas"]) {
            s.time = true;
        }
        // Day of week — "día de la semana", "qué día es", or just
        // "qué día" without "del mes". The "del mes" branch below
        // overrides this for day-of-month queries.
        if contains_any(
            &t,
            &[
                "dia de la semana",
                "que dia es",
                "que dia estamos",
                "dia es hoy",
            ],
        ) {
            s.weekday = true;
        }
        // Day of month — explicit "día del mes" or "qué número".
        // Most natural in "en qué día del mes estamos" / "qué día
        // del mes es hoy".
        if contains_any(&t, &["dia del mes", "que numero del mes"]) {
            s.day_of_month = true;
        }
        // Month name — "en qué mes", "qué mes es", "mes actual".
        if contains_any(&t, &["que mes", "mes actual", "mes es hoy", "mes estamos"]) {
            s.month = true;
        }
        // Full date — "qué fecha" / "fecha de hoy" is the unambiguous
        // trigger that the user wants the full date.
        if contains_any(
            &t,
            &["fecha de hoy", "que fecha", "fecha actual", "fecha es hoy"],
        ) {
            s.date_full = true;
        }

        // Resolve overlaps explicitly: if the user said "qué día del mes"
        // they want the number, not the weekday. Likewise "qué fecha"
        // implies the full date, not just weekday or just day-of-month.
        if s.day_of_month {
            s.weekday = false;
        }
        if s.date_full {
            s.weekday = false;
            s.day_of_month = false;
        }

        // Default: if nothing matched, surface only the time — the
        // most common fallback. We never return `None` from the
        // surrounding user_facing_summary unless our scope is empty
        // AND the tool has nothing useful to say, which never
        // happens for get_time.
        if s.is_empty() {
            s.time = true;
        }
        s
    }
}

/// True if the normalized `haystack` contains ANY of the needles as
/// whole words (so "hora" does not match inside "ahora").
fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| contains_phrase(haystack, n))
}

#[async_trait]
impl Tool for GetTime {
    fn name(&self) -> &'static str {
        "get_time"
    }

    fn description(&self) -> &'static str {
        // Spanish; trigger phrases the LLM looks for. Includes time,
        // day of week, day of month, month, full date — five trigger
        // phrasings the user can use.
        "Da la hora actual del sistema, el día de la semana, el día del mes, el mes, la fecha completa, y una narración lista en español (ej: \"son las ocho menos diez de la noche\"). Úsala cuando el usuario pregunte por la hora, el día de la semana, el día del mes, el mes, o la fecha actual. NO la uses para duraciones, fechas pasadas/futuras ni chitchat. Reconoce frases tipo \"qué hora es\", \"qué día de la semana\", \"qué día del mes\", \"qué mes\", \"qué fecha\"."
    }

    fn router_description(&self) -> &'static str {
        "Gets the current time, date, weekday, month, and day of month. Use it when the user asks for the current time, date, weekday, month, or day of month."
    }

    fn parameter_schema(&self) -> &'static str {
        "ninguno — ignora los args"
    }

    fn match_intent(&self, user_message: &str) -> Option<String> {
        is_time_query(user_message).then(String::new)
    }

    fn intent_only(&self) -> bool {
        // The deterministic matcher answers time/date questions in
        // microseconds; offering the tool to Hailo FC-v1 made it answer
        // greetings with the time, and the router spent ~6 s per request.
        true
    }

    async fn execute(&self, _args: &str) -> Result<String, ToolError> {
        let now = Local::now();
        let hh: u32 = now.format("%H").to_string().parse().unwrap_or(0);
        let mm: u32 = now.format("%M").to_string().parse().unwrap_or(0);
        let time = now.format("%H:%M:%S").to_string();
        let date = now.format("%Y-%m-%d").to_string();
        let tz = now.format("%Z").to_string();
        let tz_segment = if tz.is_empty() {
            String::new()
        } else {
            format!(" ({})", tz)
        };
        let weekday = weekday_narrate(now.weekday());
        let month = month_narrate(now.month());
        let day_of_month = now.day();
        let narration = narrate(hh, mm);
        Ok(format!(
            "Hora actual: {}{} — fecha {} — día: {} — mes: {} — día del mes: {} — narración: \"{}\"",
            time, tz_segment, date, weekday, month, day_of_month, narration
        ))
    }

    fn user_facing_summary(&self, user_message: &str, result: &str) -> Option<String> {
        // Step 1: figure out which fields the user asked for.
        let scope = Scope::from_user_text(user_message);

        // Step 2: pull the field values out of the structured payload.
        // Borrow-checker-friendly: keep them as `Option<String>`
        // and clone/copy into the parts instead of moving, since
        // the same value might be referenced from multiple branches
        // (e.g. scope.date_full peeks at weekday+day_of_month+month).
        let mut parts: Vec<String> = Vec::new();
        let narration =
            extract_field(result, "narración:").map(|s| s.trim_matches('"').trim().to_string());
        let weekday = extract_field(result, "día:");
        let month = extract_field(result, "mes:");
        let day_of_month = extract_field(result, "día del mes:");

        // Step 3: assemble exactly the requested pieces, in a
        // natural Spanish order. Combined sentences use ", "
        // (Spanish list separator in conversational replies).
        if scope.time {
            if let Some(n) = narration.as_ref() {
                parts.push(n.clone());
            }
        }
        if scope.weekday {
            if let Some(wd) = weekday.as_ref() {
                parts.push(format!("hoy es {wd}"));
            }
        }
        if scope.day_of_month {
            if let Some(dm) = day_of_month.as_ref() {
                parts.push(format!("estamos a {dm}"));
            }
        }
        if scope.month {
            if let Some(m) = month.as_ref() {
                parts.push(format!("es el mes de {m}"));
            }
        }
        if scope.date_full {
            // "miércoles, 8 de julio" (no year; user rarely cares
            // about year for "qué fecha es"). Combine the three
            // bits when all available; otherwise leave parts empty
            // for this branch — we don't fake partial dates.
            match (
                weekday.as_deref(),
                day_of_month.as_deref(),
                month.as_deref(),
            ) {
                (Some(wd), Some(dm), Some(m)) => {
                    parts.push(format!("{wd}, {dm} de {m}"));
                }
                _ => {}
            }
        }

        if parts.is_empty() {
            // Scope default ensures we always ask for at least one
            // field, but if a future scope field yields nothing
            // usable, fall back to the narration alone.
            return narration;
        }
        Some(parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper that simulates `user_facing_summary` against an
    /// arbitrary user message and the structured payload get_time
    /// produces today. Returns the rendered reply or panics on
    /// `None`.
    fn render(user_message: &str) -> String {
        let tool = GetTime;
        let payload = tokio_test::block_on(async { tool.execute("").await.unwrap() });
        tool.user_facing_summary(user_message, &payload)
            .expect("must produce a reply")
    }

    #[tokio::test]
    async fn execute_returns_a_string_with_time_prefix() {
        let tool = GetTime;
        let out = tool.execute("").await.expect("execute must succeed");
        assert!(
            out.starts_with("Hora actual:"),
            "output should start with the documented marker, got: {out:?}"
        );
    }

    #[tokio::test]
    async fn execute_ignores_args() {
        let tool = GetTime;
        let out = tool
            .execute("absolutely anything — we should ignore this")
            .await
            .expect("execute must succeed");
        assert!(out.starts_with("Hora actual:"));
    }

    #[tokio::test]
    async fn execute_completes_quickly() {
        let tool = GetTime;
        let start = std::time::Instant::now();
        let _ = tool.execute("").await.unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[tokio::test]
    async fn output_is_structured_for_llm_narration() {
        let tool = GetTime;
        let out = tool.execute("").await.unwrap();
        assert!(out.starts_with("Hora actual: "));
        let after_prefix = &out["Hora actual: ".len()..];
        let time_part = after_prefix.split(" — ").next().unwrap();
        assert!(
            time_part.len() >= 8
                && time_part.as_bytes()[2] == b':'
                && time_part.as_bytes()[5] == b':',
            "expected HH:MM:SS shape, got {time_part:?}"
        );
        assert!(out.contains("fecha"), "output missing date");
        assert!(out.contains("día:"), "output missing weekday label");
        assert!(out.contains("mes:"), "output missing month label");
        assert!(
            out.contains("día del mes:"),
            "output missing day-of-month label"
        );
        assert!(out.contains("narración:"), "output missing narration");
    }

    #[test]
    fn scope_time_only_does_not_leak_weekday() {
        // Production feedback: previously the reply always included
        // weekday even when the user only asked for the hour. Guard
        // against regressing into that mode.
        let s = Scope::from_user_text("BMO, qué hora es?");
        assert!(s.time);
        assert!(!s.weekday);
        assert!(!s.day_of_month);
        assert!(!s.month);
        assert!(!s.date_full);

        let rendered = render("BMO, qué hora es?");
        let lower = rendered.to_lowercase();
        // Use the universal narration suffix as detector: every
        // Spanish time phrase produced by `narrate()` ends with one
        // of these (no matter whether the hour is "la una" or "las
        // dos" or "es medianoche").
        assert!(
            is_time_narration(&lower),
            "rendered must be a Spanish time narration, got: {rendered:?}"
        );
        let weekdays = [
            "lunes",
            "martes",
            "miércoles",
            "jueves",
            "viernes",
            "sábado",
            "domingo",
        ];
        for wd in weekdays {
            assert!(
                !lower.contains(wd),
                "time-only reply leaked weekday {wd}: {rendered:?}"
            );
        }
    }

    #[test]
    fn scope_weekday_only_does_not_leak_time() {
        let s = Scope::from_user_text("qué día de la semana es hoy?");
        assert!(!s.time);
        assert!(s.weekday);

        let rendered = render("qué día de la semana es hoy?");
        assert!(
            rendered.starts_with("hoy es "),
            "weekday-only reply should start with 'hoy es', got: {rendered:?}"
        );
        // No narration phrase should appear.
        let lower = rendered.to_lowercase();
        assert!(
            !is_time_narration(&lower),
            "weekday-only reply leaked time narration: {rendered:?}"
        );
    }

    #[test]
    fn scope_day_of_month_includes_only_day_number() {
        let s = Scope::from_user_text("qué día del mes es hoy?");
        assert!(!s.time);
        assert!(!s.weekday);
        assert!(s.day_of_month);

        let rendered = render("qué día del mes es hoy?");
        assert!(
            rendered.starts_with("estamos a "),
            "day-of-month-only reply should start with 'estamos a', got: {rendered:?}"
        );
    }

    #[test]
    fn scope_combined_time_and_weekday() {
        let s = Scope::from_user_text("qué hora es? dime también el día de la semana");
        assert!(s.time);
        assert!(s.weekday);
        assert!(!s.day_of_month);

        let rendered = render("qué hora es? dime también el día de la semana");
        let lower = rendered.to_lowercase();
        assert!(is_time_narration(&lower));
        let weekdays = [
            "lunes",
            "martes",
            "miércoles",
            "jueves",
            "viernes",
            "sábado",
            "domingo",
        ];
        assert!(
            weekdays.iter().any(|w| lower.contains(w)),
            "expected weekday in combined reply, got: {rendered:?}"
        );
        assert!(
            rendered.contains(", "),
            "combined reply should join pieces with ', ', got: {rendered:?}"
        );
    }

    #[test]
    fn scope_full_date_includes_only_full_date() {
        let s = Scope::from_user_text("qué fecha es hoy?");
        assert!(!s.time);
        assert!(!s.weekday);
        assert!(!s.day_of_month);
        assert!(!s.month);
        assert!(s.date_full);

        let rendered = render("qué fecha es hoy?");
        let lower = rendered.to_lowercase();
        assert!(
            !is_time_narration(&lower),
            "date_full reply leaked time narration: {rendered:?}"
        );
        let months = [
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
        assert!(
            months.iter().any(|m| lower.contains(m)),
            "expected a month name in date_full reply, got: {rendered:?}"
        );
    }

    #[test]
    fn default_scope_falls_back_to_time() {
        // Truly ambiguous message ("hola, qué tal?") doesn't trigger
        // any specific scope. Our contract for tool implementations
        // is to never return None when we have relevant data, so we
        // fall back to the time narration — confirming only that
        // piece is present and weekday/day-of-month/month didn't
        // leak into the fallback.
        let rendered = render("hola, qué tal?");
        let lower = rendered.to_lowercase();
        assert!(
            is_time_narration(&lower),
            "ambiguous message should fall back to time narration, got: {rendered:?}"
        );
        let weekdays = [
            "lunes",
            "martes",
            "miércoles",
            "jueves",
            "viernes",
            "sábado",
            "domingo",
        ];
        for wd in weekdays {
            assert!(
                !lower.contains(wd),
                "default-fallback reply leaked weekday {wd}: {rendered:?}"
            );
        }
        assert!(
            !lower.contains("estamos a ") && !lower.contains("mes de"),
            "default-fallback reply leaked day/month: {rendered:?}"
        );
    }

    #[test]
    fn get_time_is_intent_only_and_hidden_from_models() {
        use crate::tools::ToolRegistry;
        use std::sync::Arc;
        let mut r = ToolRegistry::new();
        r.register(Arc::new(GetTime));
        // Answered deterministically, so never offered to the router/LLM.
        assert!(r.model_tool_names().is_empty());
        assert_eq!(r.prompt_block(), "");
        assert!(r.tools_hailo_json().is_empty());
        // ...but still reachable through the intent matcher and by name.
        let (tool, args) = r.match_intent("¿Qué hora es?").expect("time intent");
        assert_eq!(tool.name(), "get_time");
        assert_eq!(args, "");
        assert!(r.match_intent("Cuéntame un chiste").is_none());
        assert!(r.get("get_time").is_some());
    }

    #[test]
    fn scope_ignores_missing_accents() {
        let s = Scope::from_user_text("que dia de la semana es");
        assert!(s.weekday && !s.time);
        let s = Scope::from_user_text("que fecha es hoy");
        assert!(s.date_full && !s.time);
        // "ahora" must not switch on the time field.
        let s = Scope::from_user_text("ahora dime que dia de la semana es");
        assert!(!s.time);
    }
}

/// Minimal `tokio_test::block_on`-style local helper so tests can
/// run synchronously without pulling `tokio-test` as a dependency.
/// `execute()` is async but never blocks; running it on a fresh
/// current-thread runtime is plenty.
#[cfg(test)]
mod tokio_test {
    pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime must build");
        rt.block_on(future)
    }
}

/// True if `s` contains a Spanish time narration produced by
/// `narrate()`. Uses substring (not ends_with) matching because
/// the user's reply for combined queries like "qué hora y día"
/// looks like `"la una menos once de la noche, hoy es miércoles"`
/// — narration in the middle, weekday after a comma.
/// Substring matching is robust enough here: these six suffixes
/// don't appear in normal conversational Spanish outside of a
/// time narration, so false positives are negligible.
#[cfg(test)]
fn is_time_narration(s: &str) -> bool {
    s.contains("de la mañana")
        || s.contains("de la tarde")
        || s.contains("de la noche")
        || s.contains("del mediodía")
        || s.contains("es medianoche")
        || s.contains("es mediodía")
}
