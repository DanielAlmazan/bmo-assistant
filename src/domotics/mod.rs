//! Domotics — unified device control for bmo-ai.
//!
//! Supports two backends:
//! - **Zigbee2MQTT** (local MQTT): for devices paired to the Sonoff
//!   Dongle-E connected to the RPi.
//! - **eWeLink** (cloud): for devices paired to the ZB Bridge-U
//!   controlled via the eWeLink cloud API. Used as a fallback.

mod ewelink;
mod zigbee2mqtt;

pub use ewelink::EwelinkClient;
pub use zigbee2mqtt::{Device as ZigbeeDevice, StateChange, ZigbeeClient};

use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use thiserror::Error;

/// How long an order waits for its Zigbee devices to confirm.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);

/// Why one device did not end up in the requested state.
#[derive(Debug, Error)]
pub enum SetError {
    /// Zigbee2MQTT or the MQTT broker is not running: nothing was sent.
    #[error("zigbee2mqtt is not running")]
    Unreachable,
    /// Zigbee2MQTT reports the device as offline.
    #[error("the device is offline")]
    Offline,
    /// The order was sent but the device never reported the new state.
    #[error("no confirmation within {0:?}")]
    NoReply(Duration),
    /// Anything else (sending failed, unknown device, cloud error…).
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Unified device control interface used by the rest of bmo-ai.
#[derive(Clone)]
pub enum Domotics {
    Zigbee(Arc<ZigbeeClient>),
    Ewelink(Arc<EwelinkClient>),
    Both {
        zigbee: Arc<ZigbeeClient>,
        ewelink: Arc<EwelinkClient>,
    },
}

impl Domotics {
    /// Build a domotics instance from a Zigbee2MQTT client and an
    /// eWeLink client. The `Both` variant is used when both are
    /// configured; commands are sent to Zigbee first, with eWeLink
    /// as a fallback.
    pub fn new(zigbee: Option<ZigbeeClient>, ewelink: Option<EwelinkClient>) -> Option<Self> {
        match (zigbee, ewelink) {
            (Some(z), Some(e)) => Some(Self::Both {
                zigbee: Arc::new(z),
                ewelink: Arc::new(e),
            }),
            (Some(z), None) => Some(Self::Zigbee(Arc::new(z))),
            (None, Some(e)) => Some(Self::Ewelink(Arc::new(e))),
            (None, None) => None,
        }
    }

    /// Turn devices on/off by friendly name, all at once, and wait (up to
    /// `timeout`) for each Zigbee device to confirm. With both backends, a
    /// device Zigbee could not switch is retried through eWeLink. Results
    /// come back in the order of `orders`.
    pub async fn set_many(
        &self,
        orders: &[(String, bool)],
        timeout: Duration,
    ) -> Vec<(String, Result<(), SetError>)> {
        match self {
            Self::Zigbee(z) => z.set_states(orders, timeout).await,
            Self::Ewelink(e) => {
                join_all(orders.iter().map(|(name, on)| async move {
                    (
                        name.clone(),
                        ewelink_set(e, name, *on).await.map_err(SetError::Failed),
                    )
                }))
                .await
            }
            Self::Both { zigbee, ewelink } => {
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
        }
    }

    /// On/off changes of Zigbee devices, for routines; `None` without
    /// Zigbee.
    pub fn subscribe_changes(&self) -> Option<tokio::sync::broadcast::Receiver<StateChange>> {
        match self {
            Self::Zigbee(z) | Self::Both { zigbee: z, .. } => Some(z.subscribe_changes()),
            Self::Ewelink(_) => None,
        }
    }

    /// Whether a Wi-Fi backend is available (today only eWeLink, and only
    /// when its login worked at startup).
    pub fn has_wifi_backend(&self) -> bool {
        matches!(self, Self::Ewelink(_) | Self::Both { .. })
    }

    /// Turn a Wi-Fi device on/off by the name its backend knows. The only
    /// Wi-Fi backend so far is the eWeLink cloud (Sonoff); without it
    /// this fails with a clear message.
    pub async fn set_wifi(&self, name: &str, on: bool) -> anyhow::Result<()> {
        let ewelink = match self {
            Self::Ewelink(e) => e,
            Self::Both { ewelink, .. } => ewelink,
            Self::Zigbee(_) => anyhow::bail!("no Wi-Fi backend is configured for {name}"),
        };
        ewelink_set(ewelink, name, on).await
    }

    /// Devices known locally through Zigbee2MQTT, with their last state.
    /// Never touches the eWeLink cloud, so it is cheap enough to call on
    /// every message. Zigbee2MQTT's own `bridge` topic is not a device.
    pub async fn local_devices(&self) -> Vec<DeviceInfo> {
        let zigbee = match self {
            Self::Zigbee(z) => z,
            Self::Both { zigbee, .. } => zigbee,
            Self::Ewelink(_) => return Vec::new(),
        };
        let mut devices: Vec<DeviceInfo> = zigbee
            .list_devices()
            .await
            .into_iter()
            .filter(|d| d.friendly_name != "bridge")
            .map(DeviceInfo::from_zigbee)
            .collect();
        devices.sort_by(|a, b| a.name.cmp(&b.name));
        devices
    }
}

/// Unified device record used by the rest of bmo-ai.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    /// Friendly name used to address the device.
    pub name: String,
    /// Last reported on/off state (`"ON"` / `"OFF"`), when known.
    pub state: Option<String>,
}

impl DeviceInfo {
    fn from_zigbee(d: ZigbeeDevice) -> Self {
        Self {
            name: d.friendly_name,
            state: d.state,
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
