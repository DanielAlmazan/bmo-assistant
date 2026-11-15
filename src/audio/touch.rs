//! Capturing one command after a touch on the face ("listen now").
//!
//! Unlike the always-on path, here we *know* someone is about to speak, so
//! the detector adapts to the room instead of using the fixed VAD
//! threshold: the first [`CALIBRATION_MS`] after the touch measure the
//! background level, and speech is whatever rises clearly above it. That
//! keeps quiet voices and the first syllable, which the global VAD (fixed
//! RMS, 100 ms above it) was missing in tests on the Pi.
//!
//! Levels come from the detection signal (all mic channels averaged); the
//! audio kept is the recognition signal (see `capture::downmix`).

/// Background measurement right after the touch.
pub const CALIBRATION_MS: usize = 200;
/// Give up if nobody starts speaking within this time.
pub const WAIT_MS: usize = 6_000;
/// Audio kept from before speech is confirmed.
pub const LEAD_MS: usize = 500;
/// Speech ends after this much quiet.
pub const END_SILENCE_MS: usize = 700;
/// Longest command.
pub const MAX_MS: usize = 8_000;
/// Consecutive loud 10 ms frames that confirm speech has started.
const START_FRAMES: usize = 3;
/// Speech must be this many times louder than the background…
const START_FACTOR: f32 = 3.0;
/// …and at least this loud (RMS, 0–1).
const START_MIN: f32 = 0.015;
/// Below this many times the background counts as quiet again…
const END_FACTOR: f32 = 1.8;
/// …or below this, whichever is higher.
const END_MIN: f32 = 0.01;
/// Cap on the measured background: if someone starts talking during the
/// calibration, their voice must not become "the room".
const BACKGROUND_MAX: f32 = 0.02;

/// What the capture decided after a frame.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Keep feeding frames.
    Continue,
    /// The command is complete.
    Done(Vec<i16>),
    /// Nobody spoke in time.
    Cancelled,
}

#[derive(Debug)]
enum Phase {
    Calibrating {
        frames: usize,
        sum: f32,
    },
    Waiting {
        start: f32,
        end: f32,
        loud: usize,
        waited: usize,
    },
    Speaking {
        end: f32,
        quiet: usize,
    },
}

/// One touch-triggered capture.
#[derive(Debug)]
pub struct TouchCapture {
    rate: usize,
    phase: Phase,
    audio: Vec<i16>,
}

impl TouchCapture {
    /// Start a capture for audio at `sample_rate` Hz.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            rate: sample_rate as usize,
            phase: Phase::Calibrating {
                frames: 0,
                sum: 0.0,
            },
            audio: Vec::new(),
        }
    }

    fn samples(&self, ms: usize) -> usize {
        self.rate * ms / 1_000
    }

    /// Feed one frame: `detect` for levels, `keep` for the recording (same
    /// length).
    pub fn push(&mut self, detect: &[i16], keep: &[i16]) -> Step {
        let level = rms(detect);
        self.audio.extend_from_slice(keep);
        let frame = keep.len().max(1);
        let (calibration, wait, end_silence, max) = (
            self.samples(CALIBRATION_MS),
            self.samples(WAIT_MS),
            self.samples(END_SILENCE_MS),
            self.samples(MAX_MS),
        );
        let recorded = self.audio.len();
        match &mut self.phase {
            Phase::Calibrating { frames, sum } => {
                *frames += 1;
                *sum += level;
                if *frames * frame >= calibration {
                    let background = (*sum / *frames as f32).min(BACKGROUND_MAX);
                    let start = (background * START_FACTOR).max(START_MIN);
                    let end = (background * END_FACTOR).max(END_MIN).min(start);
                    tracing::debug!(background, start, end, "touch capture calibrated");
                    self.phase = Phase::Waiting {
                        start,
                        end,
                        loud: 0,
                        waited: recorded,
                    };
                }
                self.trim_lead();
                Step::Continue
            }
            Phase::Waiting {
                start,
                end,
                loud,
                waited,
            } => {
                *waited += frame;
                *loud = if level > *start { *loud + 1 } else { 0 };
                if *loud >= START_FRAMES {
                    let end = *end;
                    self.phase = Phase::Speaking { end, quiet: 0 };
                    return Step::Continue;
                }
                if *waited >= wait {
                    return Step::Cancelled;
                }
                self.trim_lead();
                Step::Continue
            }
            Phase::Speaking { end, quiet } => {
                *quiet = if level < *end { *quiet + frame } else { 0 };
                if *quiet >= end_silence || recorded >= max {
                    return Step::Done(std::mem::take(&mut self.audio));
                }
                Step::Continue
            }
        }
    }

    /// Before speech starts, only the last [`LEAD_MS`] are worth keeping.
    fn trim_lead(&mut self) {
        let lead = self.samples(LEAD_MS);
        if self.audio.len() > lead {
            let excess = self.audio.len() - lead;
            self.audio.drain(..excess);
        }
    }
}

/// Root mean square of a frame, 0–1.
fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f64 = frame
        .iter()
        .map(|s| {
            let v = f64::from(*s) / f64::from(i16::MAX);
            v * v
        })
        .sum();
    (sum / frame.len() as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    /// A 10 ms frame at roughly the given RMS.
    fn frame(level: f32) -> Vec<i16> {
        let amplitude = (level * f32::from(i16::MAX)) as i16;
        (0..160)
            .map(|i| if i % 2 == 0 { amplitude } else { -amplitude })
            .collect()
    }

    fn feed(capture: &mut TouchCapture, level: f32, frames: usize) -> Option<Step> {
        let f = frame(level);
        for _ in 0..frames {
            let step = capture.push(&f, &f);
            if step != Step::Continue {
                return Some(step);
            }
        }
        None
    }

    #[test]
    fn a_quiet_voice_over_a_quiet_room_is_captured_whole() {
        let mut c = TouchCapture::new(RATE);
        // Room at 0.005, voice at only 0.025: under the global VAD's 0.05.
        assert_eq!(feed(&mut c, 0.005, 100), None);
        assert_eq!(feed(&mut c, 0.025, 150), None);
        match feed(&mut c, 0.005, 100) {
            Some(Step::Done(audio)) => {
                let voiced = audio.chunks(160).filter(|f| rms(f) > 0.02).count();
                assert_eq!(voiced, 150, "every voiced frame, including the first ones");
                assert!(
                    audio.len() <= (50 + 150 + 70) * 160,
                    "lead + voice + end silence"
                );
            }
            other => panic!("expected a command, got {other:?}"),
        }
    }

    #[test]
    fn a_noisy_room_needs_a_clearly_louder_voice() {
        let mut c = TouchCapture::new(RATE);
        assert_eq!(feed(&mut c, 0.03, 20), None);
        // Same level as the room: not speech.
        assert_eq!(feed(&mut c, 0.035, 100), None);
        assert_eq!(feed(&mut c, 0.12, 50), None);
        assert!(matches!(feed(&mut c, 0.03, 100), Some(Step::Done(_))));
    }

    #[test]
    fn talking_straight_away_is_not_mistaken_for_the_room() {
        let mut c = TouchCapture::new(RATE);
        // Speech from the first frame, louder than the background cap.
        assert_eq!(feed(&mut c, 0.08, 60), None);
        assert!(matches!(feed(&mut c, 0.004, 80), Some(Step::Done(_))));
    }

    #[test]
    fn silence_cancels_after_the_wait() {
        let mut c = TouchCapture::new(RATE);
        let frames = (CALIBRATION_MS + WAIT_MS) / 10;
        assert_eq!(feed(&mut c, 0.004, frames + 5), Some(Step::Cancelled));
    }

    #[test]
    fn a_long_command_is_cut_at_the_maximum() {
        let mut c = TouchCapture::new(RATE);
        assert_eq!(feed(&mut c, 0.004, 20), None);
        match feed(&mut c, 0.2, MAX_MS / 10 + 10) {
            Some(Step::Done(audio)) => assert!(audio.len() <= RATE as usize * MAX_MS / 1_000 + 160),
            other => panic!("expected a cut command, got {other:?}"),
        }
    }
}
