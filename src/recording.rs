//! Persistent recording catalogue used by the review and export APIs.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use chrono::{DateTime, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// Default lifetime shared by recording blocks and their timeline events.
pub const DEFAULT_RETENTION_HOURS: i64 = 72;
const MAX_RETENTION_HOURS: i64 = 24 * 31;
const MAX_CATALOGUE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RETAINED_CAT_EVENTS: usize = 100_000;
const MAX_EVENT_ID_BYTES: usize = 128;
const MAX_RETAINED_RECORDING_BLOCKS: usize = 1_000;

fn catalogue_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// One finalized hourly recording block.
#[derive(Debug, Clone, Serialize)]
pub struct RecordingBlock {
    /// Start time parsed from the date directory and filename when possible.
    pub started_at: DateTime<Utc>,
    /// Relative path under the recording root.
    pub path: String,
    /// File size in bytes.
    pub size_bytes: u64,
}

/// One cat-presence interval recorded for the review timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatEvent {
    /// Stable event identifier based on its UTC start instant.
    pub id: String,
    /// When the presence gate confirmed the cat.
    pub started_at: DateTime<Utc>,
    /// When the gate confirmed that the cat had left, if known.
    pub ended_at: Option<DateTime<Utc>>,
    /// Confidence on the triggering frame.
    pub confidence: f32,
}

/// Load persisted cat events, treating a missing catalogue as an empty one.
pub fn list_cat_events(root: &Path) -> std::io::Result<Vec<CatEvent>> {
    let _guard = catalogue_lock()
        .lock()
        .map_err(|_| std::io::Error::other("cat event catalogue lock poisoned"))?;
    read_cat_events(root)
}

fn read_cat_events(root: &Path) -> std::io::Result<Vec<CatEvent>> {
    let path = root.join("cat-events.json");
    match fs::metadata(&path) {
        Ok(metadata) if metadata.len() > MAX_CATALOGUE_BYTES => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "cat event catalogue exceeds the 32 MiB safety limit",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    }
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Load, expire, and order cat events using the video archive retention window.
///
/// Expired entries are removed from the persistent catalogue so event metadata
/// cannot outlive the video blocks it refers to.
pub fn list_retained_cat_events(
    root: &Path,
    now: DateTime<Utc>,
    retention_hours: i64,
) -> std::io::Result<Vec<CatEvent>> {
    let _guard = catalogue_lock()
        .lock()
        .map_err(|_| std::io::Error::other("cat event catalogue lock poisoned"))?;
    let mut events = read_cat_events(root)?;
    let original_len = events.len();
    retain_and_sort_cat_events(&mut events, now, retention_hours);
    if events.len() != original_len {
        write_cat_events(root, &events)?;
    }
    Ok(events)
}

/// Return the video/event retention window configured for this process.
pub fn retention_hours() -> i64 {
    match std::env::var("BMO_RECORDING_RETENTION_HOURS") {
        Ok(value) => match parse_retention_hours(&value) {
            Some(hours) => hours,
            None => {
                tracing::warn!(
                    value,
                    default_hours = DEFAULT_RETENTION_HOURS,
                    "invalid BMO_RECORDING_RETENTION_HOURS; using default"
                );
                DEFAULT_RETENTION_HOURS
            }
        },
        Err(std::env::VarError::NotPresent) => DEFAULT_RETENTION_HOURS,
        Err(error) => {
            tracing::warn!(%error, "invalid BMO_RECORDING_RETENTION_HOURS; using default");
            DEFAULT_RETENTION_HOURS
        }
    }
}

fn parse_retention_hours(value: &str) -> Option<i64> {
    value
        .parse::<i64>()
        .ok()
        .filter(|hours| (1..=MAX_RETENTION_HOURS).contains(hours))
}

/// Remove expired events and order the remaining catalogue newest-first.
pub fn retain_and_sort_cat_events(
    events: &mut Vec<CatEvent>,
    now: DateTime<Utc>,
    retention_hours: i64,
) {
    let safe_hours = retention_hours.clamp(1, MAX_RETENTION_HOURS);
    let cutoff = now - chrono::Duration::hours(safe_hours);
    events.retain(|event| event.started_at >= cutoff);
    events.sort_by(|left, right| right.started_at.cmp(&left.started_at));
    events.truncate(MAX_RETAINED_CAT_EVENTS);
}

/// Atomically replace the cat-event catalogue in the persistent data directory.
pub fn save_cat_events(root: &Path, events: &[CatEvent]) -> std::io::Result<()> {
    let _guard = catalogue_lock()
        .lock()
        .map_err(|_| std::io::Error::other("cat event catalogue lock poisoned"))?;
    write_cat_events(root, events)
}

fn write_cat_events(root: &Path, events: &[CatEvent]) -> std::io::Result<()> {
    if events.len() > MAX_RETAINED_CAT_EVENTS
        || events
            .iter()
            .any(|event| event.id.len() > MAX_EVENT_ID_BYTES)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cat event catalogue exceeds its safety limits",
        ));
    }
    fs::create_dir_all(root)?;
    let path = root.join("cat-events.json");
    let temporary = root.join("cat-events.json.tmp");
    let bytes = serde_json::to_vec(events)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    if bytes.len() as u64 > MAX_CATALOGUE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cat event catalogue exceeds the 32 MiB safety limit",
        ));
    }
    fs::write(&temporary, bytes)?;
    fs::rename(temporary, path)
}

/// Return the file used for cat-event metadata.
pub fn event_root() -> PathBuf {
    std::env::var_os("BMO_RECORDING_EVENT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data/recordings"))
}

/// Read finalized MP4 blocks ordered from newest to oldest.
pub fn list_blocks(root: &Path) -> std::io::Result<Vec<RecordingBlock>> {
    let mut blocks = Vec::new();
    if !root.exists() {
        return Ok(blocks);
    }
    let cutoff = Utc::now() - chrono::Duration::hours(retention_hours());
    let oldest_date = cutoff.with_timezone(&Local).date_naive();
    for date_entry in fs::read_dir(root)? {
        let date_entry = date_entry?;
        if !date_entry.file_type()?.is_dir() {
            continue;
        }
        let Ok(date) =
            NaiveDate::parse_from_str(&date_entry.file_name().to_string_lossy(), "%Y-%m-%d")
        else {
            continue;
        };
        if date < oldest_date {
            continue;
        }
        visit_recording_date(root, &date_entry.path(), cutoff, &mut blocks)?;
    }
    blocks.sort_by(|left, right| right.started_at.cmp(&left.started_at));
    Ok(blocks)
}

fn visit_recording_date(
    root: &Path,
    directory: &Path,
    cutoff: DateTime<Utc>,
    blocks: &mut Vec<RecordingBlock>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = entry.metadata()?;
        if metadata.is_file()
            && path.extension().and_then(|extension| extension.to_str()) == Some("mp4")
        {
            let modified = metadata.modified()?;
            let modified_at: DateTime<Utc> = modified.into();
            // ffmpeg writes the MP4 index only when a segment is finalized.
            // Do not expose the currently written hour as a broken download.
            if Utc::now().signed_duration_since(modified_at).num_seconds() < 15 {
                continue;
            }
            let relative = path.strip_prefix(root).unwrap_or(&path);
            let started_at = recording_start(relative).unwrap_or(modified_at);
            if started_at < cutoff {
                continue;
            }
            if blocks.len() >= MAX_RETAINED_RECORDING_BLOCKS {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "recording catalogue exceeds its safety limit",
                ));
            }
            blocks.push(RecordingBlock {
                started_at,
                path: relative.to_string_lossy().into_owned(),
                size_bytes: metadata.len(),
            });
        }
    }
    Ok(())
}

fn recording_start(relative: &Path) -> Option<DateTime<Utc>> {
    let date = relative.components().next()?.as_os_str().to_str()?;
    let filename = relative.file_stem()?.to_str()?;
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let time = NaiveTime::parse_from_str(filename, "%H-%M-%S").ok()?;
    Local
        .from_local_datetime(&date.and_time(time))
        .single()
        .map(|timestamp| timestamp.with_timezone(&Utc))
}

/// Returns the configured persistent archive root.
pub fn archive_root() -> PathBuf {
    std::env::var_os("BMO_RECORDINGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data/recordings"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_root_defaults_to_persistent_data_directory() {
        assert_eq!(archive_root(), PathBuf::from("data/recordings"));
    }

    #[test]
    fn recording_start_uses_the_archive_date_and_filename() {
        let parsed = recording_start(Path::new("2026-07-21/13-45-00.mp4"));
        assert_eq!(
            parsed,
            Local
                .with_ymd_and_hms(2026, 7, 21, 13, 45, 0)
                .single()
                .map(|timestamp| timestamp.with_timezone(&Utc))
        );
    }

    #[test]
    fn cat_events_are_expired_and_sorted_newest_first() {
        let now = Utc
            .with_ymd_and_hms(2026, 8, 6, 12, 0, 0)
            .single()
            .expect("valid time");
        let event = |id: &str, hours_ago: i64| CatEvent {
            id: id.to_string(),
            started_at: now - chrono::Duration::hours(hours_ago),
            ended_at: None,
            confidence: 0.8,
        };
        let mut events = vec![event("middle", 2), event("expired", 73), event("newest", 1)];

        retain_and_sort_cat_events(&mut events, now, 72);

        assert_eq!(
            events
                .iter()
                .map(|event| event.id.as_str())
                .collect::<Vec<_>>(),
            vec!["newest", "middle"]
        );
    }

    #[test]
    fn retention_parser_rejects_zero_negative_and_extreme_values() {
        assert_eq!(parse_retention_hours("72"), Some(72));
        assert_eq!(parse_retention_hours("0"), None);
        assert_eq!(parse_retention_hours("-1"), None);
        assert_eq!(parse_retention_hours("745"), None);
        assert_eq!(parse_retention_hours("not-a-number"), None);
    }

    #[test]
    fn event_at_the_retention_boundary_is_kept() {
        let now = Utc
            .with_ymd_and_hms(2026, 8, 6, 12, 0, 0)
            .single()
            .expect("valid time");
        let mut events = vec![CatEvent {
            id: "boundary".to_string(),
            started_at: now - chrono::Duration::hours(72),
            ended_at: None,
            confidence: 0.8,
        }];

        retain_and_sort_cat_events(&mut events, now, 72);

        assert_eq!(events.len(), 1);
    }
}
