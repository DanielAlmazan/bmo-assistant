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
}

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
        }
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
