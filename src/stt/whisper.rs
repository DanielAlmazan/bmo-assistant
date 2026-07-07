//! Whisper STT engine via `whisper-rs` (whisper.cpp bindings).
//!
//! ## Setup
//! 1. Enable the `whisper` feature in Cargo.toml.
//! 2. Download a Whisper model (ggml format) from:
//!    <https://huggingface.co/ggerganov/whisper.cpp>
//! 3. Recommended: `ggml-medium.bin` (~1.5GB) for Spanish.
//!    For Raspberry Pi 5 (8GB): `ggml-small.bin` (~500MB) works well.
//! 4. Place the model file in `models/` and configure `llm.model_path` in config.toml.

use super::{SpeechToTextEngine, SttError};
use std::path::Path;

/// Whisper STT engine.
pub struct WhisperStt {
    ctx: whisper_rs::WhisperContext,
}

impl WhisperStt {
    pub fn new<P: AsRef<Path>>(model_path: P) -> Result<Self, SttError> {
        let path = model_path.as_ref();
        tracing::info!("Loading Whisper model from {}", path.display());
        let ctx = whisper_rs::WhisperContext::new_with_params(
            path.to_string_lossy().as_ref(),
            whisper_rs::WhisperContextParameters::default(),
        )
        .map_err(|e| SttError::TranscriptionFailed(format!("Failed to load model: {e}")))?;

        Ok(Self { ctx })
    }
}

impl SpeechToTextEngine for WhisperStt {
    fn transcribe(&self, audio: &[f32], language: Option<&str>) -> Result<String, SttError> {
        if audio.is_empty() {
            return Ok(String::new());
        }

        let mut params = whisper_rs::FullParams::new(
            whisper_rs::SamplingStrategy::Greedy { best_of: 1 },
        );

        // Configure language
        if let Some(lang) = language {
            params.set_language(Some(lang));
        }

        // Disable translation — transcribe in source language
        params.set_translate(false);
        params.set_n_threads(4);
        params.set_token_timestamps(false);

        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| SttError::TranscriptionFailed(format!("Failed to create state: {e}")))?;

        state
            .full(params, audio)
            .map_err(|e| SttError::TranscriptionFailed(format!("Whisper inference failed: {e}")))?;

        let num_segments = state.full_n_segments();
        let mut text = String::new();
        for i in 0..num_segments {
            if let Some(segment) = state.get_segment(i) {
                if let Ok(segment_text) = segment.to_str_lossy() {
                    text.push_str(&segment_text);
                }
            }
        }

        Ok(text.trim().to_string())
    }

    fn name(&self) -> &str {
        "whisper"
    }
}
