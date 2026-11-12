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
    #[error("Inference failed: {0}")]
    InferenceFailed(String),
}

/// Trait for LLM inference engines.
pub trait LlmEngine: Send + Sync {
    /// Generate a response to a user message with conversation history.
    fn chat(&mut self, user_message: &str, history: &[ChatMessage]) -> Result<String, LlmError>;

    /// Structured-prompt completion. Builds the actual chat request
    /// internally using the engine's most efficient representation:
    ///   * Hailo: builds role/content JSON dicts and forwards them
    ///     along with `tools_json` to the LLM runtime's
    ///     `LLMGenerator::write(json_msgs, tools_json_strings)` path.
    ///   * CPU: routes through `chat()` with the canonical history path.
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

    /// Load whatever the engine needs so the first real request is fast.
    /// Called once in the background at startup; the default does nothing.
    fn warm_up(&mut self) -> Result<(), LlmError> {
        Ok(())
    }

    /// Like [`LlmEngine::complete_structured`], but calls `on_chunk` with
    /// each piece of the reply as soon as the engine produces it, so the
    /// caller can start speaking before generation ends. Returns the full
    /// reply, identical to the concatenated chunks.
    ///
    /// The default implementation does not stream: it generates the whole
    /// reply and passes it to `on_chunk` once. The Hailo engine overrides it.
    fn complete_structured_stream(
        &mut self,
        system_prompt: &str,
        history: &[ChatMessage],
        user_message: &str,
        tools_json: &[String],
        on_chunk: &mut dyn FnMut(&str),
    ) -> Result<String, LlmError> {
        let reply = self.complete_structured(system_prompt, history, user_message, tools_json)?;
        on_chunk(&reply);
        Ok(reply)
    }
}

/// No-op engine used only when the selected inference backend was not compiled.
#[cfg(any(not(feature = "llama"), not(feature = "hailo-llm")))]
pub struct NoopLlmEngine;

#[cfg(any(not(feature = "llama"), not(feature = "hailo-llm")))]
impl LlmEngine for NoopLlmEngine {
    fn chat(&mut self, _msg: &str, _history: &[ChatMessage]) -> Result<String, LlmError> {
        Ok(String::new())
    }
}

/// Holds the stable system prompt for stateless BMO turns.
///
/// The Hailo function-calling model is not reliable when prefixed with prior
/// turns. Each external message therefore starts with an empty history. Tool
/// dispatch may still build short-lived context within that single request.
pub struct ConversationManager {
    system_prompt: String,
}

impl ConversationManager {
    /// Create a stateless turn context with the given system prompt.
    pub fn new(system_prompt: String) -> Self {
        Self { system_prompt }
    }

    /// Build a prompt string from the system prompt and history for unit tests.
    #[cfg(test)]
    pub fn build_prompt(&self) -> String {
        prompt::build_chat_prompt(&self.system_prompt, &[], None)
    }

    /// Return a reference to the system prompt. Used by
    /// `tools::dispatch::chat_with_tools` so the dispatch can rebuild
    /// the prompt with tool descriptions appended without needing to
    /// store a separate copy of the prompt.
    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conversation_prompt_format() {
        let manager = ConversationManager::new("Eres BMO, un robot divertido.".into());
        let prompt = manager.build_prompt();
        assert!(prompt.contains("<|im_start|>system\nEres BMO"));
        assert!(prompt.ends_with("<|im_start|>assistant\n"));
    }

    #[cfg(any(not(feature = "llama"), not(feature = "hailo-llm")))]
    #[test]
    fn test_noop_engine() {
        let mut engine = NoopLlmEngine;
        let result = engine.chat("hola", &[]).unwrap();
        assert!(result.is_empty());
    }
}
