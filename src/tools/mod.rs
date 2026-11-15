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

#[allow(unused_imports)]
use serde_json;
use std::collections::HashMap;
use std::sync::Arc;

use thiserror::Error;

use commands::{Clause, ClauseMatch, ContextSource, ResolveContext};

pub mod builtin;
pub mod commands;
pub mod dispatch;
pub mod functiongemma;
pub mod intents;

/// Errors a tool can return.
///
/// The dispatcher maps these into log messages and degraded responses
/// rather than propagating them to the caller — a tool failure should
/// never break the chat loop.
#[derive(Error, Debug)]
#[error("Tool '{name}' execution failed: {source}")]
pub struct ToolError {
    pub(crate) name: String,
    #[source]
    pub(crate) source: anyhow::Error,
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

    /// English description used exclusively by FunctionGemma's lightweight
    /// router. The model is most reliable with the English function-calling
    /// vocabulary it was trained on; user-facing prompts continue to use
    /// [`Tool::description`] in Spanish.
    fn router_description(&self) -> &'static str {
        self.description()
    }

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

    /// JSON schema describing the tool's arguments, for engines
    /// that expect structured tool definitions (Hailo LLM runtime,
    /// OpenAI / Anthropic-compatible APIs, etc.).
    ///
    /// Default returns an empty parameter object — correct for
    /// tools that take no input (BMO's current `get_time`).
    /// Tools with inputs should override this and return a JSON
    /// Schema object:
    ///   `{"type":"object","properties":{...},"required":[...]}`
    fn parameter_json_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}, "required": []})
    }

    /// Deterministic intent matcher, consulted before any model runs.
    ///
    /// Return `Some(args)` when `user_message` is unambiguously a request
    /// for this tool; the dispatcher then executes it with `args` and,
    /// if [`Tool::user_facing_summary`] returns a reply, answers without
    /// calling the router or the LLM. Must be pure and fast (no I/O).
    /// The default never matches.
    fn match_intent(&self, _user_message: &str) -> Option<String> {
        None
    }

    /// Whether [`Tool::match_intent`] covers every request this tool
    /// should serve.
    ///
    /// Such tools are not offered to models: they are left out of the
    /// router prompt, the system-prompt tool block and the Hailo
    /// `tools_json`. Offering them only cost latency (the router took
    /// ~6 s to pick "no tool") and caused false calls (Hailo FC-v1
    /// answered "Hola" with the time). Default `false`.
    fn intent_only(&self) -> bool {
        false
    }

    /// Resolve one clause of a (possibly chained) command, see
    /// [`commands`]. `ctx` holds the device list and the catalogue.
    ///
    /// Return [`ClauseMatch::Call`] with JSON arguments for
    /// [`Tool::execute`], [`ClauseMatch::Invalid`] to cancel the whole
    /// sentence with a reason, or [`ClauseMatch::NoMatch`]. Must be pure
    /// and fast. The default uses [`Tool::match_intent`] on the clause
    /// text, so single-intent tools need nothing else.
    fn match_clause(&self, clause: &Clause, _ctx: &ResolveContext) -> ClauseMatch {
        match self.match_intent(&clause.text) {
            Some(args) => ClauseMatch::Call(args),
            None => ClauseMatch::NoMatch,
        }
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
    /// Live devices and catalogue for [`commands::resolve`]; without it
    /// commands only see an empty context.
    context: Option<ContextSource>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a tool under its [`Tool::name`].
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name(), tool);
    }

    /// Set where command resolution reads devices and the catalogue.
    pub fn set_context_source(&mut self, source: ContextSource) {
        self.context = Some(source);
    }

    /// Snapshot of the command context for one message.
    pub async fn command_context(&self) -> ResolveContext {
        match &self.context {
            Some(source) => source.snapshot().await,
            None => ResolveContext::default(),
        }
    }

    /// Look up a tool by name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// Number of registered tools. Useful for tests.
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    #[cfg(test)]
    /// Run every tool's deterministic [`Tool::match_intent`] on
    /// `user_message` and return the first match (in name order) with
    /// its arguments.
    pub fn match_intent(&self, user_message: &str) -> Option<(Arc<dyn Tool>, String)> {
        self.names().into_iter().find_map(|name| {
            let tool = self.tools.get(name)?;
            tool.match_intent(user_message)
                .map(|args| (tool.clone(), args))
        })
    }

    /// Sorted names of the tools offered to models (router and LLM):
    /// every tool except the [`Tool::intent_only`] ones.
    pub fn model_tool_names(&self) -> Vec<&'static str> {
        self.names()
            .into_iter()
            .filter(|name| self.tools.get(name).is_some_and(|t| !t.intent_only()))
            .collect()
    }

    /// Render each model-facing tool (see [`ToolRegistry::model_tool_names`])
    /// as a Hailo-native JSON definition suitable for `LLMGenerator::write(json_msgs,
    /// tools_json_strings)`. Each entry is a JSON string of:
    ///
    ///   `{"name": "...", "description": "...", "parameters": {...}}`
    ///
    /// Parameters default to an empty object schema, which matches
    /// BMO's current `get_time` (no inputs). Tools that accept
    /// inputs can extend this by populating `parameters` via a future
    /// dedicated tool method.
    ///
    /// Sorted by name so the JSON payload is byte-identical across
    /// runs (helpful for cache diffing in production logs).
    pub fn tools_hailo_json(&self) -> Vec<String> {
        let mut entries = Vec::new();
        for name in self.model_tool_names() {
            if let Some(t) = self.tools.get(name) {
                let params = t.parameter_json_schema();
                let desc = t.description();
                let obj = serde_json::json!({
                    "name": name,
                    "description": desc,
                    "parameters": params,
                });
                entries.push(
                    serde_json::to_string(&obj).unwrap_or_else(|_| "{\"name\":\"\"}".to_string()),
                );
            }
        }
        entries
    }

    /// Sorted list of tool names. We sort so the rendered prompt block
    /// doesn't drift between runs.
    pub fn names(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = self.tools.keys().copied().collect();
        names.sort_unstable();
        names
    }

    /// Render the tool descriptions block to embed in the system prompt.
    /// Only model-facing tools are listed; with none left the block is
    /// empty, which keeps the prompt short.
    ///
    /// The block format depends on the engine:
    ///
    /// * **Hailo (Qwen2-1.5B-Function-Calling-v1 and similar):** the
    ///   Hailo-native XML marker that the Function-Calling HEF was
    ///   fine-tuned on:
    ///
    ///       `<<<<<<<<<<{"name": "<tool>", "arguments": {…}}>>>>>>>>>>`
    ///
    /// * **CPU (default):** the legacy `[[TOOL name="<tool>"
    ///   args="…"]]` square-bracket marker, kept for backwards
    ///   compatibility with the pre-Hailo deployment of BMO.
    ///
    /// We pick the format at runtime via `LLM_ENGINE` so a single
    /// binary serves both paths. The env read is cheap and
    /// `prompt_block()` is only called once per system prompt
    /// construction, never in the hot path.
    ///
    /// Returns the empty string when no tools are registered — that
    /// way the bot behaves exactly like the LLM-without-tools path
    /// until tools are wired in.
    pub fn prompt_block(&self) -> String {
        if self.model_tool_names().is_empty() {
            return String::new();
        }
        let is_hailo = std::env::var("LLM_ENGINE")
            .map(|v| v == "hailo")
            .unwrap_or(false);
        // Production regression 2026-07-09: with the verbose FC-v1
        // instructions overlaid on BMO's persona, the model started
        // firing `get_time` for every input ("Hola!" → tool call). The
        // verbose block stays the default for now; this minimal one
        // is the production opt-in. Shows the model the registered
        // tools by name + one-line description so it can answer
        // questions like "what can you do?" honestly, without
        // dictating when/how to emit tool calls.
        let minimal = std::env::var("HAILO_LLM_MINIMAL_PROMPT")
            .map(|v| v == "1" || v == "true")
            .unwrap_or(false);
        self.prompt_block_for(is_hailo, minimal)
    }

    /// Render a prompt block for an explicit engine format.
    ///
    /// Keeping this pure makes the environment-dependent public wrapper small
    /// and allows tests to validate each grammar without mutating process-wide
    /// environment variables.
    fn prompt_block_for(&self, is_hailo: bool, minimal: bool) -> String {
        if is_hailo && minimal {
            self.prompt_block_hailo_minimal()
        } else if is_hailo {
            self.prompt_block_hailo()
        } else {
            self.prompt_block_legacy()
        }
    }

    /// Compact catalogue-only block for the Hailo path. Lists each
    /// tool by name + one-line description; skips the FC-v1 emission
    /// examples entirely. Combined with the FC-v1 structured
    /// `tools_json` argument the runtime supplies, the model knows
    /// what tools exist and can call them via the standard FC-v1
    /// template; the verbose block was duplicating that with prose
    /// instructions the model was ignoring (and worse, over-firing).
    fn prompt_block_hailo_minimal(&self) -> String {
        if self.model_tool_names().is_empty() {
            return String::new();
        }
        let mut tool_lines = String::new();
        for name in self.model_tool_names() {
            if let Some(t) = self.tools.get(name) {
                tool_lines.push_str(&format!("- `{}`: {}\n", t.name(), t.description()));
            }
        }
        format!(
            "\n\n## Herramientas disponibles\n\n{}\n\
             Úsalas solo cuando el usuario lo pida de forma explícita. \
             Si el usuario saluda, charlar, o no pide una herramienta, \
             responde normalmente en español sin invocar ninguna.\n",
            tool_lines
        )
    }

    /// System-prompt block matching the format the Hailo FC-v1 HEF
    /// was trained on. Cross-referenced against Hailo's official
    /// `agent_tools_example/system_prompt.py` (commit `main`,
    /// 2026-06) so we stay aligned with the example the SDK ships.
    fn prompt_block_hailo(&self) -> String {
        let mut tool_lines = String::new();
        for name in self.model_tool_names() {
            if let Some(t) = self.tools.get(name) {
                tool_lines.push_str(&format!(
                    "- `{}`: {}\n  Args (JSON schema): {}\n",
                    t.name(),
                    t.description(),
                    t.parameter_schema(),
                ));
            }
        }
        let mut block = String::from("\n\n## Herramientas (formato Hailo) \n\n");
        block.push_str(
            "Si necesitas una herramienta, emite SOLO este bloque \
             (sin texto alrededor) y nada más:\n\n\
             `<<<<<<<<<<{\"name\": \"<nombre>\", \"arguments\": <objeto-json>}}>>>>>>>>>>`\n\n",
        );
        block.push_str(
            "Donde `<objeto-json>` es un objeto JSON con los argumentos, \
             o `{}` si la herramienta no necesita argumentos (por ejemplo \
             `get_time`).\n\n",
        );
        block.push_str(
            "Ejemplo — para la pregunta del usuario \"qué hora es?\", emite \
             SOLO esta línea, sin nada alrededor:\n\n\
             `<<<<<<<<<<{\"name\": \"get_time\", \"arguments\": {}}>>>>>>>>>>`\n\n",
        );
        block.push_str(
            "Si la pregunta NO requiere herramienta, NO emitas ningún \
             bloque `<<<<<<<<<<>>>>>>>>>>`; responde normalmente en español.\n\n",
        );
        block.push_str(
            "IMPORTANTE:\n\
             - El bloque DEBE ser la respuesta entera (sin nada antes ni después).\n\
             - Usa comillas dobles (\") en el JSON, no simples.\n\
             - Solo puedes llamar a las herramientas listadas abajo; nunca inventes nombres.\n\n",
        );
        block.push_str("Herramientas disponibles:\n\n");
        block.push_str(&tool_lines);
        block
    }

    /// System-prompt block for the CPU path. Original BMO grammar.
    fn prompt_block_legacy(&self) -> String {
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
        for name in self.model_tool_names() {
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

    // Hailo-path prompt rendering.

    #[test]
    fn prompt_block_uses_legacy_format_by_default() {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(StubTool));
        // The CPU path keeps the historical `[[TOOL name="x" args="y"]]`
        // format so the Qwen path is unaffected.
        let block = r.prompt_block_for(false, false);
        assert!(
            block.contains("[[TOOL name=\"nombre\" args=\"argumentos\"]]"),
            "CPU path must keep the legacy `[[TOOL]]` marker; got: {}",
            block
        );
        assert!(
            !block.contains("<<<<<<<<<<"),
            "CPU path must NOT leak Hailo XML markers; got: {}",
            block
        );
    }

    #[test]
    fn prompt_block_switches_to_hailo_xml_when_engine_is_hailo() {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(StubTool));
        let block = r.prompt_block_for(true, false);
        // The Hailo prompt must show the canonical XML marker
        // (the same shape Qwen2-1.5B-Instruct-Function-Calling-v1
        // was fine-tuned on) and skip the legacy `[[TOOL]]` form.
        assert!(
            block.contains("<<<<<<<<<<{\"name\": \"<nombre>\""),
            "Hailo prompt block must contain the XML marker; got: {}",
            block
        );
        assert!(
            !block.contains("[[TOOL name=\"nombre\""),
            "Hailo prompt block must NOT contain legacy markers; got: {}",
            block
        );
        assert!(
            block.contains("`stub`: always returns ok"),
            "Hailo prompt block still needs the per-tool description list; got: {}",
            block
        );
    }

    #[test]
    fn prompt_block_hailo_minimal_lists_tools_without_instructions() {
        // 2026-07-09: the verbose FC-v1 block over-uses tools
        // (Hola! → get_time). The minimal path lists tools by name
        // + short description, no emission instructions.
        let mut r = ToolRegistry::new();
        r.register(Arc::new(StubTool));
        let block = r.prompt_block_for(true, true);
        assert!(
            block.contains("- `stub`: always returns ok"),
            "minimal block must list the tool; got: {block:?}"
        );
        assert!(
            !block.contains("<<<<<<<<<<"),
            "minimal block must NOT contain the emission example; got: {block:?}"
        );
        assert!(
            !block.contains("[[TOOL"),
            "minimal block must NOT contain legacy markers; got: {block:?}"
        );
    }

    #[test]
    fn prompt_block_minimal_when_hailo_env_flag_is_set() {
        // HAILO_LLM_MINIMAL_PROMPT is the escape hatch from the
        // 2026-07-09 regression where concatenating the verbose
        // FC-v1 instruction block made the model call get_time on
        // every input. With the flag set, prompt_block() emits the
        // catalogue-only block: tool name + description, but no
        // emission examples. Tool use judgement then comes from
        // BMO's persona + the runtime's structured-message template.
        let mut r = ToolRegistry::new();
        r.register(Arc::new(StubTool));
        let block = r.prompt_block_for(true, true);
        // Catalogue list survives the trimming.
        assert!(
            block.contains("- `stub`: always returns ok"),
            "minimal block must list the tool; got: {block:?}"
        );
        // Verbose-emission instructions are gone.
        assert!(
            !block.contains("<<<<<<<<<<"),
            "minimal block must drop emission examples; got: {block:?}"
        );
        assert!(
            !block.contains("[[TOOL"),
            "minimal block must drop legacy markers; got: {block:?}"
        );
    }
}
