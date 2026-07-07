//! Speech-to-Text engine trait and implementations.
//!
//! ## Engines
//! - **Whisper**: OpenAI Whisper via `whisper-rs` (whisper.cpp bindings).
//!   Requires the `whisper` feature. Supports Spanish and 99+ other languages.
//! - **Noop**: Dummy engine for testing without hardware/GPU.

#[cfg(feature = "whisper")]
pub mod whisper;

use thiserror::Error;

#[derive(Error, Debug)]
pub enum SttError {
    #[error("Model not loaded")]
    ModelNotLoaded,
    #[error("Transcription failed: {0}")]
    TranscriptionFailed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Engine that converts audio samples to text.
pub trait SpeechToTextEngine: Send + Sync {
    /// Transcribe audio samples (16 kHz, mono, f32 normalized [-1, 1])
    /// to text. The language can be auto-detected or specified.
    fn transcribe(&self, audio: &[f32], language: Option<&str>) -> Result<String, SttError>;

    /// Return the name/version of the engine.
    fn name(&self) -> &str;
}

/// No-op engine for testing without a real STT backend.
pub struct NoopSttEngine;

impl SpeechToTextEngine for NoopSttEngine {
    fn transcribe(&self, _audio: &[f32], _language: Option<&str>) -> Result<String, SttError> {
        Ok(String::new())
    }

    fn name(&self) -> &str {
        "noop"
    }
}

/// Convert i16 audio samples to f32 normalized [-1, 1].
pub fn i16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|&s| s as f32 / i16::MAX as f32).collect()
}

/// Convert f32 audio samples back to i16.
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| (s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_i16_to_f32_roundtrip() {
        let original: Vec<i16> = vec![0, 16384, -16384, i16::MAX, i16::MIN];
        let f32_samples = i16_to_f32(&original);
        let roundtrip = f32_to_i16(&f32_samples);

        for (orig, rt) in original.iter().zip(roundtrip.iter()) {
            assert!((*orig - *rt).abs() <= 1, "orig={orig}, rt={rt}");
        }
    }

    #[test]
    fn test_f32_clamping() {
        let samples = vec![2.0f32, -2.0, 0.5, -0.5];
        let clamped = f32_to_i16(&samples);
        assert_eq!(clamped[0], i16::MAX);          // 2.0 clamped to 1.0
        assert_eq!(clamped[1], -i16::MAX);         // -2.0 clamped to -1.0 → -32767
        assert!(clamped[2] > 0);                   // 0.5 → positive
        assert!(clamped[3] < 0);                   // -0.5 → negative
    }

    #[test]
    fn test_noop_engine() {
        let engine = NoopSttEngine;
        let result = engine.transcribe(&[0.0; 16000], Some("es")).unwrap();
        assert!(result.is_empty());
        assert_eq!(engine.name(), "noop");
    }
}
