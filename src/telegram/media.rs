//! Persistent, short-lived media files used while handling Telegram messages.
//!
//! Telegram voice messages must survive long enough for `ffmpeg`, Whisper, or
//! the Telegram upload to consume them, but they must not depend on `/tmp`.

use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use uuid::Uuid;

const CACHE_DIR: &str = "data/cache/telegram";
const STALE_FILE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_STALE_FILES_PER_PASS: usize = 256;

/// The persistent cache directory for transient Telegram media.
pub(crate) fn cache_dir() -> &'static Path {
    Path::new(CACHE_DIR)
}

/// A pair of unique media paths that are removed when no longer needed.
#[derive(Debug)]
pub(crate) struct TelegramMediaFiles {
    ogg_path: PathBuf,
    wav_path: PathBuf,
}

impl TelegramMediaFiles {
    /// Reserve paths for one inbound or outbound Telegram media operation.
    pub(crate) async fn new(direction: &str, chat_id: i64, message_id: i32) -> io::Result<Self> {
        let directory = cache_dir();
        tokio::fs::create_dir_all(directory).await?;
        prune_stale_files(directory).await;

        let stem = format!(
            "tg-{direction}-{chat_id}-{message_id}-{}",
            Uuid::new_v4().simple()
        );
        Ok(Self {
            ogg_path: directory.join(format!("{stem}.ogg")),
            wav_path: directory.join(format!("{stem}.wav")),
        })
    }

    /// Path for the Ogg/Opus form used by Telegram.
    pub(crate) fn ogg_path(&self) -> &Path {
        &self.ogg_path
    }

    /// Path for the 16 kHz WAV form used by Whisper and TTS.
    pub(crate) fn wav_path(&self) -> &Path {
        &self.wav_path
    }
}

impl Drop for TelegramMediaFiles {
    fn drop(&mut self) {
        for path in [&self.ogg_path, &self.wav_path] {
            if let Err(error) = std::fs::remove_file(path)
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(%error, path = %path.display(), "failed to remove Telegram media cache file");
            }
        }
    }
}

async fn prune_stale_files(directory: &Path) {
    let mut entries = match tokio::fs::read_dir(directory).await {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, path = %directory.display(), "failed to inspect Telegram media cache");
            return;
        }
    };

    for _ in 0..MAX_STALE_FILES_PER_PASS {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, path = %directory.display(), "failed while scanning Telegram media cache");
                return;
            }
        };
        let path = entry.path();
        let name_matches = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("tg-"));
        if !name_matches {
            continue;
        }

        let metadata = match entry.metadata().await {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => continue,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "failed to inspect Telegram media cache file");
                continue;
            }
        };
        let is_stale = metadata
            .modified()
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= STALE_FILE_MAX_AGE);
        if is_stale && let Err(error) = tokio::fs::remove_file(&path).await {
            tracing::warn!(%error, path = %path.display(), "failed to prune stale Telegram media cache file");
        }
    }

    tracing::warn!(
        path = %directory.display(),
        limit = MAX_STALE_FILES_PER_PASS,
        "Telegram media cache scan reached its safety limit"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn media_paths_are_unique_and_persistent() {
        let first = TelegramMediaFiles::new("incoming", -42, 9)
            .await
            .expect("cache directory should be creatable");
        let second = TelegramMediaFiles::new("incoming", -42, 9)
            .await
            .expect("cache directory should be creatable");

        assert_eq!(first.ogg_path().parent(), Some(cache_dir()));
        assert_eq!(first.wav_path().parent(), Some(cache_dir()));
        assert_ne!(first.ogg_path(), second.ogg_path());
        assert_eq!(
            first
                .ogg_path()
                .extension()
                .and_then(|value| value.to_str()),
            Some("ogg")
        );
        assert_eq!(
            first
                .wav_path()
                .extension()
                .and_then(|value| value.to_str()),
            Some("wav")
        );
    }
}
