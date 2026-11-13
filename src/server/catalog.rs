//! Web API and page for the command catalogue (`/comandos`): device
//! aliases and rooms, scenes, and a dry run that shows how BMO would
//! understand a sentence without executing anything.
//!
//! Like `/api/settings`, it has no authentication of its own: the server
//! only listens on localhost and is reached through Tailscale.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::Html,
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};

use crate::state::AppState;
use crate::tools::commands::catalog::{Catalog, CatalogError, DeviceEntry, Scene, SceneAction};
use crate::tools::commands::{self, LiveDevice, Resolution};

/// Routes mounted by [`super::AppServer::router`].
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/comandos", get(catalog_page))
        .route("/api/catalog", get(get_catalog))
        .route("/api/catalog/devices", put(put_device).delete(delete_device))
        .route("/api/catalog/scenes", put(put_scene).delete(delete_scene))
        .route("/api/catalog/try", post(try_sentence))
}

type ApiError = (StatusCode, String);

#[derive(Serialize)]
struct LiveDeviceView {
    name: String,
    state: Option<String>,
}

#[derive(Serialize)]
struct CatalogView {
    catalog: Catalog,
    /// Devices Zigbee2MQTT reports right now.
    devices: Vec<LiveDeviceView>,
}

async fn catalog_page() -> Html<&'static str> {
    Html(include_str!("catalog_page.html"))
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
        devices: live.into_iter().map(|d| LiveDeviceView { name: d.name, state: d.state }).collect(),
    })
}

fn api_error(error: CatalogError) -> ApiError {
    match error {
        CatalogError::Invalid(message) => (StatusCode::UNPROCESSABLE_ENTITY, message),
        CatalogError::NotFound(_) => (StatusCode::NOT_FOUND, error.to_string()),
        other => {
            tracing::error!(error = %other, "command catalog could not be saved");
            (StatusCode::INTERNAL_SERVER_ERROR, "no se pudo guardar el catálogo".to_string())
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
    view(&state, state.catalog.current()).await
}

async fn put_device(
    State(state): State<Arc<AppState>>,
    Json(entry): Json<DeviceEntry>,
) -> Result<Json<CatalogView>, ApiError> {
    let entry = DeviceEntry {
        name: entry.name.trim().to_string(),
        aliases: clean_list(entry.aliases),
        room: entry.room.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()),
    };
    let (_, mut known) = known_devices(&state).await;
    if !known.contains(&entry.name) {
        known.push(entry.name.clone());
    }
    tracing::info!(device = %entry.name, aliases = ?entry.aliases, room = ?entry.room, "catalog: device saved");
    let catalog = state.catalog.upsert_device(&known, entry).await.map_err(api_error)?;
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
    let catalog = state.catalog.delete_device(&known, &query.name).await.map_err(api_error)?;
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
        actions: body
            .scene
            .actions
            .into_iter()
            .map(|a| SceneAction { device: a.device.trim().to_string(), on: a.on })
            .collect(),
    };
    let (_, known) = known_devices(&state).await;
    let previous = body.previous.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    tracing::info!(scene = %scene.name, ?previous, actions = scene.actions.len(), "catalog: scene saved");
    let catalog = state
        .catalog
        .upsert_scene(&known, previous.as_deref(), scene)
        .await
        .map_err(api_error)?;
    Ok(view(&state, catalog).await)
}

async fn delete_scene(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Result<Json<CatalogView>, ApiError> {
    let (_, known) = known_devices(&state).await;
    tracing::info!(scene = %query.name, "catalog: scene deleted");
    let catalog = state.catalog.delete_scene(&known, &query.name).await.map_err(api_error)?;
    Ok(view(&state, catalog).await)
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
}

/// Longest sentence accepted by the dry run.
const MAX_TRY_CHARS: usize = 500;

/// Resolve a sentence without executing it.
async fn try_sentence(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TryBody>,
) -> Result<Json<TryResult>, ApiError> {
    if body.text.chars().count() > MAX_TRY_CHARS {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, format!("la frase pasa de {MAX_TRY_CHARS} caracteres")));
    }
    let ctx = state.tools.command_context().await;
    let result = match commands::resolve(&state.tools, &ctx, &body.text) {
        Resolution::NotACommand => TryResult { outcome: "llm", reply: None, calls: Vec::new() },
        Resolution::Rejected(reply) => TryResult { outcome: "rejected", reply: Some(reply), calls: Vec::new() },
        Resolution::Plan(plan) => TryResult {
            outcome: "plan",
            reply: None,
            calls: plan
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

    #[test]
    fn clean_list_trims_and_dedupes() {
        let cleaned = clean_list(vec![" lámpara ".into(), "".into(), "lámpara".into(), "tele".into()]);
        assert_eq!(cleaned, ["lámpara", "tele"]);
    }
}
