//! Axum HTTP + WebSocket server.

mod cat_id;
mod catalog;
mod lan_gate;
mod transcribe;
mod tv;
mod walkie;

use crate::settings::{RuntimeSettings, SettingsError, SettingsPatch};
use crate::state::{AppState, BmoState};
use crate::{archive, config::ServerConfig, recording};
use axum::{
    Router,
    body::Body,
    extract::DefaultBodyLimit,
    extract::{
        Json, Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::convert::Infallible;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

pub struct AppServer {
    config: ServerConfig,
    app_state: Arc<AppState>,
}

const PAGE_SIZE: usize = 5;

#[derive(Debug, Deserialize)]
struct PageQuery {
    #[serde(default = "first_page")]
    page: usize,
    /// Camera id (`main`, `cam2`); absent means the main camera.
    camera: Option<String>,
}

/// The web app's entry page, under `web_dir` (built from `web-app/`).
const APP_PAGE: &str = "app/index.html";

/// `?camera=` for endpoints that are not paginated.
#[derive(Debug, Deserialize)]
struct CameraQuery {
    camera: Option<String>,
}

/// The camera a request names, or 404 for an unknown or disabled one.
fn camera_for(
    state: &AppState,
    id: Option<&str>,
) -> Result<crate::cameras::Camera, StatusCode> {
    state.cameras.get(id).cloned().ok_or(StatusCode::NOT_FOUND)
}

/// One camera as listed by `/api/cameras`.
#[derive(Debug, Serialize)]
struct CameraInfo {
    id: String,
    /// Name shown to users: the one set in the settings, or the configured one.
    name: String,
    /// The configured name (`BMO_CAMERA<N>_NAME`), shown when a rename is cleared.
    default_name: String,
    /// Whether cat detection is configured for this camera.
    vision: bool,
    /// Where the walkie-talkie is heard from this camera's page: `bmo`
    /// (BMO's own speaker, the main camera), `camera` (the camera's
    /// speaker, `BMO_CAMERA<N>_SPEAKER_URL`); absent, no walkie-talkie.
    #[serde(skip_serializing_if = "Option::is_none")]
    talk: Option<&'static str>,
}

#[derive(Debug, Serialize)]
struct EventPage {
    events: Vec<recording::CatEvent>,
    recording_paths: HashMap<String, String>,
    /// Seconds from the start of the event's recording block to the cat,
    /// so «Ir al vídeo» can jump to that moment.
    recording_offsets: HashMap<String, f64>,
    page: usize,
    page_size: usize,
    total_events: usize,
    total_pages: usize,
}

#[derive(Debug, Serialize)]
struct RecordingPage {
    recordings: Vec<recording::RecordingBlock>,
    page: usize,
    page_size: usize,
    total_recordings: usize,
    total_pages: usize,
}

fn paginate_events(events: Vec<recording::CatEvent>, requested_page: usize) -> EventPage {
    let total_events = events.len();
    let total_pages = total_events.div_ceil(PAGE_SIZE);
    let page = requested_page.max(1).min(total_pages.max(1));
    let start = (page - 1) * PAGE_SIZE;
    let events = events.into_iter().skip(start).take(PAGE_SIZE).collect();
    EventPage {
        events,
        recording_paths: HashMap::new(),
        recording_offsets: HashMap::new(),
        page,
        page_size: PAGE_SIZE,
        total_events,
        total_pages,
    }
}

fn paginate_recordings(
    recordings: Vec<recording::RecordingBlock>,
    requested_page: usize,
) -> RecordingPage {
    let total_recordings = recordings.len();
    let total_pages = total_recordings.div_ceil(PAGE_SIZE);
    let page = requested_page.max(1).min(total_pages.max(1));
    let start = (page - 1) * PAGE_SIZE;
    let recordings = recordings.into_iter().skip(start).take(PAGE_SIZE).collect();
    RecordingPage {
        recordings,
        page,
        page_size: PAGE_SIZE,
        total_recordings,
        total_pages,
    }
}

const fn first_page() -> usize {
    1
}

impl AppServer {
    pub fn new(config: ServerConfig, app_state: Arc<AppState>) -> Self {
        Self { config, app_state }
    }

    pub fn router(&self) -> Router {
        let state = self.app_state.clone();
        Router::new()
            .route("/api/state", get(get_state))
            .route("/api/settings", get(get_settings).patch(patch_settings))
            .route("/api/weather", get(get_weather))
            .route("/api/volume", get(get_volume).put(put_volume))
            .route("/api/cat-photo", get(get_cat_photo))
            .route("/api/recordings", get(list_recordings))
            .route("/api/cat-events", get(list_cat_events))
            .route("/api/recordings/{date}/{filename}", get(recording_file))
            .route("/camera", get(camera_page))
            .route("/api/live/index.m3u8", get(live_playlist))
            .route("/api/camera.mjpeg", get(camera_stream))
            .route("/api/cameras", get(list_cameras))
            .route("/api/cameras/{id}/live/{file}", get(camera_live_file))
            .route("/api/cameras/{id}/archive.m3u8", get(archive_playlist))
            .route("/api/cameras/{id}/archive/coverage", get(archive_coverage))
            .route("/api/cameras/{id}/archive/clip.mp4", get(archive_clip))
            .route(
                "/api/cameras/{id}/archive/{date}/{hour}/{file}",
                get(archive_segment),
            )
            .route("/api/cameras/{id}/camera.mjpeg", get(camera_id_stream))
            .route("/directo-yi", get(second_camera_page))
            .route(
                "/api/walkie-talkie",
                post(play_walkie_talkie).layer(DefaultBodyLimit::max(1024 * 1024)),
            )
            .route("/ws", get(ws_handler))
            .merge(catalog::routes())
            .merge(tv::routes())
            .merge(walkie::routes())
            .merge(transcribe::routes())
            .merge(cat_id::routes())
            // Every page is the web app (web-app/, built into web/app), which
            // picks the screen from the path.
            .route_service("/", self.page(APP_PAGE))
            .route_service("/live", self.page(APP_PAGE))
            .route_service("/review", self.page(APP_PAGE))
            .route_service("/rutinas", self.page(APP_PAGE))
            .route_service("/dispositivos", self.page(APP_PAGE))
            .route_service("/ajustes", self.page(APP_PAGE))
            .route_service("/mando", self.page(APP_PAGE))
            .route_service("/camaras", self.page(APP_PAGE))
            .route_service("/gatos", self.page(APP_PAGE))
            .route_service("/eventos", self.page(APP_PAGE))
            .with_state(state)
            // Phones keep pages without this and would run an old chat
            // client; `no-cache` still revalidates cheaply via Last-Modified.
            .fallback_service(
                tower::ServiceBuilder::new()
                    .layer(SetResponseHeaderLayer::overriding(
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("no-cache"),
                    ))
                    .service(ServeDir::new(&self.config.web_dir)),
            )
    }

    /// A page under `web/`, served like the other static files: read from
    /// disk on every request (so UI changes need no rebuild) and marked
    /// `no-cache` so phones never keep an old copy.
    fn page(
        &self,
        file: &str,
    ) -> tower_http::set_header::SetResponseHeader<ServeFile, HeaderValue> {
        tower::ServiceBuilder::new()
            .layer(SetResponseHeaderLayer::overriding(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache"),
            ))
            .service(ServeFile::new(
                std::path::Path::new(&self.config.web_dir).join(file),
            ))
    }

    pub async fn run(self) -> anyhow::Result<()> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        tracing::info!("Server listening on {addr}");
        let main = axum::serve(listener, self.router());
        let Some(lan_port) = lan_port()? else {
            main.await?;
            return Ok(());
        };
        // The home network's TLS proxy (Caddy) comes in here: same app, but
        // every request needs a login (`lan_gate`).
        let lan_addr = format!("127.0.0.1:{lan_port}");
        let lan_listener = match tokio::net::TcpListener::bind(&lan_addr).await {
            Ok(listener) => listener,
            Err(error) => {
                // Another program on that port must not take BMO down.
                tracing::error!(%error, "Home-network port {lan_addr} unavailable (BMO_LAN_PORT); serving without it");
                main.await?;
                return Ok(());
            }
        };
        tracing::info!("Home-network port (login required) listening on {lan_addr}");
        let lan = axum::serve(lan_listener, lan_gate::LanGate::from_env().protect(self.router()));
        tokio::try_join!(main.into_future(), lan.into_future())?;
        Ok(())
    }
}

/// Port of the home network's login-gated listener (`BMO_LAN_PORT`), if any.
fn lan_port() -> anyhow::Result<Option<u16>> {
    match std::env::var("BMO_LAN_PORT") {
        Ok(port) if !port.trim().is_empty() => Ok(Some(
            port.trim().parse().map_err(|_| anyhow::anyhow!("BMO_LAN_PORT must be a port number"))?,
        )),
        _ => Ok(None),
    }
}

/// The old camera page duplicated `/live` with higher-latency settings;
/// keep the URL working for existing bookmarks.
async fn camera_page() -> Redirect {
    Redirect::to("/live")
}

/// Shortcut to the live page of the second camera.
async fn second_camera_page() -> Redirect {
    Redirect::to("/live?camera=cam2")
}

async fn list_cameras(State(state): State<Arc<AppState>>) -> Json<Vec<CameraInfo>> {
    let settings = state.settings.current();
    Json(
        state
            .cameras
            .all()
            .map(|camera| CameraInfo {
                id: camera.id.clone(),
                name: settings.camera_name(&camera.id).unwrap_or(&camera.name).to_string(),
                default_name: camera.name.clone(),
                vision: camera.vision,
                talk: if camera.id == crate::cameras::MAIN_ID {
                    Some("bmo")
                } else {
                    camera.speaker_url.as_ref().map(|_| "camera")
                },
            })
            .collect(),
    )
}

/// The live view used to read the recorder's own short playlist; it now
/// comes from the archive, so old URLs (bookmarks, cached pages) redirect.
async fn camera_live_file(
    State(state): State<Arc<AppState>>,
    Path((id, file)): Path<(String, String)>,
) -> Result<Redirect, StatusCode> {
    let camera = camera_for(&state, Some(&id))?;
    if file != "index.m3u8" {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Redirect::temporary(&format!(
        "/api/cameras/{}/archive.m3u8",
        camera.id
    )))
}

async fn live_playlist() -> Redirect {
    Redirect::temporary("/api/cameras/main/archive.m3u8")
}

/// `from`/`to` in Unix seconds; `window` in seconds for the live playlist.
#[derive(Debug, Deserialize)]
struct ArchiveQuery {
    from: Option<i64>,
    to: Option<i64>,
    window: Option<i64>,
}

fn unix_time(seconds: i64) -> Result<chrono::DateTime<chrono::Utc>, StatusCode> {
    chrono::DateTime::from_timestamp(seconds, 0).ok_or(StatusCode::BAD_REQUEST)
}

/// `[from, to]` from a query, rejecting reversed or over-long ranges.
fn archive_range(
    query: &ArchiveQuery,
    max_seconds: i64,
) -> Result<(chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>), StatusCode> {
    let (Some(from), Some(to)) = (query.from, query.to) else {
        return Err(StatusCode::BAD_REQUEST);
    };
    if to <= from || to - from > max_seconds {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok((unix_time(from)?, unix_time(to)?))
}

/// Scan a camera's archive off the async workers.
async fn scan_archive(
    root: std::path::PathBuf,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<archive::Segment>, StatusCode> {
    tokio::task::spawn_blocking(move || archive::scan(&root, from, to))
        .await
        .map_err(|error| {
            tracing::warn!(%error, "archive scan task failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .map_err(|error| {
            tracing::warn!(%error, "failed to scan the recording archive");
            StatusCode::INTERNAL_SERVER_ERROR
        })
}

/// HLS playlist of a camera's archive. Without `from`/`to` it is the live
/// playlist: a sliding window of the last `window` seconds (at most
/// `BMO_LIVE_DVR_SECONDS`, one hour by default) that players can rewind
/// through. With them it is a closed (VOD) playlist of that range.
async fn archive_playlist(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ArchiveQuery>,
) -> Result<Response, StatusCode> {
    let camera = camera_for(&state, Some(&id))?;
    let vod = query.from.is_some() || query.to.is_some();
    let (from, to) = if vod {
        archive_range(&query, archive::MAX_VOD_SECONDS)?
    } else {
        let limit = archive::live_window_seconds();
        let window = query.window.unwrap_or(limit).clamp(60, limit);
        let now = chrono::Utc::now();
        (now - chrono::Duration::seconds(window), now + chrono::Duration::minutes(1))
    };
    let mut segments = scan_archive(camera.archive_root, from, to).await?;
    if !vod {
        segments = archive::contiguous_tail(segments);
    }
    if segments.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    let playlist = archive::render_playlist(&segments, "archive/", vod);
    let mut response = Response::new(Body::from(playlist));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.apple.mpegurl"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    Ok(response)
}

/// One archive segment. Segments never change once written, so browsers
/// may keep them while scrubbing back and forth.
async fn archive_segment(
    State(state): State<Arc<AppState>>,
    Path((id, date, hour, file)): Path<(String, String, String, String)>,
) -> Result<Response, StatusCode> {
    let camera = camera_for(&state, Some(&id))?;
    let path = archive::segment_file(&camera.archive_root, &date, &hour, &file)
        .ok_or(StatusCode::NOT_FOUND)?;
    let request = axum::http::Request::builder()
        .uri("/segment.ts")
        .body(Body::empty())
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let mut response = ServeFile::new(path)
        .oneshot(request)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if response.status().is_success() {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("video/mp2t"),
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=86400, immutable"),
        );
    }
    Ok(response.map(Body::new))
}

/// Recorded spans of a camera for the timeline.
#[derive(Debug, Serialize)]
struct CoverageResponse {
    spans: Vec<archive::Span>,
    /// Cat events that overlap the range, oldest first.
    events: Vec<CoverageEvent>,
    /// Server time, so the page draws «now» with the Pi's clock.
    now: chrono::DateTime<chrono::Utc>,
    /// How far back the live playlist reaches, in seconds.
    live_window_seconds: i64,
}

/// A cat event on the timeline, with the photo the detector archived.
#[derive(Debug, Serialize)]
struct CoverageEvent {
    #[serde(flatten)]
    event: recording::CatEvent,
    /// URL of the event's thumbnail: the crop of the first cat, else the
    /// whole frame; absent when nothing was archived (e.g. it was pruned).
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnail: Option<String>,
}

/// Thumbnail URL of cat event `event_id` of camera `camera_id`, if its
/// photos are still in the archive.
fn event_thumbnail(archive: &crate::cat_id::CatArchive, camera_id: &str, event_id: &str) -> Option<String> {
    let sighting = format!("{camera_id}-{event_id}");
    let file = ["cat-0.jpg", "frame.jpg"]
        .into_iter()
        .find(|file| archive.image_path(&sighting, file).is_some())?;
    Some(format!("/api/events/{sighting}/{file}"))
}

/// Continuous recording spans in `[from, to]` (the last 24 h by default).
async fn archive_coverage(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ArchiveQuery>,
) -> Result<Json<CoverageResponse>, StatusCode> {
    let camera = camera_for(&state, Some(&id))?;
    let now = chrono::Utc::now();
    let (from, to) = if query.from.is_none() && query.to.is_none() {
        (now - chrono::Duration::hours(24), now)
    } else {
        archive_range(&query, archive::MAX_COVERAGE_SECONDS)?
    };
    let segments = scan_archive(camera.archive_root, from, to).await?;
    let (event_root, camera_id) = (camera.event_root, camera.id);
    let events = tokio::task::spawn_blocking(move || {
        let mut events = recording::list_retained_cat_events(&event_root, now, recording::retention_hours())?;
        events.retain(|event| event.started_at <= to && event.ended_at.unwrap_or(now) >= from);
        events.reverse();
        let archive = crate::cat_id::CatArchive::from_env();
        Ok::<_, std::io::Error>(
            events
                .into_iter()
                .map(|event| {
                    let thumbnail = event_thumbnail(&archive, &camera_id, &event.id);
                    CoverageEvent { event, thumbnail }
                })
                .collect::<Vec<_>>(),
        )
    })
    .await
    .map_err(|error| {
        tracing::warn!(%error, "cat event catalogue task failed");
        StatusCode::INTERNAL_SERVER_ERROR
    })?
    .map_err(|error| {
        tracing::warn!(%error, "failed to list cat events");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(Json(CoverageResponse {
        spans: archive::coverage(&segments),
        events,
        now,
        live_window_seconds: archive::live_window_seconds(),
    }))
}

/// One line of an ffmpeg concat list read from a pipe: `file:` so the
/// path is not taken relative to `pipe:`, quoted as the demuxer expects.
fn concat_line(path: &std::path::Path) -> String {
    format!(
        "file 'file:{}'\n",
        path.to_string_lossy().replace('\'', r"'\''")
    )
}

/// Download `[from, to]` (at most 30 min) as one MP4, remuxed on the fly
/// by ffmpeg without re-encoding.
async fn archive_clip(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ArchiveQuery>,
) -> Result<Response, StatusCode> {
    let camera = camera_for(&state, Some(&id))?;
    let (from, to) = archive_range(&query, archive::MAX_CLIP_SECONDS)?;
    let root = std::path::absolute(&camera.archive_root).map_err(|error| {
        tracing::warn!(%error, "archive root has no absolute path");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let segments = scan_archive(root.clone(), from, to).await?;
    if segments.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    let list: String = segments
        .iter()
        .map(|segment| concat_line(&root.join(&segment.path)))
        .collect();
    let ffmpeg_bin = std::env::var("BMO_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let mut child = tokio::process::Command::new(&ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            "pipe:0",
            "-map",
            "0",
            "-c",
            "copy",
            "-bsf:a",
            "aac_adtstoasc",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "-f",
            "mp4",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::error!(%error, "failed to start the clip remuxer");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        tracing::error!("clip remuxer has no pipes");
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    };
    tokio::spawn(async move {
        if let Err(error) = stdin.write_all(list.as_bytes()).await {
            tracing::warn!(%error, "failed to send the clip list to ffmpeg");
        }
    });
    // The child rides along with the stream: a client that disconnects
    // drops the body, which kills ffmpeg (`kill_on_drop`).
    let body = futures::stream::unfold(Some((stdout, child)), |state| async move {
        let (mut stdout, child) = state?;
        let mut buffer = vec![0_u8; 64 * 1024];
        match stdout.read(&mut buffer).await {
            Ok(0) => None,
            Ok(read) => {
                buffer.truncate(read);
                Some((Ok::<_, std::io::Error>(Bytes::from(buffer)), Some((stdout, child))))
            }
            Err(error) => {
                tracing::warn!(%error, "clip remuxer output failed");
                Some((Err(error), None))
            }
        }
    });
    let name = from
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d_%H-%M-%S");
    let disposition = HeaderValue::from_str(&format!(
        "attachment; filename=\"bmo-{}-{name}.mp4\"",
        camera.id
    ))
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut response = Response::new(Body::from_stream(body));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    response
        .headers_mut()
        .insert(header::CONTENT_DISPOSITION, disposition);
    Ok(response)
}

const WALKIE_TALKIE_MAX_SECONDS: &str = "20";

async fn play_walkie_talkie(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CameraQuery>,
    headers: HeaderMap,
    audio: Bytes,
) -> Result<StatusCode, (StatusCode, &'static str)> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !matches!(
        content_type.split(';').next(),
        Some("audio/webm" | "audio/mp4" | "audio/ogg")
    ) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported audio format",
        ));
    }
    if audio.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "empty audio message"));
    }
    tracing::info!(
        content_type,
        bytes = audio.len(),
        "walkie-talkie audio received"
    );

    // Another camera's page talks through that camera's own speaker.
    let camera = camera_for(&state, query.camera.as_deref())
        .map_err(|status| (status, "unknown camera"))?;
    if camera.id != crate::cameras::MAIN_ID {
        let Some(url) = camera.speaker_url.as_deref() else {
            return Err((StatusCode::NOT_FOUND, "this camera has no speaker"));
        };
        let volume = state.settings.current().speaker_volume_for(&camera.id);
        return walkie::play_on_camera(&camera, url, volume, content_type, audio).await;
    }

    let _playback_guard = state.speaker_lock.try_lock().map_err(|_| {
        (
            StatusCode::CONFLICT,
            "BMO or another walkie-talkie message is playing",
        )
    })?;

    // The speaker is on the HDMI output, silent while the face keeps the
    // screen off. Looking busy makes the face switch it on; then wait for
    // the link to carry sound again.
    let was_idle = *state.bmo_state.read().await == BmoState::Idle;
    let screen_was_off = crate::display::is_off();
    if was_idle {
        state.set_state(BmoState::Speaking).await;
    }
    if screen_was_off && !crate::display::wait_until_audible().await {
        tracing::warn!("the display stayed off; the walkie-talkie message may not be heard");
    }
    let result = decode_and_play(content_type, &audio).await;
    if was_idle {
        state.set_state(BmoState::Idle).await;
    }
    result
}

/// Where the decoded walkie-talkie message is kept while it plays.
const WALKIE_TALKIE_WAV: &str = "data/cache/walkie/message.wav";

/// Decodes a browser recording with ffmpeg and plays it on the speaker.
///
/// ffmpeg only decodes, to a WAV file that `pw-play` then plays: ffmpeg's
/// own PulseAudio output exits without draining its buffer, which cut the
/// last two seconds of every message and all of a short one.
async fn decode_and_play(content_type: &str, audio: &[u8]) -> Result<StatusCode, (StatusCode, &'static str)> {
    let ffmpeg_bin =
        std::env::var("BMO_WALKIE_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let audio_sink = std::env::var("BMO_WALKIE_SINK").unwrap_or_else(|_| "hdmi_stereo".to_string());
    let wav_path = std::path::Path::new(WALKIE_TALKIE_WAV);
    if let Some(dir) = wav_path.parent()
        && let Err(error) = tokio::fs::create_dir_all(dir).await
    {
        tracing::error!(%error, "failed to create the walkie-talkie cache folder");
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "audio player unavailable"));
    }
    let mut child = tokio::process::Command::new(&ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-vn",
            "-t",
            WALKIE_TALKIE_MAX_SECONDS,
            "-ac",
            "2",
            "-ar",
            "48000",
            "-f",
            "wav",
            "-y",
        ])
        .arg(wav_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::error!(%error, "failed to start walkie-talkie decoder");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "audio player unavailable",
            )
        })?;

    let mut stdin = child.stdin.take().ok_or_else(|| {
        tracing::error!("walkie-talkie decoder has no stdin");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "audio player unavailable",
        )
    })?;
    let write_result = stdin.write_all(audio).await;
    drop(stdin);

    let output = tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| {
            tracing::warn!("walkie-talkie decoding timed out");
            (StatusCode::REQUEST_TIMEOUT, "audio playback timed out")
        })?
        .map_err(|error| {
            tracing::error!(%error, "walkie-talkie decoder failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "audio playback failed")
        })?;
    if let Err(error) = write_result {
        tracing::warn!(%error, "failed to send walkie-talkie audio to decoder");
        return Err((StatusCode::BAD_REQUEST, "invalid audio message"));
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr_preview: String = stderr.chars().take(2_000).collect();
        tracing::warn!(
            status = %output.status,
            content_type,
            bytes = audio.len(),
            stderr = stderr_preview,
            "walkie-talkie audio was rejected"
        );
        return Err((StatusCode::BAD_REQUEST, "invalid audio message"));
    }

    let started = std::time::Instant::now();
    let mut player = tokio::process::Command::new("pw-play")
        .args(["--target", &audio_sink])
        .arg(wav_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::error!(%error, "failed to start pw-play for the walkie-talkie");
            (StatusCode::INTERNAL_SERVER_ERROR, "audio player unavailable")
        })?;
    let status = tokio::time::timeout(std::time::Duration::from_secs(30), player.wait())
        .await
        .map_err(|_| {
            tracing::warn!("walkie-talkie playback timed out");
            (StatusCode::REQUEST_TIMEOUT, "audio playback timed out")
        })?
        .map_err(|error| {
            tracing::error!(%error, "walkie-talkie player failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "audio playback failed")
        })?;
    if !status.success() {
        tracing::error!(%status, sink = audio_sink, "pw-play could not play the walkie-talkie message");
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "audio playback failed"));
    }

    tracing::info!(
        content_type,
        bytes = audio.len(),
        played_ms = started.elapsed().as_millis() as u64,
        "walkie-talkie audio played"
    );
    Ok(StatusCode::NO_CONTENT)
}

async fn camera_stream(State(state): State<Arc<AppState>>) -> Response {
    mjpeg_response(state.camera_frame_tx.subscribe())
}

/// MJPEG of any camera whose detector is running.
async fn camera_id_stream(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Response, StatusCode> {
    let frames = state.frame_tx(&id).ok_or(StatusCode::NOT_FOUND)?;
    Ok(mjpeg_response(frames.subscribe()))
}

fn mjpeg_response(receiver: tokio::sync::watch::Receiver<Option<Arc<[u8]>>>) -> Response {
    let stream = futures::stream::unfold(receiver, |mut receiver| async move {
        loop {
            if receiver.changed().await.is_err() {
                return None;
            }
            let frame = receiver.borrow_and_update().clone();
            if let Some(frame) = frame {
                let mut chunk = Vec::with_capacity(frame.len() + 96);
                chunk.extend_from_slice(
                    b"--bmo-frame\r\nContent-Type: image/jpeg\r\nContent-Length: ",
                );
                chunk.extend_from_slice(frame.len().to_string().as_bytes());
                chunk.extend_from_slice(b"\r\n\r\n");
                chunk.extend_from_slice(&frame);
                chunk.extend_from_slice(b"\r\n");
                return Some((Ok::<Bytes, Infallible>(Bytes::from(chunk)), receiver));
            }
        }
    });
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("multipart/x-mixed-replace; boundary=bmo-frame"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    response
}

#[derive(Debug, Serialize)]
struct SettingsResponse {
    settings: RuntimeSettings,
    /// `false` when the vision runtime is not running (disabled in
    /// `config.toml`, built without `hailo-vision`, or crashed), in which
    /// case cat toggles are stored but have no effect yet.
    vision_available: bool,
}

fn settings_response(state: &AppState, settings: RuntimeSettings) -> SettingsResponse {
    SettingsResponse {
        settings,
        vision_available: state
            .vision_available
            .load(std::sync::atomic::Ordering::Relaxed),
    }
}

async fn get_settings(State(state): State<Arc<AppState>>) -> Json<SettingsResponse> {
    Json(settings_response(&state, state.settings.current()))
}

async fn patch_settings(
    State(state): State<Arc<AppState>>,
    Json(patch): Json<SettingsPatch>,
) -> Result<Json<SettingsResponse>, (StatusCode, String)> {
    match state.settings.update(&patch).await {
        Ok(settings) => {
            // The Pi's face reloads its night window and subtitles.
            state.publish_face_event(r#"{"type":"settings"}"#.to_string());
            Ok(Json(settings_response(&state, settings)))
        }
        Err(SettingsError::Invalid(message)) => Err((StatusCode::UNPROCESSABLE_ENTITY, message)),
        Err(error) => {
            tracing::error!(%error, "failed to update runtime settings");
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "no se pudieron guardar los ajustes".to_string(),
            ))
        }
    }
}

/// The photo of the last cat alert (JPEG), for the Pi's face.
async fn get_cat_photo(
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, StatusCode> {
    let photo = state
        .last_cat_photo
        .read()
        .await
        .clone()
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "image/jpeg")],
        Bytes::copy_from_slice(&photo),
    ))
}

/// Weather at a glance for screens (the clock on the Pi's face).
async fn get_weather(
    State(state): State<Arc<AppState>>,
) -> Result<Json<crate::tools::builtin::weather::Glance>, (StatusCode, String)> {
    let Some(weather) = state.weather.get() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "weather is not configured".into(),
        ));
    };
    weather.glance().await.map(Json).map_err(|error| {
        tracing::warn!(%error, "weather glance failed");
        (
            StatusCode::BAD_GATEWAY,
            "weather service unavailable".into(),
        )
    })
}

/// Body of `PUT /api/volume`.
#[derive(Debug, Deserialize)]
struct VolumeRequest {
    /// New level, `0..=1`.
    volume: f32,
    /// Play the confirmation chime afterwards, so the level can be heard
    /// (sliders ask for it when the finger lifts).
    #[serde(default)]
    preview: bool,
}

fn volume_error(error: crate::volume::VolumeError) -> (StatusCode, String) {
    match error {
        crate::volume::VolumeError::OutOfRange => (StatusCode::BAD_REQUEST, error.to_string()),
        other => {
            tracing::warn!(error = %other, "system volume unavailable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "system volume unavailable".into(),
            )
        }
    }
}

/// System output volume (the speaker BMO talks through).
async fn get_volume() -> Result<Json<crate::volume::Volume>, (StatusCode, String)> {
    crate::volume::get().await.map(Json).map_err(volume_error)
}

/// Set the system output volume; replies with the new level. With
/// `preview`, the chime then plays on the Pi speaker (in the background,
/// skipped if BMO is talking).
async fn put_volume(
    State(state): State<Arc<AppState>>,
    Json(request): Json<VolumeRequest>,
) -> Result<Json<crate::volume::Volume>, (StatusCode, String)> {
    let volume = crate::volume::set(request.volume)
        .await
        .map_err(volume_error)?;
    tracing::info!(
        volume = volume.volume,
        preview = request.preview,
        "system volume changed"
    );
    if request.preview {
        tokio::spawn(async move {
            match crate::tts::speaker::play_volume_preview(&state).await {
                Ok(true) => {}
                Ok(false) => tracing::debug!("volume chime skipped: the speaker is busy"),
                Err(error) => tracing::warn!(%error, "could not play the volume chime"),
            }
        });
    }
    Ok(Json(volume))
}

async fn get_state(State(s): State<Arc<AppState>>) -> impl IntoResponse {
    let current = *s.bmo_state.read().await;
    format!("{current:?}")
}

async fn list_recordings(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PageQuery>,
) -> Result<Json<RecordingPage>, StatusCode> {
    let root = camera_for(&state, query.camera.as_deref())?.archive_root;
    let recordings = tokio::task::spawn_blocking(move || recording::list_blocks(&root))
        .await
        .map_err(|error| {
            tracing::warn!(%error, "recording catalogue task failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .map_err(|error| {
            tracing::warn!(%error, "failed to list recording blocks");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    Ok(Json(paginate_recordings(recordings, query.page)))
}

async fn list_cat_events(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PageQuery>,
) -> Result<Json<EventPage>, StatusCode> {
    let camera = camera_for(&state, query.camera.as_deref())?;
    let root = camera.event_root;
    let archive_root = camera.archive_root;
    let (events, blocks) = tokio::task::spawn_blocking(move || {
        let events = recording::list_retained_cat_events(
            &root,
            chrono::Utc::now(),
            recording::retention_hours(),
        )?;
        let blocks = recording::list_blocks(&archive_root)?;
        Ok::<_, std::io::Error>((events, blocks))
    })
    .await
    .map_err(|error| {
        tracing::warn!(%error, "cat event catalogue task failed");
        StatusCode::INTERNAL_SERVER_ERROR
    })?
    .map_err(|error| {
        tracing::warn!(%error, "failed to list cat events");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let mut page = paginate_events(events, query.page);
    for event in &page.events {
        if let Some(block) = find_recording_for_event(&blocks, event.started_at) {
            page.recording_paths
                .insert(event.id.clone(), block.path.clone());
            page.recording_offsets
                .insert(event.id.clone(), seconds_into(block, event.started_at));
        }
    }
    Ok(Json(page))
}

/// How much later the cat shows up in the hourly MP4 than its block's file
/// name says. The recorder names each file when it opens it, with frames
/// already queued in ffmpeg, so the video runs a few seconds behind the
/// name. Measured on five events on 2026-11-14: the cat appeared 2–6.5 s
/// after the naive offset (median 4.5 s); with this lag and the page's 2 s
/// lead, playback starts 0–4.5 s before the cat (about 2.5 s typically).
const ARCHIVE_LAG_SECONDS: f64 = 4.0;

/// Seconds into `block` where something seen at `at` appears (never
/// negative), including [`ARCHIVE_LAG_SECONDS`].
fn seconds_into(block: &recording::RecordingBlock, at: chrono::DateTime<chrono::Utc>) -> f64 {
    let naive = (at - block.started_at).num_milliseconds().max(0) as f64 / 1000.0;
    naive + ARCHIVE_LAG_SECONDS
}

fn find_recording_for_event(
    blocks: &[recording::RecordingBlock],
    event_time: chrono::DateTime<chrono::Utc>,
) -> Option<&recording::RecordingBlock> {
    blocks.iter().find(|block| {
        block.started_at <= event_time && event_time < block.started_at + chrono::Duration::hours(1)
    })
}

async fn recording_file(
    State(state): State<Arc<AppState>>,
    Path((date, filename)): Path<(String, String)>,
    Query(query): Query<CameraQuery>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !is_archive_component(&date, true) || !is_archive_component(&filename, false) {
        return Err(StatusCode::NOT_FOUND);
    }
    let root = camera_for(&state, query.camera.as_deref())?.archive_root;
    let path = root.join(date).join(filename);
    let mut request = axum::http::Request::builder()
        .uri("/recording.mp4")
        .body(Body::empty())
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if let Some(range) = headers.get(header::RANGE) {
        request.headers_mut().insert(header::RANGE, range.clone());
    }
    let response = ServeFile::new(path)
        .oneshot(request)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(response.map(Body::new))
}

fn is_archive_component(value: &str, date: bool) -> bool {
    let valid_length = if date {
        value.len() == 10
    } else {
        value.len() > 4
    };
    valid_length
        && !value.contains(['/', '\\'])
        && if date {
            value
                .chars()
                .all(|character| character.is_ascii_digit() || character == '-')
        } else {
            value.ends_with(".mp4")
                && value.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
                })
        }
}

/// Queue `text` for the web chat speaker; a closed speaker only means the
/// reply is shown without audio.
fn send_speech(speech: &tokio::sync::mpsc::UnboundedSender<String>, text: &str) {
    if speech.send(text.to_string()).is_err() {
        tracing::debug!("web chat speaker already stopped");
    }
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let origin = header("origin");
    if !ws_origin_allowed(origin, header("host"), header("x-forwarded-host"), &allowed_origins()) {
        tracing::warn!(?origin, host = ?header("host"), "WebSocket from a foreign page refused");
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// Extra page origins allowed to open `/ws` (`BMO_ALLOWED_ORIGINS`, comma
/// separated, e.g. `http://192.168.1.20:5173` for `pnpm dev` on a phone).
fn allowed_origins() -> Vec<String> {
    std::env::var("BMO_ALLOWED_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(|origin| origin.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|origin| !origin.is_empty())
        .collect()
}

/// Whether a WebSocket handshake may go on. Browsers always send `Origin`,
/// and a page can't fake it, so a page from another site (which could
/// otherwise give BMO orders from a browser inside the tailnet) is refused.
/// Clients that aren't browsers (the Pi's face) send none and are allowed.
/// The page must come from the address it connects to (`Host`, or the
/// `X-Forwarded-Host` that Tailscale Serve passes on), from the machine
/// itself, or from `extra`.
fn ws_origin_allowed(
    origin: Option<&str>,
    host: Option<&str>,
    forwarded_host: Option<&str>,
    extra: &[String],
) -> bool {
    let Some(origin) = origin.map(|origin| origin.trim().trim_end_matches('/').to_ascii_lowercase()) else {
        return true;
    };
    if extra.contains(&origin) {
        return true;
    }
    let Some(authority) = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .filter(|authority| !authority.is_empty() && !authority.contains('/'))
    else {
        return false;
    };
    let hostname = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    if matches!(hostname, "localhost" | "127.0.0.1" | "::1") {
        return true;
    }
    [host, forwarded_host]
        .into_iter()
        .flatten()
        .any(|host| host.trim().eq_ignore_ascii_case(authority))
}

/// Remove control tokens that some local chat models expose in plain output.
fn clean_chat_response(response: String) -> String {
    response.replace("<|im_end|>", "").trim().to_owned()
}

/// A chat message from one WebSocket client.
struct ChatRequest {
    message: String,
    /// Where the reply is heard: on the client itself or on the Pi.
    output: ReplyOutput,
}

/// Where a web chat reply is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyOutput {
    /// The browser that asked plays it (`"audio":"client"`).
    Client,
    /// The Pi's HDMI speaker (the default, for older pages).
    Speaker,
}

impl ReplyOutput {
    fn from_request(data: &serde_json::Value) -> Self {
        match data.get("audio").and_then(|value| value.as_str()) {
            Some("client") => Self::Client,
            _ => Self::Speaker,
        }
    }
}

/// Turn one [`ClientSpeech`](crate::tts::speaker::ClientSpeech) into the
/// WebSocket frames the page expects: a `speak_audio` JSON event, followed
/// by the WAV as a binary frame when there is audio, or a `speak_end` event.
fn client_speech_frames(speech: crate::tts::speaker::ClientSpeech) -> Vec<Message> {
    use crate::tts::speaker::ClientSpeech;
    match speech {
        ClientSpeech::Sentence {
            timeline,
            wav,
            text,
        } => {
            let event = timeline.to_client_event_json(wav.is_some(), text.as_deref());
            let mut frames = vec![Message::Text(event.into())];
            if let Some(wav) = wav {
                frames.push(Message::Binary(Bytes::from(wav)));
            }
            frames
        }
        ClientSpeech::End { id } => {
            let event = serde_json::json!({"type": "speak_end", "id": id}).to_string();
            vec![Message::Text(event.into())]
        }
    }
}

/// `{"action":"listen"}`: make the local voice loop listen now, as if it
/// had heard «Bimo» (sent when someone touches the face on the Pi's
/// screen). Only while BMO is idle: a touch while it thinks or talks must
/// not start a second command.
async fn request_listen(state: &AppState) {
    let current = *state.bmo_state.read().await;
    if current != BmoState::Idle {
        tracing::debug!(?current, "listen request ignored: BMO is busy");
        return;
    }
    if !state.listen.request() {
        tracing::warn!("listen request ignored: the local voice loop is not running");
    }
}

async fn handle_socket(socket: WebSocket, state: Arc<AppState>) {
    let (mut sender, mut receiver) = socket.split();

    let mut rx = state.state_tx.subscribe();
    let mut face_rx = state.face_tx.subscribe();

    // Send current state
    let current = *state.bmo_state.read().await;
    let msg = serde_json::json!({"type": "state", "state": format!("{current:?}")}).to_string();
    if let Err(error) = sender.send(Message::Text(msg.into())).await {
        tracing::debug!(%error, "web client left before the first state");
        return;
    }

    // Chat text replies and, for replies heard on the client, its audio.
    let (tx_out, mut rx_out) = tokio::sync::mpsc::channel::<String>(32);
    let (speech_tx, mut speech_rx) =
        tokio::sync::mpsc::channel::<crate::tts::speaker::ClientSpeech>(4);

    // Forward state changes, face events and replies to the WebSocket.
    let mut send_task = tokio::spawn(async move {
        loop {
            let frames = tokio::select! {
                Ok(new_state) = rx.recv() => {
                    let msg = serde_json::json!({"type": "state", "state": format!("{new_state:?}")}).to_string();
                    vec![Message::Text(msg.into())]
                }
                Ok(event) = face_rx.recv() => vec![Message::Text(event.as_ref().into())],
                Some(text) = rx_out.recv() => vec![Message::Text(text.into())],
                Some(speech) = speech_rx.recv() => client_speech_frames(speech),
                else => break,
            };
            for frame in frames {
                if sender.send(frame).await.is_err() {
                    return;
                }
            }
        }
    });

    // Chats are answered one at a time by a worker, so the receive loop
    // stays free to read the client's "spoken" acknowledgements.
    let (chat_tx, mut chat_rx) = tokio::sync::mpsc::channel::<ChatRequest>(8);
    let (ack_tx, mut ack_rx) = tokio::sync::mpsc::channel::<u64>(8);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        let mut reply_id: u64 = 0;
        while let Some(request) = chat_rx.recv().await {
            reply_id += 1;
            // Acks for earlier replies that timed out are stale now.
            while ack_rx.try_recv().is_ok() {}
            answer_chat(
                &worker_state,
                request,
                reply_id,
                &tx_out,
                &speech_tx,
                &mut ack_rx,
            )
            .await;
        }
    });

    let listen_state = state.clone();
    let mut recv_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = receiver.next().await {
            let Message::Text(text) = msg else { continue };
            let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            match data.get("action").and_then(|v| v.as_str()) {
                Some("chat") => {
                    let Some(message) = data.get("message").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let request = ChatRequest {
                        message: message.to_string(),
                        output: ReplyOutput::from_request(&data),
                    };
                    if chat_tx.send(request).await.is_err() {
                        break;
                    }
                }
                Some("listen") => request_listen(&listen_state).await,
                Some("spoken") => {
                    let Some(id) = data.get("id").and_then(|v| v.as_u64()) else {
                        continue;
                    };
                    let played = data.get("played").and_then(|v| v.as_u64()).unwrap_or(0);
                    let failed = data.get("failed").and_then(|v| v.as_u64()).unwrap_or(0);
                    let error = data.get("error").and_then(|v| v.as_str()).unwrap_or("");
                    if failed > 0 {
                        tracing::warn!(
                            id,
                            played,
                            failed,
                            error,
                            "web client could not play the reply audio"
                        );
                    } else {
                        tracing::info!(id, played, "web client played the reply");
                    }
                    if let Err(error) = ack_tx.try_send(id) {
                        tracing::warn!(%error, "dropped a web chat playback acknowledgement");
                    }
                }
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => recv_task.abort(),
        _ = &mut recv_task => {},
    }
    // A reply in progress finishes (or notices the client left) on its own.
    drop(worker);
}

/// Answer one web chat message: stream the LLM reply into speech, send the
/// text, and wait until it has been spoken on the chosen output.
async fn answer_chat(
    state: &Arc<AppState>,
    request: ChatRequest,
    reply_id: u64,
    tx_out: &tokio::sync::mpsc::Sender<String>,
    client_speech: &tokio::sync::mpsc::Sender<crate::tts::speaker::ClientSpeech>,
    acks: &mut tokio::sync::mpsc::Receiver<u64>,
) {
    tracing::info!(output = ?request.output, "web chat message");
    state.set_state(BmoState::Thinking).await;

    let prepared_chat = {
        let llm = state.llm.read().await;
        llm.as_ref().map(|handle| match handle.conv.lock() {
            Ok(conversation) => Ok((
                handle.engine.clone(),
                conversation.system_prompt().to_string(),
            )),
            Err(error) => Err(format!("conversation lock poisoned: {error}")),
        })
    };

    // Speech starts with the first generated sentence; the face stays in
    // Thinking until audio plays.
    let (speech_tx, speech_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let tts = state.tts.read().await.clone();

    let reply = async move {
        let response = match prepared_chat {
            Some(Ok((engine, system_prompt))) => {
                match crate::tools::dispatch::chat_with_tools_streaming(
                    engine,
                    state.tools.clone(),
                    &system_prompt,
                    &request.message,
                    &[],
                    speech_tx.clone(),
                )
                .await
                {
                    Ok(response) => clean_chat_response(response),
                    Err(error) => {
                        let reply = format!("Error: {error}");
                        send_speech(&speech_tx, &reply);
                        reply
                    }
                }
            }
            Some(Err(error)) => {
                tracing::error!(%error, "failed to prepare web chat");
                let reply = "Error interno de conversación".to_string();
                send_speech(&speech_tx, &reply);
                reply
            }
            None => {
                let reply = "LLM no disponible".to_string();
                send_speech(&speech_tx, &reply);
                reply
            }
        };
        // Closing the channel lets the speaker finish.
        drop(speech_tx);
        let resp = serde_json::json!({"type": "chat", "message": response}).to_string();
        if tx_out.send(resp).await.is_err() {
            tracing::debug!("web chat closed before the reply was sent");
        }
    };

    let speak = async {
        match request.output {
            ReplyOutput::Client => {
                crate::tts::speaker::speak_stream_to_client(
                    state,
                    tts,
                    speech_rx,
                    client_speech,
                    acks,
                    reply_id,
                )
                .await
            }
            ReplyOutput::Speaker => {
                crate::tts::speaker::speak_stream(state, tts, speech_rx, "hdmi_stereo", "bmo_chat")
                    .await
            }
        }
    };

    // One reply at a time: this returns once it has been spoken.
    let ((), spoken) = tokio::join!(reply, speak);
    if let Err(error) = spoken {
        tracing::warn!("web chat reply could not be spoken: {error:#}");
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn ws_accepts_its_own_pages_and_non_browsers() {
        let none: &[String] = &[];
        assert!(ws_origin_allowed(None, Some("127.0.0.1:8080"), None, none), "the Pi's face sends no Origin");
        assert!(ws_origin_allowed(
            Some("https://bmo.example.ts.net"),
            Some("127.0.0.1:8080"),
            Some("bmo.example.ts.net"),
            none
        ));
        assert!(ws_origin_allowed(Some("https://BMO.example.ts.net/"), Some("bmo.example.ts.net"), None, none));
        assert!(ws_origin_allowed(Some("http://localhost:5173"), Some("localhost:5173"), None, none));
        assert!(ws_origin_allowed(Some("http://127.0.0.1:8080"), Some("127.0.0.1:8080"), None, none));
        let extra = vec!["http://192.168.1.20:5173".to_string()];
        assert!(ws_origin_allowed(Some("http://192.168.1.20:5173"), Some("127.0.0.1:8080"), None, &extra));
    }

    #[test]
    fn ws_refuses_foreign_pages() {
        let none: &[String] = &[];
        let host = Some("bmo.example.ts.net");
        for origin in ["https://evil.example", "null", "", "https://bmo.example.ts.net.evil.example", "file://", "https://evil.example/bmo.example.ts.net"] {
            assert!(!ws_origin_allowed(Some(origin), host, host, none), "{origin}");
        }
        assert!(!ws_origin_allowed(Some("http://bmo.example.ts.net:8080"), host, None, none), "port must match too");
    }

    use super::*;

    #[test]
    fn concat_lines_quote_single_quotes() {
        assert_eq!(
            concat_line(std::path::Path::new("/d/it's/a.ts")),
            "file 'file:/d/it'\\''s/a.ts'\n"
        );
    }

    #[test]
    fn archive_ranges_must_be_ordered_and_bounded() {
        let query = |from, to| ArchiveQuery { from, to, window: None };
        assert!(archive_range(&query(Some(100), Some(200)), 3600).is_ok());
        assert!(archive_range(&query(Some(200), Some(100)), 3600).is_err());
        assert!(archive_range(&query(Some(0), Some(3601)), 3600).is_err());
        assert!(archive_range(&query(Some(100), None), 3600).is_err());
    }

    fn get_request(uri: &str) -> axum::http::Request<Body> {
        axum::http::Request::builder()
            .uri(uri)
            .body(Body::empty())
            .expect("request")
    }

    #[tokio::test]
    async fn unknown_or_disabled_cameras_are_not_found() {
        use tower::ServiceExt;
        let config = ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            web_dir: std::path::PathBuf::from("web"),
        };
        let server = AppServer::new(config, Arc::new(AppState::new()));
        for uri in [
            "/api/recordings?camera=garaje",
            "/api/cat-events?camera=garaje",
            "/api/cameras/garaje/live/index.m3u8",
            "/api/cameras/garaje/archive.m3u8",
            "/api/cameras/garaje/archive/coverage",
            "/api/cameras/garaje/archive/2026-11-20/10/1-2-3-2000000.ts",
            "/api/cameras/garaje/camera.mjpeg",
            "/api/recordings/2026-11-18/00-00-00.mp4?camera=garaje",
        ] {
            let response = server.router().oneshot(get_request(uri)).await.expect("response");
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        let response = server
            .router()
            .oneshot(get_request("/api/cameras"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .expect("body");
        let cameras: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(cameras[0]["id"], "main");
    }

    #[tokio::test]
    async fn pages_are_served_from_the_web_dir() {
        use tower::ServiceExt;
        let config = ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            web_dir: std::path::PathBuf::from("web"),
        };
        let server = AppServer::new(config, Arc::new(AppState::new()));
        // Every page route answers with the web app.
        for uri in ["/", "/rutinas", "/dispositivos", "/ajustes", "/camaras", "/live", "/review"] {
            let request = axum::http::Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("request");
            let response = server.router().oneshot(request).await.expect("response");
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .map(|v| v.as_bytes()),
                Some(&b"no-cache"[..]),
                "{uri}"
            );
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("body");
            let text = String::from_utf8_lossy(&body);
            assert!(
                text.contains("id=\"app\"") && text.contains("/theme.css") && text.contains("/app/assets/"),
                "{uri}"
            );
        }
    }

    #[test]
    fn reply_output_defaults_to_the_speaker() {
        let client = serde_json::json!({"action": "chat", "message": "hola", "audio": "client"});
        let bmo = serde_json::json!({"action": "chat", "message": "hola", "audio": "bmo"});
        let old = serde_json::json!({"action": "chat", "message": "hola"});
        assert_eq!(ReplyOutput::from_request(&client), ReplyOutput::Client);
        assert_eq!(ReplyOutput::from_request(&bmo), ReplyOutput::Speaker);
        assert_eq!(ReplyOutput::from_request(&old), ReplyOutput::Speaker);
    }

    #[test]
    fn client_speech_frames_put_the_wav_after_its_timeline() {
        use crate::tts::speaker::ClientSpeech;
        let timeline = crate::lipsync::SpeechTimeline::from_text("Hola");
        let frames = client_speech_frames(ClientSpeech::Sentence {
            timeline,
            wav: Some(vec![1, 2, 3]),
            text: Some("Hola".into()),
        });
        assert_eq!(frames.len(), 2);
        let Message::Text(event) = &frames[0] else {
            panic!("text first")
        };
        let event: serde_json::Value = serde_json::from_str(event.as_str()).expect("json");
        assert_eq!(event["type"], "speak_audio");
        assert_eq!(event["audio"], true);
        assert_eq!(event["text"], "Hola");
        assert!(matches!(&frames[1], Message::Binary(wav) if wav.as_ref() == [1, 2, 3]));

        let frames = client_speech_frames(ClientSpeech::End { id: 4 });
        let Message::Text(event) = &frames[0] else {
            panic!("text")
        };
        let event: serde_json::Value = serde_json::from_str(event.as_str()).expect("json");
        assert_eq!(event, serde_json::json!({"type": "speak_end", "id": 4}));
    }
    use chrono::{TimeZone, Utc};

    fn events(count: usize) -> Vec<recording::CatEvent> {
        let now = Utc
            .with_ymd_and_hms(2026, 8, 6, 12, 0, 0)
            .single()
            .expect("valid time");
        (0..count)
            .map(|index| recording::CatEvent {
                id: index.to_string(),
                started_at: now - chrono::Duration::minutes(index as i64),
                ended_at: None,
                confidence: 0.8,
            })
            .collect()
    }

    #[test]
    fn clean_chat_response_removes_end_of_turn_marker() {
        assert_eq!(clean_chat_response("Hola<|im_end|>  ".to_string()), "Hola");
    }

    #[test]
    fn event_pages_contain_five_items_and_clamp_invalid_pages() {
        let first = paginate_events(events(6), 0);
        assert_eq!(first.page, 1);
        assert_eq!(first.events.len(), 5);
        assert_eq!(first.total_pages, 2);

        let last = paginate_events(events(6), usize::MAX);
        assert_eq!(last.page, 2);
        assert_eq!(last.events.len(), 1);
    }

    #[test]
    fn empty_event_page_has_stable_metadata() {
        let page = paginate_events(Vec::new(), 4);
        assert_eq!(page.page, 1);
        assert_eq!(page.page_size, 5);
        assert_eq!(page.total_events, 0);
        assert_eq!(page.total_pages, 0);
    }

    #[test]
    fn recording_pages_contain_five_items_and_clamp_invalid_pages() {
        let now = Utc
            .with_ymd_and_hms(2026, 8, 6, 12, 0, 0)
            .single()
            .expect("valid time");
        let recordings = (0..6)
            .map(|index| recording::RecordingBlock {
                started_at: now - chrono::Duration::hours(index),
                path: format!("2026-08-06/{index:02}-00-00.mp4"),
                size_bytes: 1_000,
            })
            .collect();

        let first = paginate_recordings(recordings, 0);

        assert_eq!(first.page, 1);
        assert_eq!(first.recordings.len(), 5);
        assert!(
            first
                .recordings
                .windows(2)
                .all(|pair| pair[0].started_at > pair[1].started_at)
        );

        let recordings = (0..6)
            .map(|index| recording::RecordingBlock {
                started_at: now - chrono::Duration::hours(index),
                path: format!("2026-08-06/{index:02}-00-00.mp4"),
                size_bytes: 1_000,
            })
            .collect();
        let last = paginate_recordings(recordings, usize::MAX);

        assert_eq!(last.page, 2);
        assert_eq!(last.page_size, 5);
        assert_eq!(last.total_recordings, 6);
        assert_eq!(last.total_pages, 2);
        assert_eq!(last.recordings.len(), 1);
    }

    #[test]
    fn empty_recording_page_has_stable_metadata() {
        let page = paginate_recordings(Vec::new(), 3);
        assert_eq!(page.page, 1);
        assert_eq!(page.total_recordings, 0);
        assert_eq!(page.total_pages, 0);
        assert!(page.recordings.is_empty());
    }

    #[test]
    fn event_lookup_uses_a_half_open_recording_interval() {
        let start = Utc
            .with_ymd_and_hms(2026, 8, 6, 12, 0, 0)
            .single()
            .expect("valid time");
        let blocks = vec![recording::RecordingBlock {
            started_at: start,
            path: "2026-08-06/12-00-00.mp4".to_string(),
            size_bytes: 1_000,
        }];

        assert!(find_recording_for_event(&blocks, start).is_some());
        assert!(find_recording_for_event(&blocks, start + chrono::Duration::minutes(59)).is_some());
        assert!(find_recording_for_event(&blocks, start + chrono::Duration::hours(1)).is_none());
    }

    #[test]
    fn events_know_how_far_into_their_block_the_cat_appears() {
        let start = Utc
            .with_ymd_and_hms(2026, 11, 14, 12, 35, 39)
            .single()
            .expect("valid time");
        let block = recording::RecordingBlock {
            started_at: start,
            path: "2026-11-14/13-35-39.mp4".to_string(),
            size_bytes: 1_000,
        };
        let cat = start + chrono::Duration::milliseconds(28 * 60_000 + 21_500);
        assert!((seconds_into(&block, cat) - (1701.5 + ARCHIVE_LAG_SECONDS)).abs() < 1e-9);
        assert_eq!(
            seconds_into(&block, start - chrono::Duration::seconds(3)),
            ARCHIVE_LAG_SECONDS
        );
    }
}
