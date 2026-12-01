//! Understanding the owner's corrections («Aquí sale Luna») and answering them.
//!
//! Pure functions: the Telegram bot calls [`parse_correction`] on the text
//! of a reply that quotes a cat alert and answers with [`confirmation`] or
//! the other reply builders.

use super::archive::{CatLabel, Labelling};

/// Environment variable with the cats' names, comma separated.
pub const NAMES_ENV: &str = "BMO_CAT_NAMES";
const MAX_NAMES: usize = 16;
const MAX_NAME_CHARS: usize = 32;

/// The household's cats: the pets of the subjects catalogue
/// ([`super::subjects`]), or the names in `BMO_CAT_NAMES` until one is saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatNames {
    names: Vec<String>,
}

impl CatNames {
    /// Parse a comma-separated list, dropping blanks, duplicates and
    /// overlong entries.
    pub fn parse(list: &str) -> Self {
        let mut names: Vec<String> = Vec::new();
        for name in list.split(',').map(str::trim) {
            if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || names.len() >= MAX_NAMES
            {
                continue;
            }
            if !names.iter().any(|known| fold(known) == fold(name)) {
                names.push(name.to_string());
            }
        }
        Self { names }
    }

    /// The cats' names: the catalogue's pets, or `BMO_CAT_NAMES` when no
    /// catalogue has been saved; empty when neither exists.
    pub fn from_env() -> Self {
        Self {
            names: super::Subjects::current().names(super::archive::EventType::Pet),
        }
    }

    /// Names from `BMO_CAT_NAMES` alone; empty when unset.
    pub fn from_env_variable() -> Self {
        Self::parse(&std::env::var(NAMES_ENV).unwrap_or_default())
    }

    /// The names in configured order.
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

/// What a reply to a cat alert says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Correction {
    /// A label to store.
    Label(CatLabel),
    /// It names a cat BMO doesn't know (as written).
    UnknownName(String),
    /// It only says who it is *not* («No es Luna»).
    Unclear,
}

const NOT_A_CAT: &[&[&str]] = &[
    &["no", "es", "un", "gato"],
    &["no", "es", "una", "gata"],
    &["no", "es", "ningun", "gato"],
    &["no", "hay", "gato"],
    &["no", "hay", "ningun", "gato"],
    &["no", "hay", "nadie"],
    &["no", "sale", "ningun"],
    &["no", "sale", "nadie"],
    &["no", "es", "nadie"],
    &["ningun", "gato"],
    &["ninguno"],
    &["falsa", "alarma"],
];

const ALL_CATS: &[&[&str]] = &[
    &["los", "dos"],
    &["las", "dos"],
    &["ambos"],
    &["ambas"],
    &["todos"],
    &["todas"],
];

const NAME_VERBS: &[&str] = &["sale", "salen", "es", "son"];

/// Read a reply to a cat alert. `None` when it doesn't look like a
/// correction at all (it then goes to the normal chat).
pub fn parse_correction(text: &str, names: &CatNames) -> Option<Correction> {
    let words = words(text);
    let folded: Vec<&str> = words.iter().map(|(folded, _)| folded.as_str()).collect();

    let mut named = Vec::new();
    let mut negated = false;
    for name in names.names() {
        let target: Vec<String> = words_folded(name);
        let target: Vec<&str> = target.iter().map(String::as_str).collect();
        for start in occurrences(&folded, &target) {
            let before = &folded[start.saturating_sub(2)..start];
            if before.contains(&"no") {
                negated = true;
            } else if !named.contains(name) {
                named.push(name.clone());
            }
        }
    }
    // Keep the configured order, whatever order they were said in.
    named.sort_by_key(|name| names.names().iter().position(|known| known == name));

    if !named.is_empty() {
        return Some(Correction::Label(CatLabel::Cats { names: named }));
    }
    if NOT_A_CAT
        .iter()
        .any(|phrase| !occurrences(&folded, phrase).is_empty())
    {
        return Some(Correction::Label(CatLabel::NotACat));
    }
    if !names.names().is_empty()
        && ALL_CATS
            .iter()
            .any(|phrase| !occurrences(&folded, phrase).is_empty())
    {
        return Some(Correction::Label(CatLabel::Cats {
            names: names.names().to_vec(),
        }));
    }
    if negated {
        return Some(Correction::Unclear);
    }
    // «Aquí sale Pepa»: a capitalised word right after the verb.
    words
        .windows(2)
        .find(|pair| {
            NAME_VERBS.contains(&pair[0].0.as_str())
                && pair[1].1.chars().next().is_some_and(char::is_uppercase)
        })
        .map(|pair| Correction::UnknownName(pair[1].1.clone()))
}

/// The answer after storing `label`, mentioning the label it replaced.
pub fn confirmation(label: &CatLabel, previous: Option<&Labelling>) -> String {
    match previous.map(|labelling| &labelling.label) {
        Some(previous) if previous == label => {
            format!("Ya lo tenía apuntado: {}.", sentence(label))
        }
        Some(previous) => format!(
            "¡Corregido! {}. 🐾\n(Antes tenía apuntado: {}.)",
            capitalise(&sentence(label)),
            who(previous)
        ),
        None => format!("¡Apuntado! {}. 🐾", capitalise(&sentence(label))),
    }
}

/// The answer to a name BMO doesn't know.
pub fn unknown_name_reply(name: &str, names: &CatNames) -> String {
    if names.names().is_empty() {
        return format!(
            "No sé quién es «{name}»: aún no me habéis dicho cómo se llaman vuestros gatos (falta {NAMES_ENV} en la configuración)."
        );
    }
    format!(
        "No conozco a «{name}». Los gatos que conozco son {}.",
        join(names.names())
    )
}

/// The answer to «No es Luna» and other replies that don't say who it is.
pub fn unclear_reply(names: &CatNames) -> String {
    let example = names.names().first().map_or("Luna", String::as_str);
    format!(
        "Vale, pero ¿quién sale entonces? Dime «Aquí sale {example}», «Salen los dos» o «No es un gato»."
    )
}

/// The answer when the quoted alert has expired from the archive.
pub const EXPIRED_REPLY: &str =
    "Esa foto ya es muy antigua y no la guardé, así que no puedo apuntarlo.";

fn sentence(label: &CatLabel) -> String {
    match label {
        CatLabel::Cats { names } if names.len() == 1 => format!("aquí sale {}", names[0]),
        CatLabel::Cats { names } => format!("salen {}", join(names)),
        CatLabel::NotACat => "aquí no hay ningún gato".to_string(),
    }
}

fn who(label: &CatLabel) -> String {
    match label {
        CatLabel::Cats { names } => join(names),
        CatLabel::NotACat => "ningún gato".to_string(),
    }
}

fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} y {last}", init.join(", ")),
    }
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Start indices where `phrase` appears as consecutive words.
fn occurrences(words: &[&str], phrase: &[&str]) -> Vec<usize> {
    if phrase.is_empty() || phrase.len() > words.len() {
        return Vec::new();
    }
    (0..=words.len() - phrase.len())
        .filter(|&start| words[start..start + phrase.len()] == *phrase)
        .collect()
}

/// Words of `text` as (folded, original) pairs.
fn words(text: &str) -> Vec<(String, String)> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| (fold(word), word.to_string()))
        .collect()
}

fn words_folded(text: &str) -> Vec<String> {
    words(text).into_iter().map(|(folded, _)| folded).collect()
}

/// Lowercase without accents (ñ stays).
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cats() -> CatNames {
        CatNames::parse("Luna, Nube")
    }

    fn label(names: &[&str]) -> Option<Correction> {
        Some(Correction::Label(CatLabel::Cats {
            names: names.iter().map(|name| name.to_string()).collect(),
        }))
    }

    #[test]
    fn names_list_is_cleaned() {
        assert_eq!(
            CatNames::parse(" Luna ,, nube, luna ,").names(),
            ["Luna", "nube"]
        );
        assert!(CatNames::parse("").names().is_empty());
    }

    #[test]
    fn reads_one_cat() {
        for text in [
            "Aquí sale Luna",
            "aqui sale luna",
            "Es Luna.",
            "LUNA",
            "Este es Luna 😺",
        ] {
            assert_eq!(parse_correction(text, &cats()), label(&["Luna"]), "{text}");
        }
        assert_eq!(
            parse_correction("Aquí sale Nube", &cats()),
            label(&["Nube"])
        );
    }

    #[test]
    fn reads_both_cats() {
        for text in [
            "Salen los dos",
            "Salen Nube y Luna",
            "Están ambos",
            "Luna y Nube",
        ] {
            assert_eq!(
                parse_correction(text, &cats()),
                label(&["Luna", "Nube"]),
                "{text}"
            );
        }
    }

    #[test]
    fn negation_excludes_a_name() {
        assert_eq!(
            parse_correction("No es Luna, es Nube", &cats()),
            label(&["Nube"])
        );
        assert_eq!(
            parse_correction("Aquí no sale Luna, sale Nube", &cats()),
            label(&["Nube"])
        );
        assert_eq!(
            parse_correction("No, aquí sale Nube", &cats()),
            label(&["Nube"])
        );
        assert_eq!(
            parse_correction("No es Luna", &cats()),
            Some(Correction::Unclear)
        );
    }

    #[test]
    fn reads_false_alarms() {
        for text in [
            "No es un gato",
            "Aquí no hay ningún gato",
            "Falsa alarma",
            "No sale ninguno",
        ] {
            assert_eq!(
                parse_correction(text, &cats()),
                Some(Correction::Label(CatLabel::NotACat)),
                "{text}"
            );
        }
    }

    #[test]
    fn unknown_names_and_chat_are_told_apart() {
        assert_eq!(
            parse_correction("Aquí sale Pepa", &cats()),
            Some(Correction::UnknownName("Pepa".into()))
        );
        assert_eq!(parse_correction("Qué mono está", &cats()), None);
        assert_eq!(parse_correction("es muy mono", &cats()), None);
        // Without configured names, a name is unknown and «los dos» means nothing.
        assert_eq!(
            parse_correction("Aquí sale Luna", &CatNames::default()),
            Some(Correction::UnknownName("Luna".into()))
        );
        assert_eq!(
            parse_correction("salen los dos", &CatNames::default()),
            None
        );
    }

    #[test]
    fn confirmations_read_well() {
        let luna = CatLabel::Cats {
            names: vec!["Luna".into()],
        };
        let both = CatLabel::Cats {
            names: vec!["Luna".into(), "Nube".into()],
        };
        assert_eq!(confirmation(&luna, None), "¡Apuntado! Aquí sale Luna. 🐾");
        assert_eq!(
            confirmation(&both, None),
            "¡Apuntado! Salen Luna y Nube. 🐾"
        );
        let earlier = Labelling {
            label: luna.clone(),
            by_user: 1,
            at: chrono::Utc::now(),
        };
        assert_eq!(
            confirmation(&luna, Some(&earlier)),
            "Ya lo tenía apuntado: aquí sale Luna."
        );
        assert_eq!(
            confirmation(&CatLabel::NotACat, Some(&earlier)),
            "¡Corregido! Aquí no hay ningún gato. 🐾\n(Antes tenía apuntado: Luna.)"
        );
        assert_eq!(
            unknown_name_reply("Pepa", &cats()),
            "No conozco a «Pepa». Los gatos que conozco son Luna y Nube."
        );
    }
}
