//! `get_time` tool — returns the system's local current time.
//!
//! This is the first concrete tool. It validates that Qwen 1.5B
//! follows the `[[TOOL name="get_time" args=""]]` directive we
//! embedded in the system prompt block. If the LLM doesn't emit the
//! marker reliably, this tool won't get called and we'll know to
//! re-engineer the prompt before adding the more complex tools
//! (`get_weather`, `web_search`, `run_command`).

use async_trait::async_trait;
use chrono::{Datelike, Local};

use super::time_narration::{month_narrate, narrate, weekday_narrate};
use crate::tools::{Tool, ToolError};

pub struct GetTime;

/// Find the substring value of a `field:` segment in the payload.
/// Returns the trimmed text after the colon, up to end-of-field.
/// Used by `user_facing_summary` to compose day/date without
/// duplicating string-scan logic.
fn extract_field(payload: &str, field_name: &str) -> Option<String> {
    let start = payload.find(field_name)? + field_name.len();
    let rest = &payload[start..];
    // field runs until the next ` — ` separator or end of string.
    let end = rest.find(" — ").unwrap_or(rest.len());
    let value = rest[..end].trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}


#[async_trait]
impl Tool for GetTime {
    fn name(&self) -> &'static str {
        "get_time"
    }

    fn description(&self) -> &'static str {
        // Keep this in the LLM's voice register: WHEN to use, not WHAT
        // it does internally. Spanish so it slots into the BMO system
        // prompt naturally.
        "Da la hora actual del sistema en formato HH:MM:SS, la fecha completa, el día de la semana, y una narración en español lista para decir al usuario (ej: \"son las ocho menos diez de la noche, hoy es lunes\"). Úsala cuando el usuario pregunte la hora, el momento actual, la fecha, o el día de la semana. No la uses para duraciones ni fechas pasadas/futuras."
    }

    fn parameter_schema(&self) -> &'static str {
        "ninguno — ignora los args"
    }

    async fn execute(&self, _args: &str) -> Result<String, ToolError> {
        let now = Local::now();
        // Structured output: HH:MM:SS + date + zone + day-of-week + month
        // name, plus a ready-to-use Spanish narration. Day-of-week and
        // month are resolved in Rust because Qwen 3B hallucinates them
        // from the ISO date ("viernes" when reality is "martes").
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
        let narration = narrate(hh, mm);
        Ok(format!(
            "Hora actual: {} — fecha {}{} — día: {} {} — narración: \"{}\"",
            time, date, tz_segment, weekday, month, narration
        ))
    }

    fn user_facing_summary(&self, result: &str) -> Option<String> {
        // Extract the narration field between the first `narración: "`
        // marker and the next unescaped quote. Falling back to the
        // whole result keeps us safe against future format changes.
        let start = result.find("narración: \"")? + "narración: \"".len();
        let rest = &result[start..];
        let end = rest.find('\"')?;
        let phrase = &rest[..end];
        // If the payload also carries a weekday field, weave it in so
        // questions like "qué día de la semana es" are answered in one
        // shot without the LLM having to invent anything.
        let weekday_segment = extract_field(result, "día:");
        let combined = match weekday_segment {
            Some(wd_phrase) => format!("{phrase}. Hoy es {wd_phrase}"),
            None => phrase.to_string(),
        };
        Some(combined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // Args are documented as "ninguno". Whatever the LLM sends,
        // we just ignore. The smoke test confirms that even with
        // arbitrary text the tool still returns the time string.
        let tool = GetTime;
        let out = tool
            .execute("absolutely anything — we should ignore this")
            .await
            .expect("execute must succeed");
        assert!(out.starts_with("Hora actual:"));
    }

    #[tokio::test]
    async fn execute_completes_quickly() {
        // Sanity check: the tool is sync-ish (clock read + format) and
        // should complete in well under the dispatcher's 5s timeout.
        let tool = GetTime;
        let start = std::time::Instant::now();
        let _ = tool.execute("").await.unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[tokio::test]
    async fn output_is_structured_for_llm_narration() {
        // We don't pin exact timestamps, but the result must carry
        // HH:MM:SS and a date in a parseable shape so the LLM can
        // narrate per the rules in BMO_SYSTEM_PROMPT.
        let tool = GetTime;
        let out = tool.execute("").await.unwrap();
        assert!(out.starts_with("Hora actual: "));
        // HH:MM:SS comes right after the prefix.
        let after_prefix = &out["Hora actual: ".len()..];
        let time_part = after_prefix.split(" — ").next().unwrap();
        assert!(
            time_part.len() >= 8 && time_part.as_bytes()[2] == b':'
                && time_part.as_bytes()[5] == b':',
            "expected HH:MM:SS shape, got {time_part:?}"
        );
        assert!(
            out.contains("fecha"),
            "output should include a date with 'fecha' marker"
        );
    }

    #[test]
    fn prompt_block_mentions_get_time_when_registered() {
        // Integration smoke for the wire step: register the real
        // GetTime in a fresh ToolRegistry, render the block the LLM
        // sees, and check the description / schema are present. If
        // the tool description drifts in a future commit and the LLM
        // fails to invoke get_time, this test still passes — it only
        // asserts the description is rendered.
        use crate::tools::ToolRegistry;
        use std::sync::Arc;
        let mut r = ToolRegistry::new();
        r.register(Arc::new(GetTime));
        let block = r.prompt_block();
        assert!(block.contains("get_time"), "block should name the tool");
        assert!(block.contains("ninguno"), "block should show the parameter schema");
        assert!(
            block.contains("hora actual"),
            "block should contain the tool's description trigger phrase"
        );

        // The tool description's day-of-week trigger phrase is part
        // of the rendered block, which is what makes the LLM reach
        // for get_time on a "qué día de la semana es" question.
        assert!(
            block.contains("día de la semana") || block.contains("semana"),
            "block should reference the day-of-week trigger phrase"
        );
    }
}
