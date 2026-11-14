//! The lip-sync data the server sends with every spoken sentence.

/// Mouth shape for a group of Spanish sounds (same letters as
/// `src/lipsync.rs` and `web/face.js`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Viseme {
    /// Closed mouth, resting smile.
    #[default]
    X,
    /// Lips pressed together: b, v, m, p.
    M,
    /// Upper teeth on the lower lip: f.
    F,
    /// Wide open: a.
    A,
    /// Mid open, spread: e.
    E,
    /// Barely open, very spread: i.
    I,
    /// Round, open: o.
    O,
    /// Small, rounded: u.
    U,
    /// Tongue tip visible: t, d, n, l, r.
    L,
    /// Teeth almost closed: s, z, soft c.
    S,
    /// Mid open, tongue back: k, hard c, q, g, j.
    K,
    /// Rounded with teeth together: ch, ll, consonantal y.
    C,
}

impl Viseme {
    /// Every viseme, in declaration order.
    pub const ALL: [Viseme; 12] = [
        Viseme::X,
        Viseme::M,
        Viseme::F,
        Viseme::A,
        Viseme::E,
        Viseme::I,
        Viseme::O,
        Viseme::U,
        Viseme::L,
        Viseme::S,
        Viseme::K,
        Viseme::C,
    ];

    /// Parse the one-letter name used on the wire; unknown names rest the
    /// mouth, like the web face does.
    pub fn from_name(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.name() == name)
            .unwrap_or_default()
    }

    /// The one-letter wire name.
    pub fn name(self) -> &'static str {
        match self {
            Viseme::X => "X",
            Viseme::M => "M",
            Viseme::F => "F",
            Viseme::A => "A",
            Viseme::E => "E",
            Viseme::I => "I",
            Viseme::O => "O",
            Viseme::U => "U",
            Viseme::L => "L",
            Viseme::S => "S",
            Viseme::K => "K",
            Viseme::C => "C",
        }
    }
}

/// Expression hint for the eyes and brows while speaking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    /// Plain statement.
    #[default]
    Neutral,
    /// Laughter, exclamations, good news.
    Happy,
    /// The reply ends with a question.
    Curious,
}

impl Mood {
    /// Parse the wire name; unknown moods are neutral.
    pub fn from_name(name: &str) -> Self {
        match name {
            "happy" => Mood::Happy,
            "curious" => Mood::Curious,
            _ => Mood::Neutral,
        }
    }
}

/// One sentence's lip-sync: viseme keyframes plus the loudness envelope of
/// the real audio. Mirrors the `speak` event of `src/lipsync.rs`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Timeline {
    /// Total audio length in milliseconds.
    pub duration_ms: f64,
    /// Length of one envelope frame in milliseconds.
    pub frame_ms: f64,
    /// Loudness per frame, 0–255; empty when no audio was available.
    pub env: Vec<u8>,
    /// Keyframes `(start_ms, viseme)`, sorted, each held until the next.
    pub visemes: Vec<(f64, Viseme)>,
    /// Expression for the eyes and brows.
    pub mood: Mood,
}
