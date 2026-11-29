//! Domotics — unified device control for bmo-ai.
//!
//! Backends, all optional:
//! - **Zigbee2MQTT** (local MQTT): devices paired to a Zigbee dongle on
//!   the Pi.
//! - **Matter** (local, through python-matter-server): devices a Matter
//!   bridge such as the Sonoff ZBBridge-U publishes; the bridge can stay
//!   shared with Alexa.
//! - **eWeLink** (cloud): historical fallback and the only Wi-Fi backend.
//!
//! Zigbee and Matter devices are both "local": an order goes to whichever
//! backend knows the device's name (Matter first), so the catalogue only
//! needs the name.

mod ewelink;
mod matter;
mod zigbee2mqtt;

pub use ewelink::EwelinkClient;
pub use matter::{Device as MatterDevice, MatterClient};
pub use zigbee2mqtt::{Device as ZigbeeDevice, StateChange, ZigbeeClient};

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use serde::Serialize;
use thiserror::Error;
use tokio::sync::broadcast;

/// How long an order waits for its devices to confirm.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);

/// How many state changes a slow listener may fall behind.
const CHANGES_CAPACITY: usize = 64;

/// Why one device did not end up in the requested state.
#[derive(Debug, Error)]
pub enum SetError {
    /// The backend (Zigbee2MQTT, the MQTT broker or the Matter server) is
    /// not running: nothing was sent.
    #[error("the device backend is not running")]
    Unreachable,
    /// The backend reports the device as offline.
    #[error("the device is offline")]
    Offline,
    /// The order was sent but the device never reported the new state.
    #[error("no confirmation within {0:?}")]
    NoReply(Duration),
    /// Anything else (sending failed, unknown device, cloud error…).
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Which local backend reports a device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceSource {
    /// Zigbee2MQTT.
    #[default]
    Zigbee,
    /// A Matter controller (python-matter-server).
    Matter,
}

/// What a backend says a device probably is, when it can tell (Matter
/// device types or known models). The catalogue's own kind always wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KindHint {
    /// A light, or a relay that drives one.
    Light,
    /// A wall switch or multi-channel relay.
    Switch,
    /// A plug.
    Plug,
}

/// Unified device control interface used by the rest of bmo-ai.
#[derive(Clone)]
pub struct Domotics {
    zigbee: Option<Arc<ZigbeeClient>>,
    matter: Option<Arc<MatterClient>>,
    ewelink: Option<Arc<EwelinkClient>>,
    /// On/off changes of every local backend, merged.
    changes: broadcast::Sender<StateChange>,
}

impl Domotics {
    /// Build the domotics layer from whichever backends are configured;
    /// `None` when there is none. Must run inside the Tokio runtime: it
    /// starts the tasks that merge the backends' change streams.
    pub fn new(
        zigbee: Option<ZigbeeClient>,
        matter: Option<MatterClient>,
        ewelink: Option<EwelinkClient>,
    ) -> Option<Self> {
        if zigbee.is_none() && matter.is_none() && ewelink.is_none() {
            return None;
        }
        let (changes, _) = broadcast::channel(CHANGES_CAPACITY);
        let zigbee = zigbee.map(Arc::new);
        let matter = matter.map(Arc::new);
        if let Some(z) = &zigbee {
            forward_changes(z.subscribe_changes(), changes.clone());
        }
        if let Some(m) = &matter {
            forward_changes(m.subscribe_changes(), changes.clone());
        }
        Some(Self {
            zigbee,
            matter,
            ewelink: ewelink.map(Arc::new),
            changes,
        })
    }

    /// Whether Matter is connected; `None` when Matter isn't configured.
    pub async fn matter_connected(&self) -> Option<bool> {
        match &self.matter {
            Some(matter) => Some(matter.is_connected().await),
            None => None,
        }
    }

    /// Turn devices on/off by name, all at once, and wait (up to
    /// `timeout`) for each device to confirm. Names Matter knows go to
    /// Matter, the rest to Zigbee2MQTT; with eWeLink configured, a device
    /// Zigbee could not switch is retried through the cloud. Results come
    /// back in the order of `orders`.
    pub async fn set_many(
        &self,
        orders: &[(String, bool)],
        timeout: Duration,
    ) -> Vec<(String, Result<(), SetError>)> {
        let matter_names: HashSet<String> = match &self.matter {
            Some(m) => m.list_devices().await.into_iter().map(|d| d.name).collect(),
            None => HashSet::new(),
        };
        let (to_matter, to_zigbee): (Vec<(String, bool)>, Vec<(String, bool)>) = orders
            .iter()
            .cloned()
            .partition(|(name, _)| matter_names.contains(name) || self.only_matter());
        let matter_results = async {
            match &self.matter {
                Some(m) if !to_matter.is_empty() => m.set_states(&to_matter, timeout).await,
                _ => Vec::new(),
            }
        };
        let (mut results, zigbee_results) =
            tokio::join!(matter_results, self.set_zigbee(&to_zigbee, timeout));
        results.extend(zigbee_results);
        results.sort_by_key(|(name, _)| orders.iter().position(|(n, _)| n == name));
        results
    }

    /// Matter is the only backend that can take local orders.
    fn only_matter(&self) -> bool {
        self.matter.is_some() && self.zigbee.is_none() && self.ewelink.is_none()
    }

    /// Orders for Zigbee2MQTT, with the eWeLink fallback.
    async fn set_zigbee(
        &self,
        orders: &[(String, bool)],
        timeout: Duration,
    ) -> Vec<(String, Result<(), SetError>)> {
        if orders.is_empty() {
            return Vec::new();
        }
        match (&self.zigbee, &self.ewelink) {
            (Some(z), None) => z.set_states(orders, timeout).await,
            (None, Some(e)) => {
                join_all(orders.iter().map(|(name, on)| async move {
                    (
                        name.clone(),
                        ewelink_set(e, name, *on).await.map_err(SetError::Failed),
                    )
                }))
                .await
            }
            (Some(zigbee), Some(ewelink)) => {
                let results = zigbee.set_states(orders, timeout).await;
                join_all(results.into_iter().map(|(name, result)| async move {
                    let Err(error) = result else { return (name, Ok(())) };
                    let on = orders.iter().find(|(n, _)| *n == name).is_some_and(|(_, on)| *on);
                    match ewelink_set(ewelink, &name, on).await {
                        Ok(()) => (name, Ok(())),
                        Err(fallback) => {
                            tracing::warn!(device = %name, "eWeLink fallback failed too: {fallback:#}");
                            (name, Err(error))
                        }
                    }
                }))
                .await
            }
            (None, None) => orders
                .iter()
                .map(|(name, _)| (name.clone(), Err(SetError::Unreachable)))
                .collect(),
        }
    }

    /// On/off changes of local (Zigbee and Matter) devices, for routines;
    /// `None` without a local backend.
    pub fn subscribe_changes(&self) -> Option<broadcast::Receiver<StateChange>> {
        (self.zigbee.is_some() || self.matter.is_some()).then(|| self.changes.subscribe())
    }

    /// Whether a Wi-Fi backend is available (today only eWeLink, and only
    /// when its login worked at startup).
    pub fn has_wifi_backend(&self) -> bool {
        self.ewelink.is_some()
    }

    /// Turn a Wi-Fi device on/off by the name its backend knows. The only
    /// Wi-Fi backend so far is the eWeLink cloud (Sonoff); without it
    /// this fails with a clear message.
    pub async fn set_wifi(&self, name: &str, on: bool) -> anyhow::Result<()> {
        let Some(ewelink) = &self.ewelink else {
            anyhow::bail!("no Wi-Fi backend is configured for {name}");
        };
        ewelink_set(ewelink, name, on).await
    }

    /// Local devices (Zigbee2MQTT and Matter) with their last state.
    /// Never touches the eWeLink cloud, so it is cheap enough to call on
    /// every message. Zigbee2MQTT's own `bridge` topic is not a device.
    pub async fn local_devices(&self) -> Vec<DeviceInfo> {
        let mut devices = Vec::new();
        if let Some(zigbee) = &self.zigbee {
            devices.extend(
                zigbee
                    .list_devices()
                    .await
                    .into_iter()
                    .filter(|d| d.friendly_name != "bridge")
                    .map(DeviceInfo::from_zigbee),
            );
        }
        if let Some(matter) = &self.matter {
            devices.extend(
                matter
                    .list_devices()
                    .await
                    .into_iter()
                    .map(DeviceInfo::from_matter),
            );
        }
        devices.sort_by(|a, b| a.name.cmp(&b.name));
        devices
    }
}

/// Copy one backend's changes into the merged stream until it closes.
fn forward_changes(mut from: broadcast::Receiver<StateChange>, to: broadcast::Sender<StateChange>) {
    tokio::spawn(async move {
        loop {
            match from.recv().await {
                // No receivers just means no routine listens yet.
                Ok(change) => {
                    let _ = to.send(change);
                }
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "device changes were dropped");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Unified device record used by the rest of bmo-ai.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    /// Friendly name used to address the device.
    pub name: String,
    /// Last reported on/off state (`"ON"` / `"OFF"`), when known.
    pub state: Option<String>,
    /// Which backend reports it.
    pub source: DeviceSource,
    /// What the backend thinks it is, if it can tell.
    pub kind_hint: Option<KindHint>,
    /// A stable id from the backend, when its names can change (Matter).
    pub uid: Option<String>,
    /// Whether the backend can reach it right now.
    pub reachable: bool,
}

impl DeviceInfo {
    fn from_zigbee(d: ZigbeeDevice) -> Self {
        Self {
            name: d.friendly_name,
            state: d.state,
            source: DeviceSource::Zigbee,
            kind_hint: None,
            uid: None,
            reachable: true,
        }
    }

    fn from_matter(d: MatterDevice) -> Self {
        Self {
            name: d.name,
            state: d.on.map(|on| if on { "ON" } else { "OFF" }.to_string()),
            source: DeviceSource::Matter,
            kind_hint: d.kind_hint,
            uid: d.uid,
            reachable: d.reachable,
        }
    }
}

/// Switch one device through the eWeLink cloud, by the name it has there.
async fn ewelink_set(ewelink: &EwelinkClient, name: &str, on: bool) -> anyhow::Result<()> {
    let devices = ewelink.list_devices().await?;
    let dev = devices
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| anyhow::anyhow!("eWeLink device {name} not found"))?;
    ewelink
        .set_switch(&dev.id, if on { "on" } else { "off" })
        .await
}
