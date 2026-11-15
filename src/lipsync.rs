//! Lip-sync timeline for BMO's animated face.
//!
//! Builds a compact timeline that the web face (`web/face.js`) replays in
//! sync with the speaker:
//!
//! - **Visemes** (mouth shapes) come from the reply text. Spanish spelling
//!   is close to phonetic, so a small rule-based grapheme→viseme pass is
//!   enough; no phonemizer or ML model is needed.
//! - **Timing and loudness** come from the real Piper WAV: an RMS envelope
//!   (one byte per 20 ms frame) drives how wide the mouth opens, and its
//!   silences mark where the phrases are, so the visemes are spread only
//!   over the voiced stretches of the audio.
//!
//! Everything here is pure and cheap: a 10 s reply costs a single pass over
//! ~220 k samples and produces well under 2 KB of JSON.

use serde::Serialize;

/// Length of one envelope frame, in milliseconds.
pub const FRAME_MS: u32 = 20;

/// Silences shorter than this are absorbed into the surrounding speech.
const MIN_PAUSE_MS: u32 = 140;

/// Nominal milliseconds per unit of phoneme weight, used when there is no
/// audio to measure (TTS missing or failed).
const FALLBACK_MS_PER_WEIGHT: f32 = 85.0;

/// Pause inserted between phrases in the audio-less fallback.
const FALLBACK_PAUSE_MS: u32 = 260;

/// Mouth shape. Serialized as a single letter to keep the event small.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Viseme {
    /// Closed mouth, resting smile.
    #[serde(rename = "X")]
    Rest,
    /// Lips pressed together: b, v, m, p.
    #[serde(rename = "M")]
    Mbp,
    /// Upper teeth on the lower lip: f.
    #[serde(rename = "F")]
    Fv,
    /// Wide open: a.
    #[serde(rename = "A")]
    A,
    /// Mid open, spread: e.
    #[serde(rename = "E")]
    E,
    /// Barely open, very spread: i, vocalic y.
    #[serde(rename = "I")]
    I,
    /// Round, open: o.
    #[serde(rename = "O")]
    O,
    /// Small, rounded, pushed forward: u, w.
    #[serde(rename = "U")]
    U,
    /// Slightly open with the tongue tip visible: t, d, n, l, r, ñ.
    #[serde(rename = "L")]
    L,
    /// Teeth almost closed: s, z, soft c.
    #[serde(rename = "S")]
    S,
    /// Mid open, tongue back: k, hard c, q, g, j.
    #[serde(rename = "K")]
    K,
    /// Rounded with teeth together: ch, ll, consonantal y.
    #[serde(rename = "C")]
    Ch,
}

/// Overall expression hint derived from the reply text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mood {
    /// Plain statement.
    Neutral,
    /// Laughter, exclamations, good news.
    Happy,
    /// The reply ends with a question.
    Curious,
}

/// One mouth shape with its relative duration.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Unit {
    viseme: Viseme,
    weight: f32,
}

/// A voiced stretch of audio, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Segment {
    start: u32,
    end: u32,
}

impl Segment {
    fn len(self) -> u32 {
        self.end.saturating_sub(self.start)
    }
}

/// Everything the face needs to animate one spoken reply.
#[derive(Debug, Clone, Serialize)]
pub struct SpeechTimeline {
    /// Total audio length.
    pub duration_ms: u32,
    /// Envelope frame length (always [`FRAME_MS`]).
    pub frame_ms: u32,
    /// Loudness per frame, 0–255. Empty when no audio was available.
    pub env: Vec<u8>,
    /// Keyframes `[start_ms, viseme]`, sorted, each held until the next.
    pub visemes: Vec<(u32, Viseme)>,
    /// Expression hint for the eyes and brows.
    pub mood: Mood,
}

impl SpeechTimeline {
    /// Build a timeline from the reply text and the WAV Piper produced.
    ///
    /// Falls back to [`SpeechTimeline::from_text`] if the WAV cannot be
    /// decoded, so a bad file never leaves the face frozen.
    pub fn from_wav(text: &str, wav: &[u8]) -> Self {
        match Envelope::from_wav(wav) {
            Ok(envelope) => Self::from_envelope(text, &envelope),
            Err(error) => {
                tracing::warn!(%error, "lip-sync: could not decode TTS audio; using text timing");
                Self::from_text(text)
            }
        }
    }

    /// Build a timeline from text alone, with estimated timing. Used when
    /// there is no audio (TTS unavailable).
    pub fn from_text(text: &str) -> Self {
        let phrases = spanish_phrases(text);
        let mut segments = Vec::with_capacity(phrases.len());
        let mut cursor = 0u32;
        for phrase in &phrases {
            let weight: f32 = phrase.iter().map(|unit| unit.weight).sum();
            let len = (weight * FALLBACK_MS_PER_WEIGHT).round().max(1.0) as u32;
            segments.push(Segment {
                start: cursor,
                end: cursor + len,
            });
            cursor += len + FALLBACK_PAUSE_MS;
        }
        let duration_ms = segments.last().map_or(0, |segment| segment.end);
        Self {
            duration_ms,
            frame_ms: FRAME_MS,
            env: Vec::new(),
            visemes: align(&phrases, &segments),
            mood: mood_of(text),
        }
    }

    /// A timeline that keeps the mouth closed for `duration_ms` while the
    /// face shows `mood`: for sounds that are not speech (the confirmation
    /// chime).
    pub fn silent(duration_ms: u32, mood: Mood) -> Self {
        Self {
            duration_ms,
            frame_ms: FRAME_MS,
            env: Vec::new(),
            visemes: vec![(0, Viseme::Rest)],
            mood,
        }
    }

    fn from_envelope(text: &str, envelope: &Envelope) -> Self {
        let phrases = spanish_phrases(text);
        let mut segments = envelope.voiced_segments();
        if segments.is_empty() && envelope.duration_ms > 0 {
            segments.push(Segment {
                start: 0,
                end: envelope.duration_ms,
            });
        }
        Self {
            duration_ms: envelope.duration_ms,
            frame_ms: FRAME_MS,
            env: envelope.normalized(),
            visemes: align(&phrases, &segments),
            mood: mood_of(text),
        }
    }

    /// Serialize as the `{"type":"speak", ...}` WebSocket event.
    pub fn to_event_json(&self) -> String {
        self.to_json("speak", None, None)
    }

    /// Like [`to_event_json`](Self::to_event_json), plus the sentence being
    /// said, for subtitles on the Pi's face.
    pub fn to_spoken_event_json(&self, text: &str) -> String {
        self.to_json("speak", None, Some(text))
    }

    /// Serialize as the `{"type":"speak_audio", "audio": bool, ...}` event
    /// sent to a web client that plays the sentence itself, with the
    /// sentence for subtitles. When `has_audio` is true the WAV follows as
    /// the next binary WebSocket frame.
    pub fn to_client_event_json(&self, has_audio: bool, text: Option<&str>) -> String {
        self.to_json("speak_audio", Some(has_audio), text)
    }

    fn to_json(&self, kind: &str, audio: Option<bool>, text: Option<&str>) -> String {
        #[derive(Serialize)]
        struct Event<'a> {
            r#type: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            audio: Option<bool>,
            #[serde(skip_serializing_if = "Option::is_none")]
            text: Option<&'a str>,
            #[serde(flatten)]
            timeline: &'a SpeechTimeline,
        }
        match serde_json::to_string(&Event {
            r#type: kind,
            audio,
            text,
            timeline: self,
        }) {
            Ok(json) => json,
            Err(error) => {
                // Only plain numbers and enums are serialized, so this cannot
                // really fail; keep the face moving with an empty timeline.
                tracing::warn!(%error, "lip-sync: failed to serialize timeline");
                let audio = audio.map_or(String::new(), |audio| format!(r#","audio":{audio}"#));
                format!(
                    r#"{{"type":"{kind}"{audio},"duration_ms":{},"frame_ms":{FRAME_MS},"env":[],"visemes":[],"mood":"neutral"}}"#,
                    self.duration_ms
                )
            }
        }
    }
}

/// RMS loudness per [`FRAME_MS`] frame.
struct Envelope {
    rms: Vec<f32>,
    duration_ms: u32,
}

impl Envelope {
    fn from_wav(wav: &[u8]) -> anyhow::Result<Self> {
        let mut reader = hound::WavReader::new(std::io::Cursor::new(wav))?;
        let spec = reader.spec();
        anyhow::ensure!(
            spec.sample_rate > 0 && spec.channels > 0,
            "invalid WAV header"
        );
        let per_frame =
            (spec.sample_rate as usize * spec.channels as usize * FRAME_MS as usize / 1000).max(1);

        let mut rms = Vec::new();
        let mut acc = 0.0f64;
        let mut count = 0usize;
        let mut total = 0usize;
        let push = |value: f32, acc: &mut f64, count: &mut usize, rms: &mut Vec<f32>| {
            *acc += f64::from(value) * f64::from(value);
            *count += 1;
            if *count == per_frame {
                rms.push((*acc / *count as f64).sqrt() as f32);
                *acc = 0.0;
                *count = 0;
            }
        };
        match spec.sample_format {
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1i64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
                for sample in reader.samples::<i32>() {
                    push(sample? as f32 * scale, &mut acc, &mut count, &mut rms);
                    total += 1;
                }
            }
            hound::SampleFormat::Float => {
                for sample in reader.samples::<f32>() {
                    push(sample?, &mut acc, &mut count, &mut rms);
                    total += 1;
                }
            }
        }
        if count > 0 {
            rms.push((acc / count as f64).sqrt() as f32);
        }
        let frames = total / spec.channels as usize;
        let duration_ms = (frames as u64 * 1000 / u64::from(spec.sample_rate)) as u32;
        Ok(Self { rms, duration_ms })
    }

    /// Loudness that counts as "full open": the 95th percentile, so a single
    /// plosive spike does not flatten the rest of the reply.
    fn reference(&self) -> f32 {
        let mut sorted: Vec<f32> = self.rms.iter().copied().filter(|v| *v > 0.0).collect();
        if sorted.is_empty() {
            return 0.0;
        }
        sorted.sort_by(f32::total_cmp);
        let index = (sorted.len() - 1) * 95 / 100;
        sorted[index]
    }

    fn silence_threshold(&self) -> f32 {
        (self.reference() * 0.08).max(0.004)
    }

    fn normalized(&self) -> Vec<u8> {
        let reference = self.reference();
        if reference <= 0.0 {
            return vec![0; self.rms.len()];
        }
        self.rms
            .iter()
            .map(|value| ((value / reference).clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect()
    }

    fn voiced_segments(&self) -> Vec<Segment> {
        let threshold = self.silence_threshold();
        let min_pause = (MIN_PAUSE_MS / FRAME_MS) as usize;
        let mut segments: Vec<Segment> = Vec::new();
        let mut start: Option<usize> = None;
        let mut last_voiced = 0usize;
        for (index, value) in self.rms.iter().enumerate() {
            if *value >= threshold {
                match start {
                    Some(_) if index - last_voiced > min_pause => {
                        if let Some(begin) = start {
                            segments.push(frames_to_segment(begin, last_voiced));
                        }
                        start = Some(index);
                    }
                    Some(_) => {}
                    None => start = Some(index),
                }
                last_voiced = index;
            }
        }
        if let Some(begin) = start {
            segments.push(frames_to_segment(begin, last_voiced));
        }
        segments
    }
}

fn frames_to_segment(first: usize, last: usize) -> Segment {
    Segment {
        start: first as u32 * FRAME_MS,
        end: (last as u32 + 1) * FRAME_MS,
    }
}

/// Place the phrases' visemes over the voiced segments.
///
/// Piper pauses at most punctuation but not all (short commas often run
/// together), so there are usually as many or fewer voiced segments than
/// phrases. In that case adjacent phrases are grouped so that each group
/// fills one segment; if the audio has *more* segments than phrases (a
/// breath mid-phrase), all units are spread over the concatenated voiced
/// time. Either way, silences between segments show the resting mouth.
fn align(phrases: &[Vec<Unit>], segments: &[Segment]) -> Vec<(u32, Viseme)> {
    let mut keys: Vec<(u32, Viseme)> = vec![(0, Viseme::Rest)];
    if phrases.is_empty() || segments.is_empty() {
        return keys;
    }
    if phrases.len() >= segments.len() {
        for (group, segment) in group_phrases(phrases, segments).iter().zip(segments) {
            distribute(group, std::slice::from_ref(segment), &mut keys);
        }
    } else {
        let all: Vec<Unit> = phrases.iter().flatten().copied().collect();
        distribute(&all, segments, &mut keys);
    }
    dedupe(keys)
}

/// Merge adjacent phrases into exactly `segments.len()` groups.
///
/// Each pause between segments is matched to the phrase boundary whose
/// share of the total text weight is closest to the pause's share of the
/// total voiced time, keeping boundaries in order. Requires
/// `phrases.len() >= segments.len() >= 1`.
fn group_phrases(phrases: &[Vec<Unit>], segments: &[Segment]) -> Vec<Vec<Unit>> {
    let weight = |phrase: &Vec<Unit>| phrase.iter().map(|unit| unit.weight).sum::<f32>();
    let total_weight: f32 = phrases.iter().map(weight).sum::<f32>().max(f32::EPSILON);
    let total_voiced = segments
        .iter()
        .map(|segment| segment.len())
        .sum::<u32>()
        .max(1) as f32;

    // Cumulative weight share at the end of each phrase except the last.
    let mut boundary_share = Vec::with_capacity(phrases.len());
    let mut acc = 0.0f32;
    for phrase in &phrases[..phrases.len() - 1] {
        acc += weight(phrase);
        boundary_share.push(acc / total_weight);
    }

    let gaps = segments.len() - 1;
    let mut cuts: Vec<usize> = Vec::with_capacity(gaps); // phrase index after which to cut
    let mut voiced = 0u32;
    let mut first_free = 0usize;
    for (gap, segment) in segments[..gaps].iter().enumerate() {
        voiced += segment.len();
        let target = voiced as f32 / total_voiced;
        // Leave enough boundaries for the remaining gaps.
        let last_allowed = boundary_share.len() - (gaps - gap);
        let best = (first_free..=last_allowed)
            .min_by(|a, b| {
                (boundary_share[*a] - target)
                    .abs()
                    .total_cmp(&(boundary_share[*b] - target).abs())
            })
            .unwrap_or(first_free);
        cuts.push(best);
        first_free = best + 1;
    }

    let mut groups: Vec<Vec<Unit>> = Vec::with_capacity(segments.len());
    let mut current: Vec<Unit> = Vec::new();
    let mut cut_iter = cuts.into_iter().peekable();
    for (index, phrase) in phrases.iter().enumerate() {
        current.extend_from_slice(phrase);
        if cut_iter.peek() == Some(&index) {
            cut_iter.next();
            groups.push(std::mem::take(&mut current));
        }
    }
    groups.push(current);
    groups
}

/// Spread `units` over `segments`, proportionally to their weights, and
/// append the keyframes (including rests in the gaps) to `keys`.
fn distribute(units: &[Unit], segments: &[Segment], keys: &mut Vec<(u32, Viseme)>) {
    let total_weight: f32 = units.iter().map(|unit| unit.weight).sum();
    let voiced: u32 = segments.iter().map(|segment| segment.len()).sum();
    if units.is_empty() || total_weight <= 0.0 || voiced == 0 {
        return;
    }

    let mut timed: Vec<(u32, Viseme)> = Vec::with_capacity(units.len());
    let mut before = 0.0f32;
    for unit in units {
        let offset = (before / total_weight * voiced as f32) as u32;
        timed.push((voiced_offset_to_time(offset, segments), unit.viseme));
        before += unit.weight;
    }

    let mut out: Vec<(u32, Viseme)> = Vec::with_capacity(timed.len() + segments.len() * 2);
    let mut next = 0usize;
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            // Resume whatever unit was active when the gap began.
            if let Some(&(_, active)) = out.iter().rev().find(|(_, v)| *v != Viseme::Rest) {
                if timed
                    .get(next)
                    .is_none_or(|(time, _)| *time > segment.start)
                {
                    out.push((segment.start, active));
                }
            }
        }
        while let Some(&(time, viseme)) = timed.get(next) {
            if time >= segment.end {
                break;
            }
            out.push((time, viseme));
            next += 1;
        }
        out.push((segment.end, Viseme::Rest));
    }
    keys.extend(out);
}

fn voiced_offset_to_time(offset: u32, segments: &[Segment]) -> u32 {
    let mut cumulative = 0u32;
    for segment in segments {
        if offset < cumulative + segment.len() {
            return segment.start + (offset - cumulative);
        }
        cumulative += segment.len();
    }
    segments
        .last()
        .map_or(0, |segment| segment.end.saturating_sub(1))
}

fn dedupe(keys: Vec<(u32, Viseme)>) -> Vec<(u32, Viseme)> {
    let mut out: Vec<(u32, Viseme)> = Vec::with_capacity(keys.len());
    for (time, viseme) in keys {
        match out.last_mut() {
            Some(last) if last.1 == viseme => {}
            Some(last) if last.0 == time => last.1 = viseme,
            _ => out.push((time, viseme)),
        }
    }
    out
}

fn mood_of(text: &str) -> Mood {
    let lower = text.to_lowercase();
    if lower.trim_end().ends_with('?') {
        return Mood::Curious;
    }
    const HAPPY: [&str; 8] = [
        "jaja",
        "jeje",
        "genial",
        "estupendo",
        "¡",
        "!",
        "perfecto",
        "hola",
    ];
    if HAPPY.iter().any(|marker| lower.contains(marker)) {
        Mood::Happy
    } else {
        Mood::Neutral
    }
}

fn is_vowel(c: char) -> bool {
    matches!(
        c,
        'a' | 'e' | 'i' | 'o' | 'u' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'ü'
    )
}

fn is_front_vowel(c: char) -> bool {
    matches!(c, 'e' | 'i' | 'é' | 'í')
}

fn is_phrase_break(c: char) -> bool {
    matches!(
        c,
        ',' | '.' | ';' | ':' | '!' | '?' | '¡' | '¿' | '…' | '—' | '(' | ')' | '\n'
    )
}

/// Spanish grapheme→viseme pass, split into phrases at punctuation.
///
/// Iterates over `char`s, never byte offsets, so accented text is safe.
fn spanish_phrases(text: &str) -> Vec<Vec<Unit>> {
    let chars: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let mut phrases: Vec<Vec<Unit>> = Vec::new();
    let mut current: Vec<Unit> = Vec::new();
    let push = |current: &mut Vec<Unit>, viseme: Viseme, weight: f32| match current.last_mut() {
        Some(last) if last.viseme == viseme => last.weight += weight,
        _ => current.push(Unit { viseme, weight }),
    };

    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        let after = chars.get(i + 2).copied().unwrap_or(' ');
        let mut skip = 0usize;
        match c {
            'a' => push(&mut current, Viseme::A, 1.0),
            'á' => push(&mut current, Viseme::A, 1.3),
            'e' => push(&mut current, Viseme::E, 1.0),
            'é' => push(&mut current, Viseme::E, 1.3),
            'i' => push(&mut current, Viseme::I, 0.9),
            'í' => push(&mut current, Viseme::I, 1.2),
            'o' => push(&mut current, Viseme::O, 1.0),
            'ó' => push(&mut current, Viseme::O, 1.3),
            'u' | 'ü' => push(&mut current, Viseme::U, 0.9),
            'ú' => push(&mut current, Viseme::U, 1.2),
            'w' => push(&mut current, Viseme::U, 0.7),
            'y' if is_vowel(next) => push(&mut current, Viseme::Ch, 0.7),
            'y' => push(&mut current, Viseme::I, 0.8),
            'b' | 'v' | 'm' | 'p' => push(&mut current, Viseme::Mbp, 0.7),
            'f' => push(&mut current, Viseme::Fv, 0.7),
            'r' if next == 'r' => {
                push(&mut current, Viseme::L, 0.8);
                skip = 1;
            }
            'l' if next == 'l' => {
                push(&mut current, Viseme::Ch, 0.8);
                skip = 1;
            }
            't' | 'd' | 'n' | 'l' | 'r' | 'ñ' => push(&mut current, Viseme::L, 0.55),
            's' | 'z' => push(&mut current, Viseme::S, 0.75),
            'x' => {
                push(&mut current, Viseme::K, 0.5);
                push(&mut current, Viseme::S, 0.6);
            }
            'c' if next == 'h' => {
                push(&mut current, Viseme::Ch, 0.8);
                skip = 1;
            }
            'c' if is_front_vowel(next) => push(&mut current, Viseme::S, 0.75),
            'c' | 'k' | 'j' => push(&mut current, Viseme::K, 0.6),
            'q' => {
                push(&mut current, Viseme::K, 0.6);
                if next == 'u' {
                    skip = 1;
                }
            }
            'g' => {
                push(&mut current, Viseme::K, 0.6);
                if next == 'u' && is_front_vowel(after) {
                    skip = 1;
                }
            }
            'h' => {}
            '0'..='9' => {
                // Piper reads digits as words; two generic syllables keep the
                // mouth busy for roughly the right time.
                push(&mut current, Viseme::K, 0.5);
                push(&mut current, Viseme::A, 1.0);
                push(&mut current, Viseme::L, 0.5);
                push(&mut current, Viseme::O, 1.0);
            }
            c if is_phrase_break(c) => {
                if !current.is_empty() {
                    phrases.push(std::mem::take(&mut current));
                }
            }
            _ => {}
        }
        i += 1 + skip;
    }
    if !current.is_empty() {
        phrases.push(current);
    }
    phrases
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visemes(text: &str) -> Vec<Viseme> {
        spanish_phrases(text)
            .into_iter()
            .flatten()
            .map(|unit| unit.viseme)
            .collect()
    }

    /// Build a 16-bit mono WAV with tone bursts (amplitude 0.5) at the given
    /// millisecond ranges and silence elsewhere.
    fn wav_with_bursts(total_ms: u32, bursts: &[(u32, u32)]) -> Vec<u8> {
        let rate = 16_000u32;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = hound::WavWriter::new(&mut cursor, spec).expect("writer");
            for n in 0..(rate * total_ms / 1000) {
                let ms = n * 1000 / rate;
                let on = bursts.iter().any(|(a, b)| ms >= *a && ms < *b);
                let value = if on {
                    (f32::sin(n as f32 * 0.2) * 16_000.0) as i16
                } else {
                    0
                };
                writer.write_sample(value).expect("sample");
            }
            writer.finalize().expect("finalize");
        }
        cursor.into_inner()
    }

    #[test]
    fn spoken_events_carry_the_sentence_for_subtitles() {
        let timeline = SpeechTimeline::from_text("¿Qué tal?");
        let plain: serde_json::Value =
            serde_json::from_str(&timeline.to_event_json()).unwrap_or_default();
        assert!(plain.get("text").is_none());
        let spoken: serde_json::Value =
            serde_json::from_str(&timeline.to_spoken_event_json("¿Qué tal?"))
                .unwrap_or_default();
        assert_eq!(spoken["type"], "speak");
        assert_eq!(spoken["text"], "¿Qué tal?");
        assert!(spoken["visemes"].is_array());
    }

    #[test]
    fn spanish_digraphs_and_silent_letters() {
        assert_eq!(visemes("hola"), vec![Viseme::O, Viseme::L, Viseme::A]);
        assert_eq!(
            visemes("queso"),
            vec![Viseme::K, Viseme::E, Viseme::S, Viseme::O]
        );
        assert_eq!(
            visemes("chulo"),
            vec![Viseme::Ch, Viseme::U, Viseme::L, Viseme::O]
        );
        assert_eq!(
            visemes("guiso"),
            vec![Viseme::K, Viseme::I, Viseme::S, Viseme::O]
        );
        assert_eq!(
            visemes("cielo"),
            vec![Viseme::S, Viseme::I, Viseme::E, Viseme::L, Viseme::O]
        );
        assert_eq!(
            visemes("perro"),
            vec![Viseme::Mbp, Viseme::E, Viseme::L, Viseme::O]
        );
        assert_eq!(
            visemes("llave"),
            vec![Viseme::Ch, Viseme::A, Viseme::Mbp, Viseme::E]
        );
    }

    #[test]
    fn accents_are_handled_by_char_not_byte() {
        // Would panic with byte slicing; also checks stressed vowels weigh more.
        let phrases = spanish_phrases("Está aquí, ñandú.");
        assert_eq!(phrases.len(), 2);
        let first = &phrases[0];
        assert!(
            first
                .iter()
                .any(|unit| unit.viseme == Viseme::A && unit.weight > 1.0)
        );
    }

    #[test]
    fn punctuation_splits_phrases_and_symbols_are_ignored() {
        let phrases = spanish_phrases("¡Hola! ¿Qué tal? 😺 Bien.");
        assert_eq!(phrases.len(), 3);
        assert!(spanish_phrases("... ¿? 😺").is_empty());
    }

    #[test]
    fn text_timeline_is_sorted_and_ends_at_rest() {
        let timeline = SpeechTimeline::from_text("Hola, soy BMO.");
        assert!(timeline.duration_ms > 0);
        assert!(timeline.env.is_empty());
        assert!(timeline.visemes.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(timeline.visemes.first().map(|k| k.0), Some(0));
        assert_eq!(timeline.visemes.last().map(|k| k.1), Some(Viseme::Rest));
    }

    #[test]
    fn wav_envelope_finds_voiced_segments() {
        let wav = wav_with_bursts(2_000, &[(200, 800), (1_200, 1_800)]);
        let envelope = Envelope::from_wav(&wav).expect("decode");
        assert_eq!(envelope.duration_ms, 2_000);
        assert_eq!(envelope.rms.len(), 100);
        let segments = envelope.voiced_segments();
        assert_eq!(segments.len(), 2, "{segments:?}");
        assert!(segments[0].start.abs_diff(200) <= FRAME_MS);
        assert!(segments[1].end.abs_diff(1_800) <= FRAME_MS);
    }

    #[test]
    fn phrases_map_onto_matching_segments() {
        let wav = wav_with_bursts(2_000, &[(200, 800), (1_200, 1_800)]);
        let timeline = SpeechTimeline::from_wav("Hola, adiós.", &wav);
        assert_eq!(timeline.env.len(), 100);
        assert!(timeline.env.iter().any(|v| *v > 200));
        // Rest during the gap between phrases.
        let at = |ms: u32| {
            timeline
                .visemes
                .iter()
                .rev()
                .find(|(t, _)| *t <= ms)
                .map(|k| k.1)
        };
        assert_eq!(at(100), Some(Viseme::Rest));
        assert_eq!(at(1_000), Some(Viseme::Rest));
        assert_eq!(at(1_900), Some(Viseme::Rest));
        assert_ne!(at(300), Some(Viseme::Rest));
        // Second phrase ("adiós") starts with A at the second burst.
        assert_eq!(at(1_210), Some(Viseme::A));
    }

    #[test]
    fn mismatched_phrase_count_keeps_units_inside_voiced_time() {
        let wav = wav_with_bursts(2_000, &[(200, 800), (1_200, 1_800)]);
        let timeline = SpeechTimeline::from_wav("Hola qué tal estás hoy", &wav);
        for (time, viseme) in &timeline.visemes {
            if *viseme != Viseme::Rest {
                let inside = (180..820).contains(time) || (1_180..1_820).contains(time);
                assert!(inside, "{viseme:?} at {time} ms falls in silence");
            }
        }
    }

    #[test]
    fn extra_phrases_are_grouped_onto_fewer_segments() {
        // Like real Piper output: "Soy BMO, tu amigo" runs the comma together.
        let wav = wav_with_bursts(3_000, &[(100, 400), (800, 1_700), (2_100, 2_900)]);
        let text = "¡Hola! Soy BMO, tu amigo. ¿Quieres algo?";
        let phrases = spanish_phrases(text);
        assert_eq!(phrases.len(), 4);
        let envelope = Envelope::from_wav(&wav).expect("decode");
        let segments = envelope.voiced_segments();
        assert_eq!(segments.len(), 3);
        let groups = group_phrases(&phrases, &segments);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0], phrases[0]);
        assert_eq!(groups[2], phrases[3]);

        let timeline = SpeechTimeline::from_wav(text, &wav);
        let at = |ms: u32| {
            timeline
                .visemes
                .iter()
                .rev()
                .find(|(t, _)| *t <= ms)
                .map(|k| k.1)
        };
        // "Hola" starts with O and "Quieres" with K, each on its own burst.
        assert_eq!(at(110), Some(Viseme::O));
        assert_eq!(at(2_110), Some(Viseme::K));
        assert_eq!(at(1_900), Some(Viseme::Rest));
    }

    #[test]
    fn group_phrases_with_single_segment_merges_everything() {
        let phrases = spanish_phrases("Uno, dos, tres.");
        let segments = [Segment { start: 0, end: 900 }];
        let groups = group_phrases(&phrases, &segments);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), phrases.iter().map(Vec::len).sum::<usize>());
    }

    #[test]
    fn invalid_wav_falls_back_to_text_timing() {
        let timeline = SpeechTimeline::from_wav("Hola.", b"not a wav");
        assert!(timeline.duration_ms > 0);
        assert!(timeline.env.is_empty());
    }

    #[test]
    fn event_json_has_compact_shape() {
        let json = SpeechTimeline::from_text("¿Hola?").to_event_json();
        let value: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(value["type"], "speak");
        assert_eq!(value["mood"], "curious");
        assert_eq!(value["visemes"][0], serde_json::json!([0, "O"]));
        assert!(value.get("audio").is_none());
    }

    #[test]
    fn client_event_json_says_whether_audio_follows() {
        let timeline = SpeechTimeline::from_text("Hola");
        let with: serde_json::Value =
            serde_json::from_str(&timeline.to_client_event_json(true, None)).expect("json");
        assert_eq!(with["type"], "speak_audio");
        assert_eq!(with["audio"], true);
        assert_eq!(with["duration_ms"], timeline.duration_ms);
        let without: serde_json::Value =
            serde_json::from_str(&timeline.to_client_event_json(false, None)).expect("json");
        assert_eq!(without["audio"], false);
    }

    #[test]
    fn mood_detection() {
        assert_eq!(mood_of("Jajaja, qué bueno"), Mood::Happy);
        assert_eq!(mood_of("¿Quieres que encienda la luz?"), Mood::Curious);
        assert_eq!(mood_of("Son las cinco."), Mood::Neutral);
    }
}
