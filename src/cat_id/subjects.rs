//! Who lives in the house: the pets and people an event can be tagged with.
//!
//! The catalogue is `subjects.json` in the archive folder (`data/cat-id/`),
//! edited from the web (Cámaras › Eventos). Until it exists, the pets are
//! the names in `BMO_CAT_NAMES`, so an installation that only set that
//! variable keeps working. Names never live in the repository.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use super::archive::EventType;

const FILE: &str = "subjects.json";
/// Most subjects the catalogue holds.
pub const MAX_SUBJECTS: usize = 24;
/// Longest name, in characters.
pub const MAX_NAME_CHARS: usize = 32;
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// One pet or person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    /// Name as shown and stored in tags.
    pub name: String,
    /// [`EventType::Pet`] or [`EventType::Person`].
    pub kind: EventType,
}

/// The catalogue of subjects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subjects {
    subjects: Vec<Subject>,
}

/// Why a catalogue was rejected (a message for the user, in Spanish).
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{0}")]
pub struct InvalidSubjects(String);

fn fold(name: &str) -> String {
    name.trim().to_lowercase()
}

impl Subjects {
    /// Check and tidy a list: names trimmed, no blanks, no duplicates (a
    /// name is unique across pets and people), only pets and people.
    pub fn new(list: Vec<Subject>) -> Result<Self, InvalidSubjects> {
        if list.len() > MAX_SUBJECTS {
            return Err(InvalidSubjects(format!("como mucho {MAX_SUBJECTS} nombres")));
        }
        let mut subjects: Vec<Subject> = Vec::with_capacity(list.len());
        for subject in list {
            let name = subject.name.trim().to_string();
            if name.is_empty() {
                return Err(InvalidSubjects("hay un nombre vacío".into()));
            }
            if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
                return Err(InvalidSubjects(format!("«{name}» no vale como nombre")));
            }
            if subject.kind == EventType::Movement {
                return Err(InvalidSubjects(format!("«{name}» tiene que ser una mascota o una persona")));
            }
            if subjects.iter().any(|known| fold(&known.name) == fold(&name)) {
                return Err(InvalidSubjects(format!("«{name}» está repetido")));
            }
            subjects.push(Subject { name, kind: subject.kind });
        }
        Ok(Self { subjects })
    }

    /// Pets named `names` (already tidy), as when only `BMO_CAT_NAMES` is set.
    pub fn pets(names: &[String]) -> Self {
        Self {
            subjects: names
                .iter()
                .map(|name| Subject { name: name.clone(), kind: EventType::Pet })
                .collect(),
        }
    }

    /// The catalogue stored under `root`, or `fallback` when there is none
    /// (or it can't be read: a broken file must not hide the cats).
    pub fn load(root: &Path, fallback: impl FnOnce() -> Self) -> Self {
        let path = root.join(FILE);
        match fs::metadata(&path) {
            Ok(metadata) if metadata.len() <= MAX_FILE_BYTES => {}
            Ok(_) => {
                tracing::warn!(path = %path.display(), "subjects catalogue too large; ignoring it");
                return fallback();
            }
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, "could not read the subjects catalogue");
                }
                return fallback();
            }
        }
        let parsed = fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| serde_json::from_slice::<Subjects>(&bytes).map_err(|error| error.to_string()))
            .and_then(|stored| Self::new(stored.subjects).map_err(|error| error.to_string()));
        match parsed {
            Ok(subjects) => subjects,
            Err(error) => {
                tracing::warn!(%error, "subjects catalogue is not valid; ignoring it");
                fallback()
            }
        }
    }

    /// The catalogue in use: the one saved in the archive folder
    /// (`BMO_CAT_ID_DIR`), or the pets of `BMO_CAT_NAMES`.
    pub fn current() -> Self {
        Self::load(&super::archive::root_from_env(), || {
            Self::pets(super::CatNames::from_env_variable().names())
        })
    }

    /// Store the catalogue under `root` (atomically).
    pub fn save(&self, root: &Path) -> io::Result<()> {
        fs::create_dir_all(root)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let temporary = root.join(format!("{FILE}.tmp"));
        fs::write(&temporary, bytes)?;
        fs::rename(temporary, root.join(FILE))
    }

    /// Every subject, in catalogue order.
    pub fn all(&self) -> &[Subject] {
        &self.subjects
    }

    /// The names of one kind, in catalogue order.
    pub fn names(&self, kind: EventType) -> Vec<String> {
        self.subjects
            .iter()
            .filter(|subject| subject.kind == kind)
            .map(|subject| subject.name.clone())
            .collect()
    }

    /// The catalogue's spelling of each of `names` if they all are of
    /// `kind`; the first unknown one otherwise.
    pub fn resolve(&self, kind: EventType, names: &[String]) -> Result<Vec<String>, String> {
        let mut resolved: Vec<String> = Vec::with_capacity(names.len());
        for name in names {
            let known = self
                .subjects
                .iter()
                .find(|subject| subject.kind == kind && fold(&subject.name) == fold(name))
                .ok_or_else(|| name.clone())?;
            if !resolved.contains(&known.name) {
                resolved.push(known.name.clone());
            }
        }
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subject(name: &str, kind: EventType) -> Subject {
        Subject { name: name.into(), kind }
    }

    #[test]
    fn tidies_and_rejects_bad_lists() {
        let tidy = Subjects::new(vec![subject("  Luna ", EventType::Pet), subject("Ana", EventType::Person)]).expect("valid");
        assert_eq!(tidy.names(EventType::Pet), ["Luna"]);
        assert_eq!(tidy.names(EventType::Person), ["Ana"]);
        assert!(Subjects::new(vec![subject("Luna", EventType::Pet), subject("luna", EventType::Person)]).is_err());
        assert!(Subjects::new(vec![subject(" ", EventType::Pet)]).is_err());
        assert!(Subjects::new(vec![subject("Luna", EventType::Movement)]).is_err());
        assert!(Subjects::new(vec![subject(&"x".repeat(MAX_NAME_CHARS + 1), EventType::Pet)]).is_err());
        let many = (0..=MAX_SUBJECTS).map(|i| subject(&format!("n{i}"), EventType::Pet)).collect();
        assert!(Subjects::new(many).is_err());
    }

    #[test]
    fn resolves_names_of_one_kind() {
        let subjects = Subjects::new(vec![subject("Luna", EventType::Pet), subject("Ana", EventType::Person)]).expect("valid");
        assert_eq!(subjects.resolve(EventType::Pet, &["luna".into(), "Luna".into()]), Ok(vec!["Luna".to_string()]));
        assert_eq!(subjects.resolve(EventType::Pet, &["Ana".into()]), Err("Ana".to_string()));
        assert_eq!(subjects.resolve(EventType::Person, &[]), Ok(Vec::new()));
    }

    #[test]
    fn falls_back_until_a_catalogue_is_saved() {
        let root = std::env::temp_dir().join(format!("bmo-subjects-{}", uuid::Uuid::new_v4()));
        let fallback = || Subjects::pets(&["Luna".to_string()]);
        assert_eq!(Subjects::load(&root, fallback).names(EventType::Pet), ["Luna"]);
        let saved = Subjects::new(vec![subject("Nube", EventType::Pet), subject("Ana", EventType::Person)]).expect("valid");
        saved.save(&root).expect("save");
        assert_eq!(Subjects::load(&root, fallback), saved);
        fs::write(root.join(FILE), b"not json").expect("write");
        assert_eq!(Subjects::load(&root, fallback).names(EventType::Pet), ["Luna"]);
        fs::remove_dir_all(root).ok();
    }
}
