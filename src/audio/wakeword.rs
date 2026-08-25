//! Wake word detection.
//!
//! ## Spanish pronunciation
//! The three wake words MUST use Spanish phonetics:
//! - "BMO"   → suena "Bimo"  [ˈbi.mo]
//! - "Hey, BMO" → suena "Hey, Bimo"
//! - "Oye, BMO" → suena "Oye, Bimo"
//!
//! ## Engines
//! - **Porcupine**: Picovoice Porcupine v3 (recommended). Create custom .ppn files
//!   in the Picovoice Console using Spanish phonetics. Requires `pv_porcupine` crate
//!   and a free Picovoice developer account (for non-commercial use).
//! - **OpenWakeWord**: Free alternative, ONNX-based. Train locally with Spanish audio.
//!
//! Currently this module provides the trait and a no-op placeholder.

#[cfg(feature = "porcupine")]
use std::path::Path;

/// Result of a wake word detection.
#[derive(Debug, Clone, PartialEq)]
pub enum WakeWord {
    Bmo,
    HeyBmo,
    OyeBmo,
}

impl WakeWord {
    /// All supported wake words, using Spanish pronunciation rules.
    pub const ALL: [Self; 3] = [Self::Bmo, Self::HeyBmo, Self::OyeBmo];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bmo => "BMO",
            Self::HeyBmo => "Hey, BMO",
            Self::OyeBmo => "Oye, BMO",
        }
    }

    /// Return whether a configuration value identifies this wake word.
    pub fn matches_config(&self, value: &str) -> bool {
        normalized_wake_word(value).eq(normalized_wake_word(self.as_str()))
    }
}

fn normalized_wake_word(value: &str) -> impl Iterator<Item = char> + '_ {
    value
        .chars()
        .filter(|character| !character.is_whitespace() && *character != ',')
        .map(|character| character.to_ascii_lowercase())
}

/// Trait for wake word detection engines.
pub trait WakeWordEngine: Send + Sync {
    /// Process an audio frame (16 kHz, mono, i16 or f32 samples).
    /// Returns the detected wake word, or None.
    fn process(&mut self, samples: &[i16]) -> Option<WakeWord>;

    /// Reset internal state (e.g. after a detection).
    fn reset(&mut self);
}

/// No-op engine for testing without a real wake word detector.
pub struct NoopEngine;

impl WakeWordEngine for NoopEngine {
    fn process(&mut self, _samples: &[i16]) -> Option<WakeWord> {
        None
    }

    fn reset(&mut self) {}
}

/// Test engine that fires on the first speech frame detected by VAD.
///
/// Useful for testing the full pipeline without a wake word model.
/// Set via env `BMO_TEST_MODE=1`.
pub struct AlwaysOnEngine {
    fired: bool,
}

impl AlwaysOnEngine {
    pub fn new() -> Self {
        Self { fired: false }
    }
}

impl WakeWordEngine for AlwaysOnEngine {
    fn process(&mut self, _samples: &[i16]) -> Option<WakeWord> {
        if !self.fired {
            self.fired = true;
            Some(WakeWord::Bmo)
        } else {
            None
        }
    }

    fn reset(&mut self) {
        // Don't reset — stay quiet after first fire to avoid spam
    }
}

/// Porcupine-based wake word engine.
///
/// ## Setup
/// 1. Create an account at <https://picovoice.ai/>
/// 2. Go to Porcupine Console, create 3 custom wake words:
///    - "Bimo"       (label = "BMO")
///    - "Hey, Bimo"  (label = "Hey, BMO")
///    - "Oye, Bimo"  (label = "Oye, BMO")
/// 3. Use Spanish (es) as the target language for all three.
/// 4. Download the `.ppn` files.
/// 5. Place them in `models/wakewords/` or configure the path.
/// 6. Set `PICOVOICE_ACCESS_KEY` in `secrets.env`.
///
/// The bmo-ai Cargo.toml has `pv_porcupine` guarded behind the `porcupine` feature.
#[cfg(feature = "porcupine")]
pub struct PorcupineEngine {
    porcupine: pv_porcupine::Porcupine,
    keyword_to_word: Vec<WakeWord>,
}

#[cfg(feature = "porcupine")]
impl PorcupineEngine {
    pub fn new(
        access_key: &str,
        keyword_paths: &[std::path::PathBuf],
        sensitivities: &[f32],
    ) -> anyhow::Result<Self> {
        use anyhow::Context;

        let porcupine =
            pv_porcupine::PorcupineBuilder::new_with_keyword_paths(access_key, keyword_paths)
                .sensitivities(sensitivities)
                .init()
                .context("Failed to initialize Porcupine")?;

        let keyword_to_word = keyword_paths
            .iter()
            .map(|p| {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                match stem {
                    s if s.contains("Hola_BMO_es") || s.contains("bmo_es") => WakeWord::Bmo,
                    s if s.contains("Hey_BMO_es") || s.contains("hey_bmo") => WakeWord::HeyBmo,
                    s if s.contains("Oye_BMO_es") || s.contains("oye_bmo") => WakeWord::OyeBmo,
                    _ => WakeWord::Bmo,
                }
            })
            .collect();

        Ok(Self {
            porcupine,
            keyword_to_word,
        })
    }
}

#[cfg(feature = "porcupine")]
impl WakeWordEngine for PorcupineEngine {
    fn process(&mut self, samples: &[i16]) -> Option<WakeWord> {
        let frame_length = self.porcupine.frame_length();
        for chunk in samples.chunks(frame_length) {
            if chunk.len() == frame_length {
                if let Ok(idx) = self.porcupine.process(chunk) {
                    if idx >= 0 && (idx as usize) < self.keyword_to_word.len() {
                        return Some(self.keyword_to_word[idx as usize].clone());
                    }
                }
            }
        }
        None
    }

    fn reset(&mut self) {}
}
