//! Axum HTTP + WebSocket server.

mod catalog;

use crate::settings::{RuntimeSettings, SettingsError, SettingsPatch};
use crate::state::{AppState, BmoState};
use crate::{config::ServerConfig, recording};
use axum::{
    Router,
    body::Body,
    extract::DefaultBodyLimit,
    extract::{
        Json, Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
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
}

#[derive(Debug, Serialize)]
struct EventPage {
    events: Vec<recording::CatEvent>,
    recording_paths: HashMap<String, String>,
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
            .route("/ajustes", get(settings_page))
            .route("/api/recordings", get(list_recordings))
            .route("/api/cat-events", get(list_cat_events))
            .route("/api/recordings/{date}/{filename}", get(recording_file))
            .route("/camera", get(camera_page))
            .route("/live", get(live_page))
            .route("/api/live/index.m3u8", get(live_playlist))
            .route("/review", get(review_page))
            .route("/api/camera.mjpeg", get(camera_stream))
            .route(
                "/api/walkie-talkie",
                post(play_walkie_talkie).layer(DefaultBodyLimit::max(1024 * 1024)),
            )
            .route("/ws", get(ws_handler))
            .merge(catalog::routes())
            .nest_service("/api/live", ServeDir::new("data/live"))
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

    pub async fn run(self) -> anyhow::Result<()> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        tracing::info!("Server listening on {addr}");
        axum::serve(listener, self.router()).await?;
        Ok(())
    }
}

/// The old camera page duplicated `/live` with higher-latency settings;
/// keep the URL working for existing bookmarks.
async fn camera_page() -> Redirect {
    Redirect::to("/live")
}

async fn live_playlist() -> Result<Response, StatusCode> {
    const MAX_PLAYLIST_BYTES: u64 = 256 * 1024;
    let path = "data/live/index.m3u8";
    let file = tokio::fs::File::open(path).await.map_err(|error| {
        tracing::warn!(%error, "failed to open live playlist");
        StatusCode::NOT_FOUND
    })?;
    let mut playlist = Vec::new();
    file.take(MAX_PLAYLIST_BYTES + 1)
        .read_to_end(&mut playlist)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "failed to read live playlist");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    if playlist.len() as u64 > MAX_PLAYLIST_BYTES {
        tracing::warn!(
            playlist_bytes = playlist.len(),
            "live playlist exceeds safety limit"
        );
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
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

async fn live_page() -> Html<&'static str> {
    Html(
        r#"<!doctype html><html lang="es"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>BMO · Directo</title><style>:root{color-scheme:dark;font-family:system-ui}body{margin:0;background:#101817;color:#e8f4ef;display:grid;place-items:center;min-height:100vh}main{width:min(94vw,1000px)}video{width:100%;background:#050807;border-radius:18px}a{color:#8de4c8}.muted{color:#a7c7bd}.controls{display:flex;gap:.8rem;align-items:center;flex-wrap:wrap}.ptt{border:0;border-radius:999px;padding:1rem 1.4rem;background:#168b68;color:white;font-weight:700;font-size:1rem;touch-action:none;user-select:none;cursor:pointer}.ptt.recording{background:#c43d4f;transform:scale(.98)}.ptt:disabled{opacity:.55;cursor:not-allowed}</style><script src="https://cdn.jsdelivr.net/npm/hls.js@1.5.20"></script></head><body><main><h1>Directo</h1><video id="live" controls autoplay muted playsinline></video><div class="controls"><button id="sound" type="button">Activar sonido</button><button id="go-live" type="button">Ir al directo</button><button id="ptt" class="ptt" type="button">🎙️ Mantén para hablar</button></div><p id="ptt-status" class="muted">El directo se silenciará mientras grabas.</p><p id="status" class="muted">Conectando al directo…</p></main><script>const video=document.querySelector('#live'),url='/api/live/index.m3u8',status=document.querySelector('#status'),sound=document.querySelector('#sound'),goLive=document.querySelector('#go-live'),ptt=document.querySelector('#ptt'),pttStatus=document.querySelector('#ptt-status');let recorder=null,stream=null,chunks=[],pressed=false,wasMuted=true,limit=null;function seekToLive(){if(video.seekable.length)video.currentTime=Math.max(0,video.seekable.end(video.seekable.length-1)-1.5)}goLive.onclick=seekToLive;sound.onclick=()=>{video.muted=false;video.play().catch(()=>{});sound.textContent='Sonido activado'};async function startTalking(event){event.preventDefault();if(recorder||ptt.disabled)return;pressed=true;wasMuted=video.muted;video.muted=true;ptt.classList.add('recording');ptt.textContent='🔴 Hablando… suelta para enviar';pttStatus.textContent='Grabando; el directo está silenciado.';try{stream=await navigator.mediaDevices.getUserMedia({audio:{echoCancellation:true,noiseSuppression:true},video:false});const preferred=['audio/webm;codecs=opus','audio/mp4','audio/ogg;codecs=opus'].find(MediaRecorder.isTypeSupported);recorder=preferred?new MediaRecorder(stream,{mimeType:preferred}):new MediaRecorder(stream);chunks=[];recorder.ondataavailable=e=>{if(e.data.size)chunks.push(e.data)};recorder.onstop=sendRecording;recorder.start(250);limit=setTimeout(stopTalking,20000);if(!pressed)stopTalking()}catch(error){resetTalking();pttStatus.textContent=window.isSecureContext?'No se pudo acceder al micrófono.':'El micrófono web requiere HTTPS.'}}function stopTalking(event){if(event)event.preventDefault();pressed=false;if(recorder&&recorder.state==='recording')recorder.stop();else if(!recorder)resetTalking()}function resetTalking(){clearTimeout(limit);limit=null;if(stream)stream.getTracks().forEach(track=>track.stop());stream=null;recorder=null;video.muted=wasMuted;ptt.classList.remove('recording');ptt.disabled=false;ptt.textContent='🎙️ Mantén para hablar'}async function sendRecording(){const mime=recorder.mimeType||'audio/webm',blob=new Blob(chunks,{type:mime});ptt.disabled=true;pttStatus.textContent='Enviando a BMO…';resetTalking();ptt.disabled=true;try{const response=await fetch('/api/walkie-talkie',{method:'POST',headers:{'Content-Type':mime},body:blob});if(!response.ok)throw new Error();pttStatus.textContent='Mensaje reproducido por HDMI.'}catch(_){pttStatus.textContent='No se pudo reproducir el mensaje.'}finally{ptt.disabled=false}}ptt.addEventListener('pointerdown',startTalking);window.addEventListener('pointerup',stopTalking);window.addEventListener('pointercancel',stopTalking);ptt.addEventListener('contextmenu',event=>event.preventDefault());ptt.addEventListener('keydown',event=>{if((event.key===' '||event.key==='Enter')&&!event.repeat)startTalking(event)});ptt.addEventListener('keyup',event=>{if(event.key===' '||event.key==='Enter')stopTalking(event)});if(video.canPlayType('application/vnd.apple.mpegurl')){video.src=url;video.addEventListener('loadedmetadata',()=>{seekToLive()},{once:true});status.textContent='Directo con baja latencia.'}else if(window.Hls&&Hls.isSupported()){const hls=new Hls({lowLatencyMode:true,liveSyncDuration:1.5,liveMaxLatencyDuration:5,maxLiveSyncPlaybackRate:1.2,maxBufferLength:4,backBufferLength:30});hls.loadSource(url);hls.attachMedia(video);hls.on(Hls.Events.MANIFEST_PARSED,()=>{seekToLive();status.textContent='Directo con baja latencia.';video.play().catch(()=>{})});hls.on(Hls.Events.ERROR,(_,data)=>{if(data.fatal)status.textContent='No se pudo conectar al directo.'})}else{status.textContent='Este navegador no soporta HLS.';}</script><script src="/nav.js" defer></script></body></html>"#,
    )
}

const WALKIE_TALKIE_MAX_SECONDS: &str = "20";

async fn play_walkie_talkie(
    State(state): State<Arc<AppState>>,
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

    let _playback_guard = state.speaker_lock.try_lock().map_err(|_| {
        (
            StatusCode::CONFLICT,
            "BMO or another walkie-talkie message is playing",
        )
    })?;
    let ffmpeg_bin =
        std::env::var("BMO_WALKIE_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let audio_sink = std::env::var("BMO_WALKIE_SINK").unwrap_or_else(|_| "hdmi_stereo".to_string());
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
            "pulse",
        ])
        .arg(&audio_sink)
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
    let write_result = stdin.write_all(&audio).await;
    drop(stdin);

    let output = tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| {
            tracing::warn!("walkie-talkie playback timed out");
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

    tracing::info!(
        content_type,
        bytes = audio.len(),
        "walkie-talkie audio played"
    );
    Ok(StatusCode::NO_CONTENT)
}

async fn review_page() -> Html<&'static str> {
    Html(
        r#"<!doctype html>
<html lang="es">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>BMO · Revisar</title>
  <style>
    :root{color-scheme:dark;font-family:system-ui}
    body{margin:0;background:#101817;color:#e8f4ef;min-height:100vh}
    main{width:min(94vw,1080px);margin:2rem auto}
    a,button{color:#8de4c8}
    section{padding:1rem;margin:1rem 0;border:1px solid #31564c;border-radius:14px}
    button{background:#17352e;border:1px solid #4c947e;border-radius:8px;padding:.5rem .7rem;margin:.25rem;cursor:pointer}
    button:disabled{cursor:default;opacity:.45}
    .muted{color:#a7c7bd}
    #player{width:100%;max-height:65vh;background:#050807;border-radius:12px}
    .event{border-left:4px solid #e6bd57;padding:.6rem;margin:.5rem 0}
    .block{font-variant-numeric:tabular-nums}
    .pagination{display:flex;align-items:center;justify-content:center;gap:.5rem;margin-top:1rem}
  </style>
</head>
<body>
<main>
  <h1>Revisar grabaciones</h1>
  <p class="muted">El archivo y sus eventos comparten el periodo de conservación configurado. Los bloques son de una hora.</p>
  <video id="player" controls playsinline></video>
  <section>
    <h2>Eventos de gatos</h2>
    <div id="events" class="muted">Cargando…</div>
    <nav id="event-pagination" class="pagination" aria-label="Paginación de eventos" hidden>
      <button id="events-previous" type="button">← Anterior</button>
      <span id="events-page" class="muted"></span>
      <button id="events-next" type="button">Siguiente →</button>
    </nav>
  </section>
  <section>
    <h2>Bloques disponibles</h2>
    <div id="blocks" class="muted">Cargando…</div>
    <nav id="recording-pagination" class="pagination" aria-label="Paginación de grabaciones" hidden>
      <button id="recordings-previous" type="button">← Anterior</button>
      <span id="recordings-page" class="muted"></span>
      <button id="recordings-next" type="button">Siguiente →</button>
    </nav>
  </section>
</main>
<script>
const fmt=d=>new Date(d).toLocaleString('es-ES');
const bytes=n=>n>1e9?(n/1e9).toFixed(2)+' GB':(n/1e6).toFixed(1)+' MB';
const player=document.querySelector('#player');
let blocks=[];
let eventPage=1;
let recordingPage=1;
function url(path){const [date,file]=path.split('/');return '/api/recordings/'+encodeURIComponent(date)+'/'+encodeURIComponent(file)}
function attr(value){return String(value).replaceAll('&','&amp;').replaceAll('"','&quot;').replaceAll("'",'&#39;').replaceAll('<','&lt;').replaceAll('>','&gt;')}
function play(path){player.src=url(path);player.play().catch(()=>{});window.scrollTo({top:0,behavior:'smooth'})}
function bindPlayButtons(){document.querySelectorAll('[data-path]').forEach(button=>button.onclick=()=>play(button.dataset.path))}
async function loadEvents(page=1){
  const response=await fetch('/api/cat-events?page='+page);
  if(!response.ok)throw new Error();
  const result=await response.json();
  eventPage=result.page;
  document.querySelector('#events').innerHTML=result.events.length?result.events.map(event=>{
    const recordingPath=result.recording_paths[event.id];
    const end=event.ended_at?' · hasta '+fmt(event.ended_at):' · en curso o interrumpido';
    return '<div class="event"><strong>Gato detectado</strong> · '+fmt(event.started_at)+end+' · '+Math.round(event.confidence*100)+'% '+(recordingPath?'<button data-path="'+attr(recordingPath)+'">Ir al vídeo</button>':'<span class="muted">sin bloque conservado</span>')+'</div>'
  }).join(''):'<span class="muted">Aún no hay eventos guardados.</span>';
  const pagination=document.querySelector('#event-pagination');
  pagination.hidden=result.total_pages<=1;
  document.querySelector('#events-page').textContent='Página '+result.page+' de '+Math.max(result.total_pages,1);
  document.querySelector('#events-previous').disabled=result.page<=1;
  document.querySelector('#events-next').disabled=result.page>=result.total_pages;
  bindPlayButtons();
}
async function fetchRecordingPage(page){
  const response=await fetch('/api/recordings?page='+page);
  if(!response.ok)throw new Error();
  return response.json();
}
async function loadRecordings(page=1){
  const result=await fetchRecordingPage(page);
  recordingPage=result.page;
  document.querySelector('#blocks').innerHTML=result.recordings.length?result.recordings.map(block=>'<div class="block">'+fmt(block.started_at)+' · '+bytes(block.size_bytes)+' <button data-path="'+attr(block.path)+'">Reproducir</button> <a href="'+attr(url(block.path))+'" download>Descargar</a></div>').join(''):'<span class="muted">Aún no hay bloques grabados.</span>';
  const pagination=document.querySelector('#recording-pagination');
  pagination.hidden=result.total_pages<=1;
  document.querySelector('#recordings-page').textContent='Página '+result.page+' de '+Math.max(result.total_pages,1);
  document.querySelector('#recordings-previous').disabled=result.page<=1;
  document.querySelector('#recordings-next').disabled=result.page>=result.total_pages;
  bindPlayButtons();
}
async function load(){
  try{
    await loadRecordings();
    await loadEvents();
    bindPlayButtons();
  }catch(_){
    document.querySelector('#events').textContent='No se pudo cargar el catálogo.';
    document.querySelector('#blocks').textContent='No se pudo cargar el catálogo.';
  }
}
document.querySelector('#events-previous').onclick=()=>loadEvents(eventPage-1).catch(()=>document.querySelector('#events').textContent='No se pudo cargar el catálogo.');
document.querySelector('#events-next').onclick=()=>loadEvents(eventPage+1).catch(()=>document.querySelector('#events').textContent='No se pudo cargar el catálogo.');
document.querySelector('#recordings-previous').onclick=()=>loadRecordings(recordingPage-1).catch(()=>document.querySelector('#blocks').textContent='No se pudo cargar el catálogo.');
document.querySelector('#recordings-next').onclick=()=>loadRecordings(recordingPage+1).catch(()=>document.querySelector('#blocks').textContent='No se pudo cargar el catálogo.');
load();
</script>
<script src="/nav.js" defer></script>
</body>
</html>"#,
    )
}

async fn camera_stream(State(state): State<Arc<AppState>>) -> Response {
    let receiver = state.camera_frame_tx.subscribe();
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
        Ok(settings) => Ok(Json(settings_response(&state, settings))),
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

async fn settings_page() -> Html<&'static str> {
    Html(include_str!("settings_page.html"))
}

async fn get_state(State(s): State<Arc<AppState>>) -> impl IntoResponse {
    let current = *s.bmo_state.read().await;
    format!("{current:?}")
}

async fn list_recordings(
    Query(query): Query<PageQuery>,
) -> Result<Json<RecordingPage>, StatusCode> {
    let root = recording::archive_root();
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

async fn list_cat_events(Query(query): Query<PageQuery>) -> Result<Json<EventPage>, StatusCode> {
    let root = recording::event_root();
    let archive_root = recording::archive_root();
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
    page.recording_paths = page
        .events
        .iter()
        .filter_map(|event| {
            find_recording_for_event(&blocks, event.started_at)
                .map(|block| (event.id.clone(), block.path.clone()))
        })
        .collect();
    Ok(Json(page))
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
    Path((date, filename)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !is_archive_component(&date, true) || !is_archive_component(&filename, false) {
        return Err(StatusCode::NOT_FOUND);
    }
    let path = recording::archive_root().join(date).join(filename);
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

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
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
        ClientSpeech::Sentence { timeline, wav } => {
            let event = timeline.to_client_event_json(wav.is_some());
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
            answer_chat(&worker_state, request, reply_id, &tx_out, &speech_tx, &mut ack_rx).await;
        }
    });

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
                Some("spoken") => {
                    let Some(id) = data.get("id").and_then(|v| v.as_u64()) else {
                        continue;
                    };
                    let played = data.get("played").and_then(|v| v.as_u64()).unwrap_or(0);
                    let failed = data.get("failed").and_then(|v| v.as_u64()).unwrap_or(0);
                    let error = data.get("error").and_then(|v| v.as_str()).unwrap_or("");
                    if failed > 0 {
                        tracing::warn!(id, played, failed, error, "web client could not play the reply audio");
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
            Ok(conversation) => Ok((handle.engine.clone(), conversation.system_prompt().to_string())),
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
    use super::*;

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
        });
        assert_eq!(frames.len(), 2);
        let Message::Text(event) = &frames[0] else { panic!("text first") };
        let event: serde_json::Value = serde_json::from_str(event.as_str()).expect("json");
        assert_eq!(event["type"], "speak_audio");
        assert_eq!(event["audio"], true);
        assert!(matches!(&frames[1], Message::Binary(wav) if wav.as_ref() == [1, 2, 3]));

        let frames = client_speech_frames(ClientSpeech::End { id: 4 });
        let Message::Text(event) = &frames[0] else { panic!("text") };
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
}
