//! Label buttons under a cat alert: «Luna · Nube · Los dos · No es un gato».
//!
//! Pure functions: the notifier attaches [`keyboard`] to the photo, and the
//! bot reads a press with [`parse_callback`], stores the label and redraws
//! the caption ([`labelled_caption`]) and the keyboard (the choice ticked,
//! so another press can still change it).

use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};

use crate::cat_id::{CatNames, archive::CatLabel};

/// Prefix of every cat-label callback.
pub const CALLBACK_PREFIX: &str = "cat:";
/// Telegram's limit for callback data.
const MAX_CALLBACK_BYTES: usize = 64;
/// Start of the caption line that shows the label.
const LABEL_LINE: &str = "\n🏷 ";

/// One button's choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// This cat, by name.
    Cat(String),
    /// Every configured cat.
    All,
    /// Not a cat.
    None,
}

impl Choice {
    fn code(&self) -> String {
        match self {
            Choice::Cat(name) => format!("c:{name}"),
            Choice::All => "a".to_string(),
            Choice::None => "n".to_string(),
        }
    }

    /// The label this choice stores; `None` for a name no longer configured.
    pub fn label(&self, names: &CatNames) -> Option<CatLabel> {
        match self {
            Choice::Cat(name) => names
                .names()
                .iter()
                .find(|known| *known == name)
                .map(|known| CatLabel::Cats {
                    names: vec![known.clone()],
                }),
            Choice::All if !names.names().is_empty() => Some(CatLabel::Cats {
                names: names.names().to_vec(),
            }),
            Choice::All => None,
            Choice::None => Some(CatLabel::NotACat),
        }
    }

    /// The button a stored label ticks.
    pub fn from_label(label: &CatLabel) -> Self {
        match label {
            CatLabel::NotACat => Choice::None,
            CatLabel::Cats { names } if names.len() == 1 => Choice::Cat(names[0].clone()),
            CatLabel::Cats { .. } => Choice::All,
        }
    }
}

/// The buttons under the alert of `sighting_id`, with `chosen` ticked.
/// `None` when no button would fit Telegram's callback limit.
pub fn keyboard(
    sighting_id: &str,
    names: &CatNames,
    chosen: Option<&Choice>,
) -> Option<InlineKeyboardMarkup> {
    let button = |text: &str, choice: Choice| {
        let data = format!("{CALLBACK_PREFIX}{sighting_id}:{}", choice.code());
        if data.len() > MAX_CALLBACK_BYTES {
            return None;
        }
        let text = if chosen == Some(&choice) {
            format!("✓ {text}")
        } else {
            text.to_string()
        };
        Some(InlineKeyboardButton::callback(text, data))
    };
    let mut cats: Vec<InlineKeyboardButton> = names
        .names()
        .iter()
        .filter_map(|name| button(name, Choice::Cat(name.clone())))
        .collect();
    if names.names().len() >= 2 {
        let all = if names.names().len() == 2 {
            "Los dos"
        } else {
            "Todos"
        };
        cats.extend(button(all, Choice::All));
    }
    let none = button("No es un gato", Choice::None)?;
    let mut rows = Vec::new();
    if !cats.is_empty() {
        rows.push(cats);
    }
    rows.push(vec![none]);
    Some(InlineKeyboardMarkup::new(rows))
}

/// Read a button press: the sighting id and the choice.
pub fn parse_callback(data: &str) -> Option<(&str, Choice)> {
    let rest = data.strip_prefix(CALLBACK_PREFIX)?;
    let (id, code) = rest.split_once(':')?;
    if id.is_empty() {
        return None;
    }
    let choice = match code {
        "a" => Choice::All,
        "n" => Choice::None,
        _ => Choice::Cat(
            code.strip_prefix("c:")
                .filter(|name| !name.is_empty())?
                .to_string(),
        ),
    };
    Some((id, choice))
}

/// The alert caption with a line naming the label, replacing an earlier one.
pub fn labelled_caption(caption: &str, label: &CatLabel) -> String {
    let base = caption.split(LABEL_LINE).next().unwrap_or(caption);
    let who = match label {
        CatLabel::Cats { names } if names.len() == 1 => format!("Aquí sale {}", names[0]),
        CatLabel::Cats { names } => match names.split_last() {
            Some((last, init)) if !init.is_empty() => format!("Salen {} y {last}", init.join(", ")),
            _ => "Salen varios".to_string(),
        },
        CatLabel::NotACat => "No es un gato".to_string(),
    };
    format!("{base}{LABEL_LINE}{who}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cats() -> CatNames {
        CatNames::parse("Luna, Nube")
    }

    fn texts(markup: &InlineKeyboardMarkup) -> Vec<Vec<String>> {
        markup
            .inline_keyboard
            .iter()
            .map(|row| row.iter().map(|button| button.text.clone()).collect())
            .collect()
    }

    #[test]
    fn keyboard_has_each_cat_both_and_not_a_cat() {
        let markup = keyboard("cam2-cat-1795914324981", &cats(), None).expect("keyboard");
        assert_eq!(
            texts(&markup),
            [vec!["Luna", "Nube", "Los dos"], vec!["No es un gato"]]
        );
        let ticked =
            keyboard("main-cat-1", &cats(), Some(&Choice::Cat("Nube".into()))).expect("keyboard");
        assert_eq!(texts(&ticked)[0], ["Luna", "✓ Nube", "Los dos"]);
        let alone = keyboard("main-cat-1", &CatNames::default(), None).expect("keyboard");
        assert_eq!(texts(&alone), [vec!["No es un gato"]]);
        assert!(keyboard(&"x".repeat(80), &cats(), None).is_none());
    }

    #[test]
    fn callbacks_round_trip() {
        for choice in [Choice::Cat("Luna".into()), Choice::All, Choice::None] {
            let data = format!("{CALLBACK_PREFIX}main-cat-1:{}", choice.code());
            assert_eq!(parse_callback(&data), Some(("main-cat-1", choice)));
        }
        assert_eq!(parse_callback("cfg:deteccion"), None);
        assert_eq!(parse_callback("cat::n"), None);
        assert_eq!(parse_callback("cat:main-cat-1:c:"), None);
    }

    #[test]
    fn choices_become_labels() {
        assert_eq!(
            Choice::Cat("Nube".into()).label(&cats()),
            Some(CatLabel::Cats {
                names: vec!["Nube".into()]
            })
        );
        assert_eq!(Choice::Cat("Pepa".into()).label(&cats()), None);
        assert_eq!(
            Choice::All.label(&cats()),
            Some(CatLabel::Cats {
                names: vec!["Luna".into(), "Nube".into()]
            })
        );
        assert_eq!(Choice::None.label(&cats()), Some(CatLabel::NotACat));
    }

    #[test]
    fn caption_gets_one_label_line() {
        let caption = "🐈 He detectado un gato (confianza: 83 %).";
        let luna = CatLabel::Cats {
            names: vec!["Luna".into()],
        };
        let once = labelled_caption(caption, &luna);
        assert_eq!(once, format!("{caption}\n🏷 Aquí sale Luna"));
        assert_eq!(
            labelled_caption(&once, &CatLabel::NotACat),
            format!("{caption}\n🏷 No es un gato")
        );
        let both = CatLabel::Cats {
            names: vec!["Luna".into(), "Nube".into()],
        };
        assert_eq!(
            labelled_caption(caption, &both),
            format!("{caption}\n🏷 Salen Luna y Nube")
        );
    }
}
