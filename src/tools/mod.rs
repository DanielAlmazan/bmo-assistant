//! Tool calling abstraction for BMO.
//!
//! A [`Tool`] is a unit of work the LLM can ask BMO to perform on the
//! user's behalf: current time, weather, web search, controlled shell
//! commands, etc. Tools live independently of any specific integration
//! (Telegram, orchestrator, web UI) so adding a new capability doesn't
//! ripple through call sites — they go through [`chat_with_tools`].
//!
//! ## Layout
//! - `mod.rs` (this file): the [`Tool`] trait, [`ToolRegistry`], and
//!   the [`ToolError`] taxonomy.
//! - `dispatch.rs`: parsing the `[[TOOL name="..." args="..."]]`
//!   marker the LLM emits, executing the tool, feeding the result back
//!   so the LLM can produce a final natural-language answer.
//!
//! Concrete tools (`get_time`, `get_weather`, `web_search`,
//! `run_command`) live under `src/tools/builtin/` and get registered in
//! `main.rs` once this framework lands.
//!
//! [`chat_with_tools`]: crate::tools::dispatch::chat_with_tools

use std::collections::HashMap;
use std::sync::Arc;

use thiserror::Error;

pub mod dispatch;
pub mod builtin;

/// Errors a tool can return.
///
/// The dispatcher maps these into log messages and degraded responses
/// rather than propagating them to the caller — a tool failure should
/// never break the chat loop. So this type is exhaustive for tests but
/// in production you mostly see [`ToolError::ExecutionFailed`] and
/// [`ToolError::NotPermitted`].
#[derive(Error, Debug)]
pub enum ToolError {
    #[error("Unknown tool: {0}")]
    UnknownTool(String),

    #[error("Tool '{name}' rejected the arguments: {reason}")]
    InvalidArgs { name: String, reason: String },

    #[error("Tool '{name}' execution failed: {source}")]
    ExecutionFailed {
        name: String,
        source: anyhow::Error,
    },

    #[error("Tool '{name}' timed out after {seconds}s")]
    Timeout { name: String, seconds: u64 },

    #[error("Tool '{name}' not allowed by current policy")]
    NotPermitted { name: String },
}

/// A unit of work the LLM can invoke.
///
/// Tools are async because most of them do I/O (HTTP for weather/web,
/// process spawn for `run_command`, clock reads in `tokio` time).
/// `dyn Tool` is dispatched through `Arc<dyn Tool>` so the registry
/// can hold heterogeneous implementations.
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    /// Identifier the LLM uses in `[[TOOL name="<this>" args="..."]]`.
    fn name(&self) -> &'static str;

    /// One-line description the LLM sees in the system prompt. Should
    /// say WHEN to invoke the tool, not what the tool does internally
    /// (the LLM doesn't care about internals, only the trigger
    /// conditions).
    fn description(&self) -> &'static str;

    /// Description of the arguments the tool accepts. Free-form string
    /// the LLM is expected to encode inside `args="..."`. The framework
    /// does not validate the format — each tool parses its own.
    fn parameter_schema(&self) -> &'static str;

    /// Run the tool. The `args` string is whatever the LLM wrote inside
    /// the marker; the tool parses it itself.
    async fn execute(&self, args: &str) -> Result<String, ToolError>;

    /// Return the user-facing reply string if this tool's result already
    /// IS the answer to the user, no LLM synthesis needed.
    ///
    /// The dispatcher calls this immediately after `execute`. If it
    /// returns `Some(s)`, that `s` is the final chat response and the
    /// usual synthesis round (`"Integra el resultado..."`) is skipped.
    /// The default is `None` — every tool went through synthesis
    /// before this method existed.
    ///
    /// ## Why this exists
    ///
    /// Qwen 3B's synthesis step routinely invents data instead of
    /// using the tool result: it returns plausible-sounding time and
    /// day phrases that don't match the structured payload. By
    /// short-circuiting for tools whose payload already contains the
    /// complete answer (e.g. `get_time` with a pre-baked Spanish
    /// narration), we remove the failure mode at its source rather
    /// than fight it with stronger prompts.
    ///
    /// ## Contract
    /// - `user_message` is the original text from the user that
    ///   triggered this tool call. Implementations may use it to
    ///   decide which sub-fields of their payload to surface (e.g.
    ///   only "hora" if the user asked only for the time, not the
    ///   weekday). The raw user text is passed verbatim, including
    ///   any accents or casing the LLM-or-transcription preserved.
    /// - `result` is the exact string returned by `execute`.
    /// - Implementations must be deterministic; no I/O, no randomness.
    /// - The returned string should be ready to send verbatim (no
    ///   marker syntax, no debug prefixes).
    /// - Return `None` when the user's intent is unclear (no specific
    ///   trigger matched). The dispatcher will then fall through to
    ///   the synthesis round-trip with the LLM, which is fine for
    ///   chitchat but unreliable for data fields — so concrete tools
    ///   that *could* match a scope should err on returning `Some`
    ///   with at least the most relevant field, not `None`.
    fn user_facing_summary(&self, _user_message: &str, _result: &str) -> Option<String> {
        None
    }
}

/// Registry of tools available to the LLM.
///
/// The dispatcher consults this when it encounters a marker. Lookup is
/// by `Tool::name()`. Registration is last-write-wins on duplicate
/// names (silent replace; in main.rs we want a single ownership site).
#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<&'static str, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a tool under its [`Tool::name`].
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name(), tool);
    }

    /// Look up a tool by name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// Number of registered tools. Useful for tests.
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Sorted list of tool names. We sort so the rendered prompt block
    /// doesn't drift between runs.
    pub fn names(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = self.tools.keys().copied().collect();
        names.sort_unstable();
        names
    }

    /// Render the tool descriptions block to embed in the system prompt.
    ///
    /// Returns the empty string when no tools are registered — that
    /// way the bot behaves exactly like the LLM-without-tools path
    /// until tools are wired in.
    pub fn prompt_block(&self) -> String {
        if self.tools.is_empty() {
            return String::new();
        }
        let mut block = String::from(
            "\n\n## Herramientas\n\n\
             Si la pregunta del usuario requiere una herramienta, responde \
             con EXACTAMENTE una línea con este formato y NADA MÁS:\n\n\
             [[TOOL name=\"nombre\" args=\"argumentos\"]]\n\n\
             Ejemplo — si el usuario pregunta \"qué hora es?\", tu respuesta \
             debe ser SOLO la siguiente línea, sin texto alrededor:\n\n\
             [[TOOL name=\"get_time\" args=\"\"]]\n\n\
             Si la pregunta se responde sin herramienta, NO emitas ningún \
             marker; responde normalmente en español.\n\n\
             IMPORTANTE: el marker DEBE ser la respuesta entera. NO escribas \
             \"[get_time]\" (sin el formato completo) ni lo mezcles con otra frase.\n\n",
        );
        for name in self.names() {
            if let Some(t) = self.tools.get(name) {
                block.push_str(&format!(
                    "- `{}`: {}\n  Args: {}\n",
                    t.name(),
                    t.description(),
                    t.parameter_schema(),
                ));
            }
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct StubTool;

    #[async_trait::async_trait]
    impl Tool for StubTool {
        fn name(&self) -> &'static str {
            "stub"
        }
        fn description(&self) -> &'static str {
            "always returns ok"
        }
        fn parameter_schema(&self) -> &'static str {
            "ninguno"
        }
        async fn execute(&self, _args: &str) -> Result<String, ToolError> {
            Ok("ok".to_string())
        }
    }

    struct OtherStub;

    #[async_trait::async_trait]
    impl Tool for OtherStub {
        fn name(&self) -> &'static str {
            "other"
        }
        fn description(&self) -> &'static str {
            "second stub for sorting test"
        }
        fn parameter_schema(&self) -> &'static str {
            "ninguno"
        }
        async fn execute(&self, _args: &str) -> Result<String, ToolError> {
            Ok("ok".to_string())
        }
    }

    #[test]
    fn registry_register_get_len() {
        let mut r = ToolRegistry::new();
        assert_eq!(r.len(), 0);
        assert!(r.get("stub").is_none());
        r.register(Arc::new(StubTool));
        r.register(Arc::new(OtherStub));
        assert_eq!(r.len(), 2);
        assert!(r.get("stub").is_some());
        assert!(r.get("other").is_some());
        assert!(r.get("missing").is_none());
    }

    #[test]
    fn names_are_sorted() {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(OtherStub));
        r.register(Arc::new(StubTool));
        assert_eq!(r.names(), vec!["other", "stub"]);
    }

    #[test]
    fn prompt_block_empty_when_no_tools() {
        let r = ToolRegistry::new();
        assert_eq!(r.prompt_block(), "");
    }

    #[test]
    fn prompt_block_contains_each_tool() {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(StubTool));
        let block = r.prompt_block();
        assert!(block.contains("## Herramientas"));
        assert!(block.contains("[[TOOL name=\"nombre\" args=\"argumentos\"]]"));
        assert!(block.contains("- `stub`: always returns ok"));
        assert!(block.contains("Args: ninguno"));
    }

    #[test]
    fn last_register_wins_on_duplicate_name() {
        struct A;
        struct B;
        #[async_trait::async_trait]
        impl Tool for A {
            fn name(&self) -> &'static str {
                "dup"
            }
            fn description(&self) -> &'static str {
                "a"
            }
            fn parameter_schema(&self) -> &'static str {
                ""
            }
            async fn execute(&self, _: &str) -> Result<String, ToolError> {
                Ok("A".into())
            }
        }
        #[async_trait::async_trait]
        impl Tool for B {
            fn name(&self) -> &'static str {
                "dup"
            }
            fn description(&self) -> &'static str {
                "b"
            }
            fn parameter_schema(&self) -> &'static str {
                ""
            }
            async fn execute(&self, _: &str) -> Result<String, ToolError> {
                Ok("B".into())
            }
        }
        let mut r = ToolRegistry::new();
        r.register(Arc::new(A));
        r.register(Arc::new(B));
        assert!(r.prompt_block().contains("`dup`: b"));
    }
}
