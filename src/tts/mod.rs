//! TTS client — communicates with the Python TTS sidecar.
//!
//! The sidecar (`scripts/tts_server.py`) serves an HTTP endpoint backed by
//! Piper today. Repeated phrases are served from [`cache`] without asking
//! it, and [`prewarm`] fills that cache with predictable replies while BMO
//! is idle.

pub mod cache;
pub mod chime;
pub mod prewarm;
pub mod sentences;
pub mod speaker;

use crate::config::TtsConfig;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a voice id read from the sidecar is trusted before asking
/// again (the sidecar may be restarted with another voice).
const VOICE_CHECK_INTERVAL: Duration = Duration::from_secs(300);
/// Timeout of the `/health` request that reads the voice id.
const VOICE_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether `text` has anything to say. A reply made only of symbols (the
/// silent `✓` of a device order, see
/// [`commands::SILENT_ACK`](crate::tools::commands::SILENT_ACK)) is shown
/// but never synthesized.
pub fn is_speakable(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// `text` as it should be synthesized in one piece: without the silent
/// acknowledgement a reply may start with ("✓ ¡Mecachis! …", see
/// [`commands::run`](crate::tools::commands::run)).
pub fn spoken_text(text: &str) -> String {
    let ack = crate::tools::commands::SILENT_ACK;
    text.trim_start()
        .strip_prefix(ack)
        .unwrap_or(text)
        .trim()
        .to_string()
}

#[derive(Debug, Default)]
struct VoiceState {
    id: Option<String>,
    checked: Option<Instant>,
}

/// HTTP client of the TTS sidecar, with the phrase cache in front.
/// Clones share the cache.
#[derive(Clone)]
pub struct TtsClient {
    config: TtsConfig,
    client: reqwest::Client,
    cache: Option<Arc<cache::PhraseCache>>,
    voice: Arc<tokio::sync::Mutex<VoiceState>>,
}

impl TtsClient {
    /// Client for `config.sidecar_url`, caching phrases unless
    /// `config.cache` is off.
    pub fn new(config: TtsConfig) -> Self {
        let cache = config.cache.then(|| {
            Arc::new(cache::PhraseCache::new(
                config.cache_dir.clone(),
                config.cache_max_mb.saturating_mul(1024 * 1024),
            ))
        });
        Self {
            config,
            client: reqwest::Client::new(),
            cache,
            voice: Arc::new(tokio::sync::Mutex::new(VoiceState::default())),
        }
    }

    /// Id of the sidecar's current voice, re-read every
    /// [`VOICE_CHECK_INTERVAL`]. `None` when the sidecar cannot say (then
    /// nothing is cached or served from cache).
    pub async fn voice_id(&self) -> Option<String> {
        let cache = self.cache.as_ref()?;
        let mut voice = self.voice.lock().await;
        let fresh = voice
            .checked
            .is_some_and(|at| at.elapsed() < VOICE_CHECK_INTERVAL);
        if !fresh {
            voice.checked = Some(Instant::now());
            match self.read_voice_id().await {
                Ok(id) => {
                    if voice.id.as_deref() != Some(id.as_str()) {
                        tracing::info!(voice = %id, "TTS voice");
                    }
                    if let Err(error) = cache.use_voice(&id).await {
                        tracing::warn!(%error, "TTS cache unavailable for this voice");
                        voice.id = None;
                    } else {
                        voice.id = Some(id);
                    }
                }
                Err(error) => {
                    tracing::warn!("could not read the TTS voice id, not caching: {error:#}");
                    voice.id = None;
                }
            }
        }
        voice.id.clone()
    }

    /// Whether the sidecar answers `/health` with a voice loaded.
    pub async fn check_health(&self) -> anyhow::Result<()> {
        self.read_voice_id().await.map(|_| ())
    }

    async fn read_voice_id(&self) -> anyhow::Result<String> {
        let url = format!("{}/health", self.config.sidecar_url);
        let health: serde_json::Value = self
            .client
            .get(&url)
            .timeout(VOICE_CHECK_TIMEOUT)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if health.get("model_loaded").and_then(|v| v.as_bool()) == Some(false) {
            anyhow::bail!("the sidecar has no voice loaded");
        }
        // Older sidecars only report the model's file name.
        health
            .get("voice_id")
            .or_else(|| health.get("model"))
            .and_then(|v| v.as_str())
            .filter(|id| !id.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow::anyhow!("/health has no voice_id"))
    }

    /// Whether `text` is already cached for the current voice.
    pub async fn is_cached(&self, text: &str) -> bool {
        let text = crate::pronunciation::for_speech(text);
        let text = text.as_ref();
        match (&self.cache, self.voice_id().await) {
            (Some(cache), Some(voice)) => cache.contains(&voice, text),
            _ => false,
        }
    }

    /// Phrases and bytes in the cache for the current voice.
    pub fn cache_stats(&self) -> Option<(usize, u64)> {
        self.cache.as_ref().map(|c| c.stats())
    }

    /// WAV audio of `text`: from the cache when this voice already said
    /// it, otherwise from the sidecar (and then cached). The name is sent
    /// in its spoken spelling ([`crate::pronunciation::for_speech`]), which
    /// is also the cache key.
    pub async fn synthesize(&self, text: &str) -> anyhow::Result<Vec<u8>> {
        let text = crate::pronunciation::for_speech(text);
        let text = text.as_ref();
        let voice = self.voice_id().await;
        if let (Some(cache), Some(voice)) = (&self.cache, &voice) {
            if let Some(wav) = cache.get(voice, text).await {
                tracing::debug!(target: "bmo_ai::tts", chars = text.chars().count(), "TTS cache hit");
                return Ok(wav);
            }
        }
        let wav = self.synthesize_remote(text).await?;
        if let (Some(cache), Some(voice)) = (&self.cache, &voice) {
            if let Err(error) = cache.put(voice, text, &wav).await {
                tracing::warn!(%error, "could not cache a synthesized phrase");
            }
        }
        Ok(wav)
    }

    /// Ask the sidecar, bypassing the cache.
    async fn synthesize_remote(&self, text: &str) -> anyhow::Result<Vec<u8>> {
        let url = format!("{}/tts", self.config.sidecar_url);

        let mut body = HashMap::new();
        body.insert("text", text);

        let resp = self.client.post(&url).json(&body).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            anyhow::bail!("TTS sidecar error ({status}): {err_body}");
        }

        let audio = resp.bytes().await?;
        Ok(audio.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tts_client_config() {
        let config = TtsConfig {
            sidecar_url: "http://127.0.0.1:5005".into(),
            ..TtsConfig::default()
        };
        let client = TtsClient::new(config);
        assert_eq!(client.config.sidecar_url, "http://127.0.0.1:5005");
        assert!(client.cache.is_some(), "the phrase cache is on by default");
        assert!(is_speakable("He encendido la luz."));
        assert!(!is_speakable("✓"));
        assert!(!is_speakable("  ¡! "));
        assert_eq!(
            spoken_text("✓ ¡Porras! No sé lo que es «x»."),
            "¡Porras! No sé lo que es «x»."
        );
        assert_eq!(spoken_text("✓"), "");
        assert_eq!(spoken_text("Hola."), "Hola.");
    }

    /// Fake sidecar: `/health` with `voice`, `/tts` counting requests.
    async fn fake_sidecar(voice: &'static str) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use axum::routing::{get, post};
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let app = axum::Router::new()
            .route(
                "/health",
                get(move || async move {
                    axum::Json(serde_json::json!({"model_loaded": true, "voice_id": voice}))
                }),
            )
            .route(
                "/tts",
                post(move || {
                    let counter = counter.clone();
                    async move {
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let mut wav = b"RIFF\0\0\0\0WAVE".to_vec();
                        wav.resize(64, 1);
                        wav
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (url, calls)
    }

    #[tokio::test]
    async fn repeated_phrases_skip_the_sidecar() {
        let (url, calls) = fake_sidecar("piper-test").await;
        let dir = std::env::temp_dir().join(format!("bmo-tts-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let client = TtsClient::new(TtsConfig {
            sidecar_url: url,
            cache_dir: dir.clone(),
            ..TtsConfig::default()
        });
        assert!(!client.is_cached("He encendido la entrada.").await);
        let first = client
            .synthesize("He encendido la entrada.")
            .await
            .expect("synth");
        let second = client
            .clone()
            .synthesize("he encendido  la entrada.")
            .await
            .expect("cached");
        assert_eq!(first, second);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(client.is_cached("He encendido la entrada.").await);
        assert!(dir.join("piper-test").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
