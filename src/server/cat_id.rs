//! Camera events API for the review page (Cámaras › Eventos).
//!
//! `GET /api/events?all=1&kind=pet,person&tag=<name>,<name>&camera=<id>&limit=N`
//! lists the newest events (not yet reviewed only unless `all`), with the
//! subjects catalogue for the buttons. `kind`, `tag` and `camera` take
//! comma-separated lists. A tag belongs to its subject's type, so `kind` and
//! `tag` are one choice: an event shows when its type is listed, or when it
//! is of a listed name's type and tagged with it. `camera` narrows that. `GET /api/events/{id}/{file}` serves
//! their images. `POST /api/events/{id}/review` stores the owner's answer
//! (`{"kind":"pet"|"person"|"movement","names":[…]}`; names must be in the
//! catalogue, and a pet needs at least one). Reviews from the web are
//! stored with user id 0. `GET /api/events/{id}/guess` asks the identifier
//! (see [`crate::cat_id::identify`]) what it thinks each crop is.
//! `POST /api/events/reidentify` asks it again for every event nobody
//! reviewed, so labels given since then count (one run at a time).
//! `GET`/`PUT /api/subjects` read and replace the catalogue of pets and
//! people ([`crate::cat_id::subjects`]).
//!
//! The older `/api/cat-id/sightings…` paths answer the same, and
//! `POST …/label` still takes the Telegram button codes
//! (`{"choice":"c:<name>"|"a"|"n"}`).
//! `GET /api/litter?days=N` is the litter-box log of the last N days.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::cat_id::{
    CatArchive, CatNames, Subjects,
    archive::{Event, EventType, Labelling},
    subjects::Subject,
};
use crate::state::AppState;
use crate::telegram::cat_buttons::{CALLBACK_PREFIX, parse_callback};

/// Most sightings one request lists.
const MAX_LIMIT: usize = 200;
/// Most values one filter list takes.
const MAX_FILTER_VALUES: usize = 32;

type ApiError = (StatusCode, String);

/// Routes of the sightings API.
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/events", get(list))
        .route("/api/events/reidentify", post(reidentify))
        .route("/api/events/{id}/review", post(review))
        .route("/api/events/{id}/guess", get(guess))
        .route("/api/events/{id}/{file}", get(image))
        .route("/api/subjects", get(subjects).put(put_subjects))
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
    /// Only events of these types (comma separated).
    #[serde(default)]
    kind: Option<String>,
    /// Only events tagged with one of these names (comma separated).
    #[serde(default)]
    tag: Option<String>,
    /// Only events of these cameras (comma separated).
    #[serde(default)]
    camera: Option<String>,
}

/// Which events a listing shows: those of a listed type or carrying a
/// listed name of their own type, on a listed camera. Empty lists don't
/// narrow anything.
#[derive(Debug, Default, PartialEq)]
struct EventFilter {
    kinds: Vec<EventType>,
    /// Lower-cased names with the type their subject belongs to (`None`
    /// for a name that is not in the catalogue: any type).
    tags: Vec<(String, Option<EventType>)>,
    cameras: Vec<String>,
}

fn comma_list(value: Option<&str>) -> impl Iterator<Item = &str> {
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .take(MAX_FILTER_VALUES)
}

impl EventFilter {
    /// Parse the query's lists; `Err` names a type that doesn't exist.
    fn parse(
        kind: Option<&str>,
        tag: Option<&str>,
        camera: Option<&str>,
        catalogue: &Subjects,
    ) -> Result<Self, String> {
        let kinds = comma_list(kind)
            .map(|name| match name {
                "movement" => Ok(EventType::Movement),
                "person" => Ok(EventType::Person),
                "pet" => Ok(EventType::Pet),
                other => Err(other.to_string()),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            kinds,
            tags: comma_list(tag)
                .map(|name| {
                    let name = name.to_lowercase();
                    let kind = catalogue
                        .all()
                        .iter()
                        .find(|subject| subject.name.to_lowercase() == name)
                        .map(|subject| subject.kind);
                    (name, kind)
                })
                .collect(),
            cameras: comma_list(camera).map(str::to_string).collect(),
        })
    }

    fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.tags.is_empty() && self.cameras.is_empty()
    }

    fn matches(&self, event: &Event) -> bool {
        if !self.cameras.is_empty() && !self.cameras.contains(&event.camera_id) {
            return false;
        }
        if self.kinds.is_empty() && self.tags.is_empty() {
            return true;
        }
        self.kinds.contains(&event.kind)
            || self.tags.iter().any(|(name, kind)| {
                kind.is_none_or(|kind| kind == event.kind)
                    && event.tags.iter().any(|tag| tag.name.to_lowercase() == *name)
            })
    }
}

#[derive(Serialize)]
struct ListView {
    /// The cats' names (the catalogue's pets).
    names: Vec<String>,
    /// The catalogue of pets and people, for the buttons.
    subjects: Vec<Subject>,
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
    let catalogue = Subjects::current();
    let filter = EventFilter::parse(query.kind.as_deref(), query.tag.as_deref(), query.camera.as_deref(), &catalogue)
        .map_err(|kind| (StatusCode::UNPROCESSABLE_ENTITY, format!("no existe el tipo «{kind}»")))?;
    let filtered = !filter.is_empty();
    let sightings = tokio::task::spawn_blocking(move || {
        let archive = CatArchive::from_env();
        // Unlabelled ones may be few among many labelled: read enough.
        archive
            .list(if all && !filtered { limit } else { usize::MAX })
            .map(|list| {
                list.into_iter()
                    .filter(|sighting| all || sighting.review.is_none())
                    .filter(|sighting| filter.matches(sighting))
                    .take(limit)
                    .map(EventView::from)
                    .collect::<Vec<_>>()
            })
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    Ok(Json(ListView {
        names: catalogue.names(EventType::Pet),
        subjects: catalogue.all().to_vec(),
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
struct ReviewBody {
    kind: EventType,
    #[serde(default)]
    names: Vec<String>,
}

fn stored_event(stored: std::io::Result<Event>) -> Result<Json<EventView>, ApiError> {
    match stored {
        Ok(event) => Ok(Json(event.into())),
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

async fn review(
    Path(id): Path<String>,
    Json(body): Json<ReviewBody>,
) -> Result<Json<EventView>, ApiError> {
    let unprocessable = |message: String| (StatusCode::UNPROCESSABLE_ENTITY, message);
    let names = match body.kind {
        EventType::Movement => Vec::new(),
        kind => Subjects::current()
            .resolve(kind, &body.names)
            .map_err(|name| unprocessable(format!("no conozco a «{name}»: añádelo en «Quién vive en casa»")))?,
    };
    if body.kind == EventType::Pet && names.is_empty() {
        return Err(unprocessable("di qué mascota es".to_string()));
    }
    let stored = tokio::task::spawn_blocking(move || {
        CatArchive::from_env().review(&id, body.kind, &names, 0, chrono::Utc::now())
    })
    .await
    .map_err(internal)?;
    stored_event(stored)
}

#[derive(Serialize, Deserialize)]
struct SubjectsBody {
    subjects: Vec<Subject>,
}

async fn subjects() -> Json<SubjectsBody> {
    Json(SubjectsBody {
        subjects: Subjects::current().all().to_vec(),
    })
}

async fn put_subjects(Json(body): Json<SubjectsBody>) -> Result<Json<SubjectsBody>, ApiError> {
    let catalogue = Subjects::new(body.subjects)
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    let saved = catalogue.clone();
    tokio::task::spawn_blocking(move || saved.save(&crate::cat_id::archive::root_from_env()))
        .await
        .map_err(internal)?
        .map_err(internal)?;
    tracing::info!(subjects = catalogue.all().len(), "subjects catalogue saved");
    Ok(Json(SubjectsBody {
        subjects: catalogue.all().to_vec(),
    }))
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
    stored_event(stored.map(|(sighting, _)| sighting))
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
                        Class::NotACat | Class::Person => None,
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

/// Set while a re-identification runs, so a second tap doesn't start another.
static REIDENTIFYING: AtomicBool = AtomicBool::new(false);

/// Clears [`REIDENTIFYING`] however the run ends.
struct RunningGuard;

impl Drop for RunningGuard {
    fn drop(&mut self) {
        REIDENTIFYING.store(false, Ordering::Release);
    }
}

async fn reidentify(
    State(state): State<Arc<AppState>>,
) -> Result<Json<crate::cat_id::identify::Reidentified>, ApiError> {
    let embedder = state.cat_embedder.clone();
    if !embedder.available() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "el identificador no está instalado".to_string(),
        ));
    }
    if REIDENTIFYING.swap(true, Ordering::AcqRel) {
        return Err((
            StatusCode::CONFLICT,
            "ya estoy volviendo a mirar los eventos".to_string(),
        ));
    }
    let guard = RunningGuard;
    let done = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        crate::cat_id::identify::reidentify_pending(&CatArchive::from_env(), &embedder)
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    Ok(Json(done))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventType, camera: &str, tags: &[&str]) -> Event {
        let json = serde_json::json!({
            "id": format!("{camera}-cat-1"), "event_id": "cat-1", "camera_id": camera,
            "started_at": "2026-12-01T10:00:00Z", "trigger": "detector", "kind": kind,
            "tags": tags.iter().map(|name| serde_json::json!({
                "name": name, "source": {"by": "owner", "user": 0}, "at": "2026-12-01T10:00:00Z"
            })).collect::<Vec<_>>(),
            "frame": "frame.jpg", "crops": [],
        });
        serde_json::from_value(json).expect("event")
    }

    #[test]
    fn filter_takes_a_type_or_a_name_of_that_type() {
        use crate::cat_id::subjects::Subject;
        let catalogue = Subjects::new(vec![
            Subject { name: "Luna".into(), kind: EventType::Pet },
            Subject { name: "Ana".into(), kind: EventType::Person },
        ])
        .expect("catalogue");
        let luna = event(EventType::Pet, "cam2", &["Luna"]);
        let nube = event(EventType::Pet, "cam2", &["Nube"]);
        let ana = event(EventType::Person, "main", &["Ana"]);
        let moved = event(EventType::Movement, "cam2", &[]);
        // The identifier's unsure «Luna» on something that only moved.
        let maybe = event(EventType::Movement, "cam2", &["Luna"]);
        let parse = |kind, tag, camera| EventFilter::parse(kind, tag, camera, &catalogue).expect("filter");

        let everything = parse(None, None, None);
        assert!(everything.is_empty() && [&luna, &ana, &moved].iter().all(|e| everything.matches(e)));

        let kinds = parse(Some("pet, movement"), None, None);
        assert!(kinds.matches(&luna) && kinds.matches(&moved) && !kinds.matches(&ana));

        // A name is a narrower choice inside its type…
        let name = parse(None, Some("luna"), None);
        assert!(name.matches(&luna) && !name.matches(&nube) && !name.matches(&maybe) && !name.matches(&moved));
        // …and adds to the types ticked whole.
        let mixed = parse(Some("movement"), Some("Luna,ANA"), None);
        assert!(mixed.matches(&luna) && mixed.matches(&ana) && mixed.matches(&moved) && !mixed.matches(&nube));

        let on_main = parse(Some("pet,person"), None, Some("main"));
        assert!(on_main.matches(&ana) && !on_main.matches(&luna));
        assert!(!parse(None, None, Some("main")).matches(&luna));

        // A name the catalogue no longer has still finds its events.
        assert!(parse(None, Some("nube"), None).matches(&nube));
        assert_eq!(EventFilter::parse(Some("pet,bird"), None, None, &catalogue), Err("bird".to_string()));
        assert!(parse(Some(" , "), Some(""), None).is_empty());
    }
}
