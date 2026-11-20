//! Wake-word detection.
//!
//! ## Spanish pronunciation
//! The three wake words MUST use Spanish phonetics:
//! - "BMO" → «Bimo» [ˈbi.mo]
//! - "Hey, BMO" → «Hey, Bimo»
//! - "Oye, BMO" → «Oye, Bimo»
//!
//! Two local engines run as small Python workers (their maintained inference
//! APIs are Python-based); Rust owns microphone capture and sends them
//! 16-bit, mono, 16 kHz PCM only:
//! - [`VoskEngine`]: no trained model, a stock Spanish Vosk model decoding a
//!   closed grammar ("bi mo" / "vi mo", plus look-alike decoys).
//! - [`OpenWakeWordEngine`]: a custom-trained OpenWakeWord ONNX model.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

/// Both Python workers take 80 ms frames at 16 kHz.
const WORKER_FRAME_SAMPLES: usize = 1_280;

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

    /// Speech ended while the detection window was still open: decide on
    /// what was heard so far («Bimo.» said on its own, before a pause).
    /// Engines that decide frame by frame have nothing more to say.
    fn finish(&mut self) -> Option<WakeWord> {
        None
    }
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
    worker: Mutex<PythonWorker>,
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
            model_path.is_file(),
            "OpenWakeWord ONNX model does not exist: {}",
            model_path.display()
        );
        anyhow::ensure!(
            (0.0..=1.0).contains(&threshold),
            "OpenWakeWord threshold must be in [0, 1]"
        );
        let model_path = model_path.canonicalize()?;
        let args = [
            "--model".into(),
            model_path.into_os_string(),
            "--threshold".into(),
            threshold.to_string().into(),
        ];
        let worker = PythonWorker::spawn("OpenWakeWord", python_path, worker_path, &args)?;
        Ok(Self {
            worker: Mutex::new(worker),
            pending_samples: Vec::with_capacity(WORKER_FRAME_SAMPLES * 2),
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
        while self.pending_samples.len() >= WORKER_FRAME_SAMPLES {
            let frame: Vec<i16> = self.pending_samples.drain(..WORKER_FRAME_SAMPLES).collect();
            let Ok(mut worker) = self.worker.lock() else {
                tracing::error!("OpenWakeWord worker lock poisoned; dropping audio frame");
                continue;
            };
            let reply = worker
                .send(&pcm_bytes(None, &frame))
                .and_then(|()| worker.read_line());
            match reply.as_deref() {
                Ok("1") => {
                    self.pending_samples.clear();
                    return Some(WakeWord::Bmo);
                }
                Ok("0") => {}
                Ok(other) => {
                    self.failed = true;
                    tracing::error!(
                        reply = other,
                        "Unexpected OpenWakeWord reply; detector disabled until restart"
                    )
                }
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

/// Wake-word engine that needs no trained model: a stock Spanish Vosk
/// model decodes the audio against a closed grammar where «Bimo» is spelled
/// "bi mo" / "vi mo" (see `scripts/vosk_wakeword_worker.py`).
pub struct VoskEngine {
    worker: Mutex<PythonWorker>,
    pending_samples: Vec<i16>,
    /// Whether the worker has audio of the current utterance to forget.
    dirty: bool,
    failed: bool,
}

impl VoskEngine {
    /// Start the local worker with a Vosk model directory.
    ///
    /// `stable_frames` is how many 80 ms frames a partial «Bimo» must hold
    /// before it counts; it trades latency for fewer false triggers.
    pub fn new(
        python_path: &Path,
        worker_path: &Path,
        model_path: &Path,
        stable_frames: u32,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            model_path.join("am").is_dir(),
            "Vosk model directory does not exist: {}",
            model_path.display()
        );
        anyhow::ensure!(
            (1..=25).contains(&stable_frames),
            "Vosk stable_frames must be in [1, 25]"
        );
        let model_path = model_path.canonicalize()?;
        let args = [
            "--model".into(),
            model_path.into_os_string(),
            "--stable-frames".into(),
            stable_frames.to_string().into(),
        ];
        let worker = PythonWorker::spawn("Vosk wake-word", python_path, worker_path, &args)?;
        Ok(Self {
            worker: Mutex::new(worker),
            pending_samples: Vec::with_capacity(WORKER_FRAME_SAMPLES * 2),
            dirty: false,
            failed: false,
        })
    }
}

/// Parse one Vosk worker reply: `0`, or `1 <variant>`.
fn parse_vosk_reply(reply: &str) -> anyhow::Result<Option<WakeWord>> {
    match reply.split_once(' ') {
        None if reply == "0" => Ok(None),
        Some(("1", "bmo")) => Ok(Some(WakeWord::Bmo)),
        Some(("1", "hey")) => Ok(Some(WakeWord::HeyBmo)),
        Some(("1", "oye")) => Ok(Some(WakeWord::OyeBmo)),
        _ => anyhow::bail!("Unexpected Vosk worker reply: {reply:?}"),
    }
}

impl WakeWordEngine for VoskEngine {
    fn process(&mut self, samples: &[i16]) -> Option<WakeWord> {
        if self.failed {
            return None;
        }
        self.pending_samples.extend_from_slice(samples);
        while self.pending_samples.len() >= WORKER_FRAME_SAMPLES {
            let frame: Vec<i16> = self.pending_samples.drain(..WORKER_FRAME_SAMPLES).collect();
            let Ok(mut worker) = self.worker.lock() else {
                tracing::error!("Vosk worker lock poisoned; dropping audio frame");
                continue;
            };
            self.dirty = true;
            let reply = worker
                .send(&pcm_bytes(Some(b'A'), &frame))
                .and_then(|()| worker.read_line())
                .and_then(|reply| parse_vosk_reply(&reply));
            match reply {
                Ok(Some(wake_word)) => {
                    // The worker already forgot the utterance.
                    self.dirty = false;
                    self.pending_samples.clear();
                    return Some(wake_word);
                }
                Ok(None) => {}
                Err(error) => {
                    self.failed = true;
                    tracing::error!(%error, "Vosk worker failed; detector disabled until restart")
                }
            }
        }
        None
    }

    fn finish(&mut self) -> Option<WakeWord> {
        self.pending_samples.clear();
        if !self.dirty || self.failed {
            return None;
        }
        self.dirty = false;
        let Ok(mut worker) = self.worker.lock() else {
            tracing::error!("Vosk worker lock poisoned; cannot finish the utterance");
            return None;
        };
        let reply = worker
            .send(b"F")
            .and_then(|()| worker.read_line())
            .and_then(|reply| parse_vosk_reply(&reply));
        match reply {
            Ok(wake_word) => wake_word,
            Err(error) => {
                self.failed = true;
                tracing::error!(%error, "Vosk worker failed on finish; detector disabled until restart");
                None
            }
        }
    }

    fn reset(&mut self) {
        self.pending_samples.clear();
        if !self.dirty || self.failed {
            return;
        }
        self.dirty = false;
        let Ok(mut worker) = self.worker.lock() else {
            tracing::error!("Vosk worker lock poisoned; cannot reset");
            return;
        };
        let reply = worker.send(b"R").and_then(|()| worker.read_line());
        match reply.as_deref() {
            Ok("OK") => {}
            Ok(other) => {
                self.failed = true;
                tracing::error!(
                    reply = other,
                    "Unexpected Vosk reset reply; detector disabled until restart"
                )
            }
            Err(error) => {
                self.failed = true;
                tracing::error!(%error, "Vosk worker failed on reset; detector disabled until restart")
            }
        }
    }
}

/// Encode PCM as little-endian bytes, optionally after a message tag.
fn pcm_bytes(tag: Option<u8>, samples: &[i16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(1 + samples.len() * std::mem::size_of::<i16>());
    bytes.extend(tag);
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// A persistent Python worker speaking a line protocol on stdout.
struct PythonWorker {
    name: &'static str,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl PythonWorker {
    /// Start `python worker args...` and wait for its `READY` line.
    fn spawn(
        name: &'static str,
        python_path: &Path,
        worker_path: &Path,
        args: &[OsString],
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            python_path.is_file(),
            "{name} Python executable does not exist: {}",
            python_path.display()
        );
        anyhow::ensure!(
            worker_path.is_file(),
            "{name} worker does not exist: {}",
            worker_path.display()
        );
        // Not `canonicalize`: a venv's `python` is a symlink to the system
        // interpreter, and resolving it would lose the venv's packages.
        let python_path = std::path::absolute(python_path)?;
        let worker_path = worker_path.canonicalize()?;
        // Libraries may write caches next to the working directory, and only
        // `data/` is writable under the service sandbox.
        let cache_dir = Path::new("data/cache/wakeword");
        std::fs::create_dir_all(cache_dir)?;
        let cache_dir = cache_dir.canonicalize()?;

        let mut child = Command::new(python_path)
            .arg(worker_path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .current_dir(cache_dir)
            .spawn()
            .map_err(|error| anyhow::anyhow!("Failed to start local {name} worker: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("{name} worker stdin is unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("{name} worker stdout is unavailable"))?;
        let mut worker = Self {
            name,
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };
        let ready = worker.read_line()?;
        anyhow::ensure!(
            ready == "READY",
            "{name} worker failed to initialize: {ready:?}"
        );
        Ok(worker)
    }

    fn send(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            anyhow::bail!("{} worker exited unexpectedly: {status}", self.name);
        }
        self.stdin.write_all(bytes)?;
        self.stdin.flush()?;
        Ok(())
    }

    /// Read one reply line, without its line ending.
    fn read_line(&mut self) -> anyhow::Result<String> {
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line)?;
        anyhow::ensure!(read > 0, "{} worker closed stdout", self.name);
        Ok(line.trim().to_string())
    }
}

impl Drop for PythonWorker {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            if error.kind() != std::io::ErrorKind::InvalidInput {
                tracing::warn!(%error, "Failed to stop {} worker", self.name);
            }
        }
        if let Err(error) = self.child.wait() {
            tracing::warn!(%error, "Failed to reap {} worker", self.name);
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

    #[test]
    fn vosk_replies_map_to_wake_word_variants() {
        assert_eq!(parse_vosk_reply("0").ok(), Some(None));
        assert_eq!(parse_vosk_reply("1 bmo").ok(), Some(Some(WakeWord::Bmo)));
        assert_eq!(parse_vosk_reply("1 hey").ok(), Some(Some(WakeWord::HeyBmo)));
        assert_eq!(parse_vosk_reply("1 oye").ok(), Some(Some(WakeWord::OyeBmo)));
        assert!(parse_vosk_reply("1").is_err());
        assert!(parse_vosk_reply("1 primo").is_err());
        assert!(parse_vosk_reply("READY").is_err());
    }

    #[test]
    fn pcm_frames_are_tagged_little_endian() {
        assert_eq!(
            pcm_bytes(Some(b'A'), &[1, -2]),
            vec![b'A', 1, 0, 0xFE, 0xFF]
        );
        assert_eq!(pcm_bytes(None, &[256]), vec![0, 1]);
    }
}
