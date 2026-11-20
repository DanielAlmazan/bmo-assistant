//! Web API for the command catalogue, edited from the "Rutinas" page
//! (`/rutinas`, served from `web/`): rooms, devices (aliases, room, kind,
//! backend), routines (actions, trigger phrases, reply), a preview of what
//! a trigger pattern expands to, and a dry run that shows how BMO would
//! understand a sentence without executing anything.
//!
//! Like `/api/settings`, it has no authentication of its own: the server
//! only listens on localhost and is reached through Tailscale.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{
        Redirect,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};

use crate::state::AppState;
use crate::tools::commands::catalog::{
    Backend, Catalog, CatalogError, DeviceEntry, DeviceKind, DeviceTrigger, Room, Scene,
    SceneAction,
};
use crate::tools::commands::{self, LiveDevice, Resolution, patterns};

/// Routes mounted by [`super::AppServer::router`].
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        // The page used to be "Órdenes" at /comandos.
        .route(
            "/comandos",
            get(|| async { Redirect::permanent("/rutinas") }),
        )
        .route("/api/catalog", get(get_catalog))
        .route("/api/catalog/rooms", put(put_room).delete(delete_room))
        .route(
            "/api/catalog/devices",
            put(put_device).delete(delete_device),
        )
        .route("/api/catalog/scenes", put(put_scene).delete(delete_scene))
        .route("/api/catalog/scenes/enabled", put(put_scene_enabled))
        .route("/api/catalog/scenes/run", post(run_scene))
        .route("/api/catalog/expand", post(expand_pattern))
        .route("/api/catalog/try", post(try_sentence))
        .route("/api/devices/state", post(set_device_state))
        .route("/api/devices/events", get(device_events))
}

/// Every on/off change of a Zigbee or Matter device, as server-sent
/// events, so the web follows switches flipped from Alexa or the wall:
/// `state` with `{"name","state":"ON"|"OFF"}`, and `refresh` when this
/// listener fell behind and should reload the device list. Waits for the
/// domotics backend if it is not up yet.
async fn device_events(
    State(state): State<Arc<AppState>>,
) -> Sse<impl futures::Stream<Item = Result<Event, std::convert::Infallible>>> {
    use tokio::sync::broadcast::error::RecvError;
    type Changes = tokio::sync::broadcast::Receiver<crate::domotics::StateChange>;
    let stream = futures::stream::unfold(
        (state, None::<Changes>),
        |(state, mut changes)| async move {
            loop {
                let Some(receiver) = changes.as_mut() else {
                    changes = match state.domotics.read().await.clone() {
                        Some(domotics) => domotics.subscribe_changes(),
                        None => None,
                    };
                    if changes.is_none() {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                    continue;
                };
                let event = match receiver.recv().await {
                    Ok(change) => Event::default().event("state").data(
                        serde_json::json!({
                            "name": change.device,
                            "state": if change.on { "ON" } else { "OFF" },
                        })
                        .to_string(),
                    ),
                    Err(RecvError::Lagged(_)) => Event::default().event("refresh").data("{}"),
                    Err(RecvError::Closed) => {
                        changes = None;
                        continue;
                    }
                };
                return Some((Ok(event), (state, changes)));
            }
        },
    );
    Sse::new(stream).keep_alive(KeepAlive::default())
}

type ApiError = (StatusCode, String);

#[derive(Serialize)]
struct LiveDeviceView {
    name: String,
    state: Option<String>,
    /// `zigbee` or `matter`.
    source: crate::domotics::DeviceSource,
    /// Kind guessed from its name or backend, used while the catalogue
    /// gives none.
    kind: Option<DeviceKind>,
    /// Whether its backend can reach it now.
    reachable: bool,
}

#[derive(Serialize)]
struct CatalogView {
    catalog: Catalog,
    /// Devices Zigbee2MQTT and Matter report right now.
    devices: Vec<LiveDeviceView>,
}

/// Live devices plus the catalogue's, for validating scene actions.
async fn known_devices(state: &AppState) -> (Vec<LiveDevice>, Vec<String>) {
    let ctx = state.tools.command_context().await;
    let names = ctx.device_names();
    (ctx.devices, names)
}

async fn view(state: &AppState, catalog: Catalog) -> Json<CatalogView> {
    let (live, _) = known_devices(state).await;
    Json(CatalogView {
        catalog,
        devices: live
            .into_iter()
            .map(|d| LiveDeviceView {
                name: d.name,
                state: d.state,
                source: d.source,
                kind: d.kind,
                reachable: d.reachable,
            })
            .collect(),
    })
}

fn api_error(error: CatalogError) -> ApiError {
    match error {
        CatalogError::Invalid(message) => (StatusCode::UNPROCESSABLE_ENTITY, message),
        CatalogError::NotFound(_) => (StatusCode::NOT_FOUND, error.to_string()),
        other => {
            tracing::error!(error = %other, "command catalog could not be saved");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "no se pudo guardar el catálogo".to_string(),
            )
        }
    }
}

/// Trim names and drop empty aliases, so the form can send raw input.
fn clean_list(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        let value = value.trim().to_string();
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

async fn get_catalog(State(state): State<Arc<AppState>>) -> Json<CatalogView> {
    // The snapshot first: it may move entries to renamed devices.
    let ctx = state.tools.command_context().await;
    view(&state, ctx.catalog).await
}

#[derive(Deserialize)]
struct RoomBody {
    /// Old name when renaming an existing room.
    #[serde(default)]
    previous: Option<String>,
    room: Room,
    /// Full list of its devices afterwards; `None` leaves them as they are.
    #[serde(default)]
    members: Option<Vec<String>>,
}

async fn put_room(
    State(state): State<Arc<AppState>>,
    Json(body): Json<RoomBody>,
) -> Result<Json<CatalogView>, ApiError> {
    let room = Room {
        name: body.room.name.trim().to_string(),
        aliases: clean_list(body.room.aliases),
    };
    let previous = body
        .previous
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    let members = body.members.map(clean_list);
    let (_, known) = known_devices(&state).await;
    tracing::info!(room = %room.name, ?previous, aliases = ?room.aliases, ?members, "catalog: room saved");
    let catalog = state
        .catalog
        .upsert_room(&known, previous.as_deref(), room, members)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

async fn delete_room(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Result<Json<CatalogView>, ApiError> {
    let (_, known) = known_devices(&state).await;
    tracing::info!(room = %query.name, "catalog: room deleted");
    let catalog = state
        .catalog
        .delete_room(&known, &query.name)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

async fn put_device(
    State(state): State<Arc<AppState>>,
    Json(entry): Json<DeviceEntry>,
) -> Result<Json<CatalogView>, ApiError> {
    let name = entry.name.trim().to_string();
    let (live, mut known) = known_devices(&state).await;
    // The stable id comes from the backend, never from the page.
    let uid = live.iter().find(|d| d.name == name).and_then(|d| d.uid.clone());
    let entry = DeviceEntry {
        label: entry
            .label
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty() && *l != name),
        name,
        uid,
        aliases: clean_list(entry.aliases),
        room: entry
            .room
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty()),
        kind: entry.kind,
        backend: entry.backend,
    };
    if !known.contains(&entry.name) {
        known.push(entry.name.clone());
    }
    tracing::info!(
        device = %entry.name,
        label = ?entry.label,
        aliases = ?entry.aliases,
        room = ?entry.room,
        kind = ?entry.kind,
        backend = ?entry.backend,
        "catalog: device saved"
    );
    let catalog = state
        .catalog
        .upsert_device(&known, entry)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

#[derive(Deserialize)]
struct NameQuery {
    name: String,
}

async fn delete_device(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Result<Json<CatalogView>, ApiError> {
    let (_, known) = known_devices(&state).await;
    tracing::info!(device = %query.name, "catalog: device entry deleted");
    let catalog = state
        .catalog
        .delete_device(&known, &query.name)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

#[derive(Deserialize)]
struct SceneBody {
    /// Old name when renaming an existing scene.
    #[serde(default)]
    previous: Option<String>,
    scene: Scene,
}

async fn put_scene(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SceneBody>,
) -> Result<Json<CatalogView>, ApiError> {
    let scene = Scene {
        name: body.scene.name.trim().to_string(),
        aliases: clean_list(body.scene.aliases),
        phrases: clean_list(body.scene.phrases),
        reply: body
            .scene
            .reply
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty()),
        actions: body
            .scene
            .actions
            .into_iter()
            .map(|a| SceneAction {
                device: if a.volume.is_some() {
                    String::new()
                } else {
                    a.device.trim().to_string()
                },
                except: if a.all.is_some() {
                    clean_list(a.except)
                } else {
                    Vec::new()
                },
                all: a.all,
                on: a.on,
                volume: a.volume,
            })
            .collect(),
        enabled: body.scene.enabled,
        schedules: body
            .scene
            .schedules
            .into_iter()
            .map(|mut s| {
                s.at = s.at.trim().to_string();
                s.days.sort_unstable();
                s.days.dedup();
                s
            })
            .collect(),
        device_triggers: body
            .scene
            .device_triggers
            .into_iter()
            .map(|t| DeviceTrigger {
                device: t.device.trim().to_string(),
                on: t.on,
            })
            .collect(),
        speak_on: body.scene.speak_on,
    };
    let (_, known) = known_devices(&state).await;
    let previous = body
        .previous
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    tracing::info!(scene = %scene.name, ?previous, actions = scene.actions.len(), "catalog: scene saved");
    let catalog = state
        .catalog
        .upsert_scene(&known, previous.as_deref(), scene)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

#[derive(Deserialize)]
struct EnabledBody {
    name: String,
    enabled: bool,
}

/// Switch a routine on or off (the toggle in the list).
async fn put_scene_enabled(
    State(state): State<Arc<AppState>>,
    Json(body): Json<EnabledBody>,
) -> Result<Json<CatalogView>, ApiError> {
    let (_, known) = known_devices(&state).await;
    tracing::info!(scene = %body.name, enabled = body.enabled, "catalog: scene toggled");
    let catalog = state
        .catalog
        .update(&known, |catalog| {
            let scene = catalog
                .scenes
                .iter_mut()
                .find(|s| s.name == body.name)
                .ok_or_else(|| CatalogError::NotFound(body.name.clone()))?;
            scene.enabled = body.enabled;
            Ok(())
        })
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

#[derive(Serialize)]
struct RunResult {
    /// What BMO answered (`✓` when the routine ran in silence).
    reply: String,
}

/// Run a routine now, as if one of its triggers fired ("Ejecutar" in the
/// editor). Nothing is spoken: the reply comes back to the page.
async fn run_scene(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Result<Json<RunResult>, ApiError> {
    let ctx = state.tools.command_context().await;
    let scene = ctx
        .catalog
        .scenes
        .iter()
        .find(|s| s.name == query.name)
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("no existe la rutina «{}»", query.name),
            )
        })?;
    let plan = commands::routine_plan(&state.tools, &ctx, scene, "ejecutar desde la web")
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "no hay herramienta de domótica".to_string(),
            )
        })?;
    tracing::info!(scene = %scene.name, "catalog: scene run from the web");
    let reply = commands::run(&plan).await;
    Ok(Json(RunResult { reply }))
}

#[derive(Deserialize)]
struct DeviceStateRequest {
    /// Device name, as listed in `/api/catalog`.
    name: String,
    /// Whether to turn it on.
    on: bool,
}

#[derive(Serialize)]
struct DeviceStateResult {
    /// The state it is in now (`"ON"` / `"OFF"`).
    state: &'static str,
}

/// Switch one device from the «Dispositivos» page and wait for it to
/// confirm, like a voice order (Wi-Fi devices go through their backend).
async fn set_device_state(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DeviceStateRequest>,
) -> Result<Json<DeviceStateResult>, ApiError> {
    use crate::domotics::{CONFIRM_TIMEOUT, SetError};
    let Some(domotics) = state.domotics.read().await.clone() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "la domótica no está conectada".to_string(),
        ));
    };
    let name = request.name.trim().to_string();
    let ctx = state.tools.command_context().await;
    tracing::info!(device = %name, on = request.on, "device switched from the web");
    let result = if ctx.backend_of(&name) == Backend::Wifi {
        domotics
            .set_wifi(&name, request.on)
            .await
            .map_err(SetError::Failed)
    } else {
        domotics
            .set_many(&[(name.clone(), request.on)], CONFIRM_TIMEOUT)
            .await
            .into_iter()
            .next()
            .map_or_else(|| Err(SetError::Failed(anyhow::anyhow!("no result"))), |(_, r)| r)
    };
    match result {
        Ok(()) => Ok(Json(DeviceStateResult {
            state: if request.on { "ON" } else { "OFF" },
        })),
        Err(error) => {
            tracing::warn!(device = %name, %error, "device switch from the web failed");
            let message = match error {
                SetError::Unreachable => "el sistema de domótica no responde ahora mismo".to_string(),
                SetError::Offline => format!("«{name}» está desconectado"),
                SetError::NoReply(_) => format!("«{name}» no ha confirmado el cambio"),
                SetError::Failed(error) => format!("no se pudo: {error}"),
            };
            Err((StatusCode::BAD_GATEWAY, message))
        }
    }
}

async fn delete_scene(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Result<Json<CatalogView>, ApiError> {
    let (_, known) = known_devices(&state).await;
    tracing::info!(scene = %query.name, "catalog: scene deleted");
    let catalog = state
        .catalog
        .delete_scene(&known, &query.name)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

#[derive(Deserialize)]
struct ExpandBody {
    pattern: String,
}

#[derive(Serialize)]
struct ExpandResult {
    phrases: Vec<String>,
}

/// Phrases a trigger pattern stands for, so the page can show them while
/// the user types.
async fn expand_pattern(Json(body): Json<ExpandBody>) -> Result<Json<ExpandResult>, ApiError> {
    if body.pattern.chars().count() > MAX_TRY_CHARS {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("el patrón pasa de {MAX_TRY_CHARS} caracteres"),
        ));
    }
    patterns::expand(&body.pattern)
        .map(|phrases| Json(ExpandResult { phrases }))
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))
}

#[derive(Deserialize)]
struct TryBody {
    text: String,
}

#[derive(Serialize)]
struct TriedCall {
    tool: &'static str,
    args: serde_json::Value,
    clause: String,
}

#[derive(Serialize)]
struct TryResult {
    /// `"plan"`, `"rejected"` or `"llm"`.
    outcome: &'static str,
    /// The reply for a rejected sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<String>,
    calls: Vec<TriedCall>,
    /// Names in the order that BMO does not know (the rest still runs).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unknown: Vec<String>,
}

/// Longest sentence accepted by the dry run.
const MAX_TRY_CHARS: usize = 500;

/// Resolve a sentence without executing it. Trigger phrases count, as in
/// the real chat path.
async fn try_sentence(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TryBody>,
) -> Result<Json<TryResult>, ApiError> {
    if body.text.chars().count() > MAX_TRY_CHARS {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("la frase pasa de {MAX_TRY_CHARS} caracteres"),
        ));
    }
    let ctx = state.tools.command_context().await;
    let result = match commands::resolve(&state.tools, &ctx, &body.text) {
        Resolution::NotACommand => TryResult {
            outcome: "llm",
            reply: None,
            calls: Vec::new(),
            unknown: Vec::new(),
        },
        Resolution::Rejected(reply) => TryResult {
            outcome: "rejected",
            reply: Some(reply),
            calls: Vec::new(),
            unknown: Vec::new(),
        },
        Resolution::Plan(plan) => TryResult {
            outcome: "plan",
            reply: None,
            unknown: plan.unknown,
            calls: plan
                .calls
                .into_iter()
                .map(|call| TriedCall {
                    tool: call.tool.name(),
                    args: serde_json::from_str(&call.args).unwrap_or(serde_json::Value::Null),
                    clause: call.clause,
                })
                .collect(),
        },
    };
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolRegistry;
    use crate::tools::builtin::domotics::ControlDevice;
    use crate::tools::commands::{CatalogStore, ContextSource, DomoticsSlot};
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::json;
    use tower::ServiceExt;

    #[test]
    fn clean_list_trims_and_dedupes() {
        let cleaned = clean_list(vec![
            " lámpara ".into(),
            "".into(),
            "lámpara".into(),
            "tele".into(),
        ]);
        assert_eq!(cleaned, ["lámpara", "tele"]);
    }

    fn app(dir: &std::path::Path) -> Router {
        let catalog = Arc::new(CatalogStore::load(dir.join("comandos.json")));
        let slot: DomoticsSlot = Arc::new(tokio::sync::RwLock::new(None));
        let mut tools = ToolRegistry::new();
        tools.register(Arc::new(ControlDevice::new(slot.clone())));
        tools.set_context_source(ContextSource {
            catalog: catalog.clone(),
            domotics: slot.clone(),
        });
        let settings = Arc::new(crate::settings::SettingsStore::load(
            dir.join("settings.json"),
        ));
        let state = Arc::new(AppState::with_parts(
            Arc::new(tools),
            settings,
            catalog,
            slot,
        ));
        routes().with_state(state)
    }

    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .expect("request");
        let response = app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("body");
        let json = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).into()));
        (status, json)
    }

    #[tokio::test]
    async fn rooms_devices_and_routines_round_trip_through_the_api() {
        let dir = std::env::temp_dir().join(format!("bmo-catalog-api-{}", std::process::id()));
        let app = app(&dir);

        let (status, view) = call(
            &app,
            "PUT",
            "/api/catalog/rooms",
            json!({
                "room": {"name": " despacho ", "aliases": ["estudio", ""]},
                "members": ["enchufe monitor", "interruptor despacho"],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["catalog"]["rooms"][0]["aliases"], json!(["estudio"]));
        assert_eq!(view["catalog"]["devices"].as_array().map(Vec::len), Some(2));

        let (status, _) = call(
            &app,
            "PUT",
            "/api/catalog/devices",
            json!({
                "name": "enchufe monitor", "aliases": [], "room": "despacho", "kind": "plug",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            &app,
            "PUT",
            "/api/catalog/devices",
            json!({
                "name": "interruptor despacho", "aliases": [], "room": "despacho", "kind": "switch",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, view) = call(&app, "PUT", "/api/catalog/devices", json!({
            "name": "ventilador", "aliases": [], "room": "salón", "kind": "plug", "backend": "wifi",
        }))
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown room: {view}"
        );

        let (status, view) = call(&app, "PUT", "/api/catalog/scenes", json!({
            "scene": {"name": "dormir", "aliases": [], "phrases": ["buenas noches [bmo]", " "], "reply": "¡Hasta mañana!",
                      "actions": [{"device": "interruptor despacho", "on": false}]},
        }))
        .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(
            view["catalog"]["scenes"][0]["phrases"],
            json!(["buenas noches [bmo]"])
        );

        let (_, tried) = call(
            &app,
            "POST",
            "/api/catalog/try",
            json!({"text": "Buenas noches, BMO"}),
        )
        .await;
        assert_eq!(tried["outcome"], "plan", "{tried}");
        assert_eq!(tried["calls"][0]["args"]["reply"], "¡Hasta mañana!");
        let (_, tried) = call(
            &app,
            "POST",
            "/api/catalog/try",
            json!({"text": "enciende el monitor y la luz del despacho"}),
        )
        .await;
        assert_eq!(tried["calls"].as_array().map(Vec::len), Some(2), "{tried}");
        assert_eq!(
            tried["calls"][1]["args"]["actions"][0]["device"],
            "interruptor despacho"
        );

        let (status, expanded) = call(
            &app,
            "POST",
            "/api/catalog/expand",
            json!({"pattern": "(hola|buenas) [bmo]"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(expanded["phrases"].as_array().map(Vec::len), Some(4));
        let (status, _) = call(
            &app,
            "POST",
            "/api/catalog/expand",
            json!({"pattern": "(hola"}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let (status, view) = call(
            &app,
            "DELETE",
            "/api/catalog/rooms?name=despacho",
            serde_json::Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(view["catalog"]["rooms"], json!([]));

        let request = Request::builder()
            .uri("/comandos")
            .body(Body::empty())
            .expect("request");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
