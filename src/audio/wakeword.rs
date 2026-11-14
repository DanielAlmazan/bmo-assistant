//! Wake-word detection.
//!
//! ## Spanish pronunciation
//! The three wake words MUST use Spanish phonetics:
//! - "BMO" → «Bimo» [ˈbi.mo]
//! - "Hey, BMO" → «Hey, Bimo»
//! - "Oye, BMO" → «Oye, Bimo»
//!
//! The production engine is OpenWakeWord. It is executed locally in a small
//! Python worker because its maintained inference API is Python-based. Rust
//! owns microphone capture and sends it 16-bit, mono, 16 kHz PCM only.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

const OPEN_WAKE_WORD_FRAME_SAMPLES: usize = 1_280;

/// Result of a wake-word detection.
#[derive(Debug, Clone, PartialEq)]
pub enum WakeWord {
    Bmo,
    HeyBmo,
    OyeBmo,
    /// Not spoken: someone touched BMO's face on the Pi's screen. Never
    /// produced by a detector, so it is not in [`WakeWord::ALL`].
    Touch,
}

impl WakeWord {
    /// All supported wake words, using Spanish pronunciation rules.
    pub const ALL: [Self; 3] = [Self::Bmo, Self::HeyBmo, Self::OyeBmo];

    /// Human-readable wake-word label.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bmo => "BMO",
            Self::HeyBmo => "Hey, BMO",
            Self::OyeBmo => "Oye, BMO",
            Self::Touch => "toque en la pantalla",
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

/// Trait for wake-word detection engines.
pub trait WakeWordEngine: Send + Sync {
    /// Process 16 kHz mono PCM and return a detection, if any.
    fn process(&mut self, samples: &[i16]) -> Option<WakeWord>;

    /// Reset internal state after a detection.
    fn reset(&mut self);
}

/// Disabled engine used when local voice activation has not been provisioned.
pub struct NoopEngine;

impl WakeWordEngine for NoopEngine {
    fn process(&mut self, _samples: &[i16]) -> Option<WakeWord> {
        None
    }

    fn reset(&mut self) {}
}

/// Test engine that fires on the first speech frame detected by VAD.
pub struct AlwaysOnEngine {
    fired: bool,
}

impl AlwaysOnEngine {
    /// Create a one-shot test engine.
    pub fn new() -> Self {
        Self { fired: false }
    }
}

impl WakeWordEngine for AlwaysOnEngine {
    fn process(&mut self, _samples: &[i16]) -> Option<WakeWord> {
        if self.fired {
            None
        } else {
            self.fired = true;
            Some(WakeWord::Bmo)
        }
    }

    fn reset(&mut self) {}
}

/// Local OpenWakeWord engine backed by a persistent Python worker.
pub struct OpenWakeWordEngine {
    worker: Mutex<OpenWakeWordWorker>,
    pending_samples: Vec<i16>,
    failed: bool,
}

impl OpenWakeWordEngine {
    /// Start the local worker for one custom OpenWakeWord model.
    pub fn new(
        python_path: &Path,
        worker_path: &Path,
        model_path: &Path,
        threshold: f32,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            python_path.is_file(),
            "OpenWakeWord Python executable does not exist: {}",
            python_path.display()
        );
        anyhow::ensure!(
            worker_path.is_file(),
            "OpenWakeWord worker does not exist: {}",
            worker_path.display()
        );
        anyhow::ensure!(
            model_path.is_file(),
            "OpenWakeWord ONNX model does not exist: {}",
            model_path.display()
        );
        anyhow::ensure!(
            (0.0..=1.0).contains(&threshold),
            "OpenWakeWord threshold must be in [0, 1]"
        );

        let python_path = python_path.canonicalize()?;
        let worker_path = worker_path.canonicalize()?;
        let model_path = model_path.canonicalize()?;
        let cache_dir = Path::new("data/cache/openwakeword");
        std::fs::create_dir_all(cache_dir)?;
        let cache_dir = cache_dir.canonicalize()?;

        let mut command = Command::new(python_path);
        command
            .arg(worker_path)
            .arg("--model")
            .arg(model_path)
            .arg("--threshold")
            .arg(threshold.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .current_dir(cache_dir);
        let mut child = command.spawn().map_err(|error| {
            anyhow::anyhow!("Failed to start local OpenWakeWord worker: {error}")
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("OpenWakeWord worker stdin is unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("OpenWakeWord worker stdout is unavailable"))?;
        let mut worker = OpenWakeWordWorker {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };
        worker.wait_until_ready()?;

        Ok(Self {
            worker: Mutex::new(worker),
            pending_samples: Vec::with_capacity(OPEN_WAKE_WORD_FRAME_SAMPLES * 2),
            failed: false,
        })
    }
}

impl WakeWordEngine for OpenWakeWordEngine {
    fn process(&mut self, samples: &[i16]) -> Option<WakeWord> {
        if self.failed {
            return None;
        }
        self.pending_samples.extend_from_slice(samples);
        while self.pending_samples.len() >= OPEN_WAKE_WORD_FRAME_SAMPLES {
            let frame: Vec<i16> = self
                .pending_samples
                .drain(..OPEN_WAKE_WORD_FRAME_SAMPLES)
                .collect();
            let Ok(mut worker) = self.worker.lock() else {
                tracing::error!("OpenWakeWord worker lock poisoned; dropping audio frame");
                continue;
            };
            match worker.process_frame(&frame) {
                Ok(true) => {
                    self.pending_samples.clear();
                    return Some(WakeWord::Bmo);
                }
                Ok(false) => {}
                Err(error) => {
                    self.failed = true;
                    tracing::error!(%error, "OpenWakeWord worker failed; detector disabled until restart")
                }
            }
        }
        None
    }

    fn reset(&mut self) {
        self.pending_samples.clear();
    }
}

struct OpenWakeWordWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl OpenWakeWordWorker {
    fn wait_until_ready(&mut self) -> anyhow::Result<()> {
        let mut response = String::new();
        let read = self.stdout.read_line(&mut response)?;
        anyhow::ensure!(read > 0, "OpenWakeWord worker closed stdout during startup");
        anyhow::ensure!(
            response.trim() == "READY",
            "OpenWakeWord worker failed to initialize: {response:?}"
        );
        Ok(())
    }

    fn process_frame(&mut self, samples: &[i16]) -> anyhow::Result<bool> {
        if let Some(status) = self.child.try_wait()? {
            anyhow::bail!("OpenWakeWord worker exited unexpectedly: {status}");
        }
        let mut bytes = Vec::with_capacity(samples.len() * std::mem::size_of::<i16>());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        self.stdin.write_all(&bytes)?;
        self.stdin.flush()?;

        let mut response = String::new();
        let read = self.stdout.read_line(&mut response)?;
        anyhow::ensure!(read > 0, "OpenWakeWord worker closed stdout");
        match response.trim() {
            "0" => Ok(false),
            "1" => Ok(true),
            other => anyhow::bail!("Unexpected OpenWakeWord worker response: {other:?}"),
        }
    }
}

impl Drop for OpenWakeWordWorker {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            if error.kind() != std::io::ErrorKind::InvalidInput {
                tracing::warn!(%error, "Failed to stop OpenWakeWord worker");
            }
        }
        if let Err(error) = self.child.wait() {
            tracing::warn!(%error, "Failed to reap OpenWakeWord worker");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_word_configuration_accepts_spanish_forms() {
        assert!(WakeWord::Bmo.matches_config("BMO"));
        assert!(WakeWord::HeyBmo.matches_config("Hey BMO"));
        assert!(WakeWord::OyeBmo.matches_config("Oye, BMO"));
        assert!(!WakeWord::Bmo.matches_config("Be eme o"));
    }
}
