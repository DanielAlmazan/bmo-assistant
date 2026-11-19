//! Deterministic intent matching that runs before any model.
//!
//! Local models are the slow part of a chat turn on the Pi (seconds per
//! call, see `CHANGELOG.md` 2026-11-12), and for the most common requests
//! they add nothing: "¿qué hora es?" has a fixed answer and a bare
//! greeting needs no reasoning. These matchers answer such messages in
//! microseconds; anything they don't recognise falls through to the
//! router/LLM path unchanged.
//!
//! All matching works on [`normalize`]d text: lower-case, accents removed,
//! punctuation turned into spaces. Typed and transcribed Spanish varies a
//! lot in accents and punctuation ("que hora es", "¿Qué hora es?"), so the
//! patterns are written without them.

/// Lower-case `text`, strip Spanish accents and replace every
/// non-alphanumeric character with a single space.
///
/// Works on `char`s, never byte offsets, so multi-byte input is safe.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = true;
    for c in text.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            other => other,
        };
        if c.is_alphanumeric() {
            out.push(c);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Whether `normalized` contains `phrase` as whole words.
///
/// Both arguments must already be [`normalize`]d. Padding with spaces
/// keeps "hora" from matching inside "ahora".
pub fn contains_phrase(normalized: &str, phrase: &str) -> bool {
    let haystack = format!(" {normalized} ");
    haystack.contains(&format!(" {phrase} "))
}

/// Longest message (in words) still treated as a plain time/date
/// question. Longer messages usually carry more than the question, so
/// they go to the LLM instead.
const MAX_TIME_QUERY_WORDS: usize = 10;

/// Phrases that ask for the current time or date.
const TIME_PHRASES: &[&str] = &[
    "que hora",
    "que horas",
    "la hora",
    "hora es",
    "hora tienes",
    "hora seran",
    "que dia es",
    "que dia estamos",
    "dia es hoy",
    "dia de la semana",
    "dia del mes",
    "que fecha",
    "fecha de hoy",
    "fecha es hoy",
    "fecha actual",
    "que mes",
    "mes estamos",
    "mes actual",
];

/// Phrases that look like time questions but ask about something else:
/// a schedule ("¿a qué hora abre…?"), a past or future date, or a
/// duration.
const TIME_EXCLUSIONS: &[&str] = &[
    "a que hora",
    "que hora abre",
    "que hora cierra",
    "manana",
    "ayer",
    "pasado",
    "cuantas horas",
    "cuanto falta",
    "cuantos dias",
    "hora de",
];

/// Whether `message` asks for the current time or date, and nothing
/// else. Used by `get_time`'s intent matcher.
pub fn is_time_query(message: &str) -> bool {
    let n = normalize(message);
    if n.is_empty() || n.split(' ').count() > MAX_TIME_QUERY_WORDS {
        return false;
    }
    TIME_PHRASES.iter().any(|p| contains_phrase(&n, p))
        && !TIME_EXCLUSIONS.iter().any(|p| contains_phrase(&n, p))
}

/// Words that may appear in a pure greeting. A message made only of
/// these words (and containing a [`GREETING_TRIGGERS`] phrase) is a
/// greeting; any other word sends it to the LLM.
const GREETING_WORDS: &[&str] = &[
    "hola", "holi", "holaa", "hey", "ey", "oye", "buenas", "buenos", "buena", "dias", "tardes",
    "noches", "saludos", "hi", "hello", "bmo", "bimo", "beemo", "que", "tal", "como", "estas",
    "esta", "va", "todo", "bien", "amigo", "amiguito",
];

/// Phrases that make a message a greeting (and not, say, a bare "¿qué?").
const GREETING_TRIGGERS: &[&str] = &[
    "hola",
    "holi",
    "holaa",
    "hey",
    "ey",
    "oye",
    "buenas",
    "buenos dias",
    "saludos",
    "hi",
    "hello",
    "que tal",
    "como estas",
    "como va",
];

/// Whether `message` is only a greeting ("Hola BMO, ¿qué tal?").
pub fn is_greeting(message: &str) -> bool {
    let n = normalize(message);
    if n.is_empty() {
        return false;
    }
    n.split(' ').all(|w| GREETING_WORDS.contains(&w))
        && GREETING_TRIGGERS.iter().any(|p| contains_phrase(&n, p))
}

/// In-character replies to a bare greeting. Short on purpose: TTS time
/// grows with the length of the text. Public so the TTS cache can be
/// pre-warmed with them. The «hola» opens a longer sentence instead of
/// being a lone «¡Hola!»: replies are synthesized sentence by sentence, and
/// the trained voice says a one-word exclamation oddly.
pub const GREETING_REPLIES: &[&str] = &[
    "Hola, soy BMO. ¡Qué bien que vengas a jugar conmigo!",
    "Hola, amigo, BMO está muy contento de verte.",
    "Hola, aquí BMO, listo para la aventura. ¿Qué hacemos?",
    "Hey, BMO está genial. ¿Y tú qué tal?",
];

/// Reply for a bare greeting, or `None` if `message` is not one.
///
/// `seed` picks the variant (callers pass something that changes between
/// requests, e.g. the current second) so BMO doesn't always say the same
/// line; the function itself stays pure and testable.
pub fn greeting_reply(message: &str, seed: u64) -> Option<&'static str> {
    if !is_greeting(message) {
        return None;
    }
    let index = (seed % GREETING_REPLIES.len() as u64) as usize;
    GREETING_REPLIES.get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_accents_and_punctuation() {
        assert_eq!(normalize("¿Qué hora es?"), "que hora es");
        assert_eq!(normalize("  ¡Hola,   BMO!  "), "hola bmo");
        assert_eq!(normalize("Año"), "ano");
        assert_eq!(normalize(""), "");
        assert_eq!(normalize("¿¡!?"), "");
    }

    #[test]
    fn phrase_match_respects_word_boundaries() {
        assert!(contains_phrase("que hora es", "hora es"));
        assert!(!contains_phrase("ahora no", "hora"));
        assert!(contains_phrase("hola", "hola"));
    }

    #[test]
    fn time_queries_are_detected() {
        for q in [
            "¿Qué hora es?",
            "que hora es",
            "Dime la hora, BMO",
            "¿Qué horas son?",
            "BMO, ¿qué día es hoy?",
            "¿Qué fecha es hoy?",
            "¿En qué mes estamos?",
            "¿Qué día de la semana es?",
            "¿sabes la hora?",
        ] {
            assert!(is_time_query(q), "{q:?} should be a time query");
        }
    }

    #[test]
    fn non_time_questions_are_left_to_the_llm() {
        for q in [
            "Hola BMO, ¿qué tal?",
            "¿A qué hora abre el súper?",
            "¿Qué día es mañana?",
            "Ya es hora de dormir",
            "Ahora cuéntame un chiste",
            "¿Cuántas horas faltan para Navidad?",
            "Cuéntame una historia larga sobre la hora de aventuras con Finn y Jake en el bosque",
            "",
        ] {
            assert!(!is_time_query(q), "{q:?} should not be a time query");
        }
    }

    #[test]
    fn greetings_are_detected() {
        for g in [
            "Hola BMO, ¿qué tal?",
            "hola",
            "¡Buenos días, BMO!",
            "Oye BMO",
            "¿Cómo estás?",
            "Hey bimo, ¿qué tal todo?",
        ] {
            assert!(is_greeting(g), "{g:?} should be a greeting");
        }
    }

    #[test]
    fn greetings_with_content_go_to_the_llm() {
        for g in [
            "Hola BMO, cuéntame un chiste",
            "Hola, ¿qué hora es?",
            "¿Qué?",
            "BMO",
            "Cuéntame un chiste corto",
            "",
        ] {
            assert!(!is_greeting(g), "{g:?} should not be a greeting");
        }
    }

    #[test]
    fn greeting_reply_rotates_and_rejects_non_greetings() {
        let a = greeting_reply("hola", 0).expect("greeting");
        let b = greeting_reply("hola", 1).expect("greeting");
        assert_ne!(a, b);
        assert_eq!(
            greeting_reply("hola", GREETING_REPLIES.len() as u64),
            Some(a)
        );
        assert!(greeting_reply("cuéntame un chiste", 0).is_none());
    }
}
