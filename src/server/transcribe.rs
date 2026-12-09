//! Speech to text for the web chat's microphone (`POST /api/transcribe`).
//!
//! The browser records a short clip (MediaRecorder: WebM/Opus, MP4/AAC or
//! Ogg/Opus) and posts it here. ffmpeg decodes it to 16 kHz mono PCM, the
//! same Whisper engine the voice loop uses transcribes it, and the text
//! goes back as JSON. The web app then sends that text as an ordinary chat
//! message, so commands, routines and replies take the same path as typed
//! ones.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    routing::post,
};
use bytes::Bytes;
use serde::Serialize;
use tokio::io::AsyncWriteExt;

use crate::state::AppState;

/// Longest clip transcribed, in seconds (the rest is dropped).
const MAX_SECONDS: &str = "20";
/// Largest upload accepted: 20 s of Opus is ~100 KB, AAC a few hundred.
const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
/// Whisper's sample rate.
const SAMPLE_RATE: &str = "16000";
/// Limit for decoding plus transcription.
const TIMEOUT: Duration = Duration::from_secs(60);

type ApiError = (StatusCode, &'static str);

/// Routes mounted by [`super::AppServer::router`].
pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/transcribe",
        post(transcribe).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
    )
}

/// What was heard; empty when the clip held no words.
#[derive(Debug, Serialize)]
struct Transcript {
    text: String,
}

async fn transcribe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    audio: Bytes,
) -> Result<Json<Transcript>, ApiError> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !is_supported(content_type) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported audio format",
        ));
    }
    if audio.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "empty audio"));
    }
    let Some(stt) = state.stt.get().cloned() else {
        tracing::error!("web transcription requested before the STT engine was set");
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "speech recognition unavailable",
        ));
    };

    let started = std::time::Instant::now();
    let work = async {
        let pcm = decode(&audio).await?;
        let decode_ms = started.elapsed().as_millis() as u64;
        let samples = pcm_to_f32(&pcm);
        let seconds = samples.len() as f32 / 16_000.0;
        let text = tokio::task::spawn_blocking(move || stt.transcribe(&samples, Some("es")))
            .await
            .map_err(|error| {
                tracing::error!(%error, "web transcription task failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "speech recognition failed",
                )
            })?
            .map_err(|error| {
                tracing::error!(%error, "web transcription failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "speech recognition failed",
                )
            })?;
        Ok::<_, ApiError>((text, seconds, decode_ms))
    };
    let (text, seconds, decode_ms) =
        tokio::time::timeout(TIMEOUT, work).await.map_err(|_| {
            tracing::warn!("web transcription timed out");
            (StatusCode::REQUEST_TIMEOUT, "speech recognition timed out")
        })??;

    tracing::info!(
        content_type,
        bytes = audio.len(),
        audio_s = seconds,
        decode_ms,
        took_ms = started.elapsed().as_millis() as u64,
        text,
        "web chat: transcribed"
    );
    Ok(Json(Transcript { text }))
}

/// Whether `content_type` is a format browsers' MediaRecorder produces.
fn is_supported(content_type: &str) -> bool {
    matches!(
        content_type.split(';').next().map(str::trim),
        Some("audio/webm" | "audio/mp4" | "audio/ogg")
    )
}

/// Decodes a browser recording to 16 kHz mono signed 16-bit PCM.
async fn decode(audio: &[u8]) -> Result<Vec<u8>, ApiError> {
    let ffmpeg_bin =
        std::env::var("BMO_WALKIE_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let mut child = tokio::process::Command::new(&ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-vn",
            "-t",
            MAX_SECONDS,
            "-ac",
            "1",
            "-ar",
            SAMPLE_RATE,
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::error!(%error, "failed to start the web transcription decoder");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "audio decoder unavailable",
            )
        })?;
    let mut stdin = child.stdin.take().ok_or_else(|| {
        tracing::error!("web transcription decoder has no stdin");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "audio decoder unavailable",
        )
    })?;
    // Feed stdin while stdout is drained, or a long clip fills both pipes.
    let input = audio.to_vec();
    let writer = tokio::spawn(async move {
        let result = stdin.write_all(&input).await;
        drop(stdin);
        result
    });
    let output = child.wait_with_output().await.map_err(|error| {
        tracing::error!(%error, "web transcription decoder failed");
        (StatusCode::INTERNAL_SERVER_ERROR, "audio decoding failed")
    })?;
    match writer.await {
        Ok(Ok(())) => {}
        // ffmpeg stops reading once it has MAX_SECONDS; a broken pipe then
        // is expected, and a bad clip shows up in its exit status below.
        Ok(Err(error)) => tracing::debug!(%error, "decoder closed its input early"),
        Err(error) => tracing::warn!(%error, "web transcription writer task failed"),
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let preview: String = stderr.chars().take(2_000).collect();
        tracing::warn!(status = %output.status, bytes = audio.len(), stderr = preview, "web chat audio was rejected");
        return Err((StatusCode::BAD_REQUEST, "invalid audio"));
    }
    Ok(output.stdout)
}

/// Little-endian signed 16-bit PCM to f32 in [-1, 1]; a trailing odd byte
/// is ignored.
fn pcm_to_f32(pcm: &[u8]) -> Vec<f32> {
    pcm.chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / i16::MAX as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_what_media_recorder_produces() {
        assert!(is_supported("audio/webm;codecs=opus"));
        assert!(is_supported("audio/mp4"));
        assert!(is_supported("audio/ogg; codecs=opus"));
        assert!(!is_supported("video/webm"));
        assert!(!is_supported(""));
    }

    #[test]
    fn pcm_is_little_endian_and_normalised() {
        let pcm = [0x00, 0x00, 0xff, 0x7f, 0x01, 0x80, 0x07];
        let samples = pcm_to_f32(&pcm);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0], 0.0);
        assert_eq!(samples[1], 1.0);
        assert_eq!(samples[2], -1.0);
    }
}
