//! Speak a reply on the local speaker with a synchronized face.
//!
//! The flow is: synthesize (face stays in *Thinking*) → build the lip-sync
//! timeline from the real WAV → start `pw-play` → publish the timeline and
//! switch to *Speaking* → wait for playback to finish → back to *Idle*.
//! Publishing right after the player starts is what keeps the mouth in
//! sync; the web face only adds a small fixed output-latency offset.

use super::TtsClient;
use crate::lipsync::SpeechTimeline;
use crate::state::{AppState, BmoState};
use std::process::Stdio;
use std::time::Duration;

/// Extra time allowed past the audio length before the player is killed.
const PLAYBACK_GRACE: Duration = Duration::from_secs(5);

/// Synthesize `text`, play it on `output_device` (a PipeWire target such as
/// `hdmi_stereo`) and drive the web face while it plays.
///
/// `cache_name` names the WAV under `data/cache/tts/` so concurrent callers
/// do not overwrite each other's file. Without a TTS client the face still
/// "speaks" the text with estimated timing; if synthesis fails it does not.
/// Always leaves the state at [`BmoState::Idle`].
pub async fn speak(
    state: &AppState,
    tts: Option<&TtsClient>,
    text: &str,
    output_device: &str,
    cache_name: &str,
) -> anyhow::Result<()> {
    let result = speak_inner(state, tts, text, output_device, cache_name).await;
    state.set_state(BmoState::Idle).await;
    result
}

async fn speak_inner(
    state: &AppState,
    tts: Option<&TtsClient>,
    text: &str,
    output_device: &str,
    cache_name: &str,
) -> anyhow::Result<()> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let Some(tts) = tts else {
        animate_without_audio(state, text).await;
        return Ok(());
    };

    let wav = match tts.synthesize(text).await {
        Ok(wav) => wav,
        // No audio means no lip-sync: a mouth moving in silence looks
        // broken, so the face just goes back to Idle (the text is already
        // in the chat).
        Err(error) => return Err(error.context("TTS synthesis failed")),
    };
    let timeline = SpeechTimeline::from_wav(text, &wav);

    let cache_dir = std::path::Path::new("data/cache/tts");
    tokio::fs::create_dir_all(cache_dir).await?;
    let audio_path = cache_dir.join(format!("{cache_name}.wav"));
    tokio::fs::write(&audio_path, &wav).await?;

    // One sound at a time on the speaker (walkie-talkie included).
    let _speaker = state.speaker_lock.lock().await;
    let mut child = tokio::process::Command::new("pw-play")
        .args(["--target", output_device])
        .arg(&audio_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    state.publish_face_event(timeline.to_event_json());
    state.set_state(BmoState::Speaking).await;

    let limit = Duration::from_millis(u64::from(timeline.duration_ms)) + PLAYBACK_GRACE;
    match tokio::time::timeout(limit, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => anyhow::bail!("pw-play exited with {status}"),
        Ok(Err(error)) => Err(anyhow::Error::from(error).context("waiting for pw-play")),
        Err(_) => {
            if let Err(error) = child.kill().await {
                tracing::warn!(%error, "failed to stop a stuck pw-play");
            }
            anyhow::bail!("pw-play did not finish within {limit:?}")
        }
    }
}

/// Mouth the text with estimated timing when there is no audio to play.
async fn animate_without_audio(state: &AppState, text: &str) {
    let timeline = SpeechTimeline::from_text(text);
    state.publish_face_event(timeline.to_event_json());
    state.set_state(BmoState::Speaking).await;
    tokio::time::sleep(Duration::from_millis(u64::from(timeline.duration_ms))).await;
}
