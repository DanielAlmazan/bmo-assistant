//! Local LLM inference engine and conversation management.
//!
//! ## Engines
//! - **LlamaCpp**: inference via the upstream `llama-cli` binary
//!   (built from llama.cpp b4500, dropped in `tools/llama-cli`).
//!   Requires the `llama` feature so the engine type is wired in.
//! - **Hailo**: inference via `libhailort-genai` on a Hailo AI HAT.
//!   Implemented as a thin Rust wrapper around a C++ shim
//!   (`tools/hailo-bmo-bridge`) so the C++ ABI never crosses into
//!   Rust. Requires the `hailo-llm` feature.
//! - **Noop**: Dummy engine for testing.
//!
//! ## Internal structure of `llama_cpp`
//! - `invocation` — pure argv builder for the subprocess
//! - `parsing` — pure stdout extractor (with unit tests)
//! - `prompt`   — BMO's persona / system prompt
//! - `llama_cpp.rs` — the thin I/O orchestrator that ties them together

pub mod prompt;

#[cfg(feature = "llama")]
mod invocation;
#[cfg(feature = "llama")]
mod parsing;

#[cfg(feature = "llama")]
pub mod llama_cpp;

#[cfg(feature = "hailo-llm")]
pub mod hailo;

use crate::state::ChatMessage;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum LlmError {
    #[error("Model not loaded")]
    ModelNotLoaded,
    #[error("Inference failed: {0}")]
    InferenceFailed(String),
    #[error("Context overflow")]
    ContextOverflow,
}

/// Trait for LLM inference engines.
pub trait LlmEngine: Send + Sync {
    /// Generate a response to a user message with conversation history.
    fn chat(&mut self, user_message: &str, history: &[ChatMessage]) -> Result<String, LlmError>;

    /// Generate a response without history (raw completion).
    fn complete(&mut self, prompt: &str) -> Result<String, LlmError>;

    /// Engine identifier.
    fn name(&self) -> &str;

    /// Register the JSON tool definitions the engine should expose
    /// to the model. Default impl is a no-op (CPU engines parse the
    /// ChatML text prompt for tool markers instead). The Hailo
    /// engine overrides this so Hailo's LLM runtime knows about
    /// available tools and emits the correct marker grammar.
    fn set_tools_json(&self, _tools: Vec<String>) {
        // No-op by default. Engines that need structured tool
        // registration (Hailo) override this.
    }

    /// Structured-prompt completion. Builds the actual chat request
    /// internally using the engine's most efficient representation:
    ///   * Hailo: builds role/content JSON dicts and forwards them
    ///     along with `tools_json` to the LLM runtime's
    ///     `LLMGenerator::write(json_msgs, tools_json_strings)` path.
    ///   * CPU: serialises the inputs into a ChatML prompt string
    ///     and calls `complete()` (the historical path).
    ///
    /// Default implementation falls back to the ChatML path so
    /// every existing engine stays compatible.
    fn complete_structured(
        &mut self,
        system_prompt: &str,
        history: &[ChatMessage],
        user_message: &str,
        _tools_json: &[String],
    ) -> Result<String, LlmError> {
        // Default: route through `chat()` so the canonical ChatML
        // history assembly lives in one place. Engines that consume
        // structured inputs (Hailo) override this and ignore the
        // user-visible message — they construct their own frame.
        let _ = system_prompt;
        let _ = _tools_json;
        self.chat(user_message, history)
    }
}

/// No-op engine for testing.
pub struct NoopLlmEngine;

impl LlmEngine for NoopLlmEngine {
    fn chat(&mut self, _msg: &str, _history: &[ChatMessage]) -> Result<String, LlmError> {
        Ok(String::new())
    }

    fn complete(&mut self, _prompt: &str) -> Result<String, LlmError> {
        Ok(String::new())
    }

    fn name(&self) -> &str {
        "noop"
    }
}

/// Manages conversation context for BMO.
///
/// Keeps a sliding window of recent messages, injects the system prompt,
/// and formats the conversation using the model's chat template.
pub struct ConversationManager {
    system_prompt: String,
    history: Vec<ChatMessage>,
    max_messages: usize,
}

impl ConversationManager {
    /// Create a new conversation with the given system prompt.
    pub fn new(system_prompt: String, max_messages: usize) -> Self {
        Self {
            system_prompt,
            history: Vec::with_capacity(max_messages),
            max_messages,
        }
    }

    /// Create a ConversationManager whose history cap comes from the
    /// `BMO_MAX_HISTORY` env var (default 8 messages = 4 turns).
    ///
    /// Production regression 2026-07-09: the previous hardcoded cap
    /// of 20 messages with the FC-v1 1.5B HEF caused the model to
    /// degenerate into repeating its own previous sentence on long
    /// sessions — prefill grew past a few hundred tokens and attention
    /// drifted. 8 messages fits the typical "saludo -> herramienta ->
    /// pregunta -> respuesta -> herramienta" micro-session with room
    /// to spare, while keeping prefill short enough for the small
    /// model.
    pub fn from_env(system_prompt: String) -> Self {
        let max = std::env::var("BMO_MAX_HISTORY")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n >= 1)
            .unwrap_or(8);
        Self::new(system_prompt, max)
    }

    /// Add a user message to the chat history.
    pub fn add_user_message(&mut self, content: String) {
        self.history.push(ChatMessage {
            role: crate::state::MessageRole::User,
            content,
        });
        self.trim_history();
    }

    /// Add an assistant message to the chat history.
    pub fn add_assistant_message(&mut self, content: String) {
        self.history.push(ChatMessage {
            role: crate::state::MessageRole::Assistant,
            content,
        });
        self.trim_history();
    }

    /// Build a prompt string from the system prompt and history, leaving
    /// the conversation open at the assistant turn.
    /// Delegates to `prompt::build_chat_prompt` so we only have one
    /// canonical ChatML template in the codebase.
    pub fn build_prompt(&self) -> String {
        prompt::build_chat_prompt(&self.system_prompt, &self.history, None)
    }

    /// Clear conversation history (keep system prompt).
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// Return a copy of the current history.
    pub fn history(&self) -> &[ChatMessage] {
        &self.history
    }

    /// Return a reference to the system prompt. Used by
    /// `tools::dispatch::chat_with_tools` so the dispatch can rebuild
    /// the prompt with tool descriptions appended without needing to
    /// store a separate copy of the prompt.
    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    fn trim_history(&mut self) {
        while self.history.len() > self.max_messages {
            self.history.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conversation_prompt_format() {
        let manager = ConversationManager::new("Eres BMO, un robot divertido.".into(), 10);
        let prompt = manager.build_prompt();
        assert!(prompt.contains("<|im_start|>system\nEres BMO"));
        assert!(prompt.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn test_history_trimming() {
        let mut manager = ConversationManager::new("test".into(), 2);
        manager.add_user_message("1".into());
        manager.add_assistant_message("a".into());
        manager.add_user_message("2".into());
        manager.add_assistant_message("b".into());
        manager.add_user_message("3".into());

        // Should only keep last 2 messages
        assert_eq!(manager.history().len(), 2);
    }

    #[test]
    fn test_noop_engine() {
        let mut engine = NoopLlmEngine;
        let result = engine.chat("hola", &[]).unwrap();
        assert!(result.is_empty());
        assert_eq!(engine.name(), "noop");
    }

    #[test]
    fn test_from_env_caps_trim() {
        // The cap comes through ConversationManager::history(); the
        // public surface is via `from_env` -> new(_, max). Verify
        // the env var path by exercising trim behaviour.
        let prev = std::env::var("BMO_MAX_HISTORY").ok();
        unsafe {
            std::env::set_var("BMO_MAX_HISTORY", "4");
        }
        let mut mgr = ConversationManager::from_env("p".into());
        for i in 0..10 {
            mgr.add_user_message(format!("u{i}"));
        }
        match prev {
            Some(v) => unsafe {
                std::env::set_var("BMO_MAX_HISTORY", v);
            },
            None => unsafe {
                std::env::remove_var("BMO_MAX_HISTORY");
            },
        }
        assert_eq!(mgr.history().len(), 4, "BMO_MAX_HISTORY=4 must cap at 4");
    }
}
