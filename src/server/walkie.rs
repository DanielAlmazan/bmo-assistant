//! Walkie-talkie through a camera's own speaker (`BMO_CAMERA<N>_SPEAKER_URL`).
//!
//! The browser's recording (WebM/Opus, MP4/AAC or Ogg) is decoded by ffmpeg
//! to raw 16 kHz mono 16-bit PCM and POSTed to the camera, which is what
//! yi-hack's `/cgi-bin/speaker.sh` plays. yi-hack answers at once when the
//! camera has an SD card (it plays in the background), so the reply here is
//! held for the length of the message: one message at a time, and the page
//! only says «reproducido» once it has been heard.
//!
//! The loudness is the camera's `speaker_volume_percent` setting, sent as
//! yi-hack's `voldb` gain: 50 % plays the message as recorded, 0 % is
//! silent and 100 % is +12 dB. `POST /api/cameras/{id}/speaker-test` plays
//! the confirmation chime there at that level (the volume slider's preview).

use crate::cameras::Camera;
use crate::settings::SPEAKER_VOLUME_ORIGINAL;
use crate::state::AppState;
use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use bytes::Bytes;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

/// Longest message sent to a camera: yi-hack refuses more than 16 s of
/// audio when it has no SD card to stage it on.
const MAX_SECONDS: &str = "16";
/// Bytes per second of 16 kHz mono 16-bit PCM.
const PCM_BYTES_PER_SECOND: u64 = 32_000;
/// How long the camera may take to accept the audio.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(20);
/// Extra wait after the message, for the camera's own buffering.
const TAIL: Duration = Duration::from_millis(500);

/// One message at a time on the camera speakers.
static CAMERA_SPEAKER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Largest gain yi-hack's `pcmvol` takes, in dB, reached at 100 %.
const MAX_GAIN_DB: f32 = 12.0;

type Rejection = (StatusCode, &'static str);

/// The camera speaker routes.
pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new().route("/api/cameras/{id}/speaker-test", post(speaker_test))
}

/// Plays the confirmation chime on camera `id`'s speaker at its volume.
async fn speaker_test(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, Rejection> {
    let camera = super::camera_for(&state, Some(&id)).map_err(|status| (status, "unknown camera"))?;
    let url = camera
        .speaker_url
        .as_deref()
        .ok_or((StatusCode::NOT_FOUND, "this camera has no speaker"))?;
    let volume = state.settings.current().speaker_volume_for(&camera.id);
    play_on_camera(&camera, url, volume, "audio/wav", Bytes::from_static(crate::tts::chime::wav())).await
}

/// yi-hack's volume parameter for `percent`: `vol=0` mutes, otherwise a
/// gain in dB around [`SPEAKER_VOLUME_ORIGINAL`].
fn volume_query(percent: u8) -> String {
    if percent == 0 {
        return "vol=0".to_string();
    }
    let span = f32::from(SPEAKER_VOLUME_ORIGINAL);
    let db = (f32::from(percent.min(100)) - span) / span * MAX_GAIN_DB;
    format!("voldb={db:.1}")
}

/// The speaker URL with the volume added; a URL that already has a query
/// (a volume set by hand) is kept as it is.
fn speaker_request_url(url: &str, percent: u8) -> String {
    if url.contains('?') {
        url.to_string()
    } else {
        format!("{url}?{}", volume_query(percent))
    }
}

/// Plays a recording on `camera`'s speaker at `url`, at `volume` percent.
pub(super) async fn play_on_camera(
    camera: &Camera,
    url: &str,
    volume: u8,
    content_type: &str,
    audio: Bytes,
) -> Result<StatusCode, Rejection> {
    let _guard = CAMERA_SPEAKER
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "another walkie-talkie message is playing"))?;

    let pcm = decode_to_pcm(content_type, audio).await?;
    if pcm.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "empty audio message"));
    }
    let length = Duration::from_millis(pcm.len() as u64 * 1000 / PCM_BYTES_PER_SECOND);

    let started = Instant::now();
    send_to_camera(&camera.id, &speaker_request_url(url, volume), pcm).await?;
    // The camera may still be playing: wait out the rest of the message.
    if let Some(left) = (length + TAIL).checked_sub(started.elapsed()) {
        tokio::time::sleep(left).await;
    }
    tracing::info!(camera = camera.id, played_ms = length.as_millis() as u64, "walkie-talkie audio played on the camera");
    Ok(StatusCode::NO_CONTENT)
}

/// Decodes the recording to raw 16 kHz mono s16le with ffmpeg.
async fn decode_to_pcm(content_type: &str, audio: Bytes) -> Result<Vec<u8>, Rejection> {
    let ffmpeg_bin =
        std::env::var("BMO_WALKIE_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let mut child = tokio::process::Command::new(&ffmpeg_bin)
        .args([
            "-hide_banner", "-loglevel", "error", "-i", "pipe:0", "-vn", "-t", MAX_SECONDS,
            "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::error!(%error, "failed to start the walkie-talkie decoder");
            (StatusCode::INTERNAL_SERVER_ERROR, "audio decoder unavailable")
        })?;
    let mut stdin = child.stdin.take().ok_or_else(|| {
        tracing::error!("walkie-talkie decoder has no stdin");
        (StatusCode::INTERNAL_SERVER_ERROR, "audio decoder unavailable")
    })?;
    // Feed the input while the output is read: both pipes are bounded.
    let writer = tokio::spawn(async move {
        let result = stdin.write_all(&audio).await;
        drop(stdin);
        result
    });
    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| {
            tracing::warn!("walkie-talkie decoding timed out");
            (StatusCode::REQUEST_TIMEOUT, "audio decoding timed out")
        })?
        .map_err(|error| {
            tracing::error!(%error, "walkie-talkie decoder failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "audio decoding failed")
        })?;
    match writer.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "failed to send walkie-talkie audio to the decoder"),
        Err(error) => tracing::warn!(%error, "walkie-talkie decoder feeder panicked"),
    }
    if !output.status.success() {
        let stderr: String = String::from_utf8_lossy(&output.stderr).chars().take(2_000).collect();
        tracing::warn!(status = %output.status, content_type, stderr, "walkie-talkie audio was rejected");
        return Err((StatusCode::BAD_REQUEST, "invalid audio message"));
    }
    Ok(output.stdout)
}

/// POSTs the PCM to the camera and checks yi-hack's JSON answer.
async fn send_to_camera(camera: &str, url: &str, pcm: Vec<u8>) -> Result<(), Rejection> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(UPLOAD_TIMEOUT)
            .build()
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "custom HTTP client failed; using the default one");
                reqwest::Client::new()
            })
    });
    let unreachable = |error: reqwest::Error| {
        tracing::warn!(camera, %error, "camera speaker unreachable");
        (StatusCode::BAD_GATEWAY, "the camera speaker did not answer")
    };
    let response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(pcm)
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status();
    let body = response.text().await.map_err(unreachable)?;
    if !status.is_success() || camera_reported_error(&body) {
        let body: String = body.chars().take(300).collect();
        tracing::warn!(camera, %status, body, "camera speaker refused the message");
        return Err((StatusCode::BAD_GATEWAY, "the camera speaker refused the message"));
    }
    Ok(())
}

/// Whether yi-hack's answer (`{"error":"true","description":"…"}`) is an
/// error. Anything that isn't that JSON counts as success: other firmwares
/// may answer differently.
fn camera_reported_error(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|reply| reply.get("error").cloned())
        .is_some_and(|error| error == "true" || error == true)
}

#[cfg(test)]
mod tests {
    use super::{camera_reported_error, speaker_request_url, volume_query};

    #[test]
    fn volume_maps_to_yi_hack_gain() {
        assert_eq!(volume_query(0), "vol=0");
        assert_eq!(volume_query(50), "voldb=0.0");
        assert_eq!(volume_query(100), "voldb=12.0");
        assert_eq!(volume_query(25), "voldb=-6.0");
        assert_eq!(volume_query(200), "voldb=12.0");
        assert_eq!(speaker_request_url("http://cam/cgi-bin/speaker.sh", 75), "http://cam/cgi-bin/speaker.sh?voldb=6.0");
        assert_eq!(speaker_request_url("http://cam/speaker.sh?vol=2", 75), "http://cam/speaker.sh?vol=2");
    }

    #[test]
    fn reads_yi_hack_answers() {
        assert!(!camera_reported_error("{\n\"error\":\"false\",\n\"description\":\"\"\n}"));
        assert!(camera_reported_error("{\n\"error\":\"true\",\n\"description\":\"Audio input is not available\"\n}"));
        assert!(camera_reported_error(r#"{"error":true}"#));
        assert!(!camera_reported_error("OK"));
    }
}
