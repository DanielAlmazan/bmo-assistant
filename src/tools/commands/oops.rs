//! BMO's little exclamation when something goes wrong ("¡Mecachis!").
//!
//! Every failure reply of the command path starts with one interjection,
//! picked at random (never the same twice in a row):
//! - rejected plans ("No sé qué es «…». No he hecho nada.") get it directly
//!   from [`interjection`];
//! - tools mark the start of a problem with [`mark`] and
//!   [`super::execute`] turns the first mark of the whole reply into an
//!   interjection with [`finish`], so a sentence with several problems
//!   still exclaims only once.
//!
//! Each interjection is its own sentence, so the speech paths synthesize
//! it separately: it is pre-warmed in the phrase cache
//! ([`crate::tts::prewarm`]) and plays at once while the rest of the reply
//! is synthesized.

use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Mild Spanish (Spain) exclamations, BMO style, written bare: [`exclaim`]
/// adds the `¡…!` when they are used.
pub const INTERJECTIONS: &[&str] = &[
    "Mecachis",
    "Jopetas",
    "Puñeta",
    "Jolines",
    "Recórcholis",
    "Córcholis",
    "Caramba",
    "Ostras",
    "Porras",
    "Rayos",
    "Atiza",
    "Cáspita",
    "Pardiez",
    "Vaya por Dios",
    "Santo cielo",
    "Santabárbara bendita, madre de Sanagustín",
];

/// Invisible marker a tool puts in front of a problem. Never spoken: it is
/// replaced or removed by [`finish`].
const MARK: char = '\u{1}';

/// Index of the last interjection used, to avoid repeating it.
static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);

/// `word` as spoken: "Mecachis" → "¡Mecachis!".
pub fn exclaim(word: &str) -> String {
    format!("¡{word}!")
}

/// Every interjection as spoken, for the phrase-cache pre-warm.
pub fn all_exclaimed() -> impl Iterator<Item = String> {
    INTERJECTIONS.iter().map(|word| exclaim(word))
}

/// A random interjection as spoken ("¡Mecachis!"), different from the
/// previous one.
pub fn interjection() -> String {
    let last = LAST.load(Ordering::Relaxed);
    // `RandomState` is randomly keyed per process and per instance: cheap
    // randomness without another dependency.
    let roll = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish() as usize;
    let mut index = roll % INTERJECTIONS.len();
    if index == last {
        index = (index + 1) % INTERJECTIONS.len();
    }
    LAST.store(index, Ordering::Relaxed);
    exclaim(INTERJECTIONS[index])
}

/// `text` marked as a problem (see the module docs).
pub fn mark(text: &str) -> String {
    format!("{MARK}{text}")
}

/// Replace the first problem mark of a full reply with an interjection and
/// drop any other mark.
pub fn finish(reply: &str) -> String {
    let Some(at) = reply.find(MARK) else {
        return reply.to_string();
    };
    let (before, after) = reply.split_at(at);
    let rest: String = after.chars().filter(|c| *c != MARK).collect();
    format!("{before}{} {rest}", interjection())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interjections_vary_and_never_repeat_back_to_back() {
        let picks: Vec<String> = (0..200).map(|_| interjection()).collect();
        assert!(picks.windows(2).all(|pair| pair[0] != pair[1]));
        let distinct: std::collections::HashSet<&String> = picks.iter().collect();
        assert!(distinct.len() > INTERJECTIONS.len() / 2, "{distinct:?}");
    }

    #[test]
    fn every_interjection_is_one_sentence() {
        // Bare words: the ¡…! is added by `exclaim`, and nothing inside may
        // split the sentence.
        for word in INTERJECTIONS {
            assert!(!word.contains(['¡', '!', '.', '?', '¿', ';']), "{word}");
            assert_eq!(
                crate::tts::sentences::split_all(&exclaim(word)),
                [exclaim(word)]
            );
        }
    }

    #[test]
    fn finish_exclaims_once_where_the_first_problem_starts() {
        assert_eq!(finish("Hecho."), "Hecho.");
        let reply = finish(&format!(
            "¡Buenas noches! {} {}",
            mark("«a» no me ha contestado."),
            mark("Otra.")
        ));
        assert!(reply.starts_with("¡Buenas noches! ¡"), "{reply}");
        assert!(
            reply.ends_with("! «a» no me ha contestado. Otra."),
            "{reply}"
        );
        assert!(!reply.contains(MARK));
        let only = finish(&mark("No he podido hacer «x»."));
        assert!(
            all_exclaimed().any(|w| only == format!("{w} No he podido hacer «x».")),
            "{only}"
        );
    }
}
