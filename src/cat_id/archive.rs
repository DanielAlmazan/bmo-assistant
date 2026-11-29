//! On-disk archive of cat sightings and their labels.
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

/// One archived cat-presence event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sighting {
    /// Folder name: `<camera_id>-<event_id>`.
    pub id: String,
    /// The matching [`crate::recording::CatEvent`] id on the timeline.
    pub event_id: String,
    /// Camera that saw it.
    pub camera_id: String,
    /// When the presence gate fired.
    pub taken_at: DateTime<Utc>,
    /// Plain frame file inside the folder.
    pub frame: String,
    /// One entry per detected cat.
    pub crops: Vec<CropRecord>,
    /// The owner's answer, once given.
    #[serde(default)]
    pub label: Option<Labelling>,
    /// When the presence gate saw the cat leave, once it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    /// What the identifier thought, the last time it was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guess: Option<StoredGuess>,
}

/// The identifier's answer for a sighting, kept for the litter-box log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredGuess {
    /// The cats it saw (one per crop it was sure of); empty: not a cat.
    pub names: Vec<String>,
    /// Whether it was sure of every crop.
    pub confident: bool,
    /// When it was asked.
    pub at: DateTime<Utc>,
}

impl Sighting {
    /// The cats in this sighting: the owner's label, else the identifier's
    /// confident guess. `None`: unknown; `Some([])`: not a cat.
    pub fn cats(&self) -> Option<Vec<String>> {
        match self.label.as_ref().map(|labelling| &labelling.label) {
            Some(CatLabel::Cats { names }) => Some(names.clone()),
            Some(CatLabel::NotACat) => Some(Vec::new()),
            None => self.guess.as_ref().filter(|guess| guess.confident).map(|guess| guess.names.clone()),
        }
    }
}

/// What the vision loop hands over for a new sighting.
#[derive(Debug)]
pub struct NewSighting<'a> {
    /// Timeline event id.
    pub event_id: &'a str,
    /// Camera id.
    pub camera_id: &'a str,
    /// When the presence gate fired.
    pub taken_at: DateTime<Utc>,
    /// Plain frame as JPEG.
    pub frame_jpeg: &'a [u8],
    /// Box, confidence and JPEG crop of each cat.
    pub crops: Vec<(NormBox, f32, &'a [u8])>,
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
        Self::new(
            std::env::var_os(ROOT_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(DEFAULT_ROOT)),
        )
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
    pub fn save(&self, new: NewSighting<'_>) -> io::Result<Sighting> {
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
        let sighting = Sighting {
            id,
            event_id: new.event_id.to_string(),
            camera_id: new.camera_id.to_string(),
            taken_at: new.taken_at,
            frame: FRAME_FILE.to_string(),
            crops,
            label: None,
            ended_at: None,
            guess: None,
        };
        write_record(&dir, &sighting)?;
        Ok(sighting)
    }

    /// Read a sighting by id; `None` when it doesn't exist (or expired).
    pub fn get(&self, id: &str) -> io::Result<Option<Sighting>> {
        read_record(&self.sighting_dir(id)?)
    }

    /// The newest `limit` sightings, newest first; unreadable ones are skipped.
    pub fn list(&self, limit: usize) -> io::Result<Vec<Sighting>> {
        let mut sightings: Vec<Sighting> = read_dir_or_empty(&self.sightings_dir())?
            .into_iter()
            .filter_map(|entry| read_record(&entry.path()).ok().flatten())
            .collect();
        sightings.sort_by(|a, b| b.taken_at.cmp(&a.taken_at));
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
        fs::write(path, bytes)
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
    ) -> io::Result<Option<Sighting>> {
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
    ) -> io::Result<(Sighting, Option<Labelling>)> {
        let dir = self.sighting_dir(id)?;
        let mut sighting = read_record(&dir)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "sighting expired"))?;
        let previous = sighting.label.replace(Labelling { label, by_user, at });
        write_record(&dir, &sighting)?;
        Ok((sighting, previous))
    }

    /// Record when the cat of sighting `id` left. A missing sighting (the
    /// event started before the archive existed) is not an error.
    pub fn set_ended(&self, id: &str, at: DateTime<Utc>) -> io::Result<()> {
        let dir = self.sighting_dir(id)?;
        let Some(mut sighting) = read_record(&dir)? else { return Ok(()) };
        sighting.ended_at = Some(at);
        write_record(&dir, &sighting)
    }

    /// Store the identifier's answer for sighting `id`.
    pub fn set_guess(&self, id: &str, guess: StoredGuess) -> io::Result<()> {
        let dir = self.sighting_dir(id)?;
        let Some(mut sighting) = read_record(&dir)? else { return Ok(()) };
        sighting.guess = Some(guess);
        write_record(&dir, &sighting)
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
                Ok(Some(sighting)) => sighting.label.is_none() && sighting.taken_at < cutoff,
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

fn read_record(dir: &Path) -> io::Result<Option<Sighting>> {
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

fn write_record(dir: &Path, sighting: &Sighting) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(sighting)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let temporary = dir.join(format!("{RECORD_FILE}.tmp"));
    fs::write(&temporary, bytes)?;
    fs::rename(temporary, dir.join(RECORD_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive() -> (CatArchive, PathBuf) {
        let root = std::env::temp_dir().join(format!("bmo-cat-id-{}", uuid::Uuid::new_v4()));
        (CatArchive::new(&root), root)
    }

    fn new_sighting(event_id: &str, taken_at: DateTime<Utc>) -> NewSighting<'_> {
        let bbox = NormBox {
            x_min: 0.1,
            y_min: 0.2,
            x_max: 0.3,
            y_max: 0.4,
        };
        NewSighting {
            event_id,
            camera_id: "main",
            taken_at,
            frame_jpeg: b"frame",
            crops: vec![(bbox, 0.8, b"crop".as_slice())],
        }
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
        assert_eq!(labelled.label.as_ref().map(|l| &l.label), Some(&luna));
        let (_, previous) = archive
            .label(&saved.id, CatLabel::NotACat, 7, now)
            .expect("relabel");
        assert_eq!(previous.map(|l| l.label), Some(luna));
        assert_eq!(
            archive
                .get(&saved.id)
                .expect("get")
                .and_then(|s| s.label)
                .map(|l| l.label),
            Some(CatLabel::NotACat)
        );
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
