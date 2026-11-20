pub mod capture;
pub(crate) mod respeaker;
pub(crate) mod touch;
pub mod vad;
pub mod wakeword;

use std::collections::VecDeque;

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
    /// A touch asked BMO to listen, but nobody spoke in time.
    ListenCancelled,
}

/// Audio from before the VAD fired that is handed to the wake-word engine
/// when its window opens (the VAD needs 100 ms of speech to fire).
const WAKE_LEAD_IN_MS: usize = 400;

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
    /// The last [`WAKE_LEAD_IN_MS`] of the recognition channel while no
    /// command is being captured. The VAD only reports speech some frames
    /// after it began, so the wake word's first syllable lives here.
    wake_lead_in: VecDeque<i16>,
    wake_lead_in_samples: usize,

    /// "Listen now" requests (touching the face); see [`ListenTrigger`](crate::state::ListenTrigger).
    listen_rx: Option<std::sync::mpsc::Receiver<()>>,
    /// The command being captured after a touch, if any. Also used after
    /// a wake word heard at the end of speech («Bimo.» + pause), since then
    /// the command has not started yet either.
    touch: Option<touch::TouchCapture>,
    /// What started `touch`: [`WakeWord::Touch`] or that wake word.
    touch_wake_word: WakeWord,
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
            wake_lead_in: VecDeque::with_capacity(sample_rate * WAKE_LEAD_IN_MS / 1_000),
            wake_lead_in_samples: sample_rate * WAKE_LEAD_IN_MS / 1_000,
            listen_rx: None,
            touch: None,
            touch_wake_word: WakeWord::Touch,
        }
    }

    /// Accept "listen now" requests from this receiver.
    pub fn set_listen_trigger(&mut self, receiver: std::sync::mpsc::Receiver<()>) {
        self.listen_rx = Some(receiver);
    }

    /// Start capturing a command right away, as if a wake word had been
    /// heard; see [`touch`] for how it finds the start and end of speech.
    /// Ignored while a command is already being captured.
    pub(crate) fn listen_now(&mut self) {
        if self.capturing_utterance || self.touch.is_some() {
            tracing::debug!("listen request ignored: already capturing a command");
            return;
        }
        tracing::info!("Listening on request (touch)");
        self.touch = Some(touch::TouchCapture::new(self.config.sample_rate));
        self.touch_wake_word = WakeWord::Touch;
        self.emit(AudioEvent::WakeWordDetected {
            wake_word: WakeWord::Touch,
        });
    }

    fn poll_listen_requests(&mut self) {
        let mut requested = false;
        if let Some(receiver) = &self.listen_rx {
            while receiver.try_recv().is_ok() {
                requested = true;
            }
        }
        if requested {
            self.listen_now();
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
            self.config.capture_channel.map(usize::from),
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

        // `vad_threshold` is a ceiling: the VAD follows the room below it.
        let mut vad = Vad::new(
            self.config.vad_threshold,
            self.config.vad_threshold * 0.4,
            50,
            10,
        )
        .adaptive();

        let mut frame_buf = vec![0i16; frame_size];
        let mut keep_buf = vec![0i16; frame_size];

        loop {
            if source.src_finished() {
                return Ok(());
            }

            // Wait for enough samples
            if source.src_available() < frame_size {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }

            let n = source.src_read(&mut frame_buf, &mut keep_buf);
            if n == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }

            self.poll_listen_requests();
            self.process_frames(
                &mut vad,
                engine,
                respeaker_vad,
                &frame_buf[..n],
                &keep_buf[..n],
            );
        }
    }

    /// One frame where detection and recognition use the same signal.
    #[cfg(test)]
    fn process_frame(
        &mut self,
        vad: &mut Vad,
        engine: &mut dyn WakeWordEngine,
        respeaker_vad: Option<&RespeakerVadMonitor>,
        frame: &[i16],
    ) {
        self.process_frames(vad, engine, respeaker_vad, frame, frame);
    }

    /// One frame: `detect` drives the VAD, `frame` (the channel picked for
    /// recognition, same length) goes to the wake word and to Whisper.
    fn process_frames(
        &mut self,
        vad: &mut Vad,
        engine: &mut dyn WakeWordEngine,
        respeaker_vad: Option<&RespeakerVadMonitor>,
        detect: &[i16],
        frame: &[i16],
    ) {
        let speech_started = vad.process_i16(detect);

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

        if let Some(capture) = self.touch.as_mut() {
            match capture.push(detect, frame) {
                touch::Step::Continue => {}
                touch::Step::Done(audio) => {
                    self.touch = None;
                    tracing::debug!(samples = audio.len(), "Touched command ready");
                    let wake_word = self.touch_wake_word.clone();
                    self.emit(AudioEvent::UtteranceReady { wake_word, audio });
                }
                touch::Step::Cancelled => {
                    self.touch = None;
                    tracing::info!("Nobody spoke after the touch; back to idle");
                    self.emit(AudioEvent::ListenCancelled);
                }
            }
            return;
        }

        if !self.capturing_utterance {
            if self.wake_lead_in.len() + frame.len() > self.wake_lead_in_samples {
                let excess = (self.wake_lead_in.len() + frame.len())
                    .saturating_sub(self.wake_lead_in_samples)
                    .min(self.wake_lead_in.len());
                self.wake_lead_in.drain(..excess);
            }
            self.wake_lead_in.extend(frame);
        }

        if !vad.is_speaking() {
            if !self.capturing_utterance && self.wake_word_window_samples > 0 {
                self.wake_word_window_samples = 0;
                if let Some(wake_word) = engine.finish() {
                    tracing::info!(
                        "Wake word detected at the end of speech: {}",
                        wake_word.as_str()
                    );
                    engine.reset();
                    // The command comes after the pause: wait for it the
                    // way a touch does.
                    self.touch = Some(touch::TouchCapture::new(self.config.sample_rate));
                    self.touch_wake_word = wake_word.clone();
                    self.emit(AudioEvent::WakeWordDetected { wake_word });
                    return;
                }
            }
            self.finish_utterance("end of speech");
            return;
        }

        if !self.capturing_utterance {
            let mut window_opened = false;
            if speech_started {
                if !self.wake_word_armed {
                    engine.reset();
                    return;
                }
                window_opened = true;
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
                // The first call gets the lead-in, which ends with `frame`.
                let lead_in: Vec<i16>;
                let input = if window_opened {
                    lead_in = self.wake_lead_in.iter().copied().collect();
                    lead_in.as_slice()
                } else {
                    frame
                };
                if let Some(wake_word) = engine.process(input) {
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
    /// Read the detection signal and the recognition signal (same length).
    fn src_read(&mut self, detect: &mut [i16], keep: &mut [i16]) -> usize;
    fn src_finished(&self) -> bool;
}

impl AudioSource for MicCapture {
    fn src_available(&self) -> usize {
        MicCapture::available(self)
    }
    fn src_read(&mut self, detect: &mut [i16], keep: &mut [i16]) -> usize {
        MicCapture::read_pair(self, detect, keep)
    }
    fn src_finished(&self) -> bool {
        false
    }
}

impl AudioSource for FileSource {
    fn src_available(&self) -> usize {
        FileSource::available(self)
    }
    fn src_read(&mut self, detect: &mut [i16], keep: &mut [i16]) -> usize {
        let n = FileSource::read(self, detect);
        keep[..n].copy_from_slice(&detect[..n]);
        n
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
                capture_channel: None,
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

    /// Runs WAV clips through the real pipeline (production VAD settings)
    /// with the Vosk worker. Needs the venv and model, so it is ignored:
    /// `BMO_WAKEWORD_CLIPS=<dir> cargo test vosk_clips -- --ignored --nocapture`
    /// where the directory holds 16 kHz mono `si-*.wav` (must wake) and
    /// `no-*.wav` (must not) clips.
    #[test]
    #[ignore = "needs the Vosk venv, model and a clip directory"]
    fn vosk_clips_through_the_pipeline() {
        let Ok(dir) = std::env::var("BMO_WAKEWORD_CLIPS") else {
            panic!("set BMO_WAKEWORD_CLIPS");
        };
        let config = crate::config::WakeWordConfig::default();
        let mut engine = wakeword::VoskEngine::new(
            &config.vosk_python_path,
            &config.vosk_worker_path,
            &config.vosk_model_path,
            config.vosk_stable_frames,
        )
        .expect("start Vosk worker");
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .expect("clip dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
            .collect();
        paths.sort();
        let mut wrong = Vec::new();
        for path in paths {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let samples: Vec<i16> = hound::WavReader::open(&path)
                .expect("wav")
                .samples::<i16>()
                .map(|sample| sample.expect("sample"))
                .collect();
            let (tx, mut rx) = mpsc::channel(8);
            let mut pipeline = AudioPipeline::new(
                AudioConfig {
                    wake_word_min_silence_ms: 700,
                    wake_word_detection_window_ms: 2_000,
                    ..test_config()
                },
                tx,
            );
            let mut vad = Vad::new(0.05, 0.02, 50, 10).adaptive();
            engine.reset();
            let silence = vec![0i16; 16_000];
            let started = std::time::Instant::now();
            for chunk in silence
                .iter()
                .chain(&samples)
                .chain(&silence)
                .copied()
                .collect::<Vec<_>>()
                .chunks(160)
            {
                pipeline.process_frame(&mut vad, &mut engine, None, chunk);
            }
            let mut woke = None;
            while let Ok(event) = rx.try_recv() {
                if let AudioEvent::WakeWordDetected { wake_word } = event {
                    woke.get_or_insert(wake_word);
                }
            }
            println!("{name:40} woke={woke:?} ({:?})", started.elapsed());
            if woke.is_some() != name.starts_with("si-") {
                wrong.push(name);
            }
        }
        assert!(wrong.is_empty(), "wrong clips: {wrong:?}");
    }

    fn test_config() -> AudioConfig {
        AudioConfig {
            input_device: None,
            output_device: None,
            sample_rate: 16_000,
            channels: 1,
            vad_threshold: 0.05,
            wake_word_min_silence_ms: 100,
            wake_word_detection_window_ms: 1_200,
            capture_channel: None,
            respeaker_vad: Default::default(),
        }
    }

    #[test]
    fn a_touch_waits_for_speech_and_keeps_its_first_syllable() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut pipeline = AudioPipeline::new(test_config(), tx);
        let mut vad = Vad::new(0.05, 0.02, 2, 3);
        // No wake-word engine at all, like production today.
        let mut engine = wakeword::NoopEngine;
        let speech = loud_frame();
        let silence = vec![0; 160];

        pipeline.listen_now();
        assert!(matches!(
            rx.try_recv(),
            Ok(AudioEvent::WakeWordDetected {
                wake_word: WakeWord::Touch
            })
        ));
        // A second of silence before speaking does not end the capture.
        for _ in 0..100 {
            pipeline.process_frame(&mut vad, &mut engine, None, &silence);
        }
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
        for _ in 0..20 {
            pipeline.process_frame(&mut vad, &mut engine, None, &speech);
        }
        for _ in 0..80 {
            pipeline.process_frame(&mut vad, &mut engine, None, &silence);
        }
        match rx.try_recv() {
            Ok(AudioEvent::UtteranceReady { wake_word, audio }) => {
                assert_eq!(wake_word, WakeWord::Touch);
                let loud = audio.iter().filter(|s| **s != 0).count();
                // All 20 speech frames, including the ones it took to
                // confirm speech.
                assert_eq!(loud, 20 * speech.len());
            }
            other => panic!("expected the touched command, got {other:?}"),
        }
    }

    #[test]
    fn detects_on_one_signal_and_records_the_other() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut pipeline = AudioPipeline::new(test_config(), tx);
        let mut vad = Vad::new(0.05, 0.02, 2, 3);
        let mut engine = wakeword::NoopEngine;
        let loud = loud_frame();
        // The recognition channel is much quieter: alone it would never
        // pass the VAD, but its audio is what Whisper must get.
        let quiet: Vec<i16> = loud.iter().map(|s| s / 10).collect();
        let silence = vec![0; 160];

        pipeline.listen_now();
        assert!(matches!(
            rx.try_recv(),
            Ok(AudioEvent::WakeWordDetected { .. })
        ));
        for _ in 0..20 {
            pipeline.process_frames(&mut vad, &mut engine, None, &silence, &silence);
        }
        for _ in 0..10 {
            pipeline.process_frames(&mut vad, &mut engine, None, &loud, &quiet);
        }
        for _ in 0..80 {
            pipeline.process_frames(&mut vad, &mut engine, None, &silence, &silence);
        }
        match rx.try_recv() {
            Ok(AudioEvent::UtteranceReady { audio, .. }) => {
                assert!(
                    audio.iter().all(|s| s.abs() <= 1_200),
                    "recorded the quiet channel"
                );
                assert_eq!(audio.iter().filter(|s| **s != 0).count(), 10 * quiet.len());
            }
            other => panic!("expected the command, got {other:?}"),
        }
    }

    #[test]
    fn a_touch_without_speech_gives_up() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut pipeline = AudioPipeline::new(test_config(), tx);
        let mut vad = Vad::new(0.05, 0.02, 2, 3);
        let mut engine = wakeword::NoopEngine;
        let silence = vec![0; 160];

        let (listen_tx, listen_rx) = std::sync::mpsc::channel();
        pipeline.set_listen_trigger(listen_rx);
        assert!(listen_tx.send(()).is_ok() && listen_tx.send(()).is_ok());
        pipeline.poll_listen_requests();
        assert!(matches!(
            rx.try_recv(),
            Ok(AudioEvent::WakeWordDetected { .. })
        ));
        assert!(
            matches!(rx.try_recv(), Err(TryRecvError::Empty)),
            "two taps, one listen"
        );
        for _ in 0..(touch::WAIT_MS / 10 + 10) {
            pipeline.process_frame(&mut vad, &mut engine, None, &silence);
        }
        assert!(matches!(rx.try_recv(), Ok(AudioEvent::ListenCancelled)));
        assert!(pipeline.touch.is_none());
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
                capture_channel: None,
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
