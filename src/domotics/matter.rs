//! Matter devices through a local python-matter-server.
//!
//! [python-matter-server](https://github.com/home-assistant-libs/python-matter-server)
//! is the Matter controller (it owns the fabric and the CHIP SDK); BMO is
//! one more client of its WebSocket API, usually `ws://127.0.0.1:5580/ws`.
//! The usual setup is a Matter bridge, such as the Sonoff ZBBridge-U, that
//! publishes its Zigbee devices as bridged endpoints. Matter allows several
//! controllers on one device, so the same bridge can stay paired with Alexa
//! (or any other controller) at the same time.
//!
//! On connect BMO sends `start_listening`, which answers with every node and
//! its attribute cache, then streams `attribute_updated` / `node_updated`
//! events. Every endpoint with an On/Off cluster (`<ep>/6/0`) is a device,
//! named by the bridge's label for it (see [`devices`]). Orders are
//! `device_command` calls to that cluster; "done" means the server accepted
//! the command and the On/Off attribute now has the requested value, as
//! with Zigbee2MQTT. While the server is unreachable orders fail at once,
//! and the connection is retried in the background.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{RwLock, broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

use super::{KindHint, SetError, StateChange};

/// Matter On/Off cluster id.
const ON_OFF_CLUSTER: u64 = 6;
/// Descriptor cluster: `PartsList` (attribute 3) of an endpoint.
const PARTS_LIST: &str = "29/3";
/// Bridged Device Basic Information: `NodeLabel` (5), `ProductName` (3),
/// `Reachable` (17).
const BRIDGED_LABEL: &str = "57/5";
const BRIDGED_PRODUCT: &str = "57/3";
const BRIDGED_REACHABLE: &str = "57/17";
/// BridgedDeviceBasicInformation UniqueID.
const BRIDGED_UNIQUE_ID: &str = "57/18";
/// Descriptor cluster: `DeviceTypeList` (attribute 0) of an endpoint.
const DEVICE_TYPES: &str = "29/0";
/// Basic Information of the node itself (on endpoint 0): `NodeLabel`,
/// `ProductName`.
const NODE_LABEL: &str = "40/5";
const NODE_PRODUCT: &str = "40/3";
/// Message id of the `start_listening` call.
const START_ID: &str = "start_listening";
/// Reconnection backoff.
const RECONNECT_MIN: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
/// Requests queued while a command is in flight.
const REQUEST_QUEUE: usize = 32;
/// How many state changes a slow listener may fall behind.
const CHANGES_CAPACITY: usize = 64;

/// One switchable Matter endpoint, as BMO sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Name used to address it: the bridge's label, plus the endpoint
    /// number when two devices share a label ("Outlet_1 (5)").
    pub name: String,
    /// Matter node id (the bridge, for bridged devices).
    pub node_id: u64,
    /// Endpoint with the On/Off cluster.
    pub endpoint: u64,
    /// Last known On/Off value.
    pub on: Option<bool>,
    /// Whether the node is up and the bridge reports the device reachable.
    pub reachable: bool,
    /// What it probably is (see [`Node::kind_hint`]).
    pub kind_hint: Option<KindHint>,
    /// The bridge's unique id for it (BridgedDeviceBasicInformation
    /// UniqueID, e.g. `0x4c97…_toggle_2`): stays the same when the bridge
    /// renumbers endpoints or two labels start to clash, unlike `name`.
    pub uid: Option<String>,
}

/// Cached state of one node.
#[derive(Debug, Clone, Default, PartialEq)]
struct Node {
    available: bool,
    /// `"<endpoint>/<cluster>/<attribute>"` → value.
    attributes: HashMap<String, Value>,
}

impl Node {
    fn attr(&self, endpoint: u64, path: &str) -> Option<&Value> {
        self.attributes.get(&format!("{endpoint}/{path}"))
    }

    fn text(&self, endpoint: u64, path: &str) -> Option<String> {
        self.attr(endpoint, path)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }

    /// Endpoints whose `PartsList` contains `endpoint` (composed devices
    /// keep the label on the parent).
    fn parents_of(&self, endpoint: u64) -> impl Iterator<Item = u64> + '_ {
        self.attributes.iter().filter_map(move |(path, value)| {
            let parent = path.strip_suffix(&format!("/{PARTS_LIST}"))?.parse().ok()?;
            let parts = value.as_array()?;
            (parent != 0 && parts.iter().any(|p| p.as_u64() == Some(endpoint))).then_some(parent)
        })
    }

    /// Label for an endpoint: its own bridged label, its parent's, its
    /// product name, then the node's.
    fn label(&self, node_id: u64, endpoint: u64) -> String {
        let mut parents: Vec<u64> = self.parents_of(endpoint).collect();
        parents.sort_unstable();
        std::iter::once(endpoint)
            .chain(parents)
            .find_map(|ep| {
                self.text(ep, BRIDGED_LABEL)
                    .or_else(|| self.text(ep, BRIDGED_PRODUCT))
            })
            .or_else(|| self.text(0, NODE_LABEL))
            .or_else(|| self.text(0, NODE_PRODUCT))
            .unwrap_or_else(|| format!("Matter {node_id}-{endpoint}"))
    }

    /// `Reachable` of the endpoint or of a parent; unknown counts as yes.
    fn reachable(&self, endpoint: u64) -> bool {
        std::iter::once(endpoint)
            .chain(self.parents_of(endpoint))
            .find_map(|ep| self.attr(ep, BRIDGED_REACHABLE).and_then(Value::as_bool))
            .unwrap_or(true)
    }

    /// What the endpoint probably is. A specific Matter device type wins
    /// (lights, on/off switch, dimmable plug); bridges publish every plain
    /// relay as an "On/Off Plug-in Unit" whatever it drives, so after that
    /// the product name of known models decides.
    fn kind_hint(&self, endpoint: u64) -> Option<KindHint> {
        let types: Vec<u64> = self
            .attr(endpoint, DEVICE_TYPES)
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|t| t.get("0").and_then(Value::as_u64))
                    .collect()
            })
            .unwrap_or_default();
        if types.iter().any(|t| LIGHT_TYPES.contains(t)) {
            return Some(KindHint::Light);
        }
        if types.contains(&ON_OFF_SWITCH_TYPE) {
            return Some(KindHint::Switch);
        }
        if types.contains(&DIMMABLE_PLUG_TYPE) {
            return Some(KindHint::Plug);
        }
        let mut parents: Vec<u64> = self.parents_of(endpoint).collect();
        parents.sort_unstable();
        std::iter::once(endpoint)
            .chain(parents)
            .find_map(|ep| self.text(ep, BRIDGED_PRODUCT))
            .and_then(|product| model_kind(&product))
    }

    /// Endpoints (other than 0) that have the On/Off attribute.
    fn on_off_endpoints(&self) -> Vec<u64> {
        let suffix = format!("/{ON_OFF_CLUSTER}/0");
        let mut endpoints: Vec<u64> = self
            .attributes
            .keys()
            .filter_map(|path| path.strip_suffix(&suffix)?.parse().ok())
            .filter(|ep| *ep != 0)
            .collect();
        endpoints.sort_unstable();
        endpoints.dedup();
        endpoints
    }
}

/// Matter device types of lights: on/off, dimmable, color temperature,
/// extended color.
const LIGHT_TYPES: [u64; 4] = [256, 257, 268, 269];
/// "On/Off Light Switch".
const ON_OFF_SWITCH_TYPE: u64 = 259;
/// "Dimmable Plug-In Unit" (the plain "On/Off Plug-in Unit", 266, is what
/// bridges use for any relay, so it says nothing).
const DIMMABLE_PLUG_TYPE: u64 = 267;

/// Kind of known models by product name (Sonoff so far): in-wall relays
/// behind a light (ZBMINI…), wall switches and multi-channel relays
/// (ZBM5…, MINI-ZB…) and plugs (S26/S40/S60…).
fn model_kind(product: &str) -> Option<KindHint> {
    let product = product.trim().to_ascii_uppercase();
    if product.starts_with("ZBMINI") {
        Some(KindHint::Light)
    } else if product.starts_with("ZBM5") || product.starts_with("MINI-ZB") {
        Some(KindHint::Switch)
    } else if ["S26", "S40", "S60"].iter().any(|p| product.starts_with(p)) {
        Some(KindHint::Plug)
    } else {
        None
    }
}

/// Parse a node object from the server (`node_id`, `available`,
/// `attributes`).
fn parse_node(value: &Value) -> Option<(u64, Node)> {
    let node_id = value.get("node_id")?.as_u64()?;
    let attributes = value
        .get("attributes")?
        .as_object()?
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let available = value
        .get("available")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some((
        node_id,
        Node {
            available,
            attributes,
        },
    ))
}

/// Every switchable endpoint of every node, with unique names: devices
/// that share a label get the endpoint number appended ("Outlet_1 (5)"),
/// or node and endpoint when there are several nodes.
fn devices(nodes: &BTreeMap<u64, Node>) -> Vec<Device> {
    let mut found: Vec<Device> = nodes
        .iter()
        .flat_map(|(&node_id, node)| {
            node.on_off_endpoints()
                .into_iter()
                .map(move |endpoint| Device {
                    name: node.label(node_id, endpoint),
                    node_id,
                    endpoint,
                    on: node
                        .attr(endpoint, &format!("{ON_OFF_CLUSTER}/0"))
                        .and_then(Value::as_bool),
                    reachable: node.available && node.reachable(endpoint),
                    kind_hint: node.kind_hint(endpoint),
                    uid: node.text(endpoint, BRIDGED_UNIQUE_ID),
                })
        })
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for device in &found {
        *counts.entry(device.name.to_lowercase()).or_default() += 1;
    }
    let several_nodes = nodes.len() > 1;
    for device in &mut found {
        if counts
            .get(&device.name.to_lowercase())
            .copied()
            .unwrap_or(0)
            > 1
        {
            device.name = if several_nodes {
                format!("{} ({}.{})", device.name, device.node_id, device.endpoint)
            } else {
                format!("{} ({})", device.name, device.endpoint)
            };
        }
    }
    found
}

/// What BMO knows about the Matter server, updated by the connection task.
#[derive(Debug, Default)]
struct Shared {
    nodes: BTreeMap<u64, Node>,
    /// Connected and listening right now.
    connected: bool,
}

/// Node cache plus a channel that ticks on every change (so waiters wake
/// up without polling) and a broadcast of on/off changes for routines.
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

    fn tick(&self) {
        self.updates.send_modify(|n| *n = n.wrapping_add(1));
    }

    async fn set_connected(&self, connected: bool) {
        self.shared.write().await.connected = connected;
        self.tick();
    }

    /// Replace the whole cache with `start_listening`'s answer.
    async fn replace_all(&self, nodes: &Value) {
        let parsed: BTreeMap<u64, Node> = nodes
            .as_array()
            .map(|list| list.iter().filter_map(parse_node).collect())
            .unwrap_or_default();
        let mut shared = self.shared.write().await;
        shared.nodes = parsed;
        shared.connected = true;
        drop(shared);
        self.tick();
    }

    /// Apply one server event.
    async fn event(&self, name: &str, data: &Value) {
        let mut change = None;
        let mut shared = self.shared.write().await;
        match name {
            "attribute_updated" => {
                let (Some(node_id), Some(path)) = (
                    data.get(0).and_then(Value::as_u64),
                    data.get(1).and_then(Value::as_str),
                ) else {
                    return;
                };
                let value = data.get(2).cloned().unwrap_or(Value::Null);
                let Some(node) = shared.nodes.get_mut(&node_id) else {
                    return;
                };
                let old = node.attributes.insert(path.to_string(), value.clone());
                change = on_off_change(path, old.as_ref(), &value).and_then(|(endpoint, on)| {
                    devices(&shared.nodes)
                        .into_iter()
                        .find(|d| d.node_id == node_id && d.endpoint == endpoint)
                        .map(|d| StateChange { device: d.name, on })
                });
            }
            "node_added" | "node_updated" => {
                if let Some((node_id, node)) = parse_node(data) {
                    shared.nodes.insert(node_id, node);
                }
            }
            "node_removed" => {
                if let Some(node_id) = data.as_u64() {
                    shared.nodes.remove(&node_id);
                }
            }
            _ => return,
        }
        drop(shared);
        self.tick();
        if let Some(change) = change {
            // No receivers just means no routine listens yet.
            let _ = self.changes.send(change);
        }
    }
}

/// `(endpoint, on)` when an update of `path` is a real On/Off switch (not
/// the first value, not a repeat).
fn on_off_change(path: &str, old: Option<&Value>, new: &Value) -> Option<(u64, bool)> {
    let endpoint = path
        .strip_suffix(&format!("/{ON_OFF_CLUSTER}/0"))?
        .parse()
        .ok()?;
    let (old, new) = (old?.as_bool()?, new.as_bool()?);
    (old != new).then_some((endpoint, new))
}

/// One API call waiting to be sent, with where its answer goes.
struct Request {
    message: Value,
    id: String,
    reply: oneshot::Sender<Result<Value, String>>,
}

/// Client of a python-matter-server WebSocket.
#[derive(Clone)]
pub struct MatterClient {
    tracker: Tracker,
    requests: mpsc::Sender<Request>,
}

impl MatterClient {
    /// Whether the connection to the Matter server is up right now.
    pub async fn is_connected(&self) -> bool {
        self.tracker.shared.read().await.connected
    }

    /// Start the connection task for `url` (`ws://host:port/ws`). It keeps
    /// reconnecting while the server is away.
    pub fn start(url: impl Into<String>) -> Self {
        let url = url.into();
        let tracker = Tracker::new();
        let (requests, queue) = mpsc::channel(REQUEST_QUEUE);
        tokio::spawn(run(url, tracker.clone(), queue));
        Self { tracker, requests }
    }

    /// On/off changes from now on (see [`StateChange`]).
    pub fn subscribe_changes(&self) -> broadcast::Receiver<StateChange> {
        self.tracker.changes.subscribe()
    }

    /// Known devices with their last state; kept while the server is away.
    pub async fn list_devices(&self) -> Vec<Device> {
        devices(&self.tracker.shared.read().await.nodes)
    }

    /// Send every order at once and wait (up to `timeout`) until each
    /// device reports the requested state. Results come back in the order
    /// of `orders`.
    pub async fn set_states(
        &self,
        orders: &[(String, bool)],
        timeout: Duration,
    ) -> Vec<(String, Result<(), SetError>)> {
        let deadline = tokio::time::Instant::now() + timeout;
        let (connected, known) = {
            let shared = self.tracker.shared.read().await;
            (shared.connected, devices(&shared.nodes))
        };
        let mut updates = self.tracker.updates.subscribe();
        let calls = orders.iter().map(|(name, on)| {
            let device = known.iter().find(|d| d.name == *name).cloned();
            async move {
                let result = match device {
                    _ if !connected => Err(SetError::Unreachable),
                    None => Err(SetError::Failed(anyhow::anyhow!(
                        "unknown Matter device {name}"
                    ))),
                    Some(d) if !d.reachable => Err(SetError::Offline),
                    Some(d) => self
                        .command(&d, *on, deadline)
                        .await
                        .map(|()| d)
                        .map_err(SetError::Failed),
                };
                (name.clone(), *on, result)
            }
        });
        let sent = futures::future::join_all(calls).await;

        // Wait for the On/Off attribute to follow.
        loop {
            let current = self.list_devices().await;
            let pending = sent
                .iter()
                .any(|(_, on, result)| matches!(result, Ok(d) if !confirmed(&current, d, *on)));
            if !pending {
                break;
            }
            match tokio::time::timeout_at(deadline, updates.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let current = self.list_devices().await;
        sent.into_iter()
            .map(|(name, on, result)| {
                let result = match result {
                    Ok(d) if confirmed(&current, &d, on) => Ok(()),
                    Ok(_) => Err(SetError::NoReply(timeout)),
                    Err(error) => Err(error),
                };
                (name, result)
            })
            .collect()
    }

    /// Send `On`/`Off` to one device and wait for the server's answer.
    async fn command(
        &self,
        device: &Device,
        on: bool,
        deadline: tokio::time::Instant,
    ) -> anyhow::Result<()> {
        let id = uuid::Uuid::new_v4().to_string();
        let message = json!({
            "message_id": id,
            "command": "device_command",
            "args": {
                "node_id": device.node_id,
                "endpoint_id": device.endpoint,
                "cluster_id": ON_OFF_CLUSTER,
                "command_name": if on { "On" } else { "Off" },
                "payload": {},
            },
        });
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request { message, id, reply })
            .await
            .map_err(|_| anyhow::anyhow!("the Matter connection task stopped"))?;
        match tokio::time::timeout_at(deadline, answer).await {
            Ok(Ok(Ok(_))) => Ok(()),
            Ok(Ok(Err(details))) => Err(anyhow::anyhow!("Matter command failed: {details}")),
            Ok(Err(_)) => Err(anyhow::anyhow!("the Matter connection was lost")),
            Err(_) => Err(anyhow::anyhow!("the Matter server did not answer in time")),
        }
    }
}

/// Whether `device` now has the requested On/Off value.
fn confirmed(current: &[Device], device: &Device, on: bool) -> bool {
    current
        .iter()
        .find(|d| d.node_id == device.node_id && d.endpoint == device.endpoint)
        .is_some_and(|d| d.on == Some(on))
}

/// Connection task: connect, listen, reconnect with backoff, until the
/// client is dropped.
async fn run(url: String, tracker: Tracker, mut queue: mpsc::Receiver<Request>) {
    let mut delay = RECONNECT_MIN;
    let mut warned = false;
    loop {
        match tokio_tungstenite::connect_async(url.as_str()).await {
            Ok((socket, _)) => {
                tracing::info!(%url, "Matter server connected");
                delay = RECONNECT_MIN;
                warned = false;
                match session(socket, &tracker, &mut queue).await {
                    Ok(()) => return, // the client is gone
                    Err(error) => tracing::warn!(%error, "Matter server connection lost; retrying"),
                }
            }
            Err(error) => {
                if !warned {
                    tracing::warn!(%url, %error, "Matter server unreachable; retrying in the background");
                    warned = true;
                }
            }
        }
        tracker.set_connected(false).await;
        // Orders sent while disconnected fail instead of waiting.
        let sleep = tokio::time::sleep(delay);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                () = &mut sleep => break,
                request = queue.recv() => match request {
                    Some(request) => {
                        if request.reply.send(Err("not connected".into())).is_err() {
                            tracing::debug!("Matter request abandoned while disconnected");
                        }
                    }
                    None => return,
                },
            }
        }
        delay = (delay * 2).min(RECONNECT_MAX);
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// One connection: start listening, then relay requests and events.
/// `Ok(())` means the client was dropped; errors mean reconnect.
async fn session(
    socket: Socket,
    tracker: &Tracker,
    queue: &mut mpsc::Receiver<Request>,
) -> anyhow::Result<()> {
    let (mut write, mut read) = socket.split();
    let start = json!({ "message_id": START_ID, "command": "start_listening", "args": {} });
    write.send(Message::text(start.to_string())).await?;
    let mut pending: HashMap<String, oneshot::Sender<Result<Value, String>>> = HashMap::new();
    let outcome = loop {
        tokio::select! {
            incoming = read.next() => {
                let message = match incoming {
                    Some(Ok(message)) => message,
                    Some(Err(error)) => break Err(error.into()),
                    None => break Err(anyhow::anyhow!("closed by the server")),
                };
                match message {
                    Message::Text(text) => handle_text(text.as_str(), tracker, &mut pending).await,
                    Message::Ping(data) => write.send(Message::Pong(data)).await?,
                    Message::Close(_) => break Err(anyhow::anyhow!("closed by the server")),
                    _ => {}
                }
            }
            request = queue.recv() => {
                let Some(request) = request else { break Ok(()) };
                match write.send(Message::text(request.message.to_string())).await {
                    Ok(()) => { pending.insert(request.id, request.reply); }
                    Err(error) => {
                        if request.reply.send(Err(error.to_string())).is_err() {
                            tracing::debug!("Matter request abandoned");
                        }
                        break Err(error.into());
                    }
                }
            }
        }
    };
    for (_, reply) in pending.drain() {
        if reply.send(Err("connection lost".into())).is_err() {
            tracing::debug!("Matter request abandoned");
        }
    }
    outcome
}

/// Route one text frame: a call's result, an event, or the server info.
async fn handle_text(
    text: &str,
    tracker: &Tracker,
    pending: &mut HashMap<String, oneshot::Sender<Result<Value, String>>>,
) {
    let Ok(message) = serde_json::from_str::<Value>(text) else {
        tracing::warn!("Matter server sent invalid JSON");
        return;
    };
    if let Some(event) = message.get("event").and_then(Value::as_str) {
        tracker
            .event(event, message.get("data").unwrap_or(&Value::Null))
            .await;
        return;
    }
    let Some(id) = message.get("message_id").and_then(Value::as_str) else {
        return; // the server info sent on connect
    };
    let error = message.get("error_code").map(|code| {
        let details = message.get("details").and_then(Value::as_str).unwrap_or("");
        format!("error {code} {details}").trim().to_string()
    });
    if id == START_ID {
        match error {
            Some(error) => tracing::warn!(%error, "Matter start_listening failed"),
            None => {
                tracker
                    .replace_all(message.get("result").unwrap_or(&Value::Null))
                    .await;
                let count = devices(&tracker.shared.read().await.nodes).len();
                tracing::info!(devices = count, "Matter devices loaded");
            }
        }
        return;
    }
    if let Some(reply) = pending.remove(id) {
        let result = match error {
            Some(error) => Err(error),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        if reply.send(result).is_err() {
            tracing::debug!("Matter answer arrived after its order gave up");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bridge shaped like the Sonoff ZBBridge-U: two plain devices, two
    /// channels with the same label and a composed plug (label on the
    /// parent endpoint).
    fn bridge() -> Value {
        json!({
            "node_id": 1,
            "available": true,
            "attributes": {
                "0/40/3": "ZBBridge-U",
                "1/29/3": [3, 5, 10, 17, 18],
                "3/57/5": "Luz despacho", "3/6/0": false, "3/57/3": "ZBMINIL2",
                "3/29/0": [{"0": 19, "1": 1}, {"0": 266, "1": 1}],
                "5/57/5": "Outlet_1", "5/6/0": false, "5/57/3": "MINI-ZB2GS",
                "10/57/5": "Outlet_1", "10/6/0": true, "10/57/17": false,
                "17/29/3": [18], "17/57/5": "Monitor", "17/57/3": "S60ZBTPF",
                "18/6/0": true, "18/29/0": [{"0": 266, "1": 1}],
            }
        })
    }

    fn nodes(list: &[Value]) -> BTreeMap<u64, Node> {
        list.iter().filter_map(parse_node).collect()
    }

    #[test]
    fn bridged_endpoints_become_named_devices() {
        let found = devices(&nodes(&[bridge()]));
        let summary: Vec<(String, u64, Option<bool>, bool)> = found
            .into_iter()
            .map(|d| (d.name, d.endpoint, d.on, d.reachable))
            .collect();
        assert_eq!(
            summary,
            [
                ("Luz despacho".to_string(), 3, Some(false), true),
                ("Outlet_1 (5)".to_string(), 5, Some(false), true),
                ("Outlet_1 (10)".to_string(), 10, Some(true), false),
                ("Monitor".to_string(), 18, Some(true), true),
            ]
        );
    }

    #[test]
    fn kinds_come_from_specific_device_types_or_known_models() {
        let mut node = bridge();
        node["attributes"]["10/29/0"] = json!([{"0": 19, "1": 1}, {"0": 257, "1": 1}]);
        let kinds: Vec<(u64, Option<KindHint>)> = devices(&nodes(&[node]))
            .into_iter()
            .map(|d| (d.endpoint, d.kind_hint))
            .collect();
        assert_eq!(
            kinds,
            [
                (3, Some(KindHint::Light)),  // ZBMINIL2, plain 266
                (5, Some(KindHint::Switch)), // MINI-ZB2GS
                (10, Some(KindHint::Light)), // dimmable light type
                (18, Some(KindHint::Plug)),  // the parent's S60ZBTPF
            ]
        );
        assert_eq!(model_kind("Unknown 9000"), None);
    }

    #[test]
    fn an_unavailable_node_makes_its_devices_unreachable() {
        let mut node = bridge();
        node["available"] = json!(false);
        assert!(devices(&nodes(&[node])).iter().all(|d| !d.reachable));
    }

    #[test]
    fn unlabelled_endpoints_fall_back_to_the_node_name() {
        let node = json!({"node_id": 7, "available": true,
            "attributes": {"0/40/3": "Plug", "1/6/0": false}});
        assert_eq!(devices(&nodes(&[node]))[0].name, "Plug");
    }

    #[tokio::test]
    async fn only_real_switches_are_broadcast() {
        let tracker = Tracker::new();
        tracker.replace_all(&json!([bridge()])).await;
        let mut changes = tracker.changes.subscribe();
        tracker
            .event("attribute_updated", &json!([1, "3/6/0", false]))
            .await; // repeat
        tracker
            .event("attribute_updated", &json!([1, "3/57/17", true]))
            .await; // not on/off
        tracker
            .event("attribute_updated", &json!([1, "18/6/0", false]))
            .await;
        assert_eq!(
            changes.try_recv().ok(),
            Some(StateChange {
                device: "Monitor".into(),
                on: false
            })
        );
        assert!(changes.try_recv().is_err());
        let current = devices(&tracker.shared.read().await.nodes);
        assert_eq!(
            current.iter().find(|d| d.endpoint == 18).and_then(|d| d.on),
            Some(false)
        );
    }

    #[tokio::test]
    async fn node_updates_and_removals_replace_the_cache() {
        let tracker = Tracker::new();
        tracker.replace_all(&json!([bridge()])).await;
        let mut renamed = bridge();
        renamed["attributes"]["3/57/5"] = json!("Luz estudio");
        tracker.event("node_updated", &renamed).await;
        let names: Vec<String> = devices(&tracker.shared.read().await.nodes)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(names.contains(&"Luz estudio".to_string()), "{names:?}");
        tracker.event("node_removed", &json!(1)).await;
        assert!(devices(&tracker.shared.read().await.nodes).is_empty());
    }

    #[tokio::test]
    async fn orders_fail_at_once_without_a_server() {
        let tracker = Tracker::new();
        tracker.replace_all(&json!([bridge()])).await;
        tracker.set_connected(false).await;
        let (requests, _queue) = mpsc::channel(1);
        let client = MatterClient { tracker, requests };
        let started = std::time::Instant::now();
        let results = client
            .set_states(&[("Luz despacho".into(), true)], Duration::from_secs(5))
            .await;
        assert!(
            matches!(results.as_slice(), [(_, Err(SetError::Unreachable))]),
            "{results:?}"
        );
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn orders_wait_for_the_attribute_and_report_offline_devices() {
        let tracker = Tracker::new();
        tracker.replace_all(&json!([bridge()])).await;
        let (requests, mut queue) = mpsc::channel::<Request>(4);
        let client = MatterClient {
            tracker: tracker.clone(),
            requests,
        };
        // A fake server: accept each command, then report the new value.
        tokio::spawn(async move {
            while let Some(request) = queue.recv().await {
                let args = &request.message["args"];
                let endpoint = args["endpoint_id"].as_u64().unwrap_or_default();
                let on = args["command_name"] == "On";
                let _ = request.reply.send(Ok(Value::Null));
                tracker
                    .event(
                        "attribute_updated",
                        &json!([1, format!("{endpoint}/6/0"), on]),
                    )
                    .await;
            }
        });
        let results = client
            .set_states(
                &[
                    ("Luz despacho".into(), true),
                    ("Outlet_1 (10)".into(), false),
                    ("garaje".into(), true),
                ],
                Duration::from_secs(2),
            )
            .await;
        let kinds: Vec<String> = results
            .iter()
            .map(|(name, r)| match r {
                Ok(()) => format!("{name}: ok"),
                Err(SetError::Offline) => format!("{name}: offline"),
                Err(other) => format!("{name}: {other}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "Luz despacho: ok",
                "Outlet_1 (10): offline",
                "garaje: unknown Matter device garaje"
            ]
        );
    }

    #[test]
    fn on_off_changes_need_a_previous_different_value() {
        assert_eq!(
            on_off_change("3/6/0", Some(&json!(false)), &json!(true)),
            Some((3, true))
        );
        assert_eq!(
            on_off_change("3/6/0", Some(&json!(true)), &json!(true)),
            None
        );
        assert_eq!(on_off_change("3/6/0", None, &json!(true)), None);
        assert_eq!(on_off_change("3/8/0", Some(&json!(1)), &json!(2)), None);
    }

    /// Lists the devices of a real server (read only: nothing is switched).
    /// `BMO_MATTER_URL` picks the server (default `ws://127.0.0.1:5580/ws`):
    /// `cargo test --features hw-tests lists_a_real_server -- --nocapture`
    #[cfg(feature = "hw-tests")]
    #[tokio::test]
    async fn lists_a_real_servers_devices() {
        let url = std::env::var("BMO_MATTER_URL")
            .unwrap_or_else(|_| "ws://127.0.0.1:5580/ws".to_string());
        let client = MatterClient::start(url);
        let mut updates = client.tracker.updates.subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while !client.tracker.shared.read().await.connected {
            if tokio::time::timeout_at(deadline, updates.changed())
                .await
                .is_err()
            {
                panic!("the Matter server did not answer");
            }
        }
        let found = client.list_devices().await;
        for d in &found {
            println!(
                "{:<24} node {} ep {:<3} on={:?} reachable={}",
                d.name, d.node_id, d.endpoint, d.on, d.reachable
            );
        }
        assert!(!found.is_empty(), "no devices");
    }
}
