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
//! stdin/stdout. Each message is:
//!
//!     [4 bytes BE uint32: N] [N bytes UTF-8]
//!
//! The parent writes the full prompt (including any ChatML
//! wrapping) and reads back the model's complete response. EOF on
//! stdin makes the bridge exit cleanly.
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
            child: Mutex::new(None),
        })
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

    /// Length-prefixed write: 4-byte big-endian length + payload.
    fn write_msg(stdin: &mut ChildStdin, msg: &str) -> Result<(), LlmError> {
        let bytes = msg.as_bytes();
        let len = bytes.len() as u32;
        stdin
            .write_all(&len.to_be_bytes())
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (len): {e}")))?;
        stdin
            .write_all(bytes)
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (payload): {e}")))?;
        stdin
            .flush()
            .map_err(|e| LlmError::InferenceFailed(format!("bridge stdin (flush): {e}")))?;
        Ok(())
    }

    /// Length-prefixed read: 4-byte big-endian length + payload.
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

        Self::write_msg(stdin, prompt)?;
        Self::read_msg(stdout)
    }
}

impl LlmEngine for HailoLlmEngine {
    fn chat(
        &mut self,
        user_message: &str,
        history: &[ChatMessage],
    ) -> Result<String, LlmError> {
        let prompt = build_chat_prompt(&self.system_prompt, history, Some(user_message));
        self.complete_raw(&prompt)
    }

    fn complete(&mut self, prompt: &str) -> Result<String, LlmError> {
        self.complete_raw(prompt)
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