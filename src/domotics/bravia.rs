//! Sony BRAVIA TV over its local IP control API.
//!
//! The TV answers JSON-RPC at `http://<host>/sony/<service>` and takes
//! remote-control key presses (IRCC codes) as SOAP at `/sony/ircc`. Both
//! need the pre-shared key set on the TV (Settings › Network › Home
//! network › IP control › Authentication «Normal and pre-shared key»),
//! sent as `X-Auth-PSK`. Waking it from standby also needs «Remote start»
//! on; a Wake-on-LAN packet goes out first in case the network interface
//! sleeps.
//!
//! The TV appears to the rest of bmo-ai as one on/off device (the power),
//! so «enciende la tele», routines and the Casa page work like for any
//! light. The rest (keys, apps, inputs) is for the remote page.
//!
//! Configuration, all from the environment (the TV's address and key
//! belong to the house, never to the repo):
//! - `BMO_BRAVIA_HOST`: the TV's IP or host name (required).
//! - `BMO_BRAVIA_PSK`: the pre-shared key (required).
//! - `BMO_BRAVIA_NAME`: the device name BMO uses (default «Tele»).
//! - `BMO_BRAVIA_MAC`: for Wake-on-LAN; otherwise asked from the TV.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use serde::Serialize;
use serde_json::{json, Value};
use thiserror::Error;
use tokio::sync::{broadcast, RwLock};

use super::{SetError, StateChange};

/// How often the power state is read, which is also how fast a change
/// made with the TV's own remote reaches routines.
const POLL_EVERY: Duration = Duration::from_secs(10);
/// Timeout of one HTTP call to the TV.
const CALL_TIMEOUT: Duration = Duration::from_secs(4);
/// Waking from standby takes longer than a plug: never wait less.
const MIN_POWER_ON_WAIT: Duration = Duration::from_secs(8);
/// Pause between power reads while waiting for a confirmation.
const CONFIRM_POLL: Duration = Duration::from_millis(500);
/// How many state changes a slow listener may fall behind.
const CHANGES_CAPACITY: usize = 16;
/// Default device name.
const DEFAULT_NAME: &str = "Tele";
/// Largest app icon BMO relays (the TV's are small PNGs).
const MAX_ICON_BYTES: usize = 512 * 1024;
/// Silence after which an icon download counts as finished.
const ICON_IDLE: Duration = Duration::from_millis(1500);

/// Connection settings for one TV.
#[derive(Clone)]
pub struct BraviaConfig {
    /// IP address or host name.
    pub host: String,
    /// Pre-shared key; may contain spaces.
    pub psk: String,
    /// Name the TV has as a device («Tele»).
    pub name: String,
    /// MAC address for Wake-on-LAN, when configured.
    pub mac: Option<[u8; 6]>,
}

impl std::fmt::Debug for BraviaConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BraviaConfig")
            .field("host", &self.host)
            .field("psk", &"<hidden>")
            .field("name", &self.name)
            .field("mac", &self.mac.map(format_mac))
            .finish()
    }
}

impl BraviaConfig {
    /// Read the settings from `BMO_BRAVIA_*`; `None` when the host or the
    /// key is missing (the TV is then simply not used).
    pub fn from_env() -> Option<Self> {
        let host = env_value("BMO_BRAVIA_HOST")?;
        let Some(psk) = env_value("BMO_BRAVIA_PSK") else {
            tracing::warn!("BMO_BRAVIA_HOST is set but BMO_BRAVIA_PSK is not: the TV stays off");
            return None;
        };
        let mac = env_value("BMO_BRAVIA_MAC").and_then(|raw| {
            let mac = parse_mac(&raw);
            if mac.is_none() {
                tracing::warn!("BMO_BRAVIA_MAC is not a MAC address; asking the TV instead");
            }
            mac
        });
        Some(Self {
            host,
            psk,
            name: env_value("BMO_BRAVIA_NAME").unwrap_or_else(|| DEFAULT_NAME.to_string()),
            mac,
        })
    }
}

/// A variable's value with surrounding whitespace removed; `None` when
/// unset or blank.
fn env_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Why a call to the TV failed.
#[derive(Debug, Error)]
pub enum BraviaError {
    /// The TV did not answer (off at the plug, wrong address, network).
    #[error("the TV did not answer: {0}")]
    Transport(#[from] reqwest::Error),
    /// The TV refused the key.
    #[error("the TV rejected the pre-shared key (check BMO_BRAVIA_PSK and the TV's IP control settings)")]
    Forbidden,
    /// The API answered with an error code.
    #[error("the TV answered error {code}: {message}")]
    Api {
        /// Sony error code (e.g. 7 «Illegal State», 40005 «Display Is Turned off»).
        code: i64,
        /// Its message.
        message: String,
    },
    /// The answer did not have the expected shape.
    #[error("unexpected answer from the TV: {0}")]
    Malformed(String),
}

/// One installed app, as the TV lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct App {
    /// Name shown on the TV.
    pub title: String,
    /// What `open_app` takes.
    pub uri: String,
    /// Icon URL on the TV, if any.
    pub icon: Option<String>,
}

/// One input (HDMI port or CEC device).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Input {
    /// Name shown on the TV («HDMI 3 (eARC/ARC)», «PlayStation 5»).
    pub title: String,
    /// What `set_input` takes.
    pub uri: String,
    /// Whether something is plugged in.
    pub connected: bool,
}

/// What the rest of bmo-ai sees of the TV as a device.
#[derive(Clone, Debug)]
pub struct Device {
    /// Device name.
    pub name: String,
    /// Whether it is on; `None` until the first read.
    pub on: Option<bool>,
    /// Whether the last read got an answer.
    pub reachable: bool,
}

#[derive(Default)]
struct Status {
    on: Option<bool>,
    reachable: bool,
}

struct Inner {
    config: BraviaConfig,
    http: reqwest::Client,
    status: RwLock<Status>,
    /// IRCC key name → code, read once from the TV.
    keys: RwLock<HashMap<String, String>>,
    /// MAC for Wake-on-LAN: configured, or asked from the TV.
    mac: RwLock<Option<[u8; 6]>>,
    changes: broadcast::Sender<StateChange>,
}

/// Client for one BRAVIA TV. Cheap to clone.
#[derive(Clone)]
pub struct BraviaClient {
    inner: Arc<Inner>,
}

impl BraviaClient {
    /// Build the client and start reading the power state in the
    /// background. Must run inside the Tokio runtime.
    pub fn start(config: BraviaConfig) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(CALL_TIMEOUT)
            .build()
            .context("building the HTTP client for the TV")?;
        let mac = config.mac;
        let client = Self {
            inner: Arc::new(Inner {
                config,
                http,
                status: RwLock::new(Status::default()),
                keys: RwLock::new(HashMap::new()),
                mac: RwLock::new(mac),
                changes: broadcast::channel(CHANGES_CAPACITY).0,
            }),
        };
        let poller = client.clone();
        tokio::spawn(async move { poller.poll_loop().await });
        Ok(client)
    }

    /// The TV's device name.
    pub fn name(&self) -> &str {
        &self.inner.config.name
    }

    /// The TV as a device, with its last known state.
    pub async fn device(&self) -> Device {
        let status = self.inner.status.read().await;
        Device {
            name: self.inner.config.name.clone(),
            on: status.on,
            reachable: status.reachable,
        }
    }

    /// Power changes, for routines' device triggers.
    pub fn subscribe_changes(&self) -> broadcast::Receiver<StateChange> {
        self.inner.changes.subscribe()
    }

    /// Turn the TV on or off and wait until it reports the new state
    /// (at least `MIN_POWER_ON_WAIT` when turning it on).
    pub async fn set_power(&self, on: bool, timeout: Duration) -> Result<(), SetError> {
        if on {
            self.wake_on_lan().await;
        }
        match self
            .call("system", "setPowerStatus", json!([{ "status": on }]), "1.0")
            .await
        {
            Ok(_) => {}
            Err(BraviaError::Transport(error)) if !on => {
                tracing::warn!("TV: no answer to power off: {error}");
                return Err(SetError::Unreachable);
            }
            // Asleep without network standby: the WoL packet may still
            // wake it, so keep waiting.
            Err(BraviaError::Transport(error)) => {
                tracing::info!("TV: no answer yet ({error}); waiting for Wake-on-LAN");
            }
            Err(error) => return Err(SetError::Failed(error.into())),
        }
        let wait = if on { timeout.max(MIN_POWER_ON_WAIT) } else { timeout };
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Ok(now_on) = self.read_power().await {
                self.record(Some(now_on), true).await;
                if now_on == on {
                    return Ok(());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(SetError::NoReply(wait));
            }
            tokio::time::sleep(CONFIRM_POLL).await;
        }
    }

    /// Press one remote-control key by its IRCC name («VolumeUp»,
    /// «Mute», «Hdmi1», «Netflix»…). The names come from the TV itself.
    pub async fn send_key(&self, key: &str) -> Result<(), BraviaError> {
        let code = self.key_code(key).await?;
        let response = self
            .inner
            .http
            .post(self.url("ircc"))
            .header("X-Auth-PSK", &self.inner.config.psk)
            .header("SOAPACTION", "\"urn:schemas-sony-com:service:IRCC:1#X_SendIRCC\"")
            .header("Content-Type", "text/xml; charset=UTF-8")
            .body(ircc_envelope(&code))
            .send()
            .await?;
        match response.status() {
            s if s.is_success() => Ok(()),
            reqwest::StatusCode::FORBIDDEN => Err(BraviaError::Forbidden),
            s => Err(BraviaError::Malformed(format!("IRCC answered HTTP {s}"))),
        }
    }

    /// Names of the keys the TV accepts.
    pub async fn key_names(&self) -> Result<Vec<String>, BraviaError> {
        self.load_keys().await?;
        let mut names: Vec<String> = self.inner.keys.read().await.keys().cloned().collect();
        names.sort();
        Ok(names)
    }

    /// Installed apps.
    pub async fn apps(&self) -> Result<Vec<App>, BraviaError> {
        let result = self
            .call("appControl", "getApplicationList", json!([]), "1.0")
            .await?;
        parse_apps(&result)
    }

    /// Open an app by the `uri` `apps` gave.
    pub async fn open_app(&self, uri: &str) -> Result<(), BraviaError> {
        self.call("appControl", "setActiveApp", json!([{ "uri": uri }]), "1.0")
            .await
            .map(drop)
    }

    /// Inputs, with what is plugged into each.
    pub async fn inputs(&self) -> Result<Vec<Input>, BraviaError> {
        let result = self
            .call("avContent", "getCurrentExternalInputsStatus", json!([]), "1.0")
            .await?;
        parse_inputs(&result)
    }

    /// Switch to an input by the `uri` `inputs` gave.
    pub async fn set_input(&self, uri: &str) -> Result<(), BraviaError> {
        self.call("avContent", "setPlayContent", json!([{ "uri": uri }]), "1.0")
            .await
            .map(drop)
    }

    /// Type text into the field the TV has open (a search box).
    pub async fn set_text(&self, text: &str) -> Result<(), BraviaError> {
        self.call("appControl", "setTextForm", json!([{ "text": text }]), "1.1")
            .await
            .map(drop)
    }

    /// Fetch an app icon. Only URLs on the TV itself are fetched, so a
    /// crafted request can't make BMO download from anywhere else.
    pub async fn icon(&self, url: &str) -> Result<(Vec<u8>, String), BraviaError> {
        if !icon_url_allowed(&self.inner.config.host, url) {
            return Err(BraviaError::Malformed(format!("icon URL outside the TV: {url}")));
        }
        let response = self.inner.http.get(url).send().await?;
        if !response.status().is_success() {
            return Err(BraviaError::Malformed(format!("icon answered HTTP {}", response.status())));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("image/png")
            .to_string();
        let bytes = read_icon_body(response).await?;
        Ok((bytes, content_type))
    }

    // ── internals ────────────────────────────────────────────────────

    fn url(&self, service: &str) -> String {
        format!("http://{}/sony/{service}", self.inner.config.host)
    }

    /// One JSON-RPC call; returns the `result` value.
    async fn call(
        &self,
        service: &str,
        method: &str,
        params: Value,
        version: &str,
    ) -> Result<Value, BraviaError> {
        let response = self
            .inner
            .http
            .post(self.url(service))
            .header("X-Auth-PSK", &self.inner.config.psk)
            .json(&rpc_body(method, params, version))
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(BraviaError::Forbidden);
        }
        let body: Value = response.json().await?;
        parse_rpc(body)
    }

    async fn read_power(&self) -> Result<bool, BraviaError> {
        let result = self.call("system", "getPowerStatus", json!([]), "1.0").await?;
        parse_power(&result)
    }

    /// Store a new state and announce a power change.
    async fn record(&self, on: Option<bool>, reachable: bool) {
        let mut status = self.inner.status.write().await;
        let changed = on.is_some() && status.on.is_some() && status.on != on;
        status.reachable = reachable;
        if on.is_some() {
            status.on = on;
        }
        drop(status);
        if let (true, Some(on)) = (changed, on) {
            // No receivers just means no routine listens.
            let _ = self.inner.changes.send(StateChange {
                device: self.inner.config.name.clone(),
                on,
            });
        }
    }

    async fn poll_loop(&self) {
        let mut warned = false;
        loop {
            match self.read_power().await {
                Ok(on) => {
                    if warned {
                        tracing::info!("TV: answering again");
                        warned = false;
                    }
                    self.record(Some(on), true).await;
                    self.learn_mac().await;
                }
                Err(error) => {
                    if !warned {
                        tracing::warn!("TV: {error}");
                        warned = true;
                    }
                    // Unplugged or off the network: off as far as anyone
                    // can tell, but say it is unreachable.
                    self.record(None, false).await;
                }
            }
            tokio::time::sleep(POLL_EVERY).await;
        }
    }

    /// Ask the TV for its MAC once, for Wake-on-LAN.
    async fn learn_mac(&self) {
        if self.inner.mac.read().await.is_some() {
            return;
        }
        match self
            .call("system", "getSystemSupportedFunction", json!([]), "1.0")
            .await
            .map(|r| parse_wol_mac(&r))
        {
            Ok(Some(mac)) => {
                tracing::info!("TV: Wake-on-LAN address {}", format_mac(mac));
                *self.inner.mac.write().await = Some(mac);
            }
            Ok(None) => tracing::debug!("TV: no Wake-on-LAN address offered"),
            Err(error) => tracing::debug!("TV: could not read its MAC: {error}"),
        }
    }

    async fn wake_on_lan(&self) {
        let Some(mac) = *self.inner.mac.read().await else {
            return;
        };
        if let Err(error) = send_magic_packet(mac).await {
            tracing::warn!("TV: Wake-on-LAN failed: {error:#}");
        }
    }

    async fn load_keys(&self) -> Result<(), BraviaError> {
        if !self.inner.keys.read().await.is_empty() {
            return Ok(());
        }
        let result = self
            .call("system", "getRemoteControllerInfo", json!([]), "1.0")
            .await?;
        let keys = parse_keys(&result)?;
        tracing::info!("TV: {} remote keys", keys.len());
        *self.inner.keys.write().await = keys;
        Ok(())
    }

    async fn key_code(&self, key: &str) -> Result<String, BraviaError> {
        self.load_keys().await?;
        self.inner
            .keys
            .read()
            .await
            .get(key)
            .cloned()
            .ok_or_else(|| BraviaError::Malformed(format!("the TV has no key «{key}»")))
    }
}

/// Read an icon body chunk by chunk. The TV's icon server sends the whole
/// PNG but then keeps the connection open without ending the body, so
/// waiting for the end only times out: stop at the PNG's last chunk
/// (`IEND`), or keep what arrived when the stream goes quiet.
async fn read_icon_body(mut response: reqwest::Response) -> Result<Vec<u8>, BraviaError> {
    let mut bytes = Vec::new();
    loop {
        match tokio::time::timeout(ICON_IDLE, response.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                bytes.extend_from_slice(&chunk);
                if bytes.len() > MAX_ICON_BYTES {
                    return Err(BraviaError::Malformed(format!(
                        "icon too large (over {MAX_ICON_BYTES} bytes)"
                    )));
                }
                if png_complete(&bytes) {
                    return Ok(bytes);
                }
            }
            Ok(Ok(None)) => return Ok(bytes),
            Ok(Err(error)) if !bytes.is_empty() => {
                tracing::debug!("TV: icon stream ended badly after {} bytes: {error}", bytes.len());
                return Ok(bytes);
            }
            Ok(Err(error)) => return Err(error.into()),
            Err(_) if !bytes.is_empty() => return Ok(bytes),
            Err(_) => return Err(BraviaError::Malformed("icon: no data".to_string())),
        }
    }
}

/// Whether `bytes` is a PNG that already ends with its `IEND` chunk.
fn png_complete(bytes: &[u8]) -> bool {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    const IEND: [u8; 8] = [b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82];
    bytes.starts_with(&SIGNATURE) && bytes.ends_with(&IEND)
}

async fn send_magic_packet(mac: [u8; 6]) -> anyhow::Result<()> {
    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .context("binding a UDP socket")?;
    socket.set_broadcast(true).context("enabling broadcast")?;
    let packet = magic_packet(mac);
    for port in [9u16, 7] {
        socket
            .send_to(&packet, SocketAddr::from((Ipv4Addr::BROADCAST, port)))
            .await
            .with_context(|| format!("sending the magic packet to port {port}"))?;
    }
    Ok(())
}

// ── pure helpers (unit-tested) ───────────────────────────────────────

/// JSON-RPC request body.
fn rpc_body(method: &str, params: Value, version: &str) -> Value {
    json!({ "method": method, "id": 1, "params": params, "version": version })
}

/// The `result` of a JSON-RPC answer, or its error.
fn parse_rpc(body: Value) -> Result<Value, BraviaError> {
    if let Some(error) = body.get("error").and_then(Value::as_array) {
        let code = error.first().and_then(Value::as_i64).unwrap_or(-1);
        let message = error
            .get(1)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        return Err(if code == 403 {
            BraviaError::Forbidden
        } else {
            BraviaError::Api { code, message }
        });
    }
    body.get("result")
        .cloned()
        .ok_or_else(|| BraviaError::Malformed(preview(&body)))
}

/// `getPowerStatus`: `[{"status":"active"|"standby"}]`.
fn parse_power(result: &Value) -> Result<bool, BraviaError> {
    match result.pointer("/0/status").and_then(Value::as_str) {
        Some("active") => Ok(true),
        Some(_) => Ok(false),
        None => Err(BraviaError::Malformed(preview(result))),
    }
}

/// `getRemoteControllerInfo`: `[{bundled, type}, [{name, value}…]]`.
fn parse_keys(result: &Value) -> Result<HashMap<String, String>, BraviaError> {
    let list = result
        .get(1)
        .and_then(Value::as_array)
        .ok_or_else(|| BraviaError::Malformed(preview(result)))?;
    Ok(list
        .iter()
        .filter_map(|k| {
            Some((
                k.get("name")?.as_str()?.to_string(),
                k.get("value")?.as_str()?.to_string(),
            ))
        })
        .collect())
}

/// `getApplicationList`: `[[{title, uri, icon}…]]`.
fn parse_apps(result: &Value) -> Result<Vec<App>, BraviaError> {
    let list = result
        .get(0)
        .and_then(Value::as_array)
        .ok_or_else(|| BraviaError::Malformed(preview(result)))?;
    Ok(list
        .iter()
        .filter_map(|a| {
            Some(App {
                title: a.get("title")?.as_str()?.to_string(),
                uri: a.get("uri")?.as_str()?.to_string(),
                icon: a
                    .get("icon")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            })
        })
        .collect())
}

/// `getCurrentExternalInputsStatus`: `[[{title, uri, connection, label}…]]`.
/// The user's own label wins over the TV's title when set.
fn parse_inputs(result: &Value) -> Result<Vec<Input>, BraviaError> {
    let list = result
        .get(0)
        .and_then(Value::as_array)
        .ok_or_else(|| BraviaError::Malformed(preview(result)))?;
    Ok(list
        .iter()
        .filter_map(|i| {
            let label = i.get("label").and_then(Value::as_str).filter(|s| !s.is_empty());
            Some(Input {
                title: label.or_else(|| i.get("title")?.as_str())?.to_string(),
                uri: i.get("uri")?.as_str()?.to_string(),
                connected: i.get("connection").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect())
}

/// `getSystemSupportedFunction`: `[[{"option":"WOL","value":"AA:BB:…"}]]`.
fn parse_wol_mac(result: &Value) -> Option<[u8; 6]> {
    result.get(0)?.as_array()?.iter().find_map(|f| {
        (f.get("option")?.as_str()? == "WOL")
            .then(|| parse_mac(f.get("value")?.as_str()?))
            .flatten()
    })
}

/// SOAP envelope for one IRCC code.
fn ircc_envelope(code: &str) -> String {
    format!(
        concat!(
            r#"<?xml version="1.0"?>"#,
            r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" "#,
            r#"s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/">"#,
            r#"<s:Body><u:X_SendIRCC xmlns:u="urn:schemas-sony-com:service:IRCC:1">"#,
            "<IRCCCode>{}</IRCCCode>",
            "</u:X_SendIRCC></s:Body></s:Envelope>"
        ),
        xml_escape(code)
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// `AA:BB:CC:DD:EE:FF` or `AA-BB-…`, any case.
fn parse_mac(raw: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = raw.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut mac = [0u8; 6];
    for (byte, part) in mac.iter_mut().zip(&parts) {
        if part.len() != 2 {
            return None;
        }
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    Some(mac)
}

fn format_mac(mac: [u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Wake-on-LAN magic packet: six 0xFF then the MAC sixteen times.
fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut packet = [0xFF; 102];
    for chunk in packet[6..].chunks_exact_mut(6) {
        chunk.copy_from_slice(&mac);
    }
    packet
}

/// Whether `url` points at the TV itself (plain http, same host).
fn icon_url_allowed(host: &str, url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "http" && parsed.host_str() == Some(host)
}

/// Short, char-safe preview of a JSON value for error messages.
fn preview(value: &Value) -> String {
    value.to_string().chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_errors_and_results() {
        let ok = json!({"result":[{"status":"active"}],"id":1});
        assert!(parse_power(&parse_rpc(ok).unwrap()).unwrap());
        let standby = json!({"result":[{"status":"standby"}],"id":1});
        assert!(!parse_power(&parse_rpc(standby).unwrap()).unwrap());
        assert!(matches!(
            parse_rpc(json!({"error":[403,"Forbidden"],"id":1})),
            Err(BraviaError::Forbidden)
        ));
        assert!(matches!(
            parse_rpc(json!({"error":[7,"Illegal State"],"id":1})),
            Err(BraviaError::Api { code: 7, .. })
        ));
        assert!(matches!(parse_rpc(json!({"id":1})), Err(BraviaError::Malformed(_))));
    }

    #[test]
    fn request_body_shape() {
        let body = rpc_body("setPowerStatus", json!([{"status": true}]), "1.0");
        assert_eq!(body["method"], "setPowerStatus");
        assert_eq!(body["params"][0]["status"], true);
        assert_eq!(body["version"], "1.0");
    }

    #[test]
    fn keys_from_remote_info() {
        let result = json!([{"bundled":true,"type":"IR_REMOTE_BUNDLE_TYPE_AEP_N"},
            [{"name":"VolumeUp","value":"AAAAAQAAAAEAAAASAw=="},{"name":"Mute","value":"AAAAAQAAAAEAAAAUAw=="}]]);
        let keys = parse_keys(&result).unwrap();
        assert_eq!(keys["VolumeUp"], "AAAAAQAAAAEAAAASAw==");
        assert_eq!(keys.len(), 2);
    }

    #[test]
    fn apps_and_inputs() {
        let apps = json!([[{"title":"Netflix","uri":"com.sony.dtv.com.netflix.ninja","icon":"http://10.0.0.5/DIAL/icon/netflix.png"},
            {"title":"Ajustes","uri":"com.sony.dtv.settings","icon":""}]]);
        let apps = parse_apps(&apps).unwrap();
        assert_eq!(apps[0].icon.as_deref(), Some("http://10.0.0.5/DIAL/icon/netflix.png"));
        assert_eq!(apps[1].icon, None);

        let inputs = json!([[{"uri":"extInput:hdmi?port=3","title":"HDMI 3 (eARC/ARC)","connection":true,"label":""},
            {"uri":"extInput:hdmi?port=1","title":"HDMI 1","connection":false,"label":"Consola"}]]);
        let inputs = parse_inputs(&inputs).unwrap();
        assert_eq!(inputs[0].title, "HDMI 3 (eARC/ARC)");
        assert!(inputs[0].connected);
        assert_eq!(inputs[1].title, "Consola");
    }

    #[test]
    fn mac_and_magic_packet() {
        let mac = parse_mac("00:00:5e:00:53:1A").unwrap();
        assert_eq!(mac, [0x00, 0x00, 0x5e, 0x00, 0x53, 0x1a]);
        assert_eq!(parse_mac("00-00-5e-00-53-1a"), Some(mac));
        assert_eq!(parse_mac("00:00:5e:00:53"), None);
        assert_eq!(parse_mac("zz:00:5e:00:53:1a"), None);
        assert_eq!(format_mac(mac), "00:00:5E:00:53:1A");
        let packet = magic_packet(mac);
        assert_eq!(&packet[..6], &[0xFF; 6]);
        assert_eq!(&packet[6..12], &mac);
        assert_eq!(&packet[96..], &mac);
        let wol = json!([[{"option":"WOL","value":"00:00:5E:00:53:1A"}]]);
        assert_eq!(parse_wol_mac(&wol), Some(mac));
    }

    #[test]
    fn png_end_is_detected() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        assert!(!png_complete(&png));
        png.extend_from_slice(&[b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
        assert!(png_complete(&png));
        assert!(!png_complete(b"IEND"));
    }

    #[test]
    fn ircc_body_carries_the_code() {
        let body = ircc_envelope("AAAAAQAAAAEAAAASAw==");
        assert!(body.contains("<IRCCCode>AAAAAQAAAAEAAAASAw==</IRCCCode>"));
        assert!(body.contains("X_SendIRCC"));
    }

    #[test]
    fn icons_only_from_the_tv() {
        assert!(icon_url_allowed("10.0.0.5", "http://10.0.0.5/DIAL/icon/a.png"));
        assert!(!icon_url_allowed("10.0.0.5", "http://10.0.0.6/a.png"));
        assert!(!icon_url_allowed("10.0.0.5", "file:///etc/passwd"));
        assert!(!icon_url_allowed("10.0.0.5", "http://10.0.0.5.evil.example/a.png"));
    }

    #[test]
    fn config_debug_hides_the_key() {
        let config = BraviaConfig {
            host: "10.0.0.5".into(),
            psk: "secret key".into(),
            name: "Tele".into(),
            mac: None,
        };
        assert!(!format!("{config:?}").contains("secret"));
    }
}
