//! The short sound BMO plays instead of saying "done".
//!
//! Device orders are silent (see [`crate::tools::commands::SILENT_ACK`]):
//! the reply is a bare `✓` that is never synthesized. When the
//! `confirm_chime` setting is on, the speech paths in [`super::speaker`]
//! play this chime for that `✓` instead, so a voice order still gets a
//! signal, like Alexa's tone after "turn on the light".
//!
//! The sound is two short rising triangle-wave notes, a nod to BMO being a
//! game console, rendered once in memory: no asset file to provision and
//! nothing to regenerate when the voice changes.

use std::sync::OnceLock;

use crate::lipsync::{Mood, SpeechTimeline};
use crate::tools::commands::SILENT_ACK;

/// Sample rate of the rendered WAV (mono, 16-bit).
const SAMPLE_RATE: u32 = 22_050;
/// `(frequency Hz, start s)` of each note: C6 then G6.
const NOTES: [(f32, f32); 2] = [(1046.5, 0.0), (1568.0, 0.085)];
/// Attack of each note, short enough to sound plucked but without a click.
const ATTACK_S: f32 = 0.004;
/// Exponential decay time constant of each note.
const DECAY_S: f32 = 0.07;
/// Total length, including the tail of the second note.
const LENGTH_MS: u32 = 380;
/// Fade-out over the last stretch, so the cut is silent.
const FADE_MS: u32 = 30;
/// Peak level as a fraction of full scale: a soft signal, quieter than the
/// voice.
const PEAK: f32 = 0.3;

/// Whether `text` is the silent acknowledgement the chime stands for.
pub fn is_ack(text: &str) -> bool {
    text.trim() == SILENT_ACK
}

/// The chime as a WAV file, rendered on first use.
pub fn wav() -> &'static [u8] {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(render)
}

/// Face timeline while the chime plays: mouth closed, happy face.
pub fn timeline() -> SpeechTimeline {
    SpeechTimeline::silent(LENGTH_MS, Mood::Happy)
}

fn render() -> Vec<u8> {
    let rate = SAMPLE_RATE as f32;
    let total = (LENGTH_MS * SAMPLE_RATE / 1000) as usize;
    let mut samples = vec![0f32; total];
    for (frequency, start) in NOTES {
        let first = (start * rate) as usize;
        for (index, sample) in samples.iter_mut().enumerate().skip(first) {
            let t = (index - first) as f32 / rate;
            let envelope = (t / ATTACK_S).min(1.0) * (-t / DECAY_S).exp();
            *sample += envelope * triangle(frequency * t);
        }
    }
    let fade = (FADE_MS * SAMPLE_RATE / 1000) as usize;
    for (offset, sample) in samples.iter_mut().rev().take(fade).enumerate() {
        *sample *= offset as f32 / fade as f32;
    }
    let peak = samples
        .iter()
        .fold(0f32, |max, sample| max.max(sample.abs()));
    let gain = if peak > 0.0 { PEAK / peak } else { 0.0 };
    encode(
        samples
            .iter()
            .map(|sample| (sample * gain * f32::from(i16::MAX)) as i16),
    )
}

/// Triangle wave in `[-1, 1]` for a phase given in cycles.
fn triangle(cycles: f32) -> f32 {
    4.0 * (cycles.fract() - 0.5).abs() - 1.0
}

fn encode(samples: impl ExactSizeIterator<Item = i16>) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chime_is_a_short_soft_wav() {
        let wav = wav();
        assert!(super::super::cache::looks_like_wav(wav));
        let data = &wav[44..];
        assert_eq!(data.len() as u32, LENGTH_MS * SAMPLE_RATE / 1000 * 2);
        let peak = data
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        let limit = (PEAK * f32::from(i16::MAX)) as u16 + 1;
        assert!(peak > limit / 2 && peak <= limit, "peak {peak}");
        // Starts and ends in silence: no clicks.
        let first = i16::from_le_bytes([data[0], data[1]]);
        let last = i16::from_le_bytes([data[data.len() - 2], data[data.len() - 1]]);
        assert_eq!((first, last), (0, 0));
    }

    #[test]
    fn only_the_silent_ack_is_a_chime() {
        assert!(is_ack("✓"));
        assert!(is_ack(" ✓\n"));
        assert!(!is_ack("He encendido la luz."));
        assert!(!is_ack(""));
    }

    #[test]
    fn chime_keeps_the_mouth_closed() {
        let timeline = timeline();
        assert_eq!(timeline.duration_ms, LENGTH_MS);
        assert_eq!(timeline.visemes, vec![(0, crate::lipsync::Viseme::Rest)]);
        assert_eq!(timeline.mood, Mood::Happy);
    }
}
