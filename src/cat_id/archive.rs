//! On-disk archive of camera events ([`Event`]) and their labels.
//!
//! An event has a type ([`EventType`]: movement, person, pet), the trigger
//! that fired it ([`Trigger`]) and tags naming who is in it. The folder and
//! file names still say «sighting», from when only cats were archived.
//!
//! Layout under the root (`data/cat-id/` by default, `BMO_CAT_ID_DIR`):
//!
//! ```text
//! sightings/<id>/sighting.json   the record (written last, atomically)
//! sightings/<id>/frame.jpg       the plain frame, without boxes
//! sightings/<id>/cat-<n>.jpg     one square crop per detected cat
//! telegram/<chat>_<message>      the sighting id an alert message shows
//! ```
//!
//! A label names every cat in the photo, not one crop: a sighting with one
//! crop and one name is a clean training sample; others need a look first.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::crop::NormBox;

/// Environment variable that moves the archive away from [`DEFAULT_ROOT`].
pub const ROOT_ENV: &str = "BMO_CAT_ID_DIR";
/// Default archive folder, relative to the project folder.
pub const DEFAULT_ROOT: &str = "data/cat-id";
/// Days an unlabelled sighting is kept. Labelled ones are kept for good.
pub const UNLABELLED_RETENTION_DAYS: i64 = 30;

/// Start of the event id of the person events the vision loop opens when
/// the detector sees a person on the whole frame.
pub const PERSON_EVENT_PREFIX: &str = "person-";

const RECORD_FILE: &str = "sighting.json";
const FRAME_FILE: &str = "frame.jpg";
const MAX_RECORD_BYTES: u64 = 1024 * 1024;
const MAX_ID_BYTES: usize = 96;
const MAX_EMBEDDING_BYTES: usize = 64 * 1024;

/// Who is in a sighting's photo, as the owner said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatLabel {
    /// These cats, by name (one or more).
    Cats {
        /// Names as configured in `BMO_CAT_NAMES`.
        names: Vec<String>,
    },
    /// The detector was wrong: there is no cat.
    NotACat,
}

/// One cat crop of a sighting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CropRecord {
    /// File name inside the sighting folder.
    pub file: String,
    /// Detection box on the frame, normalised.
    pub bbox: NormBox,
    /// Detector confidence for this box.
    pub confidence: f32,
}

/// A label and who gave it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Labelling {
    /// Who is in the photo.
    pub label: CatLabel,
    /// Telegram user id of whoever labelled it.
    pub by_user: i64,
    /// When it was labelled.
    pub at: DateTime<Utc>,
}

/// What an event is about. It starts as its trigger's default and changes
/// as the identifier or the owner say what is in the photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventType {
    /// Something moved; nobody knows (or it isn't) a person or a pet.
    Movement,
    /// A person: the detector saw one on the whole frame, or a motion
    /// started with one in view.
    Person,
    /// One of the household's pets; the tags say which.
    Pet,
}

/// What made the camera record an event. Never changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// The object detector saw a cat (in its square) or a person (on the
    /// whole frame; those events are created as [`EventType::Person`]).
    #[default]
    Detector,
    /// The motion detector saw something move.
    Motion,
}

impl Trigger {
    /// The type an event has until somebody says otherwise.
    pub fn default_kind(self) -> EventType {
        match self {
            Trigger::Detector => EventType::Pet,
            Trigger::Motion => EventType::Movement,
        }
    }
}

/// Who put a tag on an event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum TagSource {
    /// The owner, from Telegram (its user id) or the web (0).
    Owner {
        /// Telegram user id; 0 for the web.
        user: i64,
    },
    /// The identifier.
    Identifier {
        /// Whether it was sure.
        confident: bool,
    },
}

/// A subject inside an event's type: which pet (later, which person).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    /// The subject's name («Oreo»).
    pub name: String,
    /// Who said so.
    pub source: TagSource,
    /// When.
    pub at: DateTime<Utc>,
}

/// The owner looked at an event and said what it shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Review {
    /// Telegram user id; 0 for the web.
    pub by_user: i64,
    /// When.
    pub at: DateTime<Utc>,
}

/// One archived camera event: what was seen, when, and who it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredEvent")]
pub struct Event {
    /// Folder name: `<camera_id>-<event_id>`.
    pub id: String,
    /// Id within the camera; a detector event shares it with its
    /// [`crate::recording::CatEvent`] on the timeline.
    pub event_id: String,
    /// Camera that saw it.
    pub camera_id: String,
    /// When it started.
    pub started_at: DateTime<Utc>,
    /// When it ended, once it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    /// What fired it.
    pub trigger: Trigger,
    /// What it is about, as far as anyone knows.
    pub kind: EventType,
    /// Who is in it.
    pub tags: Vec<Tag>,
    /// The owner's review, once given. A reviewed event is kept for good
    /// and the identifier no longer changes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    /// When the identifier last answered for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identified_at: Option<DateTime<Utc>>,
    /// Plain frame file inside the folder.
    pub frame: String,
    /// One entry per detected subject.
    pub crops: Vec<CropRecord>,
}

/// The identifier's answer for an event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredGuess {
    /// The cats it saw (one per crop it was sure of); empty: not a cat.
    pub names: Vec<String>,
    /// Whether it was sure of every crop.
    pub confident: bool,
    /// When it was asked.
    pub at: DateTime<Utc>,
}

/// An event as read from disk: the current fields, or the ones of the
/// `Sighting` records written before events had types and tags.
#[derive(Deserialize)]
struct StoredEvent {
    id: String,
    event_id: String,
    camera_id: String,
    #[serde(alias = "taken_at")]
    started_at: DateTime<Utc>,
    #[serde(default)]
    ended_at: Option<DateTime<Utc>>,
    #[serde(default)]
    trigger: Trigger,
    #[serde(default)]
    kind: Option<EventType>,
    #[serde(default)]
    tags: Vec<Tag>,
    #[serde(default)]
    review: Option<Review>,
    #[serde(default)]
    identified_at: Option<DateTime<Utc>>,
    frame: String,
    crops: Vec<CropRecord>,
    /// Old records: the owner's label.
    #[serde(default)]
    label: Option<Labelling>,
    /// Old records: the identifier's answer.
    #[serde(default)]
    guess: Option<StoredGuess>,
}

impl From<StoredEvent> for Event {
    fn from(stored: StoredEvent) -> Self {
        let old = stored.kind.is_none();
        let mut event = Event {
            id: stored.id,
            event_id: stored.event_id,
            camera_id: stored.camera_id,
            started_at: stored.started_at,
            ended_at: stored.ended_at,
            trigger: stored.trigger,
            kind: stored.kind.unwrap_or_else(|| stored.trigger.default_kind()),
            tags: stored.tags,
            review: stored.review,
            identified_at: stored.identified_at,
            frame: stored.frame,
            crops: stored.crops,
        };
        if old {
            if let Some(guess) = stored.guess {
                event.apply_guess(&guess);
            }
            if let Some(labelling) = stored.label {
                event.apply_label(&labelling.label, labelling.by_user, labelling.at);
            }
        }
        event
    }
}

impl Event {
    /// The pets known to be in this event: the owner's tags, or the ones the
    /// identifier was sure of.
    pub fn pets(&self) -> Vec<String> {
        if self.kind != EventType::Pet {
            return Vec::new();
        }
        self.tags
            .iter()
            .filter(|tag| !matches!(tag.source, TagSource::Identifier { confident: false }))
            .map(|tag| tag.name.clone())
            .collect()
    }

    /// The owner's review as the label it was given with, if reviewed.
    pub fn label(&self) -> Option<Labelling> {
        let review = self.review.as_ref()?;
        let label = if self.kind == EventType::Pet {
            CatLabel::Cats {
                names: self.tags.iter().map(|tag| tag.name.clone()).collect(),
            }
        } else {
            CatLabel::NotACat
        };
        Some(Labelling {
            label,
            by_user: review.by_user,
            at: review.at,
        })
    }

    /// Record the owner's answer, which replaces every earlier tag. Returns
    /// the label it replaced.
    pub fn apply_label(&mut self, label: &CatLabel, by_user: i64, at: DateTime<Utc>) -> Option<Labelling> {
        let previous = self.label();
        match label {
            CatLabel::Cats { names } => self.apply_review(EventType::Pet, names, by_user, at),
            CatLabel::NotACat => self.apply_review(EventType::Movement, &[], by_user, at),
        }
        previous
    }

    /// Record the owner's review: the event is a `kind` showing `names`
    /// (none for plain movement). It replaces every earlier tag.
    pub fn apply_review(&mut self, kind: EventType, names: &[String], by_user: i64, at: DateTime<Utc>) {
        self.kind = kind;
        self.tags = if kind == EventType::Movement {
            Vec::new()
        } else {
            names
                .iter()
                .map(|name| Tag {
                    name: name.clone(),
                    source: TagSource::Owner { user: by_user },
                    at,
                })
                .collect()
        };
        self.review = Some(Review { by_user, at });
    }

    /// Record the identifier's answer. It never overrides the owner's
    /// review; otherwise a confident answer decides the type (a pet, or
    /// plain movement when it is sure there is none) and an unsure one
    /// leaves the trigger's default.
    pub fn apply_guess(&mut self, guess: &StoredGuess) {
        // The person identifier answers for these ([`Self::apply_person_guess`]).
        if self.is_person_detection() {
            return;
        }
        self.identified_at = Some(guess.at);
        // The detector saw a person: the cat identifier has no say in that.
        if self.review.is_some() || self.kind == EventType::Person {
            return;
        }
        self.tags = guess
            .names
            .iter()
            .map(|name| Tag {
                name: name.clone(),
                source: TagSource::Identifier {
                    confident: guess.confident,
                },
                at: guess.at,
            })
            .collect();
        self.kind = match (guess.confident, guess.names.is_empty()) {
            (true, false) => EventType::Pet,
            (true, true) => EventType::Movement,
            (false, _) => self.trigger.default_kind(),
        };
    }
}

impl Event {
    /// Whether the detector opened this event because it saw a person on
    /// the whole frame (as opposed to a cat, or a motion).
    pub fn is_person_detection(&self) -> bool {
        self.trigger == Trigger::Detector && self.event_id.starts_with(PERSON_EVENT_PREFIX)
    }

    /// Record whether the person identifier is sure nobody is there (the
    /// detector mistook something for a person): the event becomes plain
    /// movement until the owner says otherwise, and a person again when the
    /// identifier changes its mind. Only for unreviewed person detections.
    pub fn apply_person_guess(&mut self, nobody: bool, at: DateTime<Utc>) {
        if self.review.is_some() || !self.is_person_detection() {
            return;
        }
        self.identified_at = Some(at);
        self.kind = if nobody { EventType::Movement } else { EventType::Person };
    }
}

/// What the vision loop hands over for a new event.
#[derive(Debug)]
pub struct NewEvent<'a> {
    /// Id within the camera.
    pub event_id: &'a str,
    /// Camera id.
    pub camera_id: &'a str,
    /// When it started.
    pub started_at: DateTime<Utc>,
    /// What fired it.
    pub trigger: Trigger,
    /// Its type when the vision loop already knows it (a person the
    /// detector saw); `None` takes the trigger's default.
    pub kind: Option<EventType>,
    /// Plain frame as JPEG.
    pub frame_jpeg: &'a [u8],
    /// Box, confidence and JPEG crop of each subject.
    pub crops: Vec<(NormBox, f32, &'a [u8])>,
}

/// The archive folder: `BMO_CAT_ID_DIR`, or [`DEFAULT_ROOT`].
pub fn root_from_env() -> PathBuf {
    std::env::var_os(ROOT_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ROOT))
}

/// Handle to the archive folder. Cheap to clone; every call hits the disk.
#[derive(Clone, Debug)]
pub struct CatArchive {
    root: PathBuf,
}

impl CatArchive {
    /// Archive rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Archive at `BMO_CAT_ID_DIR`, or [`DEFAULT_ROOT`].
    pub fn from_env() -> Self {
        Self::new(root_from_env())
    }

    /// Record the owner's review of event `id`: what it is and who is in
    /// it. Returns the updated record.
    pub fn review(
        &self,
        id: &str,
        kind: EventType,
        names: &[String],
        by_user: i64,
        at: DateTime<Utc>,
    ) -> io::Result<Event> {
        let dir = self.sighting_dir(id)?;
        updating(|| {
            let mut event = read_record(&dir)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "sighting expired"))?;
            event.apply_review(kind, names, by_user, at);
            write_record(&dir, &event)?;
            Ok(event)
        })
    }

    fn sightings_dir(&self) -> PathBuf {
        self.root.join("sightings")
    }

    fn telegram_dir(&self) -> PathBuf {
        self.root.join("telegram")
    }

    fn sighting_dir(&self, id: &str) -> io::Result<PathBuf> {
        if !valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid sighting id {id:?}"),
            ));
        }
        Ok(self.sightings_dir().join(id))
    }

    /// Store a new sighting and return its record.
    pub fn save(&self, new: NewEvent<'_>) -> io::Result<Event> {
        let id = format!("{}-{}", new.camera_id, new.event_id);
        let dir = self.sighting_dir(&id)?;
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(FRAME_FILE), new.frame_jpeg)?;
        let mut crops = Vec::with_capacity(new.crops.len());
        for (index, (bbox, confidence, jpeg)) in new.crops.into_iter().enumerate() {
            let file = format!("cat-{index}.jpg");
            fs::write(dir.join(&file), jpeg)?;
            crops.push(CropRecord {
                file,
                bbox,
                confidence,
            });
        }
        let sighting = Event {
            id,
            event_id: new.event_id.to_string(),
            camera_id: new.camera_id.to_string(),
            started_at: new.started_at,
            ended_at: None,
            trigger: new.trigger,
            kind: new.kind.unwrap_or_else(|| new.trigger.default_kind()),
            tags: Vec::new(),
            review: None,
            identified_at: None,
            frame: FRAME_FILE.to_string(),
            crops,
        };
        write_record(&dir, &sighting)?;
        Ok(sighting)
    }

    /// Read a sighting by id; `None` when it doesn't exist (or expired).
    pub fn get(&self, id: &str) -> io::Result<Option<Event>> {
        read_record(&self.sighting_dir(id)?)
    }

    /// The newest `limit` sightings, newest first; unreadable ones are skipped.
    pub fn list(&self, limit: usize) -> io::Result<Vec<Event>> {
        let mut sightings: Vec<Event> = read_dir_or_empty(&self.sightings_dir())?
            .into_iter()
            .filter_map(|entry| read_record(&entry.path()).ok().flatten())
            .collect();
        sightings.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        sightings.truncate(limit);
        Ok(sightings)
    }

    /// Path of a file of a sighting (`frame.jpg`, `cat-<n>.jpg`), if it exists.
    pub fn image_path(&self, id: &str, file: &str) -> Option<PathBuf> {
        let image = file == FRAME_FILE
            || file
                .strip_prefix("cat-")
                .and_then(|rest| rest.strip_suffix(".jpg"))
                .is_some_and(|n| {
                    !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())
                });
        let path = self.sighting_dir(id).ok()?.join(file);
        (image && path.is_file()).then_some(path)
    }

    /// The cached embedding of crop `file` of sighting `id`, if any.
    pub fn embedding(&self, id: &str, file: &str) -> Option<Vec<f32>> {
        let path = self.image_path(id, file)?.with_extension("jpg.emb");
        let bytes = fs::read(path).ok()?;
        if bytes.is_empty() || bytes.len() % 4 != 0 || bytes.len() > MAX_EMBEDDING_BYTES {
            return None;
        }
        Some(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
    }

    /// Cache the embedding of crop `file` of sighting `id`.
    pub fn save_embedding(&self, id: &str, file: &str, embedding: &[f32]) -> io::Result<()> {
        let path = self
            .image_path(id, file)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "crop not found"))?
            .with_extension("jpg.emb");
        let bytes: Vec<u8> = embedding.iter().flat_map(|value| value.to_le_bytes()).collect();
        write_atomically(&path, &bytes)
    }

    /// Remember that Telegram message `message_id` in `chat_id` shows `sighting_id`.
    pub fn link_message(&self, chat_id: i64, message_id: i32, sighting_id: &str) -> io::Result<()> {
        if !valid_id(sighting_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid sighting id",
            ));
        }
        let dir = self.telegram_dir();
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(message_key(chat_id, message_id)), sighting_id)
    }

    /// The sighting a Telegram message shows, if BMO sent it as an alert.
    pub fn sighting_for_message(
        &self,
        chat_id: i64,
        message_id: i32,
    ) -> io::Result<Option<Event>> {
        let path = self.telegram_dir().join(message_key(chat_id, message_id));
        let id = match fs::read_to_string(&path) {
            Ok(id) => id,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let id = id.trim();
        if !valid_id(id) {
            return Ok(None);
        }
        self.get(id)
    }

    /// Label a sighting, replacing any earlier label. Returns the updated
    /// record and the label it replaced.
    pub fn label(
        &self,
        id: &str,
        label: CatLabel,
        by_user: i64,
        at: DateTime<Utc>,
    ) -> io::Result<(Event, Option<Labelling>)> {
        let dir = self.sighting_dir(id)?;
        updating(|| {
            let mut sighting = read_record(&dir)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "sighting expired"))?;
            let previous = sighting.apply_label(&label, by_user, at);
            write_record(&dir, &sighting)?;
            Ok((sighting, previous))
        })
    }

    /// Record when the cat of sighting `id` left. A missing sighting (the
    /// event started before the archive existed) is not an error.
    pub fn set_ended(&self, id: &str, at: DateTime<Utc>) -> io::Result<()> {
        let dir = self.sighting_dir(id)?;
        updating(|| {
            let Some(mut sighting) = read_record(&dir)? else { return Ok(()) };
            sighting.ended_at = Some(at);
            write_record(&dir, &sighting)
        })
    }

    /// Delete event `id` and its images. A missing one is not an error.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        match fs::remove_dir_all(self.sighting_dir(id)?) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Store the person identifier's answer for event `id`
    /// ([`Event::apply_person_guess`]).
    pub fn set_person_guess(&self, id: &str, nobody: bool, at: DateTime<Utc>) -> io::Result<()> {
        let dir = self.sighting_dir(id)?;
        updating(|| {
            let Some(mut event) = read_record(&dir)? else { return Ok(()) };
            event.apply_person_guess(nobody, at);
            write_record(&dir, &event)
        })
    }

    /// Store the identifier's answer for sighting `id`.
    pub fn set_guess(&self, id: &str, guess: StoredGuess) -> io::Result<()> {
        let dir = self.sighting_dir(id)?;
        updating(|| {
            let Some(mut sighting) = read_record(&dir)? else { return Ok(()) };
            sighting.apply_guess(&guess);
            write_record(&dir, &sighting)
        })
    }

    /// Delete unlabelled sightings older than [`UNLABELLED_RETENTION_DAYS`]
    /// and message links whose sighting is gone. Returns how many sightings
    /// were deleted. Another process pruning at the same time is harmless.
    pub fn prune(&self, now: DateTime<Utc>) -> io::Result<usize> {
        let cutoff = now - Duration::days(UNLABELLED_RETENTION_DAYS);
        let mut removed = 0;
        for entry in read_dir_or_empty(&self.sightings_dir())? {
            let dir = entry.path();
            let expired = match read_record(&dir) {
                Ok(Some(sighting)) => sighting.review.is_none() && sighting.started_at < cutoff,
                // Half-written or unreadable: judge by the folder's age.
                Ok(None) | Err(_) => modified_before(&dir, cutoff),
            };
            if expired {
                match fs::remove_dir_all(&dir) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        for entry in read_dir_or_empty(&self.telegram_dir())? {
            let path = entry.path();
            let alive = fs::read_to_string(&path)
                .ok()
                .map(|id| id.trim().to_string())
                .filter(|id| valid_id(id))
                .is_some_and(|id| self.sightings_dir().join(id).is_dir());
            if !alive {
                if let Err(error) = fs::remove_file(&path) {
                    if error.kind() != io::ErrorKind::NotFound {
                        return Err(error);
                    }
                }
            }
        }
        Ok(removed)
    }
}

fn message_key(chat_id: i64, message_id: i32) -> String {
    format!("{chat_id}_{message_id}")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn read_dir_or_empty(dir: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(entries) => entries.collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn modified_before(path: &Path, cutoff: DateTime<Utc>) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| DateTime::<Utc>::from(modified) < cutoff)
}

fn read_record(dir: &Path) -> io::Result<Option<Event>> {
    let path = dir.join(RECORD_FILE);
    match fs::metadata(&path) {
        Ok(metadata) if metadata.len() > MAX_RECORD_BYTES => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "sighting record too large",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let bytes = fs::read(&path)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Held while a record is read, changed and written back, so two writers
/// (the vision loop, the identifiers, the owner's review) never lose each
/// other's changes. Every writer lives in this process.
static RECORD_LOCK: Mutex<()> = Mutex::new(());

/// Run a read-modify-write of a record under [`RECORD_LOCK`].
fn updating<T>(change: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let _guard = RECORD_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    change()
}

fn write_record(dir: &Path, sighting: &Event) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(sighting)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    write_atomically(&dir.join(RECORD_FILE), &bytes)
}

/// Write `bytes` to a temporary file of its own next to `path`, then rename
/// it into place, so a reader never sees half a file.
fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let temporary = path.with_file_name(name);
    let written = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        if let Err(error) = fs::remove_file(&temporary) {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, path = %temporary.display(), "could not remove a temporary file");
            }
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive() -> (CatArchive, PathBuf) {
        let root = std::env::temp_dir().join(format!("bmo-cat-id-{}", uuid::Uuid::new_v4()));
        (CatArchive::new(&root), root)
    }

    fn new_sighting(event_id: &str, taken_at: DateTime<Utc>) -> NewEvent<'_> {
        let bbox = NormBox {
            x_min: 0.1,
            y_min: 0.2,
            x_max: 0.3,
            y_max: 0.4,
        };
        NewEvent {
            event_id,
            camera_id: "main",
            started_at: taken_at,
            trigger: Trigger::Detector,
            kind: None,
            frame_jpeg: b"frame",
            crops: vec![(bbox, 0.8, b"crop".as_slice())],
        }
    }

    #[test]
    fn a_person_event_keeps_its_type_whatever_the_identifier_says() {
        let (archive, root) = archive();
        let now = Utc::now();
        let mut new = new_sighting("motion-1", now);
        new.trigger = Trigger::Motion;
        new.kind = Some(EventType::Person);
        let mut saved = archive.save(new).expect("save");
        assert_eq!(saved.kind, EventType::Person);
        saved.apply_guess(&StoredGuess { names: vec!["Luna".into()], confident: true, at: now });
        assert_eq!(saved.kind, EventType::Person);
        assert!(saved.tags.is_empty() && saved.identified_at.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn saves_links_and_labels_a_sighting() {
        let (archive, root) = archive();
        let now = Utc::now();
        let saved = archive.save(new_sighting("cat-1", now)).expect("save");
        assert_eq!(saved.id, "main-cat-1");
        assert_eq!(
            fs::read(root.join("sightings/main-cat-1/cat-0.jpg")).expect("crop"),
            b"crop"
        );

        archive.link_message(-1001, 42, &saved.id).expect("link");
        assert_eq!(
            archive.sighting_for_message(-1001, 42).expect("lookup"),
            Some(saved.clone())
        );
        assert_eq!(
            archive.sighting_for_message(-1001, 43).expect("lookup"),
            None
        );

        let luna = CatLabel::Cats {
            names: vec!["Luna".into()],
        };
        let (labelled, previous) = archive
            .label(&saved.id, luna.clone(), 7, now)
            .expect("label");
        assert_eq!(previous, None);
        assert_eq!(labelled.label().map(|l| l.label), Some(luna.clone()));
        let (_, previous) = archive
            .label(&saved.id, CatLabel::NotACat, 7, now)
            .expect("relabel");
        assert_eq!(previous.map(|l| l.label), Some(luna));
        assert_eq!(
            archive
                .get(&saved.id)
                .expect("get")
                .and_then(|s| s.label())
                .map(|l| l.label),
            Some(CatLabel::NotACat)
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn reads_the_records_written_before_events_had_types() {
        let read = |json: &str| serde_json::from_str::<Event>(json).expect("old record");
        let base = r#""id":"cam2-cat-1","event_id":"cat-1","camera_id":"cam2",
            "taken_at":"2026-11-30T23:17:04Z","frame":"frame.jpg","crops":[]"#;
        let plain = read(&format!("{{{base},\"label\":null}}"));
        assert_eq!((plain.trigger, plain.kind), (Trigger::Detector, EventType::Pet));
        assert!(plain.tags.is_empty() && plain.review.is_none() && plain.pets().is_empty());

        let guessed = read(&format!(
            r#"{{{base},"guess":{{"names":["Oreo"],"confident":true,"at":"2026-11-30T23:17:05Z"}}}}"#
        ));
        assert_eq!(guessed.pets(), ["Oreo"]);
        assert!(guessed.identified_at.is_some() && guessed.label().is_none());

        let unsure = read(&format!(
            r#"{{{base},"guess":{{"names":["Oreo"],"confident":false,"at":"2026-11-30T23:17:05Z"}}}}"#
        ));
        assert_eq!(unsure.kind, EventType::Pet);
        assert!(unsure.pets().is_empty());

        let not_a_cat = read(&format!(
            r#"{{{base},"guess":{{"names":[],"confident":true,"at":"2026-11-30T23:17:05Z"}}}}"#
        ));
        assert_eq!(not_a_cat.kind, EventType::Movement);

        let labelled = read(&format!(
            r#"{{{base},"guess":{{"names":["Oreo"],"confident":true,"at":"2026-11-30T23:17:05Z"}},
            "label":{{"label":{{"kind":"cats","names":["Rina"]}},"by_user":7,"at":"2026-12-01T21:18:21Z"}}}}"#
        ));
        assert_eq!(labelled.pets(), ["Rina"]);
        assert_eq!(
            labelled.label().map(|l| (l.label, l.by_user)),
            Some((CatLabel::Cats { names: vec!["Rina".into()] }, 7))
        );
        // What is written now reads back the same.
        let json = serde_json::to_string(&labelled).expect("json");
        assert_eq!(read(&json), labelled);

        let rejected = read(&format!(
            r#"{{{base},"label":{{"label":{{"kind":"not_a_cat"}},"by_user":0,"at":"2026-12-01T21:18:21Z"}}}}"#
        ));
        assert_eq!(rejected.kind, EventType::Movement);
        assert_eq!(rejected.label().map(|l| l.label), Some(CatLabel::NotACat));
    }

    #[test]
    fn a_motion_event_is_a_pet_only_once_somebody_says_so() {
        let (archive, root) = archive();
        let now = Utc::now();
        let mut new = new_sighting("motion-1", now);
        new.trigger = Trigger::Motion;
        let saved = archive.save(new).expect("save");
        assert_eq!((saved.trigger, saved.kind), (Trigger::Motion, EventType::Movement));

        let guess = |names: &[&str], confident| StoredGuess {
            names: names.iter().map(|n| n.to_string()).collect(),
            confident,
            at: now,
        };
        let get = || archive.get(&saved.id).expect("get").expect("event");
        archive.set_guess(&saved.id, guess(&["Rina"], false)).expect("guess");
        assert_eq!(get().kind, EventType::Movement);
        archive.set_guess(&saved.id, guess(&["Rina"], true)).expect("guess");
        assert_eq!((get().kind, get().pets()), (EventType::Pet, vec!["Rina".to_string()]));
        archive.set_guess(&saved.id, guess(&[], true)).expect("guess");
        assert_eq!(get().kind, EventType::Movement);

        // A person, named or not, is not a pet and reads as «not a cat».
        let ana = ["Ana".to_string()];
        let person = archive.review(&saved.id, EventType::Person, &ana, 0, now).expect("review");
        assert_eq!((person.kind, person.pets().len(), person.tags.len()), (EventType::Person, 0, 1));
        assert_eq!(person.label().map(|l| l.label), Some(CatLabel::NotACat));
        let nothing = archive.review(&saved.id, EventType::Movement, &ana, 0, now).expect("review");
        assert!(nothing.tags.is_empty() && nothing.review.is_some());

        // The owner's word is final: later guesses don't change it.
        let oreo = CatLabel::Cats { names: vec!["Oreo".into()] };
        archive.label(&saved.id, oreo, 0, now).expect("label");
        archive.set_guess(&saved.id, guess(&["Rina"], true)).expect("guess");
        assert_eq!((get().kind, get().pets()), (EventType::Pet, vec!["Oreo".to_string()]));
        assert_eq!(get().trigger, Trigger::Motion);

        archive.remove(&saved.id).expect("remove");
        assert_eq!(archive.get(&saved.id).expect("get"), None);
        archive.remove(&saved.id).expect("removing twice is fine");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn prune_keeps_labelled_and_recent_sightings() {
        let (archive, root) = archive();
        let now = Utc::now();
        let old = now - Duration::days(UNLABELLED_RETENTION_DAYS + 1);
        let stale = archive.save(new_sighting("cat-old", old)).expect("old");
        let kept = archive
            .save(new_sighting("cat-old-labelled", old))
            .expect("labelled");
        archive
            .label(&kept.id, CatLabel::NotACat, 1, now)
            .expect("label");
        let recent = archive.save(new_sighting("cat-new", now)).expect("new");
        archive.link_message(1, 1, &stale.id).expect("link");
        archive.link_message(1, 2, &recent.id).expect("link");

        assert_eq!(archive.prune(now).expect("prune"), 1);
        assert_eq!(archive.get(&stale.id).expect("get"), None);
        assert!(archive.get(&kept.id).expect("get").is_some());
        assert!(archive.get(&recent.id).expect("get").is_some());
        assert!(!root.join("telegram/1_1").exists());
        assert!(root.join("telegram/1_2").exists());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn lists_newest_first_and_serves_only_its_images() {
        let (archive, root) = archive();
        let now = Utc::now();
        archive
            .save(new_sighting("cat-1", now - Duration::minutes(5)))
            .expect("old");
        archive.save(new_sighting("cat-2", now)).expect("new");
        let ids: Vec<String> = archive
            .list(10)
            .expect("list")
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, ["main-cat-2", "main-cat-1"]);
        assert_eq!(archive.list(1).expect("list").len(), 1);
        assert!(archive.image_path("main-cat-2", "cat-0.jpg").is_some());
        assert!(archive.image_path("main-cat-2", "frame.jpg").is_some());
        assert!(archive.image_path("main-cat-2", "sighting.json").is_none());
        assert!(archive.image_path("main-cat-2", "cat-9.jpg").is_none());
        assert!(archive.image_path("../x", "frame.jpg").is_none());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn caches_embeddings_beside_the_crop() {
        let (archive, root) = archive();
        let saved = archive.save(new_sighting("cat-1", Utc::now())).expect("save");
        assert_eq!(archive.embedding(&saved.id, "cat-0.jpg"), None);
        archive.save_embedding(&saved.id, "cat-0.jpg", &[0.5, -1.0, 2.0]).expect("save emb");
        assert_eq!(archive.embedding(&saved.id, "cat-0.jpg"), Some(vec![0.5, -1.0, 2.0]));
        assert!(root.join("sightings/main-cat-1/cat-0.jpg.emb").is_file());
        assert!(archive.save_embedding(&saved.id, "cat-5.jpg", &[1.0]).is_err());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn rejects_ids_that_could_escape_the_folder() {
        let (archive, root) = archive();
        assert!(archive.get("../etc").is_err());
        assert!(archive.link_message(1, 1, "a/b").is_err());
        fs::create_dir_all(root.join("telegram")).expect("dir");
        fs::write(root.join("telegram/1_1"), "../../x").expect("write");
        assert_eq!(archive.sighting_for_message(1, 1).expect("lookup"), None);
        fs::remove_dir_all(root).ok();
    }
}
