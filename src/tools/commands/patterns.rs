//! Trigger patterns: one line that stands for a list of exact phrases.
//!
//! A routine is fired by saying one of its phrases exactly, like an Alexa
//! routine. Writing every variant by hand is tedious, so a phrase may use
//! two constructs:
//!
//! - `(a|b|c)`: one of the alternatives, e.g. `(me voy|me marcho) a dormir`.
//! - `[x]` or `[a|b]`: optional, e.g. `buenas noches [bmo|bimo]`.
//!
//! Groups do not nest. [`expand`] turns a pattern into its phrases, which
//! are compared with the user's message after [`normalize`]: case,
//! accents and punctuation never matter.

use thiserror::Error;

use crate::tools::intents::normalize;

/// Most phrases one pattern may expand to; beyond this it is almost
/// certainly a mistake (and would bloat the phrase table).
pub const MAX_EXPANSIONS: usize = 64;

/// Why a pattern cannot be expanded. Messages are Spanish because they
/// are shown to the user as is.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PatternError {
    /// A `(` or `[` without its closing bracket, or the other way round.
    #[error("«{0}»: falta cerrar un paréntesis o un corchete")]
    Unbalanced(String),
    /// A group inside another group.
    #[error("«{0}»: no se pueden meter grupos dentro de otros")]
    Nested(String),
    /// `(|)` or `()`: a required group with an empty alternative.
    #[error("«{0}»: hay una alternativa vacía; para algo opcional usa corchetes")]
    EmptyAlternative(String),
    /// Too many combinations.
    #[error("«{0}» genera más de {MAX_EXPANSIONS} frases")]
    TooMany(String),
    /// Nothing left after normalizing.
    #[error("«{0}» no tiene palabras")]
    Empty(String),
}

/// One piece of a pattern: the strings it may stand for.
type Choice = Vec<String>;

fn parse(pattern: &str) -> Result<Vec<Choice>, PatternError> {
    let err = |make: fn(String) -> PatternError| make(pattern.to_string());
    let mut pieces: Vec<Choice> = Vec::new();
    let mut literal = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '(' | '[' => {
                let close = if c == '(' { ')' } else { ']' };
                pieces.push(vec![std::mem::take(&mut literal)]);
                let mut body = String::new();
                loop {
                    match chars.next() {
                        None => return Err(err(PatternError::Unbalanced)),
                        Some(inner) if inner == close => break,
                        Some('(' | '[') => return Err(err(PatternError::Nested)),
                        Some(')' | ']') => return Err(err(PatternError::Unbalanced)),
                        Some(inner) => body.push(inner),
                    }
                }
                let mut options: Vec<String> = body.split('|').map(str::to_string).collect();
                if c == '(' {
                    if options.iter().any(|o| normalize(o).is_empty()) {
                        return Err(err(PatternError::EmptyAlternative));
                    }
                } else {
                    options.push(String::new());
                }
                pieces.push(options);
            }
            ')' | ']' => return Err(err(PatternError::Unbalanced)),
            other => literal.push(other),
        }
    }
    pieces.push(vec![literal]);
    Ok(pieces)
}

/// Every phrase `pattern` stands for, [`normalize`]d and without
/// duplicates, in pattern order.
pub fn expand(pattern: &str) -> Result<Vec<String>, PatternError> {
    let pieces = parse(pattern)?;
    let mut phrases: Vec<String> = vec![String::new()];
    for choice in pieces {
        let mut next = Vec::with_capacity(phrases.len() * choice.len());
        for prefix in &phrases {
            for option in &choice {
                next.push(format!("{prefix} {option}"));
            }
        }
        if next.len() > MAX_EXPANSIONS * 4 {
            // Duplicates may still shrink it, but this bounds the work.
            return Err(PatternError::TooMany(pattern.to_string()));
        }
        phrases = next;
    }
    let mut out: Vec<String> = Vec::new();
    for phrase in phrases {
        let phrase = normalize(&phrase);
        if !phrase.is_empty() && !out.contains(&phrase) {
            out.push(phrase);
        }
    }
    if out.is_empty() {
        return Err(PatternError::Empty(pattern.to_string()));
    }
    if out.len() > MAX_EXPANSIONS {
        return Err(PatternError::TooMany(pattern.to_string()));
    }
    Ok(out)
}

/// Words that may wrap a trigger phrase without changing it ("oye BMO,
/// buenas noches, por favor").
const WRAPPER_WORDS: &[&str] = &[
    "oye", "hey", "ey", "eh", "bmo", "bimo", "beemo", "por", "favor", "porfa", "porfi", "gracias",
    "vale",
];

/// `normalized` without wrapper words at either end, so "oye bmo buenas
/// noches" and "buenas noches por favor" both compare as "buenas noches".
pub fn strip_wrappers(normalized: &str) -> String {
    let words: Vec<&str> = normalized.split(' ').filter(|w| !w.is_empty()).collect();
    let start = words
        .iter()
        .position(|w| !WRAPPER_WORDS.contains(w))
        .unwrap_or(words.len());
    let end = words
        .iter()
        .rposition(|w| !WRAPPER_WORDS.contains(w))
        .map_or(start, |i| i + 1);
    words[start..end.max(start)].join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_alternatives_and_optional_groups() {
        assert_eq!(expand("Buenas noches").unwrap(), ["buenas noches"]);
        assert_eq!(
            expand("(me voy|me marcho) a dormir").unwrap(),
            ["me voy a dormir", "me marcho a dormir"]
        );
        assert_eq!(
            expand("buenas noches [bmo|bimo]").unwrap(),
            ["buenas noches bmo", "buenas noches bimo", "buenas noches"]
        );
        // Accents and case never matter; duplicates collapse.
        assert_eq!(
            expand("[Ya] me voy (a casa|a  casa)").unwrap(),
            ["ya me voy a casa", "me voy a casa"]
        );
    }

    #[test]
    fn rejects_malformed_patterns() {
        assert!(matches!(
            expand("hola (a|b"),
            Err(PatternError::Unbalanced(_))
        ));
        assert!(matches!(
            expand("hola a)"),
            Err(PatternError::Unbalanced(_))
        ));
        assert!(matches!(expand("(a|[b])"), Err(PatternError::Nested(_))));
        assert!(matches!(
            expand("(a|) noche"),
            Err(PatternError::EmptyAlternative(_))
        ));
        assert!(matches!(expand("[¿?]"), Err(PatternError::Empty(_))));
        assert!(matches!(
            expand("(a|b|c|d) (a|b|c|d) (a|b|c|d) (a|b)"),
            Err(PatternError::TooMany(_))
        ));
    }

    #[test]
    fn wrappers_are_stripped_only_at_the_ends() {
        assert_eq!(
            strip_wrappers("oye bmo buenas noches por favor"),
            "buenas noches"
        );
        assert_eq!(strip_wrappers("buenas noches bmo"), "buenas noches");
        assert_eq!(strip_wrappers("me voy por la tarde"), "me voy por la tarde");
        assert_eq!(strip_wrappers("bmo"), "");
    }
}
