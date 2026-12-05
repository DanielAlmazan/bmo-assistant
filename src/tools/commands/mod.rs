//! Deterministic command resolution: text → validated sequence of tool calls.
//!
//! This is the first level of BMO's tooling. Before any model runs, the
//! user's message is split into clauses ("apaga la cocina y enciende el
//! salón" → two clauses), every clause is offered to every tool
//! ([`Tool::match_clause`]), and the result is a [`Resolution`]:
//!
//! - [`Resolution::NotACommand`]: nothing matched; the message goes to the
//!   LLM as chit-chat.
//! - [`Resolution::Rejected`]: it looked like a command but nothing in it
//!   can run (only unknown names), or something is ambiguous or invalid.
//!   Nothing is executed and BMO says why.
//! - [`Resolution::Plan`]: one or more calls, run in order by [`run`].
//!   Unknown names next to known ones do not cancel the sentence: the
//!   known parts run and BMO then says "No sé lo que es «…»"
//!   ([`Plan::unknown`]).
//!
//! A clause without its own verb inherits the previous one, so "enciende
//! el pasillo y la cocina" switches on both. Matching works on
//! [`normalize`]d text (no case, accents or punctuation).
//!
//! Before any of that, a message that is exactly one of a routine's
//! trigger phrases ("buenas noches", see [`patterns`]) runs that routine
//! ([`resolve_trigger`]).
//!
//! [`Tool::match_clause`]: super::Tool::match_clause

pub mod catalog;
pub mod oops;
pub mod patterns;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::RwLock;

use super::intents::{contains_phrase, normalize};
use super::{Tool, ToolRegistry};
use crate::domotics::Domotics;
pub use catalog::{Backend, Catalog, CatalogStore, DeviceKind, Scene, SpeakOn};

/// Shared, late-filled handle to the domotics layer: tools are built
/// before the MQTT connection is up, `main.rs` fills it afterwards.
pub type DomoticsSlot = Arc<RwLock<Option<Arc<Domotics>>>>;

/// Reply to a command that did everything and has nothing to say: device
/// orders are silent unless a routine sets its own reply. Shown as text in
/// the chat and Telegram; [`crate::tts::is_speakable`] keeps it off the
/// speaker.
pub const SILENT_ACK: &str = "✓";

/// How long one tool call in a plan may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Most clauses resolved from one message; longer messages are chit-chat.
const MAX_CLAUSES: usize = 8;

/// A clause without its own verb only inherits the previous one when it
/// is this short ("y la cocina"); longer ones are their own request.
const MAX_INHERIT_WORDS: usize = 4;

/// What a clause asks to do with a device or setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    /// Turn on / enable.
    On,
    /// Turn off / disable.
    Off,
}

/// Normalized words that turn something on. Kept to unambiguous verbs:
/// a clause with a verb that no tool understands cancels the sentence,
/// so words common in chit-chat ("para", "pon") must not be here.
const ON_WORDS: &[&str] = &[
    "enciende",
    "enciendeme",
    "enciendes",
    "encienda",
    "encender",
    "prende",
    "prendeme",
    "prender",
    "prenda",
    "activa",
    "activame",
    "activar",
    "active",
    "reactiva",
];

/// Normalized words that turn something off.
const OFF_WORDS: &[&str] = &[
    "apaga",
    "apagame",
    "apagas",
    "apague",
    "apagar",
    "desactiva",
    "desactivame",
    "desactivar",
    "desactive",
];

/// Whether a normalized word is one of the generic on/off verbs.
pub fn is_verb_word(word: &str) -> bool {
    ON_WORDS.contains(&word) || OFF_WORDS.contains(&word)
}

/// Words that may surround a command without meaning anything ("hola
/// BMO, por favor, …"). A clause made only of these is ignored.
const FILLER_WORDS: &[&str] = &[
    "hola", "hey", "ey", "oye", "bmo", "bimo", "beemo", "por", "favor", "porfa", "porfi",
    "gracias", "vale", "venga", "ok", "eh", "buenas", "buenos", "dias", "tardes", "noches",
    "ahora", "ya",
];

/// One piece of a message, ready for matching.
#[derive(Clone, Debug)]
pub struct Clause {
    /// The clause as the user wrote it (trimmed).
    pub text: String,
    /// [`normalize`]d text.
    pub normalized: String,
    /// The clause's own verb, or the inherited one (see [`Clause::inherited`]).
    pub verb: Option<Verb>,
    /// Whether [`Clause::verb`] came from an earlier clause.
    pub inherited: bool,
    /// What the order leaves out: "apaga todo menos la cocina y el
    /// pasillo" carries the clauses "la cocina" and "el pasillo" here
    /// (see [`ResolveContext::excepted`]).
    pub except: Vec<Clause>,
}

impl Clause {
    /// Normalized words.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.normalized.split(' ').filter(|w| !w.is_empty())
    }

    /// Whether the normalized clause contains `phrase` as whole words.
    pub fn has(&self, phrase: &str) -> bool {
        contains_phrase(&self.normalized, phrase)
    }

    /// Whether any of `phrases` appears.
    pub fn has_any(&self, phrases: &[&str]) -> bool {
        phrases.iter().any(|p| self.has(p))
    }

    fn is_filler(&self) -> bool {
        self.words().all(|w| FILLER_WORDS.contains(&w))
    }
}

/// Verb of a normalized clause, from its first verb word.
fn verb_of(normalized: &str) -> Option<Verb> {
    normalized.split(' ').find_map(|w| {
        if ON_WORDS.contains(&w) {
            Some(Verb::On)
        } else if OFF_WORDS.contains(&w) {
            Some(Verb::Off)
        } else {
            None
        }
    })
}

/// Words that open an exception: "apaga todo menos la cocina".
const EXCEPT_WORDS: &[&str] = &["menos", "excepto", "salvo"];

/// Words before "menos" that make it something else ("por lo menos", "al
/// menos", "más o menos", "ni más ni menos").
const NOT_EXCEPT_BEFORE: &[&str] = &["lo", "al", "o", "ni"];

/// Split `text` at its exception marker ("menos", "excepto", "salvo",
/// "pero no"): what comes before and what is left out. `None` without a
/// marker or with nothing after it.
fn split_exception(text: &str) -> Option<(String, String)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let keys: Vec<String> = words.iter().map(|w| normalize(w)).collect();
    let (at, len) = keys.iter().enumerate().find_map(|(i, key)| {
        if EXCEPT_WORDS.contains(&key.as_str()) {
            let idiom = i > 0 && NOT_EXCEPT_BEFORE.contains(&keys[i - 1].as_str());
            (!idiom).then_some((i, 1))
        } else if key == "pero" && keys.get(i + 1).is_some_and(|next| next == "no") {
            Some((i, 2))
        } else {
            None
        }
    })?;
    let tail = words[at + len..].join(" ");
    if normalize(&tail).is_empty() {
        return None;
    }
    Some((words[..at].join(" "), tail))
}

/// A clause for `text`, taking `previous_verb` when it is short and has
/// none of its own.
fn clause_of(text: &str, previous_verb: Option<Verb>) -> Clause {
    let normalized = normalize(text);
    let own = verb_of(&normalized);
    let short = normalized.split(' ').count() <= MAX_INHERIT_WORDS;
    let (verb, inherited) = match own {
        Some(verb) => (Some(verb), false),
        None if short => (previous_verb, previous_verb.is_some()),
        None => (None, false),
    };
    Clause {
        text: text.trim().to_string(),
        normalized,
        verb,
        inherited,
        except: Vec::new(),
    }
}

/// The clauses at the end of `clauses` that share one verb ("apaga el
/// salón" + "la cocina"): the last one and, while they inherited their
/// verb, the ones before it. `None` when the last clause is not an order.
fn order_run(clauses: &[Clause]) -> Option<std::ops::Range<usize>> {
    let last = clauses.len().checked_sub(1)?;
    clauses[last].verb?;
    let mut start = last;
    while clauses[start].inherited && start > 0 {
        start -= 1;
    }
    Some(start..clauses.len())
}

/// Split `message` into clauses at punctuation (`,` `;` `:` `.`) and at the connectors
/// "y", "e", "luego", "después", "además", "también", handing the verb
/// down to short verb-less clauses.
///
/// An exception ("menos", "excepto", "salvo", "pero no") is not a clause
/// of its own: what follows it goes to [`Clause::except`] of the order it
/// belongs to (every clause sharing that verb), and so do the short
/// verb-less clauses after it ("… menos la cocina y el pasillo").
pub fn split_clauses(message: &str) -> Vec<Clause> {
    let mut clauses: Vec<Clause> = Vec::new();
    let mut previous_verb = None;
    // Clauses whose exception list is still being said.
    let mut open: Option<std::ops::Range<usize>> = None;
    for chunk in message.split([',', ';', ':', '.', '\n']) {
        let mut current: Vec<&str> = Vec::new();
        let mut pieces: Vec<String> = Vec::new();
        for word in chunk.split_whitespace() {
            let key = normalize(word);
            if matches!(
                key.as_str(),
                "y" | "e" | "luego" | "despues" | "ademas" | "tambien"
            ) {
                if !current.is_empty() {
                    pieces.push(current.join(" "));
                    current.clear();
                }
            } else {
                current.push(word);
            }
        }
        if !current.is_empty() {
            pieces.push(current.join(" "));
        }
        for text in pieces {
            let clause = clause_of(&text, previous_verb);
            if clause.normalized.is_empty() {
                continue;
            }
            if let Some((head, tail)) = split_exception(&text) {
                // "apaga el salón menos la lámpara", or ", menos la
                // lámpara" after the order.
                if !normalize(&head).is_empty() {
                    let head = clause_of(&head, previous_verb);
                    if head.verb.is_some() {
                        if !head.inherited {
                            previous_verb = head.verb;
                        }
                        clauses.push(head);
                    }
                }
                let ordered = normalize(&head).is_empty()
                    || clauses.last().is_some_and(|c| c.text == head.trim());
                if let Some(run) = order_run(&clauses).filter(|_| ordered) {
                    let exception = clause_of(&tail, None);
                    for clause in &mut clauses[run.clone()] {
                        clause.except.push(exception.clone());
                    }
                    open = Some(run);
                    continue;
                }
            } else if let Some(run) = &open {
                // "… menos la cocina y el pasillo": one more exception.
                if clause.inherited && !clause.is_filler() {
                    let exception = clause_of(&text, None);
                    for clause in &mut clauses[run.clone()] {
                        clause.except.push(exception.clone());
                    }
                    continue;
                }
            }
            if !clause.is_filler() {
                open = None;
            }
            if clause.verb.is_some() && !clause.inherited {
                previous_verb = clause.verb;
            }
            clauses.push(clause);
        }
    }
    clauses
}

/// A device as a local backend (Zigbee2MQTT or Matter) reports it right
/// now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveDevice {
    /// Name it is addressed by (Zigbee2MQTT friendly name, Matter label).
    pub name: String,
    /// Last reported state (`"ON"`, `"OFF"`), if any.
    pub state: Option<String>,
    /// Which backend reports it.
    pub source: crate::domotics::DeviceSource,
    /// Kind guessed without the catalogue (see [`guess_kind`]); the
    /// catalogue's kind always wins.
    pub kind: Option<DeviceKind>,    /// The backend's stable id, when it has one (Matter).
    pub uid: Option<String>,
    /// Whether the backend can reach it now.
    pub reachable: bool,
}

/// Kind of a device the catalogue says nothing about: a kind word in its
/// name («Luz despacho», «Enchufe tele») first, then what its backend
/// reports (Matter device types or known models).
pub fn guess_kind(name: &str, hint: Option<crate::domotics::KindHint>) -> Option<DeviceKind> {
    use crate::domotics::KindHint;
    normalize(name)
        .split_whitespace()
        .find_map(DeviceKind::from_word)
        .or_else(|| {
            hint.map(|hint| match hint {
                KindHint::Light => DeviceKind::Light,
                KindHint::Switch => DeviceKind::Switch,
                KindHint::Plug => DeviceKind::Plug,
            })
        })
}

/// Something a clause can point at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// One device, by friendly name. `spoken` is the phrase that matched.
    Device {
        /// Friendly name.
        name: String,
        /// Phrase the user used.
        spoken: String,
    },
    /// Every device of a room.
    Room {
        /// Room name as written in the catalogue.
        name: String,
        /// Friendly names of its devices.
        devices: Vec<String>,
    },
    /// Devices picked by kind, in a room or in the whole house ("el
    /// interruptor del despacho", "los enchufes").
    Group {
        /// What the user said ("interruptor despacho").
        spoken: String,
        /// Friendly names of the devices.
        devices: Vec<String>,
    },
    /// The clause names something that cannot be resolved as asked (two
    /// plugs for "el enchufe del despacho", no light in a room). The
    /// message is Spanish, for the user; the sentence is cancelled.
    Invalid(String),
    /// A scene from the catalogue.
    Scene {
        /// Scene name.
        name: String,
    },
    /// Every known device ("todas las luces").
    All,
}

/// Snapshot of what commands can refer to, built once per message.
#[derive(Clone, Debug, Default)]
pub struct ResolveContext {
    /// Aliases, rooms and scenes.
    pub catalog: Catalog,
    /// Devices Zigbee2MQTT knows about.
    pub devices: Vec<LiveDevice>,
}

/// Phrases that mean every device when nothing more specific matched
/// ("apaga todo"; "apaga todo el salón" is the room).
const ALL_PHRASES: &[&str] = &["todo", "todos", "todas", "todos los dispositivos"];

/// Words that open a noun phrase: an unknown name is reported only when one
/// of these comes first (see [`ResolveContext::unknown_phrases`]).
const ARTICLES: &[&str] = &[
    "el", "la", "los", "las", "un", "una", "unos", "unas", "mi", "mis",
];

/// Words ignored when comparing a device name with a clause word by word
/// ("luz del salón" still matches the device "luz salon").
const NAME_STOPWORDS: &[&str] = &["el", "la", "los", "las", "de", "del", "al", "mi", "tu"];

/// Feminine kind words, for "ninguna luz" / "ningún enchufe".
const FEMININE_KIND_WORDS: &[&str] = &[
    "luz",
    "luces",
    "lampara",
    "lamparas",
    "bombilla",
    "bombillas",
];

impl ResolveContext {
    /// Names of every device commands may switch: live ones plus the
    /// catalogue's.
    pub fn device_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.devices.iter().map(|d| d.name.clone()).collect();
        for entry in &self.catalog.devices {
            if !names.contains(&entry.name) {
                names.push(entry.name.clone());
            }
        }
        names.sort();
        names
    }

    /// Kind of device `name`: the catalogue's, or else the one guessed for
    /// the live device ([`guess_kind`]).
    pub fn kind_of(&self, name: &str) -> Option<DeviceKind> {
        self.catalog.device(name).and_then(|d| d.kind).or_else(|| {
            self.devices
                .iter()
                .find(|d| d.name == name)
                .and_then(|d| d.kind)
        })
    }

    /// Backend of device `name` (Zigbee unless the catalogue says Wi-Fi).
    pub fn backend_of(&self, name: &str) -> Backend {
        self.catalog
            .device(name)
            .map(|d| d.backend)
            .unwrap_or_default()
    }

    /// Devices of `kind` among `names`. "Luz" also means a switch when
    /// there is no actual light (a switch usually drives one); devices of
    /// unknown kind are never picked.
    fn of_kind(&self, names: &[String], kind: DeviceKind) -> Vec<String> {
        let pick = |wanted: Option<DeviceKind>| -> Vec<String> {
            names
                .iter()
                .filter(|n| self.kind_of(n) == wanted)
                .cloned()
                .collect()
        };
        let found = pick(Some(kind));
        if kind != DeviceKind::Light || !found.is_empty() {
            return found;
        }
        pick(Some(DeviceKind::Switch))
    }

    /// Every light-like device: lights and switches. Never plugs, "other"
    /// or devices of unknown kind, so "apaga las luces" only touches what
    /// is known to be a light and leaves the fridge alone.
    fn lights(&self, names: &[String]) -> Vec<String> {
        names
            .iter()
            .filter(|n| {
                matches!(
                    self.kind_of(n),
                    Some(DeviceKind::Light | DeviceKind::Switch)
                )
            })
            .cloned()
            .collect()
    }

    /// Target for "<kind word> <place>": the devices of that kind among
    /// `names`, or why it cannot be resolved.
    fn kind_target(&self, word: &str, kind: DeviceKind, place: &str, names: &[String]) -> Target {
        let devices = if kind == DeviceKind::Light && kind.is_plural_word(word) {
            self.lights(names)
        } else {
            self.of_kind(names, kind)
        };
        let spoken = format!("{word} {place}");
        let feminine = FEMININE_KIND_WORDS.contains(&word);
        match devices.len() {
            0 => {
                let none = if feminine { "ninguna" } else { "ningún" };
                let singular = kind.words().first().copied().unwrap_or(word);
                Target::Invalid(format!("En «{place}» no hay {none} {singular}."))
            }
            n if n > 1 && kind != DeviceKind::Light && !kind.is_plural_word(word) => {
                Target::Invalid(format!(
                    "En «{place}» hay {n} {}: {}. Dime cuál.",
                    kind.words()
                        .iter()
                        .find(|w| w.ends_with('s'))
                        .copied()
                        .unwrap_or(word),
                    devices.join(", ")
                ))
            }
            _ => Target::Group { spoken, devices },
        }
    }

    /// Targets named by catalogue phrases (devices, aliases, rooms, kinds
    /// in a room, routines), longest phrase first and without overlaps
    /// ("luz del pasillo" wins over the room "pasillo"), and which words of
    /// the clause they used.
    fn phrase_targets(&self, clause: &Clause) -> (Vec<Target>, Vec<bool>) {
        let names = self.device_names();
        // (normalized phrase, target) candidates.
        let mut candidates: Vec<(String, Target)> = Vec::new();
        let mut explicit: Vec<String> = Vec::new();
        for name in &names {
            let device = |spoken: &str| Target::Device {
                name: name.clone(),
                spoken: spoken.to_string(),
            };
            explicit.push(normalize(name));
            candidates.push((normalize(name), device(name)));
            if let Some(entry) = self.catalog.device(name) {
                for phrase in entry.phrases() {
                    explicit.push(normalize(phrase));
                    candidates.push((normalize(phrase), device(phrase)));
                }
            }
        }
        for room in &self.catalog.rooms {
            let devices = self.catalog.devices_in(&room.name);
            for phrase in std::iter::once(&room.name).chain(&room.aliases) {
                let key = normalize(phrase);
                explicit.push(key.clone());
                candidates.push((
                    key.clone(),
                    Target::Room {
                        name: room.name.clone(),
                        devices: devices.clone(),
                    },
                ));
                // "el interruptor del despacho" / "la luz del despacho":
                // only devices of that kind, never untyped ones.
                for kind in DeviceKind::ALL {
                    for word in kind.words() {
                        candidates.push((
                            format!("{word} {key}"),
                            self.kind_target(word, kind, phrase, &devices),
                        ));
                    }
                }
            }
        }
        // Names without their kind word ("enchufe monitor" → "monitor"),
        // when that is unambiguous and not already someone's phrase.
        let mut implicit: Vec<(String, Vec<&String>)> = Vec::new();
        for name in &names {
            let key = normalize(name);
            let stripped: Vec<&str> = key
                .split(' ')
                .filter(|w| DeviceKind::from_word(w).is_none() && !NAME_STOPWORDS.contains(w))
                .collect();
            let stripped = stripped.join(" ");
            if stripped.is_empty() || stripped == key {
                continue;
            }
            match implicit.iter_mut().find(|(phrase, _)| *phrase == stripped) {
                Some((_, owners)) => owners.push(name),
                None => implicit.push((stripped, vec![name])),
            }
        }
        for (phrase, owners) in implicit {
            if let [name] = owners.as_slice() {
                if !explicit.contains(&phrase) {
                    candidates.push((
                        phrase.clone(),
                        Target::Device {
                            name: (*name).clone(),
                            spoken: phrase,
                        },
                    ));
                }
            }
        }
        for scene in &self.catalog.scenes {
            let target = Target::Scene {
                name: scene.name.clone(),
            };
            candidates.push((normalize(&scene.name), target.clone()));
            for alias in &scene.aliases {
                candidates.push((normalize(alias), target.clone()));
            }
        }
        candidates.sort_by_key(|(phrase, _)| std::cmp::Reverse(phrase.split(' ').count()));

        let words: Vec<&str> = clause.words().collect();
        let mut used = vec![false; words.len()];
        let mut found: Vec<Target> = Vec::new();
        for (phrase, target) in candidates {
            let Some(span) = find_words(&words, &used, &phrase) else {
                continue;
            };
            for index in span {
                used[index] = true;
            }
            if !found.contains(&target) {
                found.push(target);
            }
        }
        (found, used)
    }

    /// Phrases of an order clause that name nothing BMO knows, next to
    /// ones it does: "la lámpara del salón" in "enciende el pasillo la
    /// lámpara del salón" when there is no lámpara. Only runs that start
    /// with an article count ("otra vez", "todas" are not names), and
    /// they come back as the user wrote them, without the article. Empty
    /// when no catalogue phrase matched (the clause is then handled as a
    /// whole: kind fallback or rejection).
    pub fn unknown_phrases(&self, clause: &Clause) -> Vec<String> {
        let (found, used) = self.phrase_targets(clause);
        if found.is_empty() {
            return Vec::new();
        }
        let normalized: Vec<&str> = clause.words().collect();
        // The user's own words, when they line up one to one with the
        // normalized ones (they do unless a word holds punctuation inside).
        let original: Vec<&str> = clause
            .text
            .split_whitespace()
            .filter(|w| !normalize(w).is_empty())
            .collect();
        let shown = |i: usize| -> String {
            if original.len() == normalized.len() {
                original[i]
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .to_string()
            } else {
                normalized[i].to_string()
            }
        };
        let ignorable = |w: &str| {
            is_verb_word(w)
                || FILLER_WORDS.contains(&w)
                || ALL_PHRASES.contains(&w)
                || DeviceKind::from_word(w).is_some()
        };
        let mut phrases = Vec::new();
        let mut i = 0;
        while i < normalized.len() {
            if used[i] || !ARTICLES.contains(&normalized[i]) {
                i += 1;
                continue;
            }
            // An article, then the unused words after it.
            let mut end = i + 1;
            while end < normalized.len() && !used[end] && !is_verb_word(normalized[end]) {
                end += 1;
            }
            let words: Vec<usize> = (i + 1..end).collect();
            let meaningful = words
                .iter()
                .any(|&j| !NAME_STOPWORDS.contains(&normalized[j]) && !ignorable(normalized[j]));
            if meaningful {
                // Trailing articles belong to nothing.
                let mut last = end;
                while last > i + 1 && NAME_STOPWORDS.contains(&normalized[last - 1]) {
                    last -= 1;
                }
                phrases.push((i + 1..last).map(shown).collect::<Vec<_>>().join(" "));
            }
            i = end;
        }
        phrases
    }

    /// Devices the exceptions of `clause` leave out ("… menos la cocina"
    /// → the kitchen's devices). An exception that names nothing known, a
    /// routine or something ambiguous is an error (Spanish, for the user):
    /// running the order without honouring it would do exactly what the
    /// user asked not to.
    pub fn excepted(&self, clause: &Clause) -> Result<Vec<String>, String> {
        let mut devices: Vec<String> = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for exception in &clause.except {
            let targets = self.targets(exception);
            if targets.is_empty() {
                unknown.push(target_words(exception));
                continue;
            }
            unknown.extend(self.unknown_phrases(exception));
            for target in targets {
                match target {
                    Target::Device { name, .. } => devices.push(name),
                    Target::Room { devices: found, .. } | Target::Group { devices: found, .. } => {
                        devices.extend(found);
                    }
                    Target::All => devices.extend(self.device_names()),
                    Target::Scene { name } => {
                        return Err(format!(
                            "«{name}» es una rutina: no puedo dejarla fuera de una orden."
                        ));
                    }
                    Target::Invalid(reason) => return Err(reason),
                }
            }
        }
        if !unknown.is_empty() {
            return Err(unknown_sentence(&unknown));
        }
        Ok(devices)
    }

    /// Everything one clause names: catalogue phrases first, then a kind
    /// with no room ("las luces"), then "todo".
    pub fn targets(&self, clause: &Clause) -> Vec<Target> {
        let (found, _) = self.phrase_targets(clause);
        if !found.is_empty() {
            return found;
        }
        let names = self.device_names();
        let words: Vec<&str> = clause.words().collect();
        // A kind with no room: "apaga las luces", "enciende los enchufes",
        // or "la lámpara" when there is only one.
        for word in &words {
            let Some(kind) = DeviceKind::from_word(word) else {
                continue;
            };
            let target = self.kind_target(word, kind, "casa", &names);
            let plural = kind.is_plural_word(word);
            match target {
                Target::Group { devices, .. } if plural || devices.len() == 1 => {
                    return vec![Target::Group {
                        spoken: (*word).to_string(),
                        devices,
                    }];
                }
                Target::Invalid(_) if plural => return vec![target],
                _ => {}
            }
        }
        if clause.has_any(ALL_PHRASES) {
            return vec![Target::All];
        }
        Vec::new()
    }
}

/// Indices of `words` covering `phrase`: as a contiguous run, or else
/// the non-stopwords of the phrase in the same order with only stopwords
/// between them. Words already claimed by a longer phrase are skipped.
fn find_words(words: &[&str], used: &[bool], phrase: &str) -> Option<Vec<usize>> {
    let parts: Vec<&str> = phrase.split(' ').filter(|w| !w.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    // Contiguous match.
    'start: for start in 0..words.len() {
        if start + parts.len() > words.len() {
            break;
        }
        for (offset, part) in parts.iter().enumerate() {
            if used[start + offset] || words[start + offset] != *part {
                continue 'start;
            }
        }
        return Some((start..start + parts.len()).collect());
    }
    // Scattered match of the meaningful words ("luz del salon" ~ "luz salon").
    let meaningful: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|w| !NAME_STOPWORDS.contains(w))
        .collect();
    if meaningful.len() < 2 {
        return None;
    }
    // In order, with only articles and "del" in between: "luz del salon"
    // ~ "luz salon", but "el pasillo la luz del despacho" must not read
    // "luz pasillo" out of the words around it.
    'start: for start in 0..words.len() {
        if used[start] || words[start] != meaningful[0] {
            continue;
        }
        let mut span = vec![start];
        let mut at = start;
        for part in &meaningful[1..] {
            at += 1;
            while at < words.len() && NAME_STOPWORDS.contains(&words[at]) && words[at] != *part {
                at += 1;
            }
            if at >= words.len() || used[at] || words[at] != *part {
                continue 'start;
            }
            span.push(at);
        }
        return Some(span);
    }
    None
}

/// A tool's answer for one clause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClauseMatch {
    /// Not for this tool.
    NoMatch,
    /// Run the tool with these arguments (a JSON object as a string).
    Call(String),
    /// For this tool, but impossible as asked; the message (Spanish, for
    /// the user) says why, and the whole sentence is cancelled.
    Invalid(String),
}

/// One step of a plan.
#[derive(Clone)]
pub struct PlannedCall {
    /// The tool to run.
    pub tool: Arc<dyn Tool>,
    /// Its arguments.
    pub args: String,
    /// The clause it came from.
    pub clause: String,
}

impl std::fmt::Debug for PlannedCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlannedCall")
            .field("tool", &self.tool.name())
            .field("args", &self.args)
            .field("clause", &self.clause)
            .finish()
    }
}

/// Outcome of resolving a message.
#[derive(Debug)]
pub enum Resolution {
    /// Not a command: hand the message to the LLM.
    NotACommand,
    /// A command that cannot run; reply with this and do nothing.
    Rejected(String),
    /// Calls to run in order, plus what was not understood.
    Plan(Plan),
}

/// What to run for a message (see [`run`]).
#[derive(Debug, Default)]
pub struct Plan {
    /// Calls to run in order.
    pub calls: Vec<PlannedCall>,
    /// Names in the order that BMO does not know, as the user said them.
    /// The known parts still run; these are mentioned afterwards ("No sé
    /// lo que es «…»").
    pub unknown: Vec<String>,
}

/// Name of the tool that runs device actions and routines.
const CONTROL_TOOL: &str = "control_device";

/// If `message` is exactly one of a routine's trigger phrases (wrappers
/// like "oye BMO" or "por favor" aside), the plan that runs it.
pub fn resolve_trigger(
    registry: &ToolRegistry,
    ctx: &ResolveContext,
    message: &str,
) -> Option<Resolution> {
    let key = patterns::strip_wrappers(&normalize(message));
    if key.is_empty() {
        return None;
    }
    let (_, index) = ctx
        .catalog
        .trigger_phrases()
        .into_iter()
        .find(|(phrase, _)| *phrase == key)?;
    let scene = ctx.catalog.scenes.get(index)?;
    tracing::info!(target: "bmo_ai::tools", routine = %scene.name, "trigger phrase matched");
    routine_plan(registry, ctx, scene, message.trim()).map(Resolution::Plan)
}

/// The plan that runs routine `scene` (its actions, then its reply):
/// used by trigger phrases, time and device triggers and "run now".
/// `clause` names what started it, for the logs. `None` without the
/// control tool.
pub fn routine_plan(
    registry: &ToolRegistry,
    ctx: &ResolveContext,
    scene: &Scene,
    clause: &str,
) -> Option<Plan> {
    let tool = registry.get(CONTROL_TOOL)?;
    let steps = scene_steps(ctx, scene);
    let args = serde_json::json!({
        "actions": steps
            .iter()
            .map(|(device, on)| serde_json::json!({
                "device": device,
                "on": on,
                "backend": ctx.backend_of(device),
            }))
            .collect::<Vec<_>>(),
        "reply": scene.reply.clone().unwrap_or_else(|| format!("He activado «{}».", scene.name)),
        // Only a reply the user wrote is spoken.
        "speak": scene.reply.is_some(),
        "on_pi": scene.speak_on == SpeakOn::Pi,
        "volume": scene_volume(scene),
    });
    let calls = vec![PlannedCall {
        tool,
        args: args.to_string(),
        clause: clause.to_string(),
    }];
    Some(Plan {
        calls,
        unknown: Vec::new(),
    })
}

/// The volume routine `scene` sets BMO to, in percent (the last one if it
/// has several).
pub fn scene_volume(scene: &Scene) -> Option<u8> {
    scene.actions.iter().rev().find_map(|a| a.volume)
}

/// The device orders of routine `scene`, in order. "Todas las luces" is
/// resolved now, so it covers today's devices minus the ones left out. A
/// device named twice keeps its last order.
pub fn scene_steps(ctx: &ResolveContext, scene: &Scene) -> Vec<(String, bool)> {
    let names = ctx.device_names();
    let mut steps: Vec<(String, bool)> = Vec::new();
    for action in scene.actions.iter().filter(|a| a.volume.is_none()) {
        let mut devices = match action.all {
            Some(DeviceKind::Light) => ctx.lights(&names),
            Some(kind) => ctx.of_kind(&names, kind),
            None => vec![action.device.clone()],
        };
        devices.retain(|d| !action.except.contains(d));
        for device in devices {
            steps.retain(|(d, _)| *d != device);
            steps.push((device, action.on));
        }
    }
    steps
}

/// Resolve `message` against every tool in `registry`.
pub fn resolve(registry: &ToolRegistry, ctx: &ResolveContext, message: &str) -> Resolution {
    if let Some(resolution) = resolve_trigger(registry, ctx, message) {
        return resolution;
    }
    let clauses = split_clauses(message);
    if clauses.is_empty() || clauses.len() > MAX_CLAUSES {
        return Resolution::NotACommand;
    }
    let tools: Vec<Arc<dyn Tool>> = registry
        .names()
        .into_iter()
        .filter_map(|n| registry.get(n))
        .collect();

    let mut plan: Vec<PlannedCall> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut unmatched: Vec<&Clause> = Vec::new();
    for clause in &clauses {
        let mut matched = false;
        for tool in &tools {
            match tool.match_clause(clause, ctx) {
                ClauseMatch::NoMatch => continue,
                ClauseMatch::Invalid(reason) => return Resolution::Rejected(cancelled(&reason)),
                ClauseMatch::Call(args) => {
                    let duplicate = plan
                        .iter()
                        .any(|p| p.tool.name() == tool.name() && p.args == args);
                    if !duplicate {
                        plan.push(PlannedCall {
                            tool: tool.clone(),
                            args,
                            clause: clause.text.clone(),
                        });
                    }
                    if tool.name() == CONTROL_TOOL {
                        // "enciende el pasillo la lámpara del salón" with
                        // no lámpara: switch the pasillo, mention the rest.
                        unknown.extend(ctx.unknown_phrases(clause));
                    }
                    matched = true;
                    break;
                }
            }
        }
        if !matched && !clause.is_filler() {
            unmatched.push(clause);
        }
    }

    // Order clauses nothing understood ("apaga el garaje").
    let unknown_orders: Vec<String> = unmatched
        .iter()
        .filter(|c| c.verb.is_some())
        .map(|c| target_words(c))
        .collect();
    if plan.is_empty() {
        // A lone "apaga la cocina" with no cocina is still a command.
        if unmatched.iter().any(|c| c.verb.is_some() && !c.inherited) {
            return Resolution::Rejected(cancelled(&unknown_sentence(&unknown_orders)));
        }
        return Resolution::NotACommand;
    }
    for clause in unmatched.iter().filter(|c| c.verb.is_none()) {
        // Chit-chat next to a command ("enciende la luz y cuéntame un
        // chiste"): run the command, ignore the rest.
        tracing::info!(target: "bmo_ai::tools", clause = %clause.text, "ignoring non-command clause");
    }
    // The known parts run; the unknown ones are mentioned afterwards.
    for name in unknown_orders {
        if !unknown
            .iter()
            .any(|known| normalize(known) == normalize(&name))
        {
            unknown.push(name);
        }
    }
    Resolution::Plan(Plan {
        calls: plan,
        unknown,
    })
}

/// "No sé lo que es «a»." / "No sé lo que son «a», «b» ni «c»."
fn unknown_sentence(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("«{n}»")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => format!("No sé lo que es {last}."),
        Some((last, rest)) => format!("No sé lo que son {} ni {last}.", rest.join(", ")),
    }
}

/// The clause without its verb, for "no sé qué es «…»".
fn target_words(clause: &Clause) -> String {
    let words: Vec<&str> = clause
        .text
        .split_whitespace()
        .filter(|w| {
            verb_of(&normalize(w)).is_none() && !NAME_STOPWORDS.contains(&normalize(w).as_str())
        })
        .collect();
    if words.is_empty() {
        clause.text.clone()
    } else {
        words.join(" ")
    }
}

fn cancelled(reason: &str) -> String {
    format!("{} {reason} No he hecho nada.", oops::interjection())
}

/// Run `plan` in order and build the spoken reply.
///
/// Each step's reply comes from [`Tool::user_facing_summary`] (falling
/// back to the raw result). Steps that reply with nothing (a silent device
/// order) are left out; when no step has anything to say the reply is
/// [`SILENT_ACK`]. A failing step is reported and the rest still
/// run: the plan was validated up front, so a failure here is an outage
/// (MQTT down, no network), not a misunderstanding.
pub async fn execute(plan: &[PlannedCall]) -> String {
    let replies = execute_steps(plan).await;
    if replies.is_empty() {
        return SILENT_ACK.to_string();
    }
    oops::finish(&replies.join(" "))
}

/// Run a resolved [`Plan`]: its calls (see [`execute`]), then what was not
/// understood. When the calls ran silently the reply keeps the
/// [`SILENT_ACK`] in front ("✓ ¡Mecachis! No sé lo que es «…»."), so the
/// speech paths still play the confirmation chime before the sentence.
pub async fn run(plan: &Plan) -> String {
    if plan.unknown.is_empty() {
        return execute(&plan.calls).await;
    }
    let mut replies = execute_steps(&plan.calls).await;
    let silent = replies.is_empty();
    replies.push(oops::mark(&unknown_sentence(&plan.unknown)));
    let reply = oops::finish(&replies.join(" "));
    if silent {
        format!("{SILENT_ACK} {reply}")
    } else {
        reply
    }
}

/// Each step's reply (marked with [`oops::mark`] where it failed), without
/// empty ones or repeats.
async fn execute_steps(plan: &[PlannedCall]) -> Vec<String> {
    let mut replies: Vec<String> = Vec::new();
    for call in plan {
        let started = std::time::Instant::now();
        let reply = match tokio::time::timeout(CALL_TIMEOUT, call.tool.execute(&call.args)).await {
            Ok(Ok(result)) => call
                .tool
                .user_facing_summary(&call.clause, &result)
                .unwrap_or(result),
            Ok(Err(error)) => {
                tracing::warn!(target: "bmo_ai::tools", tool = call.tool.name(), "command failed: {error:#}");
                oops::mark(&format!("No he podido hacer «{}».", call.clause))
            }
            Err(_) => {
                tracing::warn!(target: "bmo_ai::tools", tool = call.tool.name(), "command timed out");
                oops::mark(&format!(
                    "«{}» está tardando demasiado; no sé si se ha hecho.",
                    call.clause
                ))
            }
        };
        tracing::info!(
            target: "bmo_ai::tools",
            tool = call.tool.name(),
            args = %call.args,
            elapsed = ?started.elapsed(),
            "command executed"
        );
        let reply = as_sentence(&reply);
        if !reply.is_empty() && !replies.contains(&reply) {
            replies.push(reply);
        }
    }
    replies
}

/// Capitalize and end with punctuation, so joined replies read (and are
/// spoken) as separate sentences. Public so the TTS cache can be
/// pre-warmed with replies in exactly the form they are spoken.
pub fn as_sentence(reply: &str) -> String {
    let reply = reply.trim();
    let mut chars = reply.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?', '…']) {
        out.push('.');
    }
    out
}

/// Where tools get the live data they match against.
#[derive(Clone)]
pub struct ContextSource {
    /// Aliases, rooms and scenes.
    pub catalog: Arc<CatalogStore>,
    /// Local (Zigbee and Matter) devices.
    pub domotics: DomoticsSlot,
}

impl ContextSource {
    /// Snapshot for one message. Only local (Zigbee and Matter) devices are listed:
    /// the eWeLink cloud list would add a network round-trip per message.
    pub async fn snapshot(&self) -> ResolveContext {
        let devices = match self.domotics.read().await.clone() {
            Some(domotics) => domotics
                .local_devices()
                .await
                .into_iter()
                .map(|d| LiveDevice {
                    kind: guess_kind(&d.name, d.kind_hint),
                    name: d.name,
                    state: d.state,
                    source: d.source,
                    uid: d.uid,
                    reachable: d.reachable,
                })
                .collect(),
            None => Vec::new(),
        };
        let catalog = self.follow_renames(&devices).await;
        ResolveContext { catalog, devices }
    }

    /// The catalogue, after moving entries whose device now has another
    /// name ([`Catalog::follow_renames`]). Saved only when something moved.
    async fn follow_renames(&self, devices: &[LiveDevice]) -> Catalog {
        let current = self.catalog.current();
        let live: Vec<(String, Option<String>)> =
            devices.iter().map(|d| (d.name.clone(), d.uid.clone())).collect();
        if devices.is_empty() || current.clone().follow_renames(&live).is_empty() {
            return current;
        }
        let names: Vec<String> = live.iter().map(|(n, _)| n.clone()).collect();
        let result = self
            .catalog
            .update(&names, |catalog| {
                let renames = catalog.follow_renames(&live);
                tracing::info!(?renames, "catalog: entries follow renamed devices");
                Ok(())
            })
            .await;
        match result {
            Ok(catalog) => catalog,
            Err(error) => {
                tracing::warn!(%error, "catalog: could not follow renamed devices");
                current
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_guessed_from_the_name_then_the_backend() {
        use crate::domotics::KindHint;
        assert_eq!(guess_kind("Luz despacho", None), Some(DeviceKind::Light));
        assert_eq!(guess_kind("Enchufe tele", Some(KindHint::Light)), Some(DeviceKind::Plug));
        assert_eq!(guess_kind("Monitor 2", Some(KindHint::Plug)), Some(DeviceKind::Plug));
        assert_eq!(guess_kind("Outlet_1 (5)", Some(KindHint::Switch)), Some(DeviceKind::Switch));
        assert_eq!(guess_kind("Monitor", None), None);
    }

    #[test]
    fn the_catalogue_kind_wins_over_the_guess() {
        let mut ctx = ResolveContext {
            catalog: Catalog::default(),
            devices: vec![LiveDevice {
                name: "Monitor".into(),
                kind: Some(DeviceKind::Plug),
                ..LiveDevice::default()
            }],
        };
        assert_eq!(ctx.kind_of("Monitor"), Some(DeviceKind::Plug));
        ctx.catalog.devices.push(catalog::DeviceEntry {
            name: "Monitor".into(),
            kind: Some(DeviceKind::Other),
            ..catalog::DeviceEntry::default()
        });
        assert_eq!(ctx.kind_of("Monitor"), Some(DeviceKind::Other));
    }
    use catalog::{DeviceEntry, Room, Scene, SceneAction};

    fn ctx() -> ResolveContext {
        let room = |name: &str| Room {
            name: name.into(),
            aliases: vec![],
        };
        let device = |name: &str, aliases: &[&str], room: &str| DeviceEntry {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            room: Some(room.into()),
            kind: Some(DeviceKind::Light),
            ..DeviceEntry::default()
        };
        ResolveContext {
            catalog: Catalog {
                rooms: vec![room("pasillo"), room("salón")],
                devices: vec![
                    device("luz pasillo", &["entrada"], "pasillo"),
                    device("lampara", &[], "salón"),
                    device("tira led", &[], "salón"),
                ],
                scenes: vec![Scene {
                    name: "modo noche".into(),
                    aliases: vec!["buenas noches".into()],
                    actions: vec![SceneAction::device("lampara", false)],
                    ..Scene::default()
                }],
            },
            devices: vec![LiveDevice {
                name: "luz pasillo".into(),
                state: Some("OFF".into()),
                ..LiveDevice::default()
            }],
        }
    }

    fn texts(clauses: &[Clause]) -> Vec<(&str, Option<Verb>)> {
        clauses
            .iter()
            .map(|c| (c.normalized.as_str(), c.verb))
            .collect()
    }

    #[test]
    fn splits_chained_orders_and_hands_the_verb_down() {
        let clauses = split_clauses("Apaga la cocina y enciende la luz del salón");
        assert_eq!(
            texts(&clauses),
            [
                ("apaga la cocina", Some(Verb::Off)),
                ("enciende la luz del salon", Some(Verb::On))
            ]
        );

        let clauses = split_clauses("enciende el pasillo y el salón, por favor");
        assert_eq!(
            texts(&clauses),
            [
                ("enciende el pasillo", Some(Verb::On)),
                ("el salon", Some(Verb::On)),
                ("por favor", Some(Verb::On))
            ]
        );
        assert!(clauses[1].inherited);

        // A long clause without a verb is its own request.
        let clauses = split_clauses("apaga la luz y dime qué tiempo va a hacer mañana");
        assert_eq!(clauses[1].verb, None);
    }

    #[test]
    fn targets_prefer_the_longest_phrase() {
        let ctx = ctx();
        let clause = |t: &str| split_clauses(t).remove(0);
        assert_eq!(
            ctx.targets(&clause("enciende la luz del pasillo")),
            [Target::Device {
                name: "luz pasillo".into(),
                spoken: "luz pasillo".into()
            }]
        );
        assert_eq!(
            ctx.targets(&clause("enciende el pasillo")),
            [Target::Room {
                name: "pasillo".into(),
                devices: vec!["luz pasillo".into()]
            }]
        );
        assert_eq!(
            ctx.targets(&clause("apaga el salon")),
            [Target::Room {
                name: "salón".into(),
                devices: vec!["lampara".into(), "tira led".into()]
            }]
        );
        assert_eq!(ctx.targets(&clause("enciende la entrada")).len(), 1);
        assert_eq!(ctx.targets(&clause("apaga todo")), [Target::All]);
        assert_eq!(
            ctx.targets(&clause("apaga todas las luces")),
            [Target::Group {
                spoken: "luces".into(),
                devices: vec!["lampara".into(), "luz pasillo".into(), "tira led".into()]
            }]
        );
        assert_eq!(
            ctx.targets(&clause("activa el modo noche")),
            [Target::Scene {
                name: "modo noche".into()
            }]
        );
        assert!(ctx.targets(&clause("enciende la cocina")).is_empty());
        // Two targets in one clause.
        assert_eq!(
            ctx.targets(&clause("apaga la lampara la tira led")).len(),
            2
        );
    }

    /// Catalogue described at the top of `corpus.toml`.
    fn corpus_ctx() -> ResolveContext {
        let device = |name: &str, aliases: &[&str], room: &str| DeviceEntry {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            room: Some(room.into()),
            ..DeviceEntry::default()
        };
        let typed = |name: &str, room: &str, kind: DeviceKind| DeviceEntry {
            kind: Some(kind),
            ..device(name, &[], room)
        };
        let light = |name: &str, aliases: &[&str], room: &str| DeviceEntry {
            kind: Some(DeviceKind::Light),
            ..device(name, aliases, room)
        };
        let room = |name: &str, aliases: &[&str]| Room {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        };
        let off = |device: &str| SceneAction::device(device, false);
        let mut catalog = Catalog {
            rooms: vec![room("despacho", &["estudio"])],
            devices: vec![
                light("luz pasillo", &["entrada"], "pasillo"),
                light("lampara", &[], "salón"),
                light("tira led", &[], "salón"),
                light("luz cocina", &[], "cocina"),
                // Untyped: never one of "las luces".
                device("cacharro", &[], "desván"),
                // A generic bridge name with its own name in BMO.
                DeviceEntry {
                    label: Some("cafetera".into()),
                    ..typed("Outlet_9", "desván", DeviceKind::Other)
                },
                typed("enchufe monitor", "despacho", DeviceKind::Plug),
                typed("interruptor despacho", "despacho", DeviceKind::Switch),
                typed("enchufe impresora", "despacho", DeviceKind::Plug),
                DeviceEntry {
                    backend: Backend::Wifi,
                    ..typed("ventilador", "dormitorio", DeviceKind::Plug)
                },
            ],
            scenes: vec![
                Scene {
                    name: "modo noche".into(),
                    aliases: vec!["noche".into()],
                    actions: vec![off("lampara"), off("tira led"), off("luz cocina")],
                    ..Scene::default()
                },
                Scene {
                    name: "dormir".into(),
                    phrases: vec!["(buenas noches|me voy a dormir) [bmo|bimo]".into()],
                    actions: vec![off("lampara"), off("luz pasillo")],
                    ..Scene::default()
                },
                Scene {
                    name: "presentación".into(),
                    phrases: vec!["(quién eres|cómo te llamas)".into()],
                    reply: Some("¡Soy BMO!".into()),
                    ..Scene::default()
                },
            ],
        };
        catalog.adopt_device_rooms();
        catalog.validate(None).expect("corpus catalog is valid");
        ResolveContext {
            catalog,
            devices: vec![LiveDevice {
                name: "luz pasillo".into(),
                state: Some("OFF".into()),
                ..LiveDevice::default()
            }],
        }
    }

    fn corpus_registry() -> ToolRegistry {
        use crate::tools::builtin::{bmo_settings, domotics, get_time, weather};
        let slot: DomoticsSlot = Arc::new(RwLock::new(None));
        let settings_path =
            std::env::temp_dir().join(format!("bmo-corpus-settings-{}.json", std::process::id()));
        let settings = Arc::new(crate::settings::SettingsStore::load(settings_path));
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(get_time::GetTime));
        registry.register(Arc::new(domotics::ControlDevice::new(slot.clone())));
        registry.register(Arc::new(domotics::DeviceStatus::new(slot)));
        registry.register(Arc::new(bmo_settings::BmoSettings::new(settings)));
        registry.register(Arc::new(weather::GetWeather::new(
            crate::config::WeatherConfig::default(),
        )));
        registry
    }

    /// Compact form of a planned call, as written in `corpus.toml`.
    fn describe(call: &PlannedCall) -> String {
        let args: serde_json::Value = if call.args.trim().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(&call.args).expect("args are JSON")
        };
        let name = call.tool.name();
        let detail = match name {
            "control_device" => args["actions"]
                .as_array()
                .expect("actions")
                .iter()
                .map(|a| {
                    format!(
                        "{}={}",
                        a["device"].as_str().unwrap_or("?"),
                        if a["on"] == true { "on" } else { "off" }
                    )
                })
                .collect::<Vec<_>>()
                .join(" "),
            "device_status" => {
                let devices: Vec<&str> = args["devices"]
                    .as_array()
                    .expect("devices")
                    .iter()
                    .filter_map(|d| d.as_str())
                    .collect();
                if devices.is_empty() {
                    "lista".into()
                } else {
                    devices.join(" ")
                }
            }
            "bmo_settings" => {
                if args["query"] == true {
                    "consulta".into()
                } else {
                    args.as_object()
                        .expect("object")
                        .iter()
                        .filter(|(k, _)| *k != "query")
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                }
            }
            "get_weather" => {
                let rain = if args["rain"] == true { " lluvia" } else { "" };
                format!("{}{rain}", args["day"].as_str().unwrap_or("?"))
            }
            _ => String::new(),
        };
        if detail.is_empty() {
            name.to_string()
        } else {
            format!("{name} {detail}")
        }
    }

    #[derive(serde::Deserialize)]
    struct Corpus {
        case: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        text: String,
        expect: toml::Value,
    }

    #[test]
    fn spanish_command_corpus() {
        let corpus: Corpus =
            toml::from_str(include_str!("corpus.toml")).expect("corpus.toml parses");
        let registry = corpus_registry();
        let ctx = corpus_ctx();
        let mut failures = Vec::new();
        for case in &corpus.case {
            let got: toml::Value = match resolve(&registry, &ctx, &case.text) {
                Resolution::NotACommand => "llm".into(),
                Resolution::Rejected(_) => "rechazada".into(),
                Resolution::Plan(plan) => {
                    let mut steps: Vec<toml::Value> =
                        plan.calls.iter().map(|c| describe(c).into()).collect();
                    if !plan.unknown.is_empty() {
                        steps.push(format!("no sé: {}", plan.unknown.join(" | ")).into());
                    }
                    toml::Value::Array(steps)
                }
            };
            if got != case.expect {
                failures.push(format!(
                    "«{}»: esperaba {}, salió {}",
                    case.text, case.expect, got
                ));
            }
        }
        assert!(
            corpus.case.len() >= 40,
            "the corpus should stay representative"
        );
        assert!(
            failures.is_empty(),
            "{} de {} frases fallan:\n{}",
            failures.len(),
            corpus.case.len(),
            failures.join("\n")
        );
    }

    #[tokio::test]
    async fn known_parts_run_then_the_unknown_ones_are_named() {
        assert_eq!(
            unknown_sentence(&["nevera".into()]),
            "No sé lo que es «nevera»."
        );
        assert_eq!(
            unknown_sentence(&["a".into(), "b".into(), "c".into()]),
            "No sé lo que son «a», «b» ni «c»."
        );
        let registry = corpus_registry();
        let tool = registry.get(CONTROL_TOOL).expect("control_device");
        let silent = PlannedCall {
            tool: tool.clone(),
            args: serde_json::json!({"actions": [], "reply": "x", "speak": false}).to_string(),
            clause: "x".into(),
        };
        let plan = Plan {
            calls: vec![silent],
            unknown: vec!["nevera".into(), "tostadora".into()],
        };
        let reply = run(&plan).await;
        // The chime for what was done, one exclamation, then the names.
        assert!(reply.starts_with("✓ ¡"), "{reply}");
        assert!(
            reply.ends_with("! No sé lo que son «nevera» ni «tostadora»."),
            "{reply}"
        );
        // A routine that answers keeps its answer instead of the chime.
        let Resolution::Plan(mut routine) = resolve(&registry, &corpus_ctx(), "¿Quién eres?")
        else {
            panic!("routine")
        };
        routine.unknown = vec!["nevera".into()];
        let reply = run(&routine).await;
        assert!(reply.starts_with("¡Soy BMO! ¡"), "{reply}");
        assert!(reply.ends_with("! No sé lo que es «nevera»."), "{reply}");
    }

    #[test]
    fn routine_volume_goes_with_the_orders_not_as_a_device() {
        let registry = corpus_registry();
        let ctx = corpus_ctx();
        let scene = Scene {
            name: "volumen bajo".into(),
            actions: vec![
                SceneAction::volume(60),
                SceneAction::device("lampara", false),
                SceneAction::volume(20),
            ],
            ..Scene::default()
        };
        assert_eq!(scene_volume(&scene), Some(20), "the last one wins");
        let steps = scene_steps(&ctx, &scene);
        assert_eq!(steps, vec![("lampara".to_string(), false)]);
        let plan = routine_plan(&registry, &ctx, &scene, "prueba").expect("plan");
        let args: serde_json::Value = serde_json::from_str(&plan.calls[0].args).expect("json");
        assert_eq!(args["volume"], 20);
        // Only the volume: no device orders, still a plan.
        let only = Scene {
            name: "silencio".into(),
            actions: vec![SceneAction::volume(0)],
            ..Scene::default()
        };
        let plan = routine_plan(&registry, &ctx, &only, "prueba").expect("plan");
        let args: serde_json::Value = serde_json::from_str(&plan.calls[0].args).expect("json");
        assert_eq!(args["volume"], 0);
        assert_eq!(args["actions"].as_array().map(Vec::len), Some(0));
        let none = Scene {
            name: "luces".into(),
            actions: vec![SceneAction::device("lampara", true)],
            ..Scene::default()
        };
        assert_eq!(scene_volume(&none), None);
    }

    #[test]
    fn routine_groups_expand_when_the_routine_runs() {
        let registry = corpus_registry();
        let ctx = corpus_ctx();
        let scene = Scene {
            name: "salir".into(),
            actions: vec![
                SceneAction {
                    all: Some(DeviceKind::Light),
                    on: false,
                    ..SceneAction::default()
                },
                SceneAction {
                    all: Some(DeviceKind::Plug),
                    on: false,
                    ..SceneAction::default()
                },
                // A later order for one device wins.
                SceneAction::device("enchufe monitor", true),
            ],
            ..Scene::default()
        };
        let plan = routine_plan(&registry, &ctx, &scene, "prueba").expect("plan");
        let args: serde_json::Value = serde_json::from_str(&plan.calls[0].args).expect("json");
        let steps: Vec<String> = args["actions"]
            .as_array()
            .expect("actions")
            .iter()
            .map(|a| {
                format!(
                    "{}={}",
                    a["device"].as_str().unwrap_or("?"),
                    if a["on"] == true { "on" } else { "off" }
                )
            })
            .collect();
        assert!(steps.contains(&"lampara=off".to_string()), "{steps:?}");
        assert!(
            steps.contains(&"interruptor despacho=off".to_string()),
            "{steps:?}"
        );
        assert!(
            steps.contains(&"enchufe impresora=off".to_string()),
            "{steps:?}"
        );
        assert_eq!(
            steps.last().map(String::as_str),
            Some("enchufe monitor=on"),
            "{steps:?}"
        );
        assert_eq!(
            steps
                .iter()
                .filter(|s| s.starts_with("enchufe monitor"))
                .count(),
            1
        );
        assert_eq!(args["on_pi"], false, "speaks where it was asked by default");
    }

    #[test]
    fn all_but_some_leaves_those_out_and_keeps_new_ones() {
        let ctx = corpus_ctx();
        let lights = ctx.lights(&ctx.device_names());
        assert!(lights.len() >= 2, "{lights:?}");
        let scene = Scene {
            name: "salir".into(),
            actions: vec![SceneAction {
                all: Some(DeviceKind::Light),
                except: vec![lights[0].clone(), "luz que ya no existe".into()],
                on: false,
                ..SceneAction::default()
            }],
            speak_on: SpeakOn::Pi,
            reply: Some("Adiós".into()),
            ..Scene::default()
        };
        let steps: Vec<String> = scene_steps(&ctx, &scene)
            .into_iter()
            .map(|(d, _)| d)
            .collect();
        assert_eq!(steps, lights[1..], "every light but the first");
        let plan = routine_plan(&corpus_registry(), &ctx, &scene, "prueba").expect("plan");
        let args: serde_json::Value = serde_json::from_str(&plan.calls[0].args).expect("json");
        assert_eq!(args["on_pi"], true);
    }

    #[test]
    fn rejections_start_with_an_interjection() {
        let Resolution::Rejected(reply) =
            resolve(&corpus_registry(), &corpus_ctx(), "apaga el garaje")
        else {
            panic!("an unknown target is rejected")
        };
        let word = oops::all_exclaimed().find(|w| reply.starts_with(w.as_str()));
        assert!(word.is_some(), "{reply}");
        assert!(
            reply.ends_with("No sé lo que es «garaje». No he hecho nada."),
            "{reply}"
        );
    }

    #[tokio::test]
    async fn silent_orders_answer_with_the_ack_and_routine_replies_are_said() {
        let registry = corpus_registry();
        let tool = registry.get(CONTROL_TOOL).expect("control_device");
        let call = |args: serde_json::Value| PlannedCall {
            tool: tool.clone(),
            args: args.to_string(),
            clause: "x".into(),
        };
        let silent = call(
            serde_json::json!({"actions": [], "reply": "He encendido la luz.", "speak": false}),
        );
        assert_eq!(execute(&[silent.clone()]).await, SILENT_ACK);
        assert!(!crate::tts::is_speakable(SILENT_ACK));
        let Resolution::Plan(plan) = resolve(&registry, &corpus_ctx(), "¿Quién eres?") else {
            panic!("routine")
        };
        let mut both = plan.calls;
        assert_eq!(execute(&both).await, "¡Soy BMO!");
        // Silent steps leave the others alone.
        both.insert(0, silent);
        assert_eq!(execute(&both).await, "¡Soy BMO!");
    }

    #[test]
    fn joined_replies_are_sentences() {
        assert_eq!(
            as_sentence("las tres y tres de la noche"),
            "Las tres y tres de la noche."
        );
        assert_eq!(as_sentence("¿Vale?"), "¿Vale?");
        assert_eq!(as_sentence("  "), "");
    }

    #[test]
    fn filler_clauses_are_recognized() {
        let clauses = split_clauses("Hola BMO, por favor");
        assert!(clauses.iter().all(Clause::is_filler));
    }
}
