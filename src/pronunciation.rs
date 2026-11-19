//! How BMO's name is written versus how it is said.
//!
//! The name is written «BMO» but pronounced «Bimo» [ˈbi.mo] in Spanish.
//! Piper (espeak) spells an all-caps word out («Be-eme-o»), and Whisper
//! writes what it hears («Bimo», «Vimo»…). So the mapping runs both ways:
//!
//! - [`for_speech`]: «BMO» → «Bimo» right before synthesis (and in the
//!   phrase cache key, so the cache holds what is actually said).
//! - [`from_speech`]: the heard spellings → «BMO» right after
//!   transcription, so commands, triggers and replies all see one name.
//!
//! Only whole words change: `bmo-ai`, `bmo_chat` or «vimos» stay as they
//! are.

use std::borrow::Cow;

/// How the name is written everywhere in text.
const WRITTEN: &str = "BMO";
/// How the name is spelled for the speech synthesizer.
const SPOKEN: &str = "Bimo";
/// Spellings speech recognition produces for «Bimo», lowercase.
const HEARD: &[&str] = &["bimo", "bímo", "bimó", "vimo", "vímo", "vimó"];

/// `text` as it should be synthesized: the name in its spoken spelling.
pub fn for_speech(text: &str) -> Cow<'_, str> {
    replace_words(text, |word| word.eq_ignore_ascii_case(WRITTEN), SPOKEN)
}

/// A transcript with the name in its written form.
pub fn from_speech(text: &str) -> Cow<'_, str> {
    replace_words(
        text,
        |word| {
            let lower = word.to_lowercase();
            HEARD.contains(&lower.as_str())
        },
        WRITTEN,
    )
}

/// Characters that glue a word to an identifier (`bmo-ai`, `bmo_chat`,
/// `/bmo/`), so it is not a spoken word.
fn is_joiner(c: char) -> bool {
    matches!(c, '-' | '_' | '/' | '@' | '\\')
}

/// Replace every whole word of `text` for which `matches` holds with
/// `replacement`. Words are runs of alphanumeric characters, so this never
/// slices inside a multi-byte character.
fn replace_words<'a>(
    text: &'a str,
    matches: impl Fn(&str) -> bool,
    replacement: &str,
) -> Cow<'a, str> {
    let mut out: Option<String> = None;
    let mut copied = 0usize;
    let mut chars = text.char_indices().peekable();
    let mut prev: Option<char> = None;
    while let Some((start, c)) = chars.next() {
        if !c.is_alphanumeric() {
            prev = Some(c);
            continue;
        }
        let mut end = start + c.len_utf8();
        let mut last = c;
        while let Some(&(i, next)) = chars.peek() {
            if !next.is_alphanumeric() {
                break;
            }
            end = i + next.len_utf8();
            last = next;
            chars.next();
        }
        let after = text[end..].chars().next();
        let glued = prev.is_some_and(is_joiner) || after.is_some_and(is_joiner);
        if !glued && matches(&text[start..end]) {
            let buf = out.get_or_insert_with(|| String::with_capacity(text.len() + 8));
            buf.push_str(&text[copied..start]);
            buf.push_str(replacement);
            copied = end;
        }
        prev = Some(last);
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&text[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_said_bimo() {
        assert_eq!(
            for_speech("¡Hola! Soy BMO. ¿Jugamos, bmo?"),
            "¡Hola! Soy Bimo. ¿Jugamos, Bimo?"
        );
        assert_eq!(for_speech("«BMO» está contento"), "«Bimo» está contento");
    }

    #[test]
    fn identifiers_and_longer_words_stay() {
        for text in ["bmo-ai", "bmo_chat", "/home/bmo/x", "BMOS", "ABMO", "Hola."] {
            assert_eq!(for_speech(text), text);
            assert!(matches!(for_speech(text), Cow::Borrowed(_)));
        }
    }

    #[test]
    fn heard_spellings_become_bmo() {
        assert_eq!(from_speech("Oye Bimo, enciende la luz."), "Oye BMO, enciende la luz.");
        assert_eq!(from_speech("Hey, Vimo."), "Hey, BMO.");
        assert_eq!(from_speech("BÍMO qué hora es"), "BMO qué hora es");
    }

    #[test]
    fn real_words_are_not_the_name() {
        for text in ["Ayer vimos una peli.", "Bimbo", "bimotor", "¿Qué hora es?"] {
            assert_eq!(from_speech(text), text);
        }
    }

    #[test]
    fn round_trip() {
        let written = "Aquí BMO, listo para la aventura.";
        assert_eq!(from_speech(&for_speech(written)), written);
    }

    #[test]
    fn accents_around_the_name_never_panic() {
        assert_eq!(for_speech("ñBMO áBMO BMOé"), "ñBMO áBMO BMOé");
        assert_eq!(for_speech("¿BMO?¡BMO!"), "¿Bimo?¡Bimo!");
    }
}
