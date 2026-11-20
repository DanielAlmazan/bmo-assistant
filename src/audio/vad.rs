//! Voice Activity Detection — energy-based with hysteresis.
//! Computes RMS of audio chunks and compares against thresholds.
//! Architecture ready for Silero VAD (ONNX) when needed.

pub struct Vad {
    /// Threshold above which audio is considered speech (RMS).
    speech_threshold: f32,

    /// Threshold below which speech transitions back to silence.
    /// Must be lower than `speech_threshold` to create hysteresis.
    silence_threshold: f32,

    /// Whether we are currently in a speech segment.
    speaking: bool,

    /// Number of consecutive silent frames before we declare end of speech.
    silence_frames: usize,

    /// Counter for consecutive silent frames.
    silent_count: usize,

    /// Minimum duration (in frames) of speech to be considered valid.
    min_speech_frames: usize,

    /// Counter for consecutive speech frames.
    speech_count: usize,

    /// RMS of the most recently processed frame, retained for the wake-word
    /// pre-silence gate without a second pass over the PCM samples.
    last_rms: f32,

    /// When set, thresholds follow the room's background level instead of
    /// staying fixed; see [`Vad::adaptive`].
    floor: Option<NoiseFloor>,
}

/// Running estimate of the background level, for [`Vad::adaptive`].
#[derive(Clone, Copy, Debug)]
struct NoiseFloor {
    level: f32,
    /// The fixed speech threshold given to [`Vad::new`], now a ceiling.
    max_speech: f32,
    /// Ceiling for the end-of-speech threshold.
    max_silence: f32,
}

/// Speech must be this many times louder than the background…
const FLOOR_START_FACTOR: f32 = 3.0;
/// …and at least this loud (RMS, 0–1). Same values as the touch capture.
const FLOOR_START_MIN: f32 = 0.015;
/// Quiet again below this many times the background…
const FLOOR_END_FACTOR: f32 = 1.8;
/// …or below this, whichever is higher.
const FLOOR_END_MIN: f32 = 0.01;
/// Per-frame smoothing when the level falls (fast) or rises (slow, ~5 s
/// with 10 ms frames, so a voice does not become the background).
const FLOOR_FALL: f32 = 0.05;
const FLOOR_RISE: f32 = 0.002;

impl Vad {
    /// Create a new VAD.
    ///
    /// - `speech_threshold`: RMS threshold to trigger speech detection.
    /// - `silence_threshold`: RMS threshold to trigger end of speech (must be ≤ speech_threshold).
    /// - `silence_frames`: Consecutive silent frames before end-of-speech.
    /// - `min_speech_frames`: Minimum speech frames to consider a valid utterance.
    pub fn new(
        speech_threshold: f32,
        silence_threshold: f32,
        silence_frames: usize,
        min_speech_frames: usize,
    ) -> Self {
        let silence_threshold = silence_threshold.min(speech_threshold);
        Self {
            speech_threshold,
            silence_threshold,
            speaking: false,
            silence_frames,
            silent_count: 0,
            min_speech_frames,
            speech_count: 0,
            last_rms: 0.0,
            floor: None,
        }
    }

    /// Follow the room's background level, like the touch capture does.
    ///
    /// The fixed thresholds missed normal voices a couple of metres from
    /// the ReSpeaker (the room sits near RMS 0.005, the fixed start was
    /// 0.05). Now speech starts at 3× the background (at least 0.015) and
    /// ends below 1.8× (at least 0.01); the speech threshold given to
    /// [`Vad::new`] becomes the ceiling for noisy rooms. The background
    /// rises slowly (more slowly still during speech) and falls fast.
    pub fn adaptive(mut self) -> Self {
        self.floor = Some(NoiseFloor {
            level: FLOOR_START_MIN / FLOOR_START_FACTOR,
            max_speech: self.speech_threshold,
            // Not the fixed silence threshold: steady noise louder than it
            // would keep the VAD "speaking" forever.
            max_silence: self.speech_threshold,
        });
        self.apply_floor();
        self
    }

    fn apply_floor(&mut self) {
        if let Some(floor) = self.floor {
            self.speech_threshold = (FLOOR_START_FACTOR * floor.level)
                .clamp(FLOOR_START_MIN, floor.max_speech.max(FLOOR_START_MIN));
            self.silence_threshold = (FLOOR_END_FACTOR * floor.level)
                .clamp(FLOOR_END_MIN, floor.max_silence.max(FLOOR_END_MIN))
                .min(self.speech_threshold);
        }
    }

    fn track_floor(&mut self, rms: f32) {
        let speech_threshold = self.speech_threshold;
        let speaking = self.speaking;
        let Some(floor) = self.floor.as_mut() else {
            return;
        };
        if rms < floor.level {
            floor.level += (rms - floor.level) * FLOOR_FALL;
        } else if speaking {
            // Even slower, so steady noise that started a "speech" segment
            // (a fan turned on) still becomes the background and ends it.
            floor.level += (rms - floor.level) * FLOOR_RISE / 4.0;
        } else if rms < speech_threshold {
            floor.level += (rms - floor.level) * FLOOR_RISE;
        }
        self.apply_floor();
    }

    /// Current speech-start threshold (RMS), for diagnostics.
    pub fn speech_threshold(&self) -> f32 {
        self.speech_threshold
    }

    /// Process 16-bit PCM directly, avoiding a per-frame conversion/allocation in
    /// the always-on microphone pipeline.
    ///
    /// Returns `true` when the VAD detects the start of a speech segment.
    pub fn process_i16(&mut self, samples: &[i16]) -> bool {
        if samples.is_empty() {
            return self.process_rms(0.0);
        }
        let sum_sq: f64 = samples
            .iter()
            .map(|sample| {
                let normalized = *sample as f64 / i16::MAX as f64;
                normalized * normalized
            })
            .sum();
        self.process_rms((sum_sq / samples.len() as f64).sqrt() as f32)
    }

    fn process_rms(&mut self, rms: f32) -> bool {
        self.last_rms = rms;
        self.track_floor(rms);
        if self.speaking {
            if rms < self.silence_threshold {
                self.silent_count += 1;
                if self.silent_count >= self.silence_frames {
                    // Transition to silence. Short utterances (< min_speech_frames)
                    // are treated as noise — they never set speaking=true.
                    self.speaking = false;
                    self.speech_count = 0;
                    self.silent_count = 0;
                }
            } else {
                self.silent_count = 0;
                self.speech_count += 1;
            }
            false // no rising edge while already speaking
        } else {
            if rms > self.speech_threshold {
                self.speech_count += 1;
                if self.speech_count >= self.min_speech_frames {
                    self.speaking = true;
                    self.silent_count = 0;
                    return true; // rising edge: speech started
                }
            } else {
                self.speech_count = 0;
            }
            false
        }
    }

    /// Returns true if we are currently in a speech segment.
    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    /// Returns whether the most recently processed frame is below the silence
    /// threshold. This is intentionally independent of the VAD end-of-speech
    /// debounce so a wake word can be armed after the actual pause duration.
    pub fn is_current_frame_silent(&self) -> bool {
        self.last_rms < self.silence_threshold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: i16) -> Vec<i16> {
        (0..160)
            .map(|index| {
                if index % 2 == 0 {
                    amplitude
                } else {
                    -amplitude
                }
            })
            .collect()
    }

    #[test]
    fn adaptive_vad_hears_a_quiet_voice_in_a_quiet_room() {
        let mut fixed = Vad::new(0.05, 0.02, 50, 10);
        let mut adaptive = Vad::new(0.05, 0.02, 50, 10).adaptive();
        // Room at RMS ~0.005 for two seconds, then a voice at ~0.03.
        for _ in 0..200 {
            fixed.process_i16(&tone(160));
            adaptive.process_i16(&tone(160));
        }
        assert!((adaptive.speech_threshold() - FLOOR_START_MIN).abs() < 1e-3);
        let voice = tone(1_000);
        let started_fixed = (0..20).any(|_| fixed.process_i16(&voice));
        let started_adaptive = (0..20).any(|_| adaptive.process_i16(&voice));
        assert!(!started_fixed);
        assert!(started_adaptive);
    }

    #[test]
    fn adaptive_vad_never_exceeds_the_configured_threshold() {
        let mut vad = Vad::new(0.05, 0.02, 50, 10).adaptive();
        // A loud fan (~0.04) for thirty seconds. It first reads as speech
        // and takes some 15 s to become the background.
        for _ in 0..3_000 {
            vad.process_i16(&tone(1_300));
        }
        assert!(vad.speech_threshold() <= 0.05 + f32::EPSILON);
        assert!(!vad.is_speaking());
        assert!(!(0..100).any(|_| vad.process_i16(&tone(1_300))));
    }

    #[test]
    fn test_silence_no_trigger() {
        let mut vad = Vad::new(0.05, 0.02, 5, 3);
        let silence = vec![0i16; 160];
        for _ in 0..100 {
            let triggered = vad.process_i16(&silence);
            assert!(!triggered);
            assert!(!vad.is_speaking());
        }
    }

    #[test]
    fn test_loud_signal_triggers() {
        let mut vad = Vad::new(0.05, 0.02, 5, 3);
        let loud: Vec<i16> = (0..160)
            .map(|i| ((i as f32 * 0.01).sin() * 0.9 * i16::MAX as f32) as i16)
            .collect();

        let mut triggered = false;
        for _ in 0..20 {
            if vad.process_i16(&loud) {
                triggered = true;
            }
        }
        assert!(triggered);
        assert!(vad.is_speaking());
    }

    #[test]
    fn test_end_of_speech() {
        let mut vad = Vad::new(0.05, 0.02, 3, 2);
        let loud: Vec<i16> = (0..160)
            .map(|i| ((i as f32 * 0.01).sin() * 0.9 * i16::MAX as f32) as i16)
            .collect();
        let silence = vec![0i16; 160];

        // Trigger speech
        for _ in 0..5 {
            vad.process_i16(&loud);
        }
        assert!(vad.is_speaking());

        // Send silence — should eventually stop
        for _ in 0..10 {
            vad.process_i16(&silence);
        }
        assert!(!vad.is_speaking());
    }

    #[test]
    fn test_too_short_utterance_ignored() {
        let mut vad = Vad::new(0.05, 0.02, 5, 10);
        let brief: Vec<i16> = (0..160)
            .map(|i| ((i as f32 * 0.01).sin() * 0.9 * i16::MAX as f32) as i16)
            .collect();
        let silence = vec![0i16; 160];

        // Brief burst — only 2 frames, less than min_speech_frames
        for _ in 0..2 {
            vad.process_i16(&brief);
        }
        for _ in 0..10 {
            vad.process_i16(&silence);
        }
        assert!(!vad.is_speaking());
    }
}
