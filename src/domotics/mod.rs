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
pub use zigbee2mqtt::{Device as ZigbeeDevice, ZigbeeClient};

use std::sync::Arc;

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

    /// Turn a device on/off by its friendly name. Tries the Zigbee
    /// path first; on failure, falls back to eWeLink.
    pub async fn set(&self, name: &str, on: bool) -> anyhow::Result<()> {
        match self {
            Self::Zigbee(z) => z.set_state(name, on).await,
            Self::Ewelink(e) => {
                let devices = e.list_devices().await?;
                let dev = devices
                    .into_iter()
                    .find(|d| d.name == name)
                    .ok_or_else(|| anyhow::anyhow!("device {} not found", name))?;
                e.set_switch(&dev.id, if on { "on" } else { "off" }).await
            }
            Self::Both { zigbee, ewelink } => {
                if let Err(err) = zigbee.set_state(name, on).await {
                    tracing::warn!(
                        "zigbee2mqtt failed for {}: {err}, falling back to ewelink",
                        name
                    );
                    let devices = ewelink.list_devices().await?;
                    let dev = devices
                        .into_iter()
                        .find(|d| d.name == name)
                        .ok_or_else(|| anyhow::anyhow!("device {} not found", name))?;
                    ewelink
                        .set_switch(&dev.id, if on { "on" } else { "off" })
                        .await
                } else {
                    Ok(())
                }
            }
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
        let devices = ewelink.list_devices().await?;
        let dev = devices
            .into_iter()
            .find(|d| d.name == name)
            .ok_or_else(|| anyhow::anyhow!("Wi-Fi device {name} not found"))?;
        ewelink.set_switch(&dev.id, if on { "on" } else { "off" }).await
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
