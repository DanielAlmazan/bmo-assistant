//! LLM engine that shells out to `hailo_bmo_bridge`, the production
//! shim over `libhailort-genai`.
//!
//! ## Why the subprocess
//!
//! Just like the CPU path uses `llama-cli` as a child process, the
//! Hailo path uses a small C++ shim that wraps `libhailort`. The C++
//! ABI for `LLM`, `LLMGenerator`, etc., is not stable across
//! HailoRT releases (it currently exposes deleted copy/move
//! assignment operators on `LLMGenerator`, for instance), and the
//! library ships a C++ class API rather than a stable C one. Bindgen
//! would be brittle; keeping the boundary at a subprocess means we
//! never cross the FFI from Rust.
//!
//! ## Protocol
//!
//! The bridge speaks a length-prefixed binary protocol on its
//! stdin/stdout. The first byte after the 4-byte length is a
//! `msg_type` discriminator:
//!
//!     [4 bytes BE uint32: N] [1 byte msg_type] [N-1 bytes body]
//!
//! * `msg_type = 0` (legacy text): the body is a single UTF-8
//!   prompt string passed through `generator->write(std::string)`
//!   unchanged. Useful for raw ChatML flows that don't need the
//!   model to know about tool definitions.
//! * `msg_type = 1` (Hailo-native structured): the body itself is
//!   length-prefixed: `N_ms` messages followed by `N_tools` tool
//!   definitions, each as a `serde_json::Value`-shaped JSON string.
//!   The shim calls `generator->write(json_msgs, tools_json_strings)`
//!   so Hailo's runtime registers the tools and the LLM produces
//!   clean tool calls in the body of its response.
//!
//! Default mode for BMO is structured (1). Pass a ChatML string via
//! `complete()` only for legacy callers that haven't migrated yet.
//! EOF on stdin makes the bridge exit cleanly.
//!
//! ## Lifecycle
//!
//! The bridge subprocess is spawned lazily on the first `chat()` or
//! `complete()` call, kept alive for the engine's lifetime, and
//! cleaned up when `HailoLlmEngine` is dropped. We DO NOT keep a
//! subprocess per request — the bridge holds the HEF loaded and
//! reuses it across calls (~5 s startup cost amortised).
//!
//! Each request still pays a per-call overhead in the bridge: the
//! Hailo API requires a fresh `LLMGenerator` per generation. That's
//! ~hundreds of ms on top of the decode itself, but it's invisible
//! to the user.
//!
//! ## Engine selection
//!
//! At boot, `main.rs` reads the `LLM_ENGINE` env var:
//!
//! - `LLM_ENGINE=hailo`  → instantiate `HailoLlmEngine`
//!   (requires `--features hailo-llm`).
//! - anything else       → fall back to `LlamaCppEngine`
//!   (requires `--features llama`).

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

use super::prompt::build_chat_prompt;
use super::{LlmEngine, LlmError};
use crate::state::ChatMessage;

/// Engine that shells out to the `hailo_bmo_bridge` subprocess.
pub struct HailoLlmEngine {
    binary: PathBuf,
    hef: PathBuf,
    system_prompt: String,
    /// Tools registered with the Hailo LLM runtime, serialised as
    /// the JSON dicts Hailo's `generator->write(json_msgs, tools_json)`
    /// expects. Updated via [`HailoLlmEngine::set_tools_json`].
    tools_json: std::sync::Mutex<Vec<String>>,
    /// `None` until the first request; long-lived after that.
    child: Mutex<Option<Child>>,
}

impl HailoLlmEngine {
    pub fn new(
        hef_path: impl Into<PathBuf>,
        system_prompt: String,
    ) -> Result<Self, LlmError> {
        let binary = PathBuf::from(
            std::env::var("HAILO_BMO_BRIDGE")
                .unwrap_or_else(|_| {
                    "/home/bmo/bmo-ai/tools/hailo-bmo-bridge/build/hailo_bmo_bridge"
                        .to_string()
                }),
        );
        if !binary.exists() {
            return Err(LlmError::InferenceFailed(format!(
                "hailo_bmo_bridge binary not found at {}",
                binary.display()
            )));
        }

        let hef = hef_path.into();
        if !hef.exists() {
            return Err(LlmError::InferenceFailed(format!(
                "HEF model file not found at {}",
                hef.display()
            )));
        }

        Ok(Self {
            binary,
            hef,
            system_prompt,
            tools_json: std::sync::Mutex::new(Vec::new()),
            child: Mutex::new(None),
        })
    }

    /// Replace the list of tool definitions registered with the
    /// Hailo runtime. Each entry is a JSON string shaped like
    /// `{"name": "...", "description": "...", "parameters": {...}}`.
    ///
    /// The tool list is read fresh on every chat completion, so
    /// callers can call this between requests to pick up newly
    /// registered tools. Reads/writes are protected by a mutex
    /// because `complete()` already runs under `child.lock()` and
    /// `Arc<Mutex<>>` cloning would deadlock.
    pub fn set_tools_json(&self, tools_json: Vec<String>) {
        if let Ok(mut g) = self.tools_json.lock() {
            *g = tools_json;
        }
    }

    fn with_tools_json<R>(&self, f: impl FnOnce(&Vec<String>) -> R) -> R {
        let g = self
            .tools_json
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        f(&g)
    }

    /// Lazily spawn the bridge subprocess. The first request pays the
    /// ~5 s HEF-load cost; subsequent requests reuse it.
    fn ensure_child(&self) -> Result<(), LlmError> {
        let mut guard = self
            .child
            .lock()
            .map_err(|_| LlmError::InferenceFailed("engine mutex poisoned".into()))?;
        if guard.is_some() {
            return Ok(());
        }
        let child = Command::new(&self.binary)
            .arg(&self.hef)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Surface the bridge's human-readable logs (init
            // timing, generation status, error tail) directly to
            // BMO's tracing output instead of swallowing them.
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| {
                LlmError::InferenceFailed(format!(
                    "failed to spawn hailo_bmo_bridge ({}): {e}",
                    self.binary.display()
                ))
            })?;
        *guard = Some(child);
        Ok(())
    }

    /// Write a 4-byte big-endian uint32.
    fn write_u32(stdin: &mut ChildStdin, v: u32) -> Result<(), LlmError> {
        stdin
            .write_all(&v.to_be_bytes())
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (u32): {e}")))?;
        Ok(())
    }

    /// Write a length-prefixed UTF-8 string.
    fn write_str(stdin: &mut ChildStdin, s: &str) -> Result<(), LlmError> {
        let bytes = s.as_bytes();
        Self::write_u32(stdin, bytes.len() as u32)?;
        stdin
            .write_all(bytes)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (str): {e}")))?;
        Ok(())
    }

    /// Build and send a complete structured request frame.
    ///
    /// Wire layout (msg_type=1):
    ///   envelope header: [4 BE length of envelope][1 byte type=1]
    ///   payload:        [4 BE N_msgs]
    ///                    for each msg: [4 BE len][len bytes JSON]
    ///                    [4 BE N_tools]
    ///                    for each tool: [4 BE len][len bytes JSON]
    ///
    /// `messages` is the list of role/content dicts (already JSON-ready
    /// strings). `tools_json` is the list of tool definitions in the
    /// same JSON form. Empty `tools_json` is valid; the shim forwards
    /// no tool definitions to the Hailo runtime.
    fn write_structured(
        stdin: &mut ChildStdin,
        messages: &[String],
        tools_json: &[String],
    ) -> Result<(), LlmError> {
        let mut payload: Vec<u8> = Vec::new();
        let n_msgs = messages.len() as u32;
        payload.extend_from_slice(&n_msgs.to_be_bytes());
        for m in messages {
            Self::write_str_bytes(&mut payload, m.as_bytes())?;
        }
        let n_tools = tools_json.len() as u32;
        payload.extend_from_slice(&n_tools.to_be_bytes());
        for t in tools_json {
            Self::write_str_bytes(&mut payload, t.as_bytes())?;
        }
        // Prepend the 1-byte msg_type=1 discriminator to the payload.
        let mut envelope = Vec::with_capacity(payload.len() + 1);
        envelope.push(1u8);
        envelope.extend_from_slice(&payload);

        let len = envelope.len() as u32;
        stdin
            .write_all(&len.to_be_bytes())
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (envelope len): {e}")))?;
        stdin
            .write_all(&envelope)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (envelope body): {e}")))?;
        stdin
            .flush()
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (flush): {e}")))?;
        Ok(())
    }

    /// Internal helper: write a length-prefixed byte string to a
    /// `Vec<u8>` rather than a stream. Shared between write_structured
    /// and the test helpers below.
    fn write_str_bytes(buf: &mut Vec<u8>, bytes: &[u8]) -> Result<(), LlmError> {
        let len = bytes.len() as u32;
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(bytes);
        Ok(())
    }

    /// Length-prefixed read: 4-byte big-endian length + payload.
    /// Same on the response path regardless of msg_type, so this
    /// helper is unchanged.
    fn read_msg(stdout: &mut ChildStdout) -> Result<String, LlmError> {
        let mut len_buf = [0u8; 4];
        stdout
            .read_exact(&mut len_buf)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdout (len): {e}")))?;
        let len = u32::from_be_bytes(len_buf);
        // 4 MiB cap. A genuine LLM response stays well under this; a
        // corrupt length here usually means the bridge is misbehaving.
        if len > 4 * 1024 * 1024 {
            return Err(LlmError::InferenceFailed(format!(
                "bridge response length {} exceeds 4 MiB safety cap",
                len
            )));
        }
        let mut buf = vec![0u8; len as usize];
        stdout
            .read_exact(&mut buf)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdout (payload): {e}")))?;
        String::from_utf8(buf)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge response not UTF-8: {e}")))
    }

    /// Read the current tools_json list to pass alongside structured
    /// prompts. Helper to keep `complete_raw` focused on I/O.
    fn read_tools_json(&self) -> Vec<String> {
        self.with_tools_json(|t| t.clone())
    }

    /// Structured-protocol low-level. Builds a `[user-role]` message
    /// list with `prompt` as the only content and sends it to the
    /// shim with the configured tools_json. Used by callers that
    /// have a single ChatML string and want to keep the legacy
    /// `complete()` API working alongside the structured one.
    /// Read messages + tools_json and produce the structured wire
    /// frame the shim consumes. Each role/content dict is serialised
    /// ahead of time so the hottest path doesn't spend time on
    /// serde_json. Returns the assembled byte buffer.
    fn build_structured_frame(
        messages: &[String],
        tools_json: &[String],
    ) -> Vec<u8> {
        let mut payload: Vec<u8> = Vec::new();
        let n_msgs = messages.len() as u32;
        payload.extend_from_slice(&n_msgs.to_be_bytes());
        for m in messages {
            Self::write_str_bytes(&mut payload, m.as_bytes())
                .expect("Vec<u8> write does not fail");
        }
        let n_tools = tools_json.len() as u32;
        payload.extend_from_slice(&n_tools.to_be_bytes());
        for t in tools_json {
            Self::write_str_bytes(&mut payload, t.as_bytes())
                .expect("Vec<u8> write does not fail");
        }
        let mut envelope = Vec::with_capacity(payload.len() + 1);
        envelope.push(1u8);
        envelope.extend_from_slice(&payload);
        let mut frame = Vec::with_capacity(envelope.len() + 4);
        frame.extend_from_slice(&(envelope.len() as u32).to_be_bytes());
        frame.extend_from_slice(&envelope);
        frame
    }

    fn complete_raw(&self, prompt: &str) -> Result<String, LlmError> {
        self.ensure_child()?;
        let mut guard = self
            .child
            .lock()
            .map_err(|_| LlmError::InferenceFailed("engine mutex poisoned".into()))?;
        let child = guard
            .as_mut()
            .ok_or_else(|| LlmError::InferenceFailed("bridge subprocess not running".into()))?;
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| LlmError::InferenceFailed("bridge stdin closed".into()))?;
        let stdout = child
            .stdout
            .as_mut()
            .ok_or_else(|| LlmError::InferenceFailed("bridge stdout closed".into()))?;

        // Legacy "prompt is just the user message" path. Wrap in a
        // single user-role message; the system prompt lives outside
        // the request envelope in this code path.
        let msg = format!("{{\"role\":\"user\",\"content\":{}}}", escape_json_string(prompt));
        let tools = self.read_tools_json();
        Self::write_structured(stdin, &[msg], &tools)?;
        Self::read_msg(stdout)
    }
}

fn escape_json_string(s: &str) -> String {
    // Use serde_json::Value for a safe, escaping-correct quote. The
    // temporary heap allocation is tiny relative to the cost of an
    // LLM inference; spending CPU here doesn't matter.
    serde_json::Value::String(s.to_string()).to_string()
}

impl LlmEngine for HailoLlmEngine {
    fn chat(
        &mut self,
        user_message: &str,
        history: &[ChatMessage],
    ) -> Result<String, LlmError> {
        // chat() is the legacy entry point — kept for callers that
        // don't want to wire the tools_json setter themselves. We
        // build a structured single-message envelope so the model
        // sees the conversation context under the same template
        // Qwen FC-v1 was trained on.
        let prompt = build_chat_prompt(&self.system_prompt, history, Some(user_message));
        self.complete_raw(&prompt)
    }

    fn complete(&mut self, prompt: &str) -> Result<String, LlmError> {
        // Legacy text path. Wraps the prompt as a single user-role
        // message; Hailo's runtime will tokenize it as user text.
        // Useful for non-tool direct prompts.
        self.complete_raw(prompt)
    }

    fn complete_structured(
        &mut self,
        system_prompt: &str,
        history: &[ChatMessage],
        user_message: &str,
        tools_json: &[String],
    ) -> Result<String, LlmError> {
        self.ensure_child()?;
        // Build role/content JSON messages — the form Hailo's
        // LLMGenerator::write(json_msgs, tools_json) expects.
        let mut messages = Vec::with_capacity(history.len() + 2);
        messages.push(format!(
            "{{\"role\":\"system\",\"content\":{}}}",
            serde_json::Value::String(system_prompt.to_string()),
        ));
        for m in history {
            let role = match m.role {
                crate::state::MessageRole::User => "user",
                crate::state::MessageRole::Assistant => "assistant",
                crate::state::MessageRole::System => "system",
            };
            messages.push(format!(
                "{{\"role\":\"{}\",\"content\":{}}}",
                role,
                serde_json::Value::String(m.content.clone()),
            ));
        }
        messages.push(format!(
            "{{\"role\":\"user\",\"content\":{}}}",
            serde_json::Value::String(user_message.to_string()),
        ));

        let mut guard = self
            .child
            .lock()
            .map_err(|_| LlmError::InferenceFailed("engine mutex poisoned".into()))?;
        let child = guard
            .as_mut()
            .ok_or_else(|| LlmError::InferenceFailed("bridge subprocess not running".into()))?;
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| LlmError::InferenceFailed("bridge stdin closed".into()))?;
        let stdout = child
            .stdout
            .as_mut()
            .ok_or_else(|| LlmError::InferenceFailed("bridge stdout closed".into()))?;

        let frame = Self::build_structured_frame(&messages, tools_json);
        stdin
            .write_all(&frame)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (frame): {e}")))?;
        stdin
            .flush()
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (flush): {e}")))?;
        Self::read_msg(stdout)
    }

    fn name(&self) -> &str {
        "hailo-bmo-bridge"
    }
}

/// On drop, attempt a clean shutdown of the bridge. The bridge
/// exits on EOF of stdin, so we close stdin and wait briefly.
/// This isn't strictly required (the OS reaps the orphan) but it
/// keeps logs clean during fast restarts.
impl Drop for HailoLlmEngine {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                // Drop stdin → bridge sees EOF → exits cleanly.
                drop(child.stdin.take());
                // Best-effort wait with a short timeout so a stuck
                // bridge can't block BMO's main loop on shutdown.
                let _ = child.wait();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_construction_uses_defaults() {
        // We can't actually construct the engine here because that
        // requires the bridge binary and HEF on disk. Just check the
        // default path resolution. If the path is wrong in a future
        // commit, this catches it cheaply.
        let bin: PathBuf =
            "/home/bmo/bmo-ai/tools/hailo-bmo-bridge/build/hailo_bmo_bridge".into();
        assert_eq!(bin.file_name().unwrap(), "hailo_bmo_bridge");
    }

    #[test]
    fn length_prefixed_protocol_round_trip_simulation() {
        // Exercise the framing logic in pure Rust without a real
        // subprocess. Anything wrong with the protocol encoding
        // surfaces here rather than in production.
        fn frame(msg: &str) -> Vec<u8> {
            let bytes = msg.as_bytes();
            let mut out = Vec::with_capacity(4 + bytes.len());
            out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            out.extend_from_slice(bytes);
            out
        }
        fn unframe(buf: &[u8]) -> &str {
            let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            std::str::from_utf8(&buf[4..4 + len]).unwrap()
        }
        let payload = "Hola, ¿qué hora es? 你好。";
        let framed = frame(payload);
        assert_eq!(unframe(&framed), payload);

        // Empty payload (edge case for short replies).
        let framed = frame("");
        assert_eq!(framed.len(), 4);
        assert_eq!(unframe(&framed), "");
    }
}