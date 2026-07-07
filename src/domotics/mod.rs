//! Domotics — unified device control for bmo-ai.
//!
//! Supports two backends:
//! - **Zigbee2MQTT** (local MQTT): for devices paired to the Sonoff
//!   Dongle-E connected to the RPi.
//! - **eWeLink** (cloud): for devices paired to the ZB Bridge-U
//!   controlled via the eWeLink cloud API. Used as a fallback.

mod ewelink;
mod zigbee2mqtt;

pub use ewelink::{Device as EwelinkDevice, EwelinkClient};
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
                e.set_switch(&dev.id, if on { "on" } else { "off" })
                    .await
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

    /// List all known devices.
    pub async fn devices(&self) -> Vec<DeviceInfo> {
        match self {
            Self::Zigbee(z) => z
                .list_devices()
                .await
                .into_iter()
                .map(DeviceInfo::from_zigbee)
                .collect(),
            Self::Ewelink(e) => match e.list_devices().await {
                Ok(devs) => devs.into_iter().map(DeviceInfo::from_ewelink).collect(),
                Err(_) => vec![],
            },
            Self::Both { zigbee, ewelink } => {
                let mut out: Vec<DeviceInfo> = zigbee
                    .list_devices()
                    .await
                    .into_iter()
                    .map(DeviceInfo::from_zigbee)
                    .collect();
                if let Ok(devs) = ewelink.list_devices().await {
                    out.extend(devs.into_iter().map(DeviceInfo::from_ewelink));
                }
                out
            }
        }
    }
}

/// Unified device record used by the rest of bmo-ai.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub source: &'static str,
    pub state: Option<String>,
}

impl DeviceInfo {
    fn from_zigbee(d: ZigbeeDevice) -> Self {
        Self {
            name: d.friendly_name,
            source: "zigbee2mqtt",
            state: d.state,
        }
    }

    fn from_ewelink(d: EwelinkDevice) -> Self {
        Self {
            name: d.name,
            source: "ewelink",
            state: d.params.and_then(|p| {
                p.get("switch").and_then(|v| v.as_str().map(String::from))
            }),
        }
    }
}
