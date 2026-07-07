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

    /// Sample rate (Hz) used to calculate frame duration.
    sample_rate: u32,

    /// Typical frame size in samples, for info only.
    frame_size: usize,
}

impl Vad {
    /// Create a new VAD.
    ///
    /// - `speech_threshold`: RMS threshold to trigger speech detection.
    /// - `silence_threshold`: RMS threshold to trigger end of speech (must be ≤ speech_threshold).
    /// - `silence_frames`: Consecutive silent frames before end-of-speech.
    /// - `min_speech_frames`: Minimum speech frames to consider a valid utterance.
    /// - `sample_rate`: Sample rate (Hz).
    pub fn new(
        speech_threshold: f32,
        silence_threshold: f32,
        silence_frames: usize,
        min_speech_frames: usize,
        sample_rate: u32,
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
            sample_rate,
            frame_size: 0,
        }
    }

    /// Default configuration for 16 kHz audio (10 ms frames = 160 samples).
    pub fn default_16k() -> Self {
        Self::new(0.05, 0.02, 30, 10, 16000)
    }

    /// Process a frame of audio samples (f32, normalized [-1, 1]).
    ///
    /// Returns `true` when the VAD detects the START of a speech segment
    /// (rising edge trigger). The caller should check `is_speaking()` to
    /// know if we are currently in speech.
    pub fn process(&mut self, samples: &[f32]) -> bool {
        self.frame_size = samples.len();
        let rms = rms(samples);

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

    /// Current frame size in samples.
    pub fn frame_size(&self) -> usize {
        self.frame_size
    }

    /// Sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
}

/// Root Mean Square of normalized audio samples.
fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_silence_no_trigger() {
        let mut vad = Vad::new(0.05, 0.02, 5, 3, 16000);
        let silence = vec![0.0f32; 160];
        for _ in 0..100 {
            let triggered = vad.process(&silence);
            assert!(!triggered);
            assert!(!vad.is_speaking());
        }
    }

    #[test]
    fn test_loud_signal_triggers() {
        let mut vad = Vad::new(0.05, 0.02, 5, 3, 16000);
        let loud: Vec<f32> = (0..160).map(|i| (i as f32 * 0.01).sin() * 0.9).collect();

        let mut triggered = false;
        for _ in 0..20 {
            if vad.process(&loud) {
                triggered = true;
            }
        }
        assert!(triggered);
        assert!(vad.is_speaking());
    }

    #[test]
    fn test_end_of_speech() {
        let mut vad = Vad::new(0.05, 0.02, 3, 2, 16000);
        let loud: Vec<f32> = (0..160).map(|i| (i as f32 * 0.01).sin() * 0.9).collect();
        let silence = vec![0.0f32; 160];

        // Trigger speech
        for _ in 0..5 {
            vad.process(&loud);
        }
        assert!(vad.is_speaking());

        // Send silence — should eventually stop
        for _ in 0..10 {
            vad.process(&silence);
        }
        assert!(!vad.is_speaking());
    }

    #[test]
    fn test_too_short_utterance_ignored() {
        let mut vad = Vad::new(0.05, 0.02, 5, 10, 16000);
        let brief: Vec<f32> = (0..160)
            .map(|i| (i as f32 * 0.01).sin() * 0.9)
            .collect();
        let silence = vec![0.0f32; 160];

        // Brief burst — only 2 frames, less than min_speech_frames
        for _ in 0..2 {
            vad.process(&brief);
        }
        for _ in 0..10 {
            vad.process(&silence);
        }
        assert!(!vad.is_speaking());
    }
}
