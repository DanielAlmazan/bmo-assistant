//! On-disk cache of synthesized phrases, keyed by voice and text.
//!
//! Many replies repeat word for word ("He encendido la entrada.", the
//! greetings, a routine's reply), so their WAV is kept under
//! `data/cache/tts/phrases/<voice>/<hash>.wav` and served without asking
//! the sidecar. The lip-sync timeline is rebuilt from the cached WAV, which
//! takes microseconds, so it never goes stale.
//!
//! The voice is part of the key on purpose: today it is Piper's
//! `es_MX-ald-medium`, later a trained BMO voice. When the sidecar reports
//! a different voice id, the cache switches to that voice's folder and
//! removes the others; the phrases are regenerated as they are used (and by
//! [`super::prewarm`]). Nothing ever has to be re-recorded by hand.
//!
//! Size is bounded: the least recently used phrases are removed once the
//! folder passes the configured limit, so one-off LLM sentences do not
//! pile up.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One cached phrase.
#[derive(Clone, Copy, Debug)]
struct Entry {
    bytes: u64,
    used: SystemTime,
}

/// What is on disk for the current voice.
#[derive(Debug, Default)]
struct Index {
    voice: Option<String>,
    entries: HashMap<String, Entry>,
    total: u64,
}

/// The phrase cache. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct PhraseCache {
    root: PathBuf,
    max_bytes: u64,
    index: std::sync::Mutex<Index>,
}

/// Stable cache key for `text`: case and runs of whitespace do not change
/// the audio, so they do not change the key; punctuation does ("¡Hola!"
/// is said differently from "hola").
pub fn phrase_key(text: &str) -> String {
    let canonical = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    // FNV-1a, 64 bit. Not cryptographic; collisions among a few thousand
    // phrases are vanishingly unlikely (~1e-11).
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Folder-safe form of a voice id.
pub fn voice_dir_name(voice: &str) -> String {
    let name: String = voice
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    if name.is_empty() || name.chars().all(|c| c == '.') {
        "voz".to_string()
    } else {
        name
    }
}

/// Whether `bytes` looks like a WAV file (so an error page is never cached).
pub fn looks_like_wav(bytes: &[u8]) -> bool {
    bytes.len() > 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

impl PhraseCache {
    /// Cache rooted at `root` (one sub-folder per voice), holding at most
    /// `max_bytes` of audio.
    pub fn new(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes,
            index: std::sync::Mutex::new(Index::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Index> {
        // A panic while holding the lock leaves the index usable: it only
        // holds sizes and timestamps.
        self.index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn path(&self, voice: &str, key: &str) -> PathBuf {
        self.root
            .join(voice_dir_name(voice))
            .join(format!("{key}.wav"))
    }

    /// Make `voice` the current one: index its folder and delete the
    /// folders of other voices. Does nothing when it already is.
    pub async fn use_voice(&self, voice: &str) -> std::io::Result<()> {
        if self.lock().voice.as_deref() == Some(voice) {
            return Ok(());
        }
        let root = self.root.clone();
        let dir_name = voice_dir_name(voice);
        let (entries, total, removed) = tokio::task::spawn_blocking(move || scan(&root, &dir_name))
            .await
            .map_err(std::io::Error::other)??;
        if !removed.is_empty() {
            tracing::info!(voice, removed = ?removed, "TTS cache: removed phrases of other voices");
        }
        tracing::info!(
            voice,
            phrases = entries.len(),
            bytes = total,
            "TTS cache ready"
        );
        let mut index = self.lock();
        *index = Index {
            voice: Some(voice.to_string()),
            entries,
            total,
        };
        Ok(())
    }

    /// Whether `text` is cached for the current voice.
    pub fn contains(&self, voice: &str, text: &str) -> bool {
        let index = self.lock();
        index.voice.as_deref() == Some(voice) && index.entries.contains_key(&phrase_key(text))
    }

    /// Cached WAV of `text` in `voice`, if there is one.
    pub async fn get(&self, voice: &str, text: &str) -> Option<Vec<u8>> {
        let key = phrase_key(text);
        if !self.contains(voice, text) {
            return None;
        }
        let path = self.path(voice, &key);
        match tokio::fs::read(&path).await {
            Ok(wav) if looks_like_wav(&wav) => {
                let now = SystemTime::now();
                if let Some(entry) = self.lock().entries.get_mut(&key) {
                    entry.used = now;
                }
                // The file's mtime is the "last used" time after a restart.
                let touch = path.clone();
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = std::fs::File::options()
                        .write(true)
                        .open(&touch)
                        .and_then(|f| f.set_modified(now))
                    {
                        tracing::debug!(%error, "TTS cache: could not update a phrase's mtime");
                    }
                });
                Some(wav)
            }
            Ok(_) | Err(_) => {
                tracing::warn!(path = %path.display(), "TTS cache: dropping an unreadable phrase");
                self.forget(&key);
                if let Err(error) = tokio::fs::remove_file(&path).await {
                    tracing::debug!(%error, "TTS cache: unreadable phrase already gone");
                }
                None
            }
        }
    }

    /// Store the WAV of `text` in `voice` (atomically), then trim the
    /// cache to its size limit. Ignored when `voice` is not the current
    /// voice or `wav` is not a WAV.
    pub async fn put(&self, voice: &str, text: &str, wav: &[u8]) -> std::io::Result<()> {
        if self.lock().voice.as_deref() != Some(voice) || !looks_like_wav(wav) {
            return Ok(());
        }
        let bytes = wav.len() as u64;
        if bytes > self.max_bytes {
            return Ok(());
        }
        let key = phrase_key(text);
        let path = self.path(voice, &key);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = path.with_extension("wav.tmp");
        tokio::fs::write(&tmp, wav).await?;
        tokio::fs::rename(&tmp, &path).await?;

        let evict = {
            let mut index = self.lock();
            if let Some(old) = index.entries.insert(
                key,
                Entry {
                    bytes,
                    used: SystemTime::now(),
                },
            ) {
                index.total = index.total.saturating_sub(old.bytes);
            }
            index.total += bytes;
            take_oldest_over(&mut index, self.max_bytes)
        };
        for key in evict {
            if let Err(error) = tokio::fs::remove_file(self.path(voice, &key)).await {
                tracing::debug!(%error, "TTS cache: evicted phrase already gone");
            }
        }
        Ok(())
    }

    fn forget(&self, key: &str) {
        let mut index = self.lock();
        if let Some(old) = index.entries.remove(key) {
            index.total = index.total.saturating_sub(old.bytes);
        }
    }

    /// Phrases and bytes cached for the current voice.
    pub fn stats(&self) -> (usize, u64) {
        let index = self.lock();
        (index.entries.len(), index.total)
    }
}

/// Remove the least recently used entries until `index.total <= max`,
/// returning their keys.
fn take_oldest_over(index: &mut Index, max: u64) -> Vec<String> {
    if index.total <= max {
        return Vec::new();
    }
    let mut by_age: Vec<(String, Entry)> =
        index.entries.iter().map(|(k, e)| (k.clone(), *e)).collect();
    by_age.sort_by_key(|(_, e)| e.used);
    let mut evicted = Vec::new();
    for (key, entry) in by_age {
        if index.total <= max {
            break;
        }
        index.entries.remove(&key);
        index.total = index.total.saturating_sub(entry.bytes);
        evicted.push(key);
    }
    evicted
}

/// Index `root/<dir_name>` and delete every other folder under `root`.
fn scan(
    root: &Path,
    dir_name: &str,
) -> std::io::Result<(HashMap<String, Entry>, u64, Vec<String>)> {
    std::fs::create_dir_all(root.join(dir_name))?;
    let mut removed = Vec::new();
    for item in std::fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if name != dir_name && item.file_type()?.is_dir() {
            std::fs::remove_dir_all(item.path())?;
            removed.push(name);
        }
    }
    let mut entries = HashMap::new();
    let mut total = 0;
    for item in std::fs::read_dir(root.join(dir_name))? {
        let item = item?;
        let path = item.path();
        let Some(key) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".wav"))
        else {
            // Leftover `.wav.tmp` from an interrupted write.
            if let Err(error) = std::fs::remove_file(&path) {
                tracing::debug!(%error, path = %path.display(), "TTS cache: could not remove a stray file");
            }
            continue;
        };
        let metadata = item.metadata()?;
        let used = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total += metadata.len();
        entries.insert(
            key.to_string(),
            Entry {
                bytes: metadata.len(),
                used,
            },
        );
    }
    Ok((entries, total, removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(size: usize) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        bytes.resize(size, 7);
        bytes
    }

    #[test]
    fn keys_ignore_case_and_spacing_but_not_punctuation() {
        assert_eq!(
            phrase_key("He encendido  la Entrada."),
            phrase_key(" he encendido la entrada. ")
        );
        assert_ne!(phrase_key("¡Hola!"), phrase_key("hola"));
        assert_eq!(phrase_key("x").len(), 16);
        assert_eq!(
            voice_dir_name("es_MX-ald-medium 63/1"),
            "es_MX-ald-medium_63_1"
        );
        assert_eq!(voice_dir_name(".."), "voz");
        assert!(!looks_like_wav(b"{\"error\":\"x\"}"));
    }

    #[tokio::test]
    async fn stores_serves_switches_voice_and_evicts_oldest() {
        let dir = std::env::temp_dir().join(format!("bmo-tts-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = PhraseCache::new(&dir, 250);
        cache.use_voice("piper-a").await.expect("voice");
        assert_eq!(cache.get("piper-a", "Hola.").await, None);
        cache.put("piper-a", "Hola.", &wav(100)).await.expect("put");
        cache
            .put("piper-a", "Adiós.", &wav(100))
            .await
            .expect("put");
        assert_eq!(cache.get("piper-a", "hola.").await, Some(wav(100)));
        // Not a WAV, or another voice: ignored.
        cache.put("piper-a", "Error.", b"oops").await.expect("put");
        cache.put("otra", "Hola.", &wav(100)).await.expect("put");
        assert_eq!(cache.stats(), (2, 200));

        // "Hola." was used last, so "Adiós." goes first.
        std::thread::sleep(std::time::Duration::from_millis(5));
        cache
            .put("piper-a", "Tercera.", &wav(100))
            .await
            .expect("put");
        assert!(cache.contains("piper-a", "Hola."));
        assert!(!cache.contains("piper-a", "Adiós."));
        assert_eq!(cache.stats(), (2, 200));

        // A restart finds the same phrases on disk.
        let again = PhraseCache::new(&dir, 250);
        again.use_voice("piper-a").await.expect("voice");
        assert_eq!(again.stats(), (2, 200));

        // A new voice starts empty and removes the old folder.
        again.use_voice("bmo-carmen").await.expect("voice");
        assert_eq!(again.stats(), (0, 0));
        assert!(!dir.join("piper-a").exists());
        assert_eq!(again.get("piper-a", "Hola.").await, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
