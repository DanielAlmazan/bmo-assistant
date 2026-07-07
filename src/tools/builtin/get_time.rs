//! `get_time` tool — returns the system's local current time.
//!
//! This is the first concrete tool. It validates that Qwen 1.5B
//! follows the `[[TOOL name="get_time" args=""]]` directive we
//! embedded in the system prompt block. If the LLM doesn't emit the
//! marker reliably, this tool won't get called and we'll know to
//! re-engineer the prompt before adding the more complex tools
//! (`get_weather`, `web_search`, `run_command`).

use async_trait::async_trait;
use chrono::Local;

use super::time_narration::narrate;
use crate::tools::{Tool, ToolError};

pub struct GetTime;

#[async_trait]
impl Tool for GetTime {
    fn name(&self) -> &'static str {
        "get_time"
    }

    fn description(&self) -> &'static str {
        // Keep this in the LLM's voice register: WHEN to use, not WHAT
        // it does internally. Spanish so it slots into the BMO system
        // prompt naturally.
        "Da la hora actual del sistema en formato HH:MM:SS con la fecha, y una narración en español lista para decir al usuario (ej: \"son las ocho menos diez de la noche\"). Úsala SOLO cuando el usuario pregunte la hora o el momento actual. No la uses para duraciones ni fechas pasadas/futuras."
    }

    fn parameter_schema(&self) -> &'static str {
        "ninguno — ignora los args"
    }

    async fn execute(&self, _args: &str) -> Result<String, ToolError> {
        let now = Local::now();
        // Structured output: structured HH:MM:SS + date + zone (so any
        // backend can parse), PLUS a ready-to-use Spanish narration.
        // The narration lives in Rust instead of in the system prompt
        // because Qwen 1.5B ignored the rules and Qwen 3B was
        // inconsistent — pure-Rust gives us a deterministic phrase.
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
        let narration = narrate(hh, mm);
        Ok(format!(
            "Hora actual: {} — fecha {}{} — narración: \"{}\"",
            time, date, tz_segment, narration
        ))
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
    }
}
