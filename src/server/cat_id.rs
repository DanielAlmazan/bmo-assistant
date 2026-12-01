//! Cat sightings API for the labelling page (Cámaras › Gatos).
//!
//! `GET /api/cat-id/sightings?all=1&limit=N` lists the newest sightings
//! (unlabelled only unless `all`), `GET /api/cat-id/sightings/{id}/{file}`
//! serves their images and `POST /api/cat-id/sightings/{id}/label` stores a
//! label (`{"choice":"c:<name>"|"a"|"n"}`, the same codes as the Telegram
//! buttons). Labels from the web are stored with user id 0.
//! `GET /api/cat-id/sightings/{id}/guess` asks the identifier (see
//! [`crate::cat_id::identify`]) what it thinks each crop is.
//! `GET /api/litter?days=N` is the litter-box log of the last N days.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::cat_id::{
    CatArchive, CatNames,
    archive::{Event, Labelling},
};
use crate::state::AppState;
use crate::telegram::cat_buttons::{CALLBACK_PREFIX, parse_callback};

/// Most sightings one request lists.
const MAX_LIMIT: usize = 200;

type ApiError = (StatusCode, String);

/// Routes of the sightings API.
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/cat-id/sightings", get(list))
        .route("/api/cat-id/sightings/{id}/label", post(label))
        .route("/api/cat-id/sightings/{id}/guess", get(guess))
        .route("/api/litter", get(litter_table))
        .route("/api/cat-id/sightings/{id}/{file}", get(image))
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    all: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Serialize)]
struct ListView {
    /// The configured cat names, for the buttons.
    names: Vec<String>,
    sightings: Vec<EventView>,
}

/// An event plus the owner's label in the shape the labelling buttons use.
#[derive(Serialize)]
struct EventView {
    #[serde(flatten)]
    event: Event,
    label: Option<Labelling>,
}

impl From<Event> for EventView {
    fn from(event: Event) -> Self {
        let label = event.label();
        Self { event, label }
    }
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::warn!(%error, "cat sightings API error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "no se pudo leer el archivo de gatos".into(),
    )
}

async fn list(Query(query): Query<ListQuery>) -> Result<Json<ListView>, ApiError> {
    let all = query.all.is_some_and(|value| value != "0");
    let limit = query.limit.unwrap_or(60).clamp(1, MAX_LIMIT);
    let sightings = tokio::task::spawn_blocking(move || {
        let archive = CatArchive::from_env();
        // Unlabelled ones may be few among many labelled: read enough.
        archive
            .list(if all { limit } else { usize::MAX })
            .map(|list| {
                list.into_iter()
                    .filter(|sighting| all || sighting.review.is_none())
                    .take(limit)
                    .map(EventView::from)
                    .collect::<Vec<_>>()
            })
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    Ok(Json(ListView {
        names: CatNames::from_env().names().to_vec(),
        sightings,
    }))
}

async fn image(Path((id, file)): Path<(String, String)>) -> Result<Response, ApiError> {
    let path = CatArchive::from_env()
        .image_path(&id, &file)
        .ok_or((StatusCode::NOT_FOUND, "no existe".to_string()))?;
    let bytes = tokio::fs::read(path).await.map_err(internal)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
struct LabelBody {
    choice: String,
}

async fn label(
    Path(id): Path<String>,
    Json(body): Json<LabelBody>,
) -> Result<Json<EventView>, ApiError> {
    let data = format!("{CALLBACK_PREFIX}{id}:{}", body.choice);
    let (_, choice) = parse_callback(&data).ok_or((
        StatusCode::UNPROCESSABLE_ENTITY,
        "opción no válida".to_string(),
    ))?;
    let label = choice.label(&CatNames::from_env()).ok_or((
        StatusCode::UNPROCESSABLE_ENTITY,
        "ese gato no está en BMO_CAT_NAMES".to_string(),
    ))?;
    let stored = tokio::task::spawn_blocking(move || {
        CatArchive::from_env().label(&id, label, 0, chrono::Utc::now())
    })
    .await
    .map_err(internal)?;
    match stored {
        Ok((sighting, _)) => Ok(Json(sighting.into())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err((
            StatusCode::NOT_FOUND,
            "esa foto ya no está guardada".to_string(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => Err((
            StatusCode::BAD_REQUEST,
            "identificador no válido".to_string(),
        )),
        Err(error) => Err(internal(error)),
    }
}

#[derive(Serialize)]
struct GuessView {
    /// One entry per crop: the guessed cat name, `null` for «not a cat».
    guesses: Vec<Option<CropGuess>>,
    /// Why there is no guess, when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct CropGuess {
    name: Option<String>,
    score: f32,
    margin: f32,
    confident: bool,
}

async fn guess(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<GuessView>, ApiError> {
    use crate::cat_id::identify::{Class, identify};
    let embedder = state.cat_embedder.clone();
    if !embedder.available() {
        return Ok(Json(GuessView {
            guesses: Vec::new(),
            reason: Some("not_installed"),
        }));
    }
    let guesses =
        tokio::task::spawn_blocking(move || identify(&CatArchive::from_env(), &embedder, &id))
            .await
            .map_err(internal)?
            .map_err(internal)?;
    let reason = guesses
        .iter()
        .all(Option::is_none)
        .then_some("not_enough_labels");
    Ok(Json(GuessView {
        guesses: guesses
            .into_iter()
            .map(|guess| {
                guess.map(|guess| CropGuess {
                    name: match guess.class {
                        Class::Cat(name) => Some(name),
                        Class::NotACat => None,
                    },
                    score: guess.score,
                    margin: guess.margin,
                    confident: guess.confident,
                })
            })
            .collect(),
        reason,
    }))
}

#[derive(Deserialize)]
struct LitterQuery {
    #[serde(default)]
    days: Option<u32>,
}

#[derive(Serialize)]
struct LitterView {
    /// The litter-box camera, `null` when none is marked.
    camera_id: Option<String>,
    camera_name: Option<String>,
    names: Vec<String>,
    days: Vec<crate::cat_id::litter::Day>,
}

async fn litter_table(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LitterQuery>,
) -> Result<Json<LitterView>, ApiError> {
    let days = query.days.unwrap_or(14).clamp(1, 60);
    let names = CatNames::from_env().names().to_vec();
    Ok(Json(
        match crate::litter::table(&state, days).await.map_err(internal)? {
            Some((camera_id, camera_name, days)) => LitterView {
                camera_id: Some(camera_id),
                camera_name: Some(camera_name),
                names,
                days,
            },
            None => LitterView {
                camera_id: None,
                camera_name: None,
                names,
                days: Vec::new(),
            },
        },
    ))
}
