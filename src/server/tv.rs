//! Web API for the TV remote (`/api/tv/...`), backed by the BRAVIA client
//! in the domotics layer. Every route answers 404 «No hay tele
//! configurada» when `BMO_BRAVIA_*` is not set.
//!
//! App icons come from the TV itself and are cached under
//! `data/cache/bravia/icons/`, so the phone (which reaches BMO through
//! Tailscale and can't see the TV) gets them too, and no logo ever lives
//! in the repository.
//!
//! Like the rest of the API it has no authentication of its own: the
//! server only listens on localhost and is reached through Tailscale.

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::domotics::{BraviaClient, BraviaError, CONFIRM_TIMEOUT};
use crate::state::AppState;

/// Where app icons are cached.
const ICON_DIR: &str = "data/cache/bravia/icons";
/// Longest text sent to the TV's search box.
const MAX_TEXT_CHARS: usize = 200;

type ApiError = (StatusCode, String);

/// Routes mounted by [`super::AppServer::router`].
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/tv", get(get_tv))
        .route("/api/tv/power", post(post_power))
        .route("/api/tv/key", post(post_key))
        .route("/api/tv/keys", get(get_keys))
        .route("/api/tv/apps", get(get_apps))
        .route("/api/tv/apps/open", post(post_open_app))
        .route("/api/tv/apps/icon", get(get_app_icon))
        .route("/api/tv/inputs", get(get_inputs))
        .route("/api/tv/input", post(post_input))
        .route("/api/tv/text", post(post_text))
}

async fn tv(state: &AppState) -> Result<BraviaClient, ApiError> {
    state
        .domotics
        .read()
        .await
        .as_ref()
        .and_then(|d| d.tv().cloned())
        .ok_or((StatusCode::NOT_FOUND, "No hay tele configurada".to_string()))
}

fn tv_error(error: BraviaError) -> ApiError {
    tracing::warn!("TV API: {error}");
    match error {
        BraviaError::Transport(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "La tele no contesta".to_string(),
        ),
        BraviaError::Forbidden => (
            StatusCode::BAD_GATEWAY,
            "La tele no acepta la clave (BMO_BRAVIA_PSK)".to_string(),
        ),
        BraviaError::Api { code: 7 | 40005, .. } => (
            StatusCode::CONFLICT,
            "La tele no puede hacerlo ahora (¿está apagada?)".to_string(),
        ),
        BraviaError::Api { .. } | BraviaError::Malformed(_) => (
            StatusCode::BAD_GATEWAY,
            "La tele no ha entendido la orden".to_string(),
        ),
    }
}

#[derive(Serialize)]
struct TvView {
    name: String,
    on: Option<bool>,
    reachable: bool,
}

async fn get_tv(State(state): State<Arc<AppState>>) -> Result<Json<TvView>, ApiError> {
    let device = tv(&state).await?.device().await;
    Ok(Json(TvView {
        name: device.name,
        on: device.on,
        reachable: device.reachable,
    }))
}

#[derive(Deserialize)]
struct PowerBody {
    on: bool,
}

async fn post_power(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PowerBody>,
) -> Result<StatusCode, ApiError> {
    tv(&state)
        .await?
        .set_power(body.on, CONFIRM_TIMEOUT)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(|error| {
            tracing::warn!("TV API: power: {error}");
            (StatusCode::SERVICE_UNAVAILABLE, "La tele no ha respondido".to_string())
        })
}

#[derive(Deserialize)]
struct KeyBody {
    key: String,
}

/// IRCC key names are short ASCII identifiers («VolumeUp», «*AD»).
fn valid_key_name(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 48
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '*')
}

async fn post_key(
    State(state): State<Arc<AppState>>,
    Json(body): Json<KeyBody>,
) -> Result<StatusCode, ApiError> {
    if !valid_key_name(&body.key) {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "Tecla no válida".to_string()));
    }
    tv(&state)
        .await?
        .send_key(&body.key)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(tv_error)
}

async fn get_keys(State(state): State<Arc<AppState>>) -> Result<Json<Vec<String>>, ApiError> {
    tv(&state).await?.key_names().await.map(Json).map_err(tv_error)
}

#[derive(Serialize)]
struct AppView {
    title: String,
    uri: String,
    /// Path of the icon on this server, when the TV has one.
    icon: Option<String>,
}

async fn get_apps(State(state): State<Arc<AppState>>) -> Result<Json<Vec<AppView>>, ApiError> {
    let apps = tv(&state).await?.apps().await.map_err(tv_error)?;
    Ok(Json(
        apps.into_iter()
            .map(|a| AppView {
                icon: a
                    .icon
                    .as_ref()
                    .map(|_| format!("/api/tv/apps/icon?uri={}", encode_query(&a.uri))),
                title: a.title,
                uri: a.uri,
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct UriBody {
    uri: String,
}

async fn post_open_app(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UriBody>,
) -> Result<StatusCode, ApiError> {
    tv(&state)
        .await?
        .open_app(&body.uri)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(tv_error)
}

#[derive(Deserialize)]
struct IconQuery {
    uri: String,
}

/// Percent-encode a query value (app URIs carry `:`, `/`, `?`, `=`).
fn encode_query(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Cache file of one app's icon: a hash of its URI, so the name is safe.
fn icon_path(uri: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    uri.hash(&mut hasher);
    PathBuf::from(ICON_DIR).join(format!("{:016x}.img", hasher.finish()))
}

/// Guess the image type from its first bytes (the cache keeps only bytes).
fn sniff_image(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xFF, 0xD8, ..] => "image/jpeg",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => "application/octet-stream",
    }
}

fn image_response(bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, sniff_image(&bytes)),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

/// An app's icon: from the cache, else from the TV (then cached).
async fn get_app_icon(
    State(state): State<Arc<AppState>>,
    Query(query): Query<IconQuery>,
) -> Result<Response, ApiError> {
    let path = icon_path(&query.uri);
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Ok(image_response(bytes));
    }
    let tv = tv(&state).await?;
    let apps = tv.apps().await.map_err(tv_error)?;
    let url = apps
        .into_iter()
        .find(|a| a.uri == query.uri)
        .and_then(|a| a.icon)
        .ok_or((StatusCode::NOT_FOUND, "Esa app no tiene icono".to_string()))?;
    let (bytes, _) = tv.icon(&url).await.map_err(tv_error)?;
    if let Err(error) = tokio::fs::create_dir_all(ICON_DIR).await {
        tracing::warn!("TV API: could not create {ICON_DIR}: {error}");
    } else if let Err(error) = tokio::fs::write(&path, &bytes).await {
        tracing::warn!("TV API: could not cache an icon: {error}");
    }
    Ok(image_response(bytes))
}

async fn get_inputs(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<crate::domotics::TvInput>>, ApiError> {
    tv(&state).await?.inputs().await.map(Json).map_err(tv_error)
}

async fn post_input(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UriBody>,
) -> Result<StatusCode, ApiError> {
    tv(&state)
        .await?
        .set_input(&body.uri)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(tv_error)
}

#[derive(Deserialize)]
struct TextBody {
    text: String,
}

async fn post_text(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TextBody>,
) -> Result<StatusCode, ApiError> {
    if body.text.chars().count() > MAX_TEXT_CHARS {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "Texto demasiado largo".to_string()));
    }
    tv(&state)
        .await?
        .set_text(&body.text)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(tv_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert!(valid_key_name("VolumeUp"));
        assert!(valid_key_name("*AD"));
        assert!(!valid_key_name(""));
        assert!(!valid_key_name("Volume Up"));
        assert!(!valid_key_name("../x"));
    }

    #[test]
    fn icon_cache_names_are_safe_and_stable() {
        let a = icon_path("com.sony.dtv.com.netflix.ninja");
        assert_eq!(a, icon_path("com.sony.dtv.com.netflix.ninja"));
        assert_ne!(a, icon_path("com.google.android.youtube.tv"));
        assert!(a.starts_with(ICON_DIR));
        assert!(icon_path("../../etc/passwd").starts_with(ICON_DIR));
    }

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(
            encode_query("localapp://webappruntime?url=http%3A%2F%2Fx"),
            "localapp%3A%2F%2Fwebappruntime%3Furl%3Dhttp%253A%252F%252Fx"
        );
        assert_eq!(encode_query("com.sony.dtv.a_b-c"), "com.sony.dtv.a_b-c");
    }

    #[test]
    fn sniffs_images() {
        assert_eq!(sniff_image(&[0x89, b'P', b'N', b'G', 0, 0]), "image/png");
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF]), "image/jpeg");
        assert_eq!(sniff_image(b"hello"), "application/octet-stream");
    }
}
