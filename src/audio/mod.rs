pub mod capture;
pub(crate) mod respeaker;
pub mod vad;
pub mod wakeword;

use crate::config::AudioConfig;
use capture::{CaptureError, FileSource, MicCapture};
use respeaker::RespeakerVadMonitor;
use thiserror::Error;
use tokio::sync::mpsc;
use vad::Vad;
use wakeword::{WakeWord, WakeWordEngine};

pub type AudioSamples = Vec<i16>;

#[derive(Error, Debug)]
pub enum AudioPipelineError {
    #[error("Capture error: {0}")]
    Capture(#[from] CaptureError),
}

/// Event produced by the audio pipeline.
#[derive(Debug, Clone)]
pub enum AudioEvent {
    /// A wake word was detected and BMO is now listening for the command.
    WakeWordDetected { wake_word: WakeWord },
    /// The post-wake utterance is ready for STT.
    ///
    /// It deliberately excludes the wake-word pre-roll. Whisper therefore
    /// receives the command rather than transcribing «Bimo» itself.
    UtteranceReady {
        wake_word: WakeWord,
        audio: AudioSamples,
    },
}

pub struct AudioPipeline {
    config: AudioConfig,

    /// Sender for pipeline events (wake word detections, etc.)
    event_tx: mpsc::Sender<AudioEvent>,

    /// Buffer where we accumulate post-wake-word audio for STT.
    post_roll: Vec<i16>,
    post_roll_samples: usize,

    /// Whether we're currently capturing post-wake-word audio.
    capturing_utterance: bool,
    active_wake_word: Option<WakeWord>,
    wake_word_armed: bool,
    silent_samples: usize,
    wake_word_window_samples: usize,
}

impl AudioPipeline {
    pub fn new(config: AudioConfig, event_tx: mpsc::Sender<AudioEvent>) -> Self {
        let sample_rate = config.sample_rate as usize;
        Self {
            config,
            event_tx,
            post_roll: Vec::with_capacity(sample_rate * 5),
            post_roll_samples: sample_rate * 5,
            capturing_utterance: false,
            active_wake_word: None,
            wake_word_armed: false,
            silent_samples: 0,
            wake_word_window_samples: 0,
        }
    }

    /// Run the audio pipeline using a WAV file as input (for testing without a microphone).
    pub fn run_file(
        &mut self,
        wav_path: &std::path::Path,
        mut engine: Box<dyn WakeWordEngine>,
    ) -> Result<(), AudioPipelineError> {
        let mut file_src = FileSource::from_wav(wav_path)?;
        self.run_impl(&mut file_src, &mut *engine, None)
    }

    /// Run the audio pipeline synchronously (blocks the calling thread).
    /// Use within `tokio::task::spawn_blocking`.
    pub fn run(&mut self, mut engine: Box<dyn WakeWordEngine>) -> Result<(), AudioPipelineError> {
        let ring_capacity = self.config.sample_rate as usize * 4;
        let mut mic = MicCapture::start_configured(
            self.config.input_device.as_deref(),
            ring_capacity,
            self.config.sample_rate,
        )?;
        let respeaker_vad = self
            .config
            .respeaker_vad
            .enabled
            .then(|| RespeakerVadMonitor::start(&self.config.respeaker_vad));
        self.run_impl(&mut mic, &mut *engine, respeaker_vad.as_ref())
    }

    /// Shared implementation for both mic and file sources.
    fn run_impl(
        &mut self,
        source: &mut dyn AudioSource,
        engine: &mut dyn WakeWordEngine,
        respeaker_vad: Option<&RespeakerVadMonitor>,
    ) -> Result<(), AudioPipelineError> {
        let frame_size = self.config.sample_rate as usize / 100; // 10ms frames

        let mut vad = Vad::new(
            self.config.vad_threshold,
            self.config.vad_threshold * 0.4,
            50,
            10,
        );

        let mut frame_buf = vec![0i16; frame_size];

        loop {
            if source.src_finished() {
                return Ok(());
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

            self.process_frame(&mut vad, engine, respeaker_vad, &frame_buf[..n]);
        }
    }

    fn process_frame(
        &mut self,
        vad: &mut Vad,
        engine: &mut dyn WakeWordEngine,
        respeaker_vad: Option<&RespeakerVadMonitor>,
        frame: &[i16],
    ) {
        let speech_started = vad.process_i16(frame);

        if vad.is_current_frame_silent() {
            self.silent_samples = self.silent_samples.saturating_add(frame.len());
            let silence_needed = self.config.sample_rate as usize
                * self.config.wake_word_min_silence_ms as usize
                / 1_000;
            if self.silent_samples >= silence_needed {
                self.wake_word_armed = true;
            }
        } else {
            self.silent_samples = 0;
        }

        if !vad.is_speaking() {
            self.finish_utterance("end of speech");
            return;
        }

        if !self.capturing_utterance {
            if speech_started {
                if !self.wake_word_armed {
                    engine.reset();
                    return;
                }
                self.wake_word_armed = false;
                self.wake_word_window_samples = self.config.sample_rate as usize
                    * self.config.wake_word_detection_window_ms as usize
                    / 1_000;
            }

            if self.wake_word_window_samples == 0 {
                return;
            }

            let hardware_detects_speech =
                respeaker_vad.is_none_or(RespeakerVadMonitor::indicates_speech_or_unavailable);
            if hardware_detects_speech {
                if let Some(wake_word) = engine.process(frame) {
                    tracing::info!("Wake word detected: {}", wake_word.as_str());
                    engine.reset();
                    self.active_wake_word = Some(wake_word.clone());
                    self.capturing_utterance = true;
                    self.post_roll.clear();
                    self.emit(AudioEvent::WakeWordDetected { wake_word });
                    return;
                }
            }

            self.wake_word_window_samples =
                self.wake_word_window_samples.saturating_sub(frame.len());
            if self.wake_word_window_samples == 0 {
                engine.reset();
            }
            return;
        }

        self.post_roll.extend_from_slice(frame);
        if self.post_roll.len() >= self.post_roll_samples {
            self.finish_utterance("maximum utterance length");
        }
    }

    fn finish_utterance(&mut self, reason: &str) {
        if !self.capturing_utterance {
            return;
        }

        self.capturing_utterance = false;
        let Some(wake_word) = self.active_wake_word.take() else {
            tracing::warn!("Post-wake capture ended without an active wake word");
            self.post_roll.clear();
            return;
        };

        let audio = std::mem::take(&mut self.post_roll);
        tracing::debug!(
            samples = audio.len(),
            %reason,
            "Post-wake utterance ready"
        );
        self.emit(AudioEvent::UtteranceReady { wake_word, audio });
    }

    fn emit(&self, event: AudioEvent) {
        if let Err(error) = self.event_tx.try_send(event) {
            tracing::warn!(%error, "Audio event dropped because the orchestrator is busy");
        }
    }
}

/// Abstraction over audio input sources (mic or file).
trait AudioSource {
    fn src_available(&self) -> usize;
    fn src_read(&mut self, buf: &mut [i16]) -> usize;
    fn src_finished(&self) -> bool;
}

impl AudioSource for MicCapture {
    fn src_available(&self) -> usize {
        MicCapture::available(self)
    }
    fn src_read(&mut self, buf: &mut [i16]) -> usize {
        MicCapture::read(self, buf)
    }
    fn src_finished(&self) -> bool {
        false
    }
}

impl AudioSource for FileSource {
    fn src_available(&self) -> usize {
        FileSource::available(self)
    }
    fn src_read(&mut self, buf: &mut [i16]) -> usize {
        FileSource::read(self, buf)
    }
    fn src_finished(&self) -> bool {
        FileSource::available(self) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::error::TryRecvError;

    fn loud_frame() -> Vec<i16> {
        (0..160)
            .map(|index| if index % 2 == 0 { 12_000 } else { -12_000 })
            .collect()
    }

    #[test]
    fn sends_only_post_wake_audio_to_stt() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut pipeline = AudioPipeline::new(
            AudioConfig {
                input_device: None,
                output_device: None,
                sample_rate: 16_000,
                channels: 1,
                vad_threshold: 0.05,
                wake_word_min_silence_ms: 100,
                wake_word_detection_window_ms: 1_200,
                respeaker_vad: Default::default(),
            },
            tx,
        );
        let mut vad = Vad::new(0.05, 0.02, 2, 1);
        let mut engine = wakeword::AlwaysOnEngine::new();
        let speech = loud_frame();
        let silence = vec![0; 160];

        for _ in 0..10 {
            pipeline.process_frame(&mut vad, &mut engine, None, &silence);
        }
        pipeline.process_frame(&mut vad, &mut engine, None, &speech);
        for _ in 0..3 {
            pipeline.process_frame(&mut vad, &mut engine, None, &speech);
        }
        for _ in 0..2 {
            pipeline.process_frame(&mut vad, &mut engine, None, &silence);
        }

        assert!(matches!(
            rx.try_recv(),
            Ok(AudioEvent::WakeWordDetected {
                wake_word: WakeWord::Bmo
            })
        ));
        match rx.try_recv() {
            Ok(AudioEvent::UtteranceReady { wake_word, audio }) => {
                assert_eq!(wake_word, WakeWord::Bmo);
                assert_eq!(audio.len(), 4 * speech.len());
                assert!(audio.iter().any(|sample| *sample != 0));
            }
            other => panic!("expected a post-wake utterance, got {other:?}"),
        }
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn requires_silence_before_a_wake_word() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut pipeline = AudioPipeline::new(
            AudioConfig {
                input_device: None,
                output_device: None,
                sample_rate: 16_000,
                channels: 1,
                vad_threshold: 0.05,
                wake_word_min_silence_ms: 100,
                wake_word_detection_window_ms: 1_200,
                respeaker_vad: Default::default(),
            },
            tx,
        );
        let mut vad = Vad::new(0.05, 0.02, 2, 1);
        let mut engine = wakeword::AlwaysOnEngine::new();
        let speech = loud_frame();
        let silence = vec![0; 160];

        pipeline.process_frame(&mut vad, &mut engine, None, &speech);
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));

        for _ in 0..10 {
            pipeline.process_frame(&mut vad, &mut engine, None, &silence);
        }
        pipeline.process_frame(&mut vad, &mut engine, None, &speech);
        assert!(matches!(
            rx.try_recv(),
            Ok(AudioEvent::WakeWordDetected {
                wake_word: WakeWord::Bmo
            })
        ));
    }
}
