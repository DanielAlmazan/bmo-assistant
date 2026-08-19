pub mod capture;
pub mod vad;
pub mod wakeword;

use crate::config::AudioConfig;
use capture::{CaptureError, FileSource, MicCapture};
use thiserror::Error;
use tokio::sync::mpsc;
use vad::Vad;
use wakeword::{WakeWord, WakeWordEngine};

pub type AudioSamples = Vec<i16>;

#[derive(Error, Debug)]
pub enum AudioPipelineError {
    #[error("Capture error: {0}")]
    Capture(#[from] CaptureError),
    #[error("Pipeline is not running")]
    NotRunning,
}

/// Event produced by the audio pipeline.
#[derive(Debug, Clone)]
pub enum AudioEvent {
    /// A wake word was detected. Contains the wake word and a buffer
    /// of audio samples for STT processing.
    WakeWordDetected {
        wake_word: WakeWord,
        audio: AudioSamples,
    },
    /// Speech started (wake word not yet detected).
    SpeechStarted,
    /// Speech ended without wake word detection.
    SpeechEnded,
}

pub struct AudioPipeline {
    config: AudioConfig,

    /// Sender for pipeline events (wake word detections, etc.)
    event_tx: mpsc::Sender<AudioEvent>,

    /// Buffer of recent audio for pre-roll (keeps ~1.5s of audio before wake word).
    pre_roll: Vec<i16>,
    pre_roll_samples: usize,

    /// Buffer where we accumulate post-wake-word audio for STT.
    post_roll: Vec<i16>,
    post_roll_samples: usize,

    /// Whether we're currently capturing post-wake-word audio.
    capturing_utterance: bool,

    /// Whether the pipeline should stop.
    stop_requested: bool,
}

impl AudioPipeline {
    pub fn new(config: AudioConfig, event_tx: mpsc::Sender<AudioEvent>) -> Self {
        let sample_rate = config.sample_rate as usize;
        Self {
            config,
            event_tx,
            pre_roll: Vec::with_capacity((sample_rate as f32 * 1.5) as usize),
            pre_roll_samples: (sample_rate as f32 * 1.5) as usize,
            post_roll: Vec::with_capacity(sample_rate * 5),
            post_roll_samples: sample_rate * 5,
            capturing_utterance: false,
            stop_requested: false,
        }
    }

    /// Run the audio pipeline using a WAV file as input (for testing without a microphone).
    pub fn run_file(
        &mut self,
        wav_path: &std::path::Path,
        mut engine: Box<dyn WakeWordEngine>,
    ) -> Result<(), AudioPipelineError> {
        let mut file_src = FileSource::from_wav(wav_path)?;
        self.run_impl(&mut file_src, &mut *engine)
    }

    /// Run the audio pipeline synchronously (blocks the calling thread).
    /// Use within `tokio::task::spawn_blocking`.
    pub fn run(&mut self, mut engine: Box<dyn WakeWordEngine>) -> Result<(), AudioPipelineError> {
        let frame_size = self.config.sample_rate as usize / 100;
        let ring_capacity = self.config.sample_rate as usize * 4;
        let mut mic = MicCapture::start_default(ring_capacity)?;
        self.run_impl(&mut mic, &mut *engine)
    }

    /// Shared implementation for both mic and file sources.
    fn run_impl(
        &mut self,
        source: &mut dyn AudioSource,
        engine: &mut dyn WakeWordEngine,
    ) -> Result<(), AudioPipelineError> {
        let frame_size = self.config.sample_rate as usize / 100; // 10ms frames

        let mut vad = Vad::new(
            self.config.vad_threshold,
            self.config.vad_threshold * 0.4,
            50,
            10,
            self.config.sample_rate,
        );

        let mut frame_buf = vec![0i16; frame_size];
        let mut f32_buf = vec![0f32; frame_size];

        loop {
            if self.stop_requested {
                source.src_close();
                break;
            }

            // Wait for enough samples
            if source.src_available() < frame_size {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }

            let n = source.src_read(&mut frame_buf);
            if n == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }

            // Convert to f32 for VAD
            for i in 0..n {
                f32_buf[i] = frame_buf[i] as f32 / i16::MAX as f32;
            }

            // Maintain pre-roll buffer (last 1.5s of audio)
            self.update_pre_roll(&frame_buf[..n]);

            // Run VAD
            let speech_started = vad.process(&f32_buf[..n]);

            if speech_started {
                tracing::debug!("VAD: speech started");
                if let Err(e) = self.event_tx.try_send(AudioEvent::SpeechStarted) {
                    tracing::warn!("Audio event dropped (SpeechStarted): {e:?}");
                }
            }

            if vad.is_speaking() {
                // Run wake word detection on this frame
                if let Some(detected) = engine.process(&frame_buf[..n]) {
                    tracing::info!("Wake word detected: {}", detected.as_str());
                    engine.reset();

                    // Send pre-roll + current frame as wake word event
                    let mut ww_audio = self.pre_roll.clone();
                    ww_audio.extend_from_slice(&frame_buf[..n]);
                    let event = AudioEvent::WakeWordDetected {
                        wake_word: detected,
                        audio: ww_audio,
                    };
                    if let Err(e) = self.event_tx.try_send(event) {
                        tracing::warn!("Audio event dropped (WakeWord): {e:?}");
                    }

                    self.capturing_utterance = true;
                    self.post_roll.clear();
                }

                // Capture post-wake-word audio for STT
                if self.capturing_utterance {
                    self.post_roll.extend_from_slice(&frame_buf[..n]);
                    if self.post_roll.len() >= self.post_roll_samples {
                        tracing::debug!("Max utterance length reached, stopping capture");
                        self.capturing_utterance = false;
                    }
                }
            } else {
                // Speech ended
                if self.capturing_utterance {
                    tracing::debug!(
                        "End of utterance, {} samples captured",
                        self.post_roll.len()
                    );
                    if !self.post_roll.is_empty() {
                        let utterance = AudioEvent::WakeWordDetected {
                            wake_word: WakeWord::Bmo,
                            audio: std::mem::take(&mut self.post_roll),
                        };
                        let _ = utterance;
                    }
                    self.capturing_utterance = false;
                }
                if let Err(e) = self.event_tx.try_send(AudioEvent::SpeechEnded) {
                    tracing::warn!("Audio event dropped (SpeechEnded): {e:?}");
                }
            }
        }

        Ok(())
    }

    fn update_pre_roll(&mut self, samples: &[i16]) {
        self.pre_roll.extend_from_slice(samples);
        if self.pre_roll.len() > self.pre_roll_samples {
            let excess = self.pre_roll.len() - self.pre_roll_samples;
            self.pre_roll.drain(..excess);
        }
    }

    /// Request the pipeline to stop.
    pub fn stop(&mut self) {
        self.stop_requested = true;
    }
}

/// Abstraction over audio input sources (mic or file).
trait AudioSource {
    fn src_available(&self) -> usize;
    fn src_read(&mut self, buf: &mut [i16]) -> usize;
    fn src_close(&self);
}

impl AudioSource for MicCapture {
    fn src_available(&self) -> usize {
        MicCapture::available(self)
    }
    fn src_read(&mut self, buf: &mut [i16]) -> usize {
        MicCapture::read(self, buf)
    }
    fn src_close(&self) {
        MicCapture::close(self);
    }
}

impl AudioSource for FileSource {
    fn src_available(&self) -> usize {
        FileSource::available(self)
    }
    fn src_read(&mut self, buf: &mut [i16]) -> usize {
        FileSource::read(self, buf)
    }
    fn src_close(&self) {
        FileSource::close(self);
    }
}
