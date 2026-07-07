//! TTS client — communicates with the Python TTS sidecar.
//!
//! The sidecar (`scripts/tts_server.py`) serves an HTTP endpoint
//! that uses XTTS v2 with BMO voice cloning.

use crate::config::TtsConfig;
use std::collections::HashMap;

pub struct TtsClient {
    config: TtsConfig,
    client: reqwest::Client,
}

impl TtsClient {
    pub fn new(config: TtsConfig) -> Self {
        Self {
            config,
            client: reqwest::Client::new(),
        }
    }

    /// Check if the TTS sidecar is healthy.
    pub async fn health_check(&self) -> anyhow::Result<bool> {
        let url = format!("{}/health", self.config.sidecar_url);
        let resp = self.client.get(&url).send().await?;
        Ok(resp.status().is_success())
    }

    /// Synthesize text to speech and return WAV audio bytes.
    pub async fn synthesize(&self, text: &str) -> anyhow::Result<Vec<u8>> {
        let url = format!("{}/tts", self.config.sidecar_url);

        let mut body = HashMap::new();
        body.insert("text", text);

        let resp = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await?;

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
        };
        let client = TtsClient::new(config);
        assert_eq!(client.config.sidecar_url, "http://127.0.0.1:5005");
    }
}
