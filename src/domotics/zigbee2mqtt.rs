//! Zigbee2MQTT control via local MQTT broker.
//!
//! Controls devices paired to the Sonoff Dongle-E. The ZB Bridge-U
//! is not used here — this is for the local RPi path.

use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// A Zigbee2MQTT device tracked by bmo-ai.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub friendly_name: String,
    pub ieee_address: String,
    pub state: Option<String>,
    pub last_seen: Option<String>,
}

/// Client for the local Zigbee2MQTT broker.
pub struct ZigbeeClient {
    pub mqtt_host: String,
    pub mqtt_port: u16,
    pub client_id: String,
    pub client: Option<AsyncClient>,
    pub devices: Arc<RwLock<HashMap<String, Device>>>,
}

impl Clone for ZigbeeClient {
    fn clone(&self) -> Self {
        Self {
            mqtt_host: self.mqtt_host.clone(),
            mqtt_port: self.mqtt_port,
            client_id: self.client_id.clone(),
            client: self.client.clone(),
            devices: self.devices.clone(),
        }
    }
}

impl ZigbeeClient {
    pub fn new(mqtt_host: impl Into<String>, mqtt_port: u16, client_id: impl Into<String>) -> Self {
        Self {
            mqtt_host: mqtt_host.into(),
            mqtt_port,
            client_id: client_id.into(),
            client: None,
            devices: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Connect to the broker and start tracking devices.
    pub async fn connect(&mut self) -> anyhow::Result<()> {
        let mut opts = MqttOptions::new(&self.client_id, &self.mqtt_host, self.mqtt_port);
        opts.set_keep_alive(std::time::Duration::from_secs(15));

        let (client, mut eventloop) = AsyncClient::new(opts, 16);
        // Device state is published on the base topic `zigbee2mqtt/<name>`;
        // `<name>/availability` only says whether it is online.
        client
            .subscribe("zigbee2mqtt/+", QoS::AtMostOnce)
            .await?;
        client
            .subscribe("zigbee2mqtt/+/availability", QoS::AtMostOnce)
            .await?;

        let devices = self.devices.clone();
        tokio::spawn(async move {
            while let Ok(event) = eventloop.poll().await {
                if let Event::Incoming(Incoming::Publish(p)) = event {
                    let topic = p.topic.clone();
                    let payload = String::from_utf8_lossy(&p.payload).to_string();
                    let parts: Vec<&str> = topic.split('/').collect();
                    let is_state = parts.len() == 2;
                    // Zigbee2MQTT's own topics are not devices.
                    if let Some(name) = parts.get(1).copied().filter(|n| *n != "bridge") {
                        let mut devs = devices.write().await;
                        let entry = devs.entry(name.to_string()).or_insert_with(|| Device {
                            friendly_name: name.to_string(),
                            ieee_address: String::new(),
                            state: None,
                            last_seen: None,
                        });
                        if is_state {
                            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&payload) {
                                if let Some(state) = json.get("state").and_then(|v| v.as_str()) {
                                    entry.state = Some(state.to_string());
                                }
                            }
                        }
                        entry.last_seen = Some(
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs().to_string())
                                .unwrap_or_else(|_| "?".into()),
                        );
                    }
                }
            }
        });

        self.client = Some(client);
        Ok(())
    }

    /// List known device names.
    pub async fn list_devices(&self) -> Vec<Device> {
        self.devices.read().await.values().cloned().collect()
    }

    /// Turn a device on or off.
    pub async fn set_state(&self, friendly_name: &str, on: bool) -> anyhow::Result<()> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("MQTT not connected"))?;
        let payload = serde_json::json!({ "state": if on { "ON" } else { "OFF" } });
        let topic = format!("zigbee2mqtt/{}/set", friendly_name);
        client
            .publish(topic, QoS::AtMostOnce, false, payload.to_string())
            .await?;
        Ok(())
    }
}
