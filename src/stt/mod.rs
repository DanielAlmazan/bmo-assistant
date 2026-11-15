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
}

/// No-op engine for testing without a real STT backend.
#[cfg(not(feature = "whisper"))]
pub struct NoopSttEngine;

#[cfg(not(feature = "whisper"))]
impl SpeechToTextEngine for NoopSttEngine {
    fn transcribe(&self, _audio: &[f32], _language: Option<&str>) -> Result<String, SttError> {
        Ok(String::new())
    }
}

/// Drop Whisper's non-speech annotations: `[música]`, `(risas)`, `*aplausos*`.
///
/// Whisper writes these when it hears no words (music, laughter, a
/// noise). Returns the text without them, or an empty string when nothing
/// spoken is left, so callers treat the clip as "nothing said" instead of
/// answering «[música]».
pub fn strip_non_speech(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut closing: Option<char> = None;
    for ch in text.chars() {
        match closing {
            Some(close) if ch == close => closing = None,
            Some(_) => {}
            None => match ch {
                '[' => closing = Some(']'),
                '(' => closing = Some(')'),
                '*' => closing = Some('*'),
                _ => out.push(ch),
            },
        }
    }
    let cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().any(char::is_alphanumeric) {
        cleaned
    } else {
        String::new()
    }
}

/// Convert i16 audio samples to f32 normalized [-1, 1].
pub fn i16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|&s| s as f32 / i16::MAX as f32)
        .collect()
}

/// Convert f32 audio samples back to i16.
#[cfg(test)]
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
    fn non_speech_annotations_are_not_words() {
        assert_eq!(strip_non_speech("[música]"), "");
        assert_eq!(strip_non_speech(" [RISA] (aplausos) "), "");
        assert_eq!(strip_non_speech("*música* ..."), "");
        assert_eq!(
            strip_non_speech("[música] Enciende la luz del salón."),
            "Enciende la luz del salón."
        );
        assert_eq!(strip_non_speech("¿Qué hora es?"), "¿Qué hora es?");
    }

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
        assert_eq!(clamped[0], i16::MAX); // 2.0 clamped to 1.0
        assert_eq!(clamped[1], -i16::MAX); // -2.0 clamped to -1.0 → -32767
        assert!(clamped[2] > 0); // 0.5 → positive
        assert!(clamped[3] < 0); // -0.5 → negative
    }

    #[cfg(not(feature = "whisper"))]
    #[test]
    fn test_noop_engine() {
        let engine = NoopSttEngine;
        let result = engine.transcribe(&[0.0; 16000], Some("es")).unwrap();
        assert!(result.is_empty());
    }
}
