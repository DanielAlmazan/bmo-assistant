//! Zigbee2MQTT control via the local MQTT broker.
//!
//! Orders go to `zigbee2mqtt/<name>/set`. Zigbee2MQTT publishes the
//! device's state on `zigbee2mqtt/<name>` once the device has acknowledged
//! the command, so [`ZigbeeClient::set_states`] sends every order at once
//! and then waits for those reports: "done" means the device answered, not
//! just that a message left. All the orders travel together, so ten lights
//! take about as long as one.
//!
//! `zigbee2mqtt/bridge/state` (retained) says whether Zigbee2MQTT itself is
//! running; while it, or the broker, is down, orders fail at once instead
//! of waiting for answers that cannot come.

use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{RwLock, broadcast, watch};

use super::SetError;

/// Base topic configured in Zigbee2MQTT.
const BASE: &str = "zigbee2mqtt";
/// Topics BMO listens to: device state, device availability and whether
/// Zigbee2MQTT itself is running.
const TOPICS: [&str; 3] = [
    "zigbee2mqtt/+",
    "zigbee2mqtt/+/availability",
    "zigbee2mqtt/bridge/state",
];
/// Wait before polling the MQTT event loop again after a connection error
/// (rumqttc reconnects on the next poll).
const RECONNECT_DELAY: Duration = Duration::from_secs(2);

/// A Zigbee2MQTT device tracked by bmo-ai.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Device {
    /// Name used in Zigbee2MQTT topics.
    pub friendly_name: String,
    /// IEEE address (not filled yet).
    pub ieee_address: String,
    /// Last reported on/off state (`"ON"` / `"OFF"`).
    pub state: Option<String>,
    /// Unix seconds of the last message about this device.
    pub last_seen: Option<String>,
    /// Last availability report, when Zigbee2MQTT's availability feature
    /// is on (`None` otherwise).
    #[serde(default)]
    pub available: Option<bool>,
    /// Update number of the last state report (see [`Tracker`]); lets a
    /// waiter tell a fresh report from an old one with the same value.
    #[serde(skip)]
    state_seq: u64,
}

/// What BMO knows about Zigbee2MQTT, updated by the MQTT event loop.
#[derive(Debug, Default)]
struct Shared {
    devices: HashMap<String, Device>,
    /// Connected to the broker right now.
    broker: bool,
    /// Zigbee2MQTT's own `bridge/state`, once heard.
    bridge_online: Option<bool>,
    /// Number of messages handled so far.
    seq: u64,
}

/// A device switched state ("ON" → "OFF"), as reported by Zigbee2MQTT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateChange {
    /// Friendly name.
    pub device: String,
    /// Whether it is on now.
    pub on: bool,
}

/// How many state changes a slow listener may fall behind.
const CHANGES_CAPACITY: usize = 64;

/// Device states plus a channel that ticks on every change, so waiters
/// wake up without polling, and a broadcast of on/off changes for
/// routines.
#[derive(Clone)]
struct Tracker {
    shared: Arc<RwLock<Shared>>,
    updates: Arc<watch::Sender<u64>>,
    changes: broadcast::Sender<StateChange>,
}

impl Tracker {
    fn new() -> Self {
        Self {
            shared: Arc::new(RwLock::new(Shared::default())),
            updates: Arc::new(watch::channel(0).0),
            changes: broadcast::channel(CHANGES_CAPACITY).0,
        }
    }

    async fn set_broker(&self, connected: bool) {
        self.shared.write().await.broker = connected;
    }

    /// Record one MQTT message.
    async fn handle(&self, topic: &str, payload: &str) {
        let parts: Vec<&str> = topic.split('/').collect();
        let mut change = None;
        let mut shared = self.shared.write().await;
        shared.seq += 1;
        let seq = shared.seq;
        match parts.as_slice() {
            [BASE, "bridge", "state"] => shared.bridge_online = parse_online(payload),
            // Zigbee2MQTT's other topics are not devices.
            [BASE, "bridge", ..] => {}
            [BASE, name] => {
                let device = device_entry(&mut shared, name);
                if let Some(state) = parse_state(payload) {
                    // Only a real switch counts: not the first report, not
                    // a repeat of the same state.
                    if device
                        .state
                        .as_deref()
                        .is_some_and(|old| !old.eq_ignore_ascii_case(&state))
                    {
                        change = Some(StateChange {
                            device: name.to_string(),
                            on: state.eq_ignore_ascii_case("ON"),
                        });
                    }
                    device.state = Some(state);
                    device.state_seq = seq;
                }
            }
            [BASE, name, "availability"] => {
                device_entry(&mut shared, name).available = parse_online(payload);
            }
            _ => {}
        }
        drop(shared);
        self.updates.send_replace(seq);
        if let Some(change) = change {
            // No receivers just means no routine listens yet.
            let _ = self.changes.send(change);
        }
    }

    /// Wait until every order in `orders` is confirmed by a state report
    /// newer than `since` with the requested value, its device is reported
    /// offline, or `timeout` runs out.
    async fn wait_for(
        &self,
        orders: &[(String, bool)],
        since: u64,
        updates: &mut watch::Receiver<u64>,
        timeout: Duration,
    ) -> Vec<(String, Result<(), SetError>)> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let progress = self.progress(orders, since).await;
            if !progress.iter().any(|p| *p == Progress::Pending) {
                break;
            }
            match tokio::time::timeout_at(deadline, updates.changed()).await {
                Ok(Ok(())) => {}
                // Timed out, or the event loop is gone.
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let progress = self.progress(orders, since).await;
        orders
            .iter()
            .zip(progress)
            .map(|((name, _), progress)| {
                let result = match progress {
                    Progress::Confirmed => Ok(()),
                    Progress::Offline => Err(SetError::Offline),
                    Progress::Pending => Err(SetError::NoReply(timeout)),
                };
                (name.clone(), result)
            })
            .collect()
    }

    async fn progress(&self, orders: &[(String, bool)], since: u64) -> Vec<Progress> {
        let shared = self.shared.read().await;
        orders
            .iter()
            .map(|(name, on)| {
                let Some(device) = shared.devices.get(name) else {
                    return Progress::Pending;
                };
                let wanted = if *on { "ON" } else { "OFF" };
                let confirmed = device.state_seq > since
                    && device
                        .state
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(wanted));
                if confirmed {
                    Progress::Confirmed
                } else if device.available == Some(false) {
                    Progress::Offline
                } else {
                    Progress::Pending
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    Confirmed,
    Offline,
    Pending,
}

fn device_entry<'a>(shared: &'a mut Shared, name: &str) -> &'a mut Device {
    let device = shared
        .devices
        .entry(name.to_string())
        .or_insert_with(|| Device {
            friendly_name: name.to_string(),
            ..Device::default()
        });
    device.last_seen = Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_else(|_| "?".into()),
    );
    device
}

/// `"online"` / `"offline"`, plain (Zigbee2MQTT 1.x) or as
/// `{"state":"online"}` (2.x).
fn parse_online(payload: &str) -> Option<bool> {
    let value = match serde_json::from_str::<serde_json::Value>(payload) {
        Ok(json) => json
            .get("state")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        Err(_) => Some(payload.trim().to_owned()),
    }?;
    match value.to_ascii_lowercase().as_str() {
        "online" => Some(true),
        "offline" => Some(false),
        _ => None,
    }
}

/// The `state` field of a device report, if it has one.
fn parse_state(payload: &str) -> Option<String> {
    let json = serde_json::from_str::<serde_json::Value>(payload).ok()?;
    json.get("state")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

/// Client for the local Zigbee2MQTT broker.
#[derive(Clone)]
pub struct ZigbeeClient {
    /// Broker host.
    pub mqtt_host: String,
    /// Broker port.
    pub mqtt_port: u16,
    /// MQTT client id.
    pub client_id: String,
    client: Option<AsyncClient>,
    tracker: Tracker,
}

impl ZigbeeClient {
    /// A client that is not connected yet (see [`ZigbeeClient::connect`]).
    pub fn new(mqtt_host: impl Into<String>, mqtt_port: u16, client_id: impl Into<String>) -> Self {
        Self {
            mqtt_host: mqtt_host.into(),
            mqtt_port,
            client_id: client_id.into(),
            client: None,
            tracker: Tracker::new(),
        }
    }

    /// Start the MQTT event loop and track devices. The loop keeps
    /// reconnecting (and resubscribing) if the broker goes away.
    pub async fn connect(&mut self) -> anyhow::Result<()> {
        let mut opts = MqttOptions::new(&self.client_id, &self.mqtt_host, self.mqtt_port);
        opts.set_keep_alive(Duration::from_secs(15));

        let (client, mut eventloop) = AsyncClient::new(opts, 64);
        let tracker = self.tracker.clone();
        let subscriber = client.clone();
        tokio::spawn(async move {
            let mut healthy = true;
            loop {
                match eventloop.poll().await {
                    Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                        healthy = true;
                        tracker.set_broker(true).await;
                        // A clean session forgets subscriptions on every
                        // reconnect.
                        for topic in TOPICS {
                            if let Err(error) = subscriber.try_subscribe(topic, QoS::AtMostOnce) {
                                tracing::warn!(topic, %error, "MQTT subscribe failed");
                            }
                        }
                    }
                    Ok(Event::Incoming(Incoming::Publish(p))) => {
                        tracker
                            .handle(&p.topic, &String::from_utf8_lossy(&p.payload))
                            .await;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if healthy {
                            tracing::warn!(%error, "MQTT connection lost; retrying");
                            healthy = false;
                        }
                        tracker.set_broker(false).await;
                        tokio::time::sleep(RECONNECT_DELAY).await;
                    }
                }
            }
        });

        self.client = Some(client);
        Ok(())
    }

    /// On/off changes from now on (see [`StateChange`]).
    pub fn subscribe_changes(&self) -> broadcast::Receiver<StateChange> {
        self.tracker.changes.subscribe()
    }

    /// Known devices.
    pub async fn list_devices(&self) -> Vec<Device> {
        self.tracker
            .shared
            .read()
            .await
            .devices
            .values()
            .cloned()
            .collect()
    }

    /// Send every order at once and wait (up to `timeout`) for each device
    /// to report its new state. Results come back in the order of
    /// `orders`.
    pub async fn set_states(
        &self,
        orders: &[(String, bool)],
        timeout: Duration,
    ) -> Vec<(String, Result<(), SetError>)> {
        if orders.is_empty() {
            return Vec::new();
        }
        let all = |error: fn() -> SetError| -> Vec<(String, Result<(), SetError>)> {
            orders
                .iter()
                .map(|(name, _)| (name.clone(), Err(error())))
                .collect()
        };
        let Some(client) = &self.client else {
            return all(|| SetError::Failed(anyhow::anyhow!("MQTT client not started")));
        };
        {
            let shared = self.tracker.shared.read().await;
            if !shared.broker || shared.bridge_online == Some(false) {
                return all(|| SetError::Unreachable);
            }
        }

        let mut updates = self.tracker.updates.subscribe();
        let since = *updates.borrow_and_update();
        let mut sent = Vec::new();
        let mut failed = Vec::new();
        for (name, on) in orders {
            let payload = serde_json::json!({ "state": if *on { "ON" } else { "OFF" } });
            let topic = format!("{BASE}/{name}/set");
            // Never blocks: a full queue means the broker is not keeping up.
            match client.try_publish(topic, QoS::AtMostOnce, false, payload.to_string()) {
                Ok(()) => sent.push((name.clone(), *on)),
                Err(error) => failed.push((name.clone(), Err(SetError::Failed(error.into())))),
            }
        }
        let mut results = self
            .tracker
            .wait_for(&sent, since, &mut updates, timeout)
            .await;
        results.extend(failed);
        results.sort_by_key(|(name, _)| orders.iter().position(|(n, _)| n == name));
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orders(list: &[(&str, bool)]) -> Vec<(String, bool)> {
        list.iter().map(|(n, on)| ((*n).to_string(), *on)).collect()
    }

    #[test]
    fn online_payloads_of_both_versions() {
        assert_eq!(parse_online(r#"{"state":"online"}"#), Some(true));
        assert_eq!(parse_online(r#"{"state":"offline"}"#), Some(false));
        assert_eq!(parse_online("online"), Some(true));
        assert_eq!(parse_online("offline\n"), Some(false));
        assert_eq!(parse_online("{}"), None);
    }

    #[tokio::test]
    async fn only_real_switches_are_broadcast() {
        let tracker = Tracker::new();
        let mut changes = tracker.changes.subscribe();
        tracker
            .handle("zigbee2mqtt/salon", r#"{"state":"OFF"}"#)
            .await; // first report
        tracker
            .handle("zigbee2mqtt/salon", r#"{"state":"OFF"}"#)
            .await; // repeat
        tracker
            .handle("zigbee2mqtt/salon", r#"{"state":"ON","brightness":3}"#)
            .await;
        tracker
            .handle("zigbee2mqtt/salon", r#"{"brightness":9}"#)
            .await; // no state
        assert_eq!(
            changes.try_recv().ok(),
            Some(StateChange {
                device: "salon".into(),
                on: true
            })
        );
        assert!(changes.try_recv().is_err());
    }

    #[tokio::test]
    async fn bridge_state_is_tracked_and_not_a_device() {
        let tracker = Tracker::new();
        tracker
            .handle("zigbee2mqtt/bridge/state", r#"{"state":"offline"}"#)
            .await;
        tracker.handle("zigbee2mqtt/bridge/info", "{}").await;
        let shared = tracker.shared.read().await;
        assert_eq!(shared.bridge_online, Some(false));
        assert!(shared.devices.is_empty());
    }

    #[tokio::test]
    async fn waits_for_fresh_reports_from_every_device() {
        let tracker = Tracker::new();
        // An old report with the target value must not count.
        tracker
            .handle("zigbee2mqtt/salon", r#"{"state":"OFF"}"#)
            .await;
        let mut updates = tracker.updates.subscribe();
        let since = *updates.borrow_and_update();

        let feeder = tracker.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            feeder
                .handle("zigbee2mqtt/cocina", r#"{"state":"OFF","brightness":10}"#)
                .await;
            feeder
                .handle("zigbee2mqtt/salon", r#"{"state":"OFF"}"#)
                .await;
        });
        let started = std::time::Instant::now();
        let results = tracker
            .wait_for(
                &orders(&[("salon", false), ("cocina", false)]),
                since,
                &mut updates,
                Duration::from_secs(5),
            )
            .await;
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "returns as soon as all confirm"
        );
    }

    #[tokio::test]
    async fn silent_and_offline_devices_are_reported() {
        let tracker = Tracker::new();
        tracker
            .handle("zigbee2mqtt/patio/availability", r#"{"state":"offline"}"#)
            .await;
        let mut updates = tracker.updates.subscribe();
        let since = *updates.borrow_and_update();
        let feeder = tracker.clone();
        tokio::spawn(async move {
            // Wrong value: the device did not do what was asked.
            feeder
                .handle("zigbee2mqtt/entrada", r#"{"state":"OFF"}"#)
                .await;
        });
        let results = tracker
            .wait_for(
                &orders(&[("entrada", true), ("patio", true), ("garaje", true)]),
                since,
                &mut updates,
                Duration::from_millis(80),
            )
            .await;
        let kinds: Vec<String> = results
            .iter()
            .map(|(name, r)| match r {
                Ok(()) => format!("{name}: ok"),
                Err(SetError::Offline) => format!("{name}: offline"),
                Err(SetError::NoReply(_)) => format!("{name}: no reply"),
                Err(other) => format!("{name}: {other}"),
            })
            .collect();
        assert_eq!(
            kinds,
            ["entrada: no reply", "patio: offline", "garaje: no reply"]
        );
    }

    #[tokio::test]
    async fn orders_fail_at_once_while_zigbee2mqtt_is_down() {
        let mut client = ZigbeeClient::new("127.0.0.1", 9, "test");
        client.client = Some(AsyncClient::new(MqttOptions::new("test", "127.0.0.1", 9), 4).0);
        client.tracker.set_broker(true).await;
        client
            .tracker
            .handle("zigbee2mqtt/bridge/state", r#"{"state":"offline"}"#)
            .await;
        let started = std::time::Instant::now();
        let results = client
            .set_states(&orders(&[("salon", true)]), Duration::from_secs(5))
            .await;
        assert!(
            matches!(results.as_slice(), [(_, Err(SetError::Unreachable))]),
            "{results:?}"
        );
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(
            client
                .set_states(&[], Duration::from_secs(5))
                .await
                .is_empty()
        );
    }
}
