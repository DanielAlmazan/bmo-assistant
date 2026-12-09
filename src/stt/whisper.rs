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

        let mut params =
            whisper_rs::FullParams::new(whisper_rs::SamplingStrategy::Greedy { best_of: 1 });

        // Configure language
        if let Some(lang) = language {
            params.set_language(Some(lang));
        }

        // Disable translation — transcribe in source language
        params.set_translate(false);
        params.set_n_threads(4);
        params.set_token_timestamps(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        // No temperature fallback: when the greedy pass repeats itself
        // («No les. No les. No les.») whisper.cpp re-decoded up to five
        // times, which took a 3.7 s web clip to 34 s on the Pi. The
        // repetition is trimmed below instead.
        params.set_temperature_inc(0.0);
        if let Some(audio_ctx) = fitted_audio_ctx(audio.len()) {
            // Short command: size the encoder to the clip instead of
            // Whisper's fixed 30 s window. Measured on the Pi 5 with
            // ggml-small: «Enciende la luz del salón, por favor» (3.4 s)
            // went from 15 s to 2.2–2.9 s with the same transcription.
            params.set_audio_ctx(audio_ctx);
            params.set_single_segment(true);
            params.set_no_context(true);
        }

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

        let text = super::collapse_repeats(&super::strip_non_speech(text.trim()));
        // «Bimo» as heard → «BMO» as written (see `pronunciation`).
        Ok(crate::pronunciation::from_speech(&text).into_owned())
    }
}

/// Encoder frames per second of audio (Whisper: 1500 frames for 30 s).
const ENCODER_FRAMES_PER_SECOND: f64 = 50.0;
/// Margin over the clip length, so the last word is never cut.
const ENCODER_MARGIN: i32 = 64;
/// Whisper's full encoder context.
const ENCODER_MAX: i32 = 1500;

/// Encoder context for a clip of `samples` at 16 kHz, or `None` for clips
/// long enough to need the full 30 s window (long Telegram voice notes).
fn fitted_audio_ctx(samples: usize) -> Option<i32> {
    let seconds = samples as f64 / 16_000.0;
    let ctx = (seconds * ENCODER_FRAMES_PER_SECOND).ceil() as i32 + ENCODER_MARGIN;
    (ctx < ENCODER_MAX).then_some(ctx)
}

#[cfg(test)]
mod tests {
    use super::fitted_audio_ctx;

    #[test]
    fn short_commands_get_a_small_encoder_and_long_notes_the_full_one() {
        assert_eq!(fitted_audio_ctx(16_000 * 3), Some(150 + 64));
        assert_eq!(fitted_audio_ctx(8_000), Some(25 + 64));
        assert_eq!(fitted_audio_ctx(16_000 * 29), None);
        assert_eq!(fitted_audio_ctx(16_000 * 120), None);
    }
}
