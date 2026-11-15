//! Small blocking HTTP client for BMO's REST API (`/api/...`), used from
//! short-lived worker threads so the window never waits on the network.
//! Results go back to the event loop as [`Event`]s.

use std::time::Duration;

use serde_json::Value;
use winit::event_loop::EventLoopProxy;

use crate::link::Event;

const TIMEOUT: Duration = Duration::from_secs(8);

/// Where BMO's HTTP API lives, derived from the WebSocket URL
/// (`ws://host:port/ws` → `http://host:port`).
#[derive(Clone, Debug)]
pub struct Api {
    base: String,
    agent: ureq::Agent,
}

impl Api {
    /// API next to the `/ws` endpoint at `ws_url`.
    pub fn from_ws_url(ws_url: &str) -> Self {
        let rest = ws_url
            .strip_prefix("ws://")
            .map(|r| format!("http://{r}"))
            .or_else(|| {
                ws_url
                    .strip_prefix("wss://")
                    .map(|r| format!("https://{r}"))
            })
            .unwrap_or_else(|| ws_url.to_string());
        let base = rest
            .strip_suffix("/ws")
            .unwrap_or(&rest)
            .trim_end_matches('/')
            .to_string();
        let agent = ureq::AgentBuilder::new().timeout(TIMEOUT).build();
        Self { base, agent }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// GET a JSON document.
    pub fn get_json(&self, path: &str) -> anyhow::Result<Value> {
        let body = self.agent.get(&self.url(path)).call()?.into_string()?;
        Ok(serde_json::from_str(&body)?)
    }

    /// GET raw bytes (photos), at most `limit` bytes.
    pub fn get_bytes(&self, path: &str, limit: u64) -> anyhow::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(self.agent.get(&self.url(path)).call()?.into_reader(), limit),
            &mut bytes,
        )?;
        Ok(bytes)
    }

    /// GET a long-lived response (the MJPEG stream) as a reader. No
    /// overall timeout: the stream ends when the reader is dropped.
    pub fn get_stream(
        &self,
        path: &str,
    ) -> anyhow::Result<Box<dyn std::io::Read + Send + Sync + 'static>> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(TIMEOUT)
            .timeout_read(TIMEOUT)
            .build();
        Ok(agent.get(&self.url(path)).call()?.into_reader())
    }

    /// Send a JSON body with `method` (POST, PATCH); returns the reply text.
    pub fn send_json(&self, method: &str, path: &str, body: &Value) -> anyhow::Result<String> {
        let response = self
            .agent
            .request(method, &self.url(path))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());
        match response {
            Ok(response) => Ok(response.into_string()?),
            Err(ureq::Error::Status(code, response)) => {
                let text = response.into_string().unwrap_or_default();
                anyhow::bail!("HTTP {code}: {text}")
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Run `job` on a worker thread and post its event, if any.
    pub fn spawn(
        &self,
        proxy: &EventLoopProxy<Event>,
        job: impl FnOnce(&Api) -> Option<Event> + Send + 'static,
    ) {
        let api = self.clone();
        let proxy = proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("bmo-api".into())
            .spawn(move || {
                if let Some(event) = job(&api)
                    && proxy.send_event(event).is_err()
                {
                    tracing::debug!("API result dropped: the window is closing");
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "could not start an API worker thread");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_sits_next_to_the_websocket() {
        assert_eq!(
            Api::from_ws_url("ws://127.0.0.1:8080/ws").url("/api/weather"),
            "http://127.0.0.1:8080/api/weather"
        );
        assert_eq!(
            Api::from_ws_url("wss://bmo.example/ws").url("/api/x"),
            "https://bmo.example/api/x"
        );
    }
}
