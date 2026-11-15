//! Speak a reply with a synchronized face, on the Pi's speaker or on the
//! web client that asked (see [`speak_stream_to_client`]).
//!
//! The flow is: synthesize (face stays in *Thinking*) → build the lip-sync
//! timeline from the real WAV → start `pw-play` → publish the timeline and
//! switch to *Speaking* → wait for playback to finish → back to *Idle*.
//! Publishing right after the player starts is what keeps the mouth in
//! sync; the web face only adds a small fixed output-latency offset.

use super::{TtsClient, chime};
use crate::lipsync::SpeechTimeline;
use crate::state::{AppState, BmoState};
use std::process::Stdio;
use std::time::Duration;

/// Extra time allowed past the audio length before the player is killed.
const PLAYBACK_GRACE: Duration = Duration::from_secs(5);

/// Synthesize `text`, play it on `output_device` (a PipeWire target such as
/// `hdmi_stereo`) and drive the web face while it plays.
///
/// The text is split into sentences and spoken like a streamed reply (see
/// [`speak_stream`]): each sentence is synthesized and cached on its own,
/// so a fixed opener ("¡Mecachis!") plays from the phrase cache while the
/// rest is synthesized. `cache_name` names the WAV under `data/cache/tts/`
/// so concurrent callers do not overwrite each other's file. Without a TTS
/// client the face still "speaks" the text with estimated timing; a
/// sentence that fails to synthesize is skipped. The silent
/// acknowledgement plays the [`chime`] instead, when enabled. Always
/// leaves the state at [`BmoState::Idle`].
pub async fn speak(
    state: &AppState,
    tts: Option<&TtsClient>,
    text: &str,
    output_device: &str,
    cache_name: &str,
) -> anyhow::Result<()> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    for sentence in super::sentences::split_all(text) {
        // The receiver lives until `speak_stream` returns.
        if tx.send(sentence).is_err() {
            break;
        }
    }
    drop(tx);
    speak_stream(state, tts.cloned(), rx, output_device, cache_name).await
}

/// Whether the silent acknowledgement should sound (runtime setting).
fn chime_enabled(state: &AppState) -> bool {
    state.settings.current().confirm_chime
}

/// Lip-sync for one clip of a reply: the chime keeps the mouth closed,
/// speech follows its own audio.
fn timeline_for(sentence: &str, wav: &[u8]) -> SpeechTimeline {
    if chime::is_ack(sentence) {
        chime::timeline()
    } else {
        SpeechTimeline::from_wav(sentence, wav)
    }
}

/// Write `wav` as `data/cache/tts/<cache_name>.wav`, the file `pw-play`
/// reads.
async fn write_cache_wav(cache_name: &str, wav: &[u8]) -> anyhow::Result<std::path::PathBuf> {
    let cache_dir = std::path::Path::new("data/cache/tts");
    tokio::fs::create_dir_all(cache_dir).await?;
    let audio_path = cache_dir.join(format!("{cache_name}.wav"));
    tokio::fs::write(&audio_path, wav).await?;
    Ok(audio_path)
}

/// Speak a reply that arrives sentence by sentence (see
/// `dispatch::chat_with_tools_streaming`), playing each sentence as soon as
/// it is synthesized.
///
/// Sentence *n+1* is synthesized while sentence *n* plays, so after the
/// first one the gaps are only the player start-up. Each sentence gets its
/// own lip-sync timeline; the face stays in *Speaking* between them. The
/// speaker lock is taken at the first sentence and held to the end, so a
/// walkie-talkie message can't cut in mid-reply. A sentence that fails to
/// synthesize is skipped (the text is in the chat anyway) and the first
/// error is returned at the end. Always leaves the state at
/// [`BmoState::Idle`].
pub async fn speak_stream(
    state: &AppState,
    tts: Option<TtsClient>,
    sentences: tokio::sync::mpsc::UnboundedReceiver<String>,
    output_device: &str,
    cache_name: &str,
) -> anyhow::Result<()> {
    let result = speak_stream_inner(state, tts, sentences, output_device, cache_name).await;
    state.set_state(BmoState::Idle).await;
    result
}

async fn speak_stream_inner(
    state: &AppState,
    tts: Option<TtsClient>,
    mut sentences: tokio::sync::mpsc::UnboundedReceiver<String>,
    output_device: &str,
    cache_name: &str,
) -> anyhow::Result<()> {
    let chime_on = chime_enabled(state);
    let Some(tts) = tts else {
        while let Some(sentence) = sentences.recv().await {
            if super::is_speakable(&sentence) {
                animate_without_audio(state, &sentence).await;
            } else if chime_on && chime::is_ack(&sentence) {
                let audio_path = write_cache_wav(cache_name, chime::wav()).await?;
                let _speaker = state.speaker_lock.lock().await;
                play(state, &audio_path, &chime::timeline(), None, output_device).await?;
            }
        }
        return Ok(());
    };

    // Synthesis runs ahead of playback, at most one sentence buffered.
    let (audio_tx, mut audio_rx) =
        tokio::sync::mpsc::channel::<(String, anyhow::Result<Vec<u8>>)>(1);
    let synth = tokio::spawn(async move {
        while let Some(sentence) = sentences.recv().await {
            let wav = if super::is_speakable(&sentence) {
                tts.synthesize(&sentence).await
            } else if chime_on && chime::is_ack(&sentence) {
                Ok(chime::wav().to_vec())
            } else {
                continue;
            };
            if audio_tx.send((sentence, wav)).await.is_err() {
                break;
            }
        }
    });

    let cache_dir = std::path::Path::new("data/cache/tts");
    tokio::fs::create_dir_all(cache_dir).await?;
    let audio_path = cache_dir.join(format!("{cache_name}.wav"));

    let mut first_error: Option<anyhow::Error> = None;
    let mut speaker = None;
    while let Some((sentence, wav)) = audio_rx.recv().await {
        let wav = match wav {
            Ok(wav) => wav,
            Err(error) => {
                tracing::warn!("sentence could not be synthesized, skipping it: {error:#}");
                first_error.get_or_insert(error.context("TTS synthesis failed"));
                continue;
            }
        };
        let timeline = timeline_for(&sentence, &wav);
        // The previous sentence has finished playing, so the file is free.
        tokio::fs::write(&audio_path, &wav).await?;

        if speaker.is_none() {
            // One sound at a time on the speaker (walkie-talkie included).
            speaker = Some(state.speaker_lock.lock().await);
        }
        let subtitle = super::is_speakable(&sentence).then_some(sentence.as_str());
        if let Err(error) = play(state, &audio_path, &timeline, subtitle, output_device).await {
            tracing::warn!("sentence playback failed: {error:#}");
            first_error.get_or_insert(error);
        }
        if audio_rx.is_empty() && !audio_rx.is_closed() {
            // The next sentence is still being generated or synthesized.
            // Without a timeline the face would babble in silence, so it
            // thinks until the audio is ready.
            state.set_state(BmoState::Thinking).await;
        }
    }
    if let Err(error) = synth.await {
        tracing::warn!(%error, "speech synthesis task failed");
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Play the confirmation chime on the Pi speaker so a new volume level can
/// be heard. Returns `false` (nothing played) when BMO or a walkie-talkie
/// message is already using the speaker. The face is left alone: this is
/// a test tone, not BMO talking.
pub async fn play_volume_preview(state: &AppState) -> anyhow::Result<bool> {
    let Ok(_speaker) = state.speaker_lock.try_lock() else {
        return Ok(false);
    };
    let audio_path = write_cache_wav("volume_preview", chime::wav()).await?;
    let mut player = tokio::process::Command::new("pw-play")
        .arg(&audio_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let status = tokio::time::timeout(PLAYBACK_GRACE, player.wait())
        .await
        .map_err(|_| anyhow::anyhow!("pw-play did not finish the volume chime"))??;
    anyhow::ensure!(status.success(), "pw-play failed: {status}");
    Ok(true)
}

/// Play one WAV with `pw-play`, publishing its timeline (and `subtitle`,
/// the sentence said, if any) as it starts, and wait for it to finish
/// (killing a stuck player after the audio length plus [`PLAYBACK_GRACE`]).
async fn play(
    state: &AppState,
    audio_path: &std::path::Path,
    timeline: &SpeechTimeline,
    subtitle: Option<&str>,
    output_device: &str,
) -> anyhow::Result<()> {
    let mut child = tokio::process::Command::new("pw-play")
        .args(["--target", output_device])
        .arg(audio_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    state.publish_face_event(match subtitle {
        Some(text) => timeline.to_spoken_event_json(text),
        None => timeline.to_event_json(),
    });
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

/// Extra time a web client gets, past the audio still queued, to report
/// that it finished playing (download, decoding and output latency).
const CLIENT_GRACE: Duration = Duration::from_secs(10);

/// One message for a web client that plays BMO's voice itself.
#[derive(Debug)]
pub enum ClientSpeech {
    /// A sentence to play: its lip-sync timeline and the WAV (`None` when
    /// there is no TTS, so the client only mouths the text).
    Sentence {
        /// Lip-sync for this sentence.
        timeline: SpeechTimeline,
        /// Audio to play, if any.
        wav: Option<Vec<u8>>,
        /// The sentence, for subtitles (`None` for the confirmation chime).
        text: Option<String>,
    },
    /// No more sentences for reply `id`. The client answers with
    /// `{"action":"spoken","id":id}` once everything has played.
    End {
        /// Reply number within the connection.
        id: u64,
    },
}

/// Speak a reply on the web client that asked for it instead of the Pi's
/// speaker: every sentence is synthesized and sent as soon as it is ready,
/// and the client queues, plays and lip-syncs them on its own clock.
///
/// The global state goes to *Speaking* with the first sentence and back to
/// [`BmoState::Idle`] when the client acknowledges reply `id` through
/// `acks` (or after the queued audio plus [`CLIENT_GRACE`]). The Pi's
/// speaker lock is not taken: nothing plays here.
pub async fn speak_stream_to_client(
    state: &AppState,
    tts: Option<TtsClient>,
    sentences: tokio::sync::mpsc::UnboundedReceiver<String>,
    client: &tokio::sync::mpsc::Sender<ClientSpeech>,
    acks: &mut tokio::sync::mpsc::Receiver<u64>,
    id: u64,
) -> anyhow::Result<()> {
    let result = speak_stream_to_client_inner(state, tts, sentences, client, acks, id).await;
    state.set_state(BmoState::Idle).await;
    result
}

async fn speak_stream_to_client_inner(
    state: &AppState,
    tts: Option<TtsClient>,
    mut sentences: tokio::sync::mpsc::UnboundedReceiver<String>,
    client: &tokio::sync::mpsc::Sender<ClientSpeech>,
    acks: &mut tokio::sync::mpsc::Receiver<u64>,
    id: u64,
) -> anyhow::Result<()> {
    let chime_on = chime_enabled(state);
    let mut queued_ms: u64 = 0;
    let mut first_error: Option<anyhow::Error> = None;
    let mut started = false;
    while let Some(sentence) = sentences.recv().await {
        let (timeline, wav) = if !super::is_speakable(&sentence) {
            if !(chime_on && chime::is_ack(&sentence)) {
                continue;
            }
            (chime::timeline(), Some(chime::wav().to_vec()))
        } else {
            match &tts {
                None => (SpeechTimeline::from_text(&sentence), None),
                Some(tts) => match tts.synthesize(&sentence).await {
                    Ok(wav) => (SpeechTimeline::from_wav(&sentence, &wav), Some(wav)),
                    Err(error) => {
                        tracing::warn!("sentence could not be synthesized, skipping it: {error:#}");
                        first_error.get_or_insert(error.context("TTS synthesis failed"));
                        continue;
                    }
                },
            }
        };
        queued_ms += u64::from(timeline.duration_ms);
        let text = super::is_speakable(&sentence).then_some(sentence);
        if client
            .send(ClientSpeech::Sentence {
                timeline,
                wav,
                text,
            })
            .await
            .is_err()
        {
            anyhow::bail!("web client disconnected before the reply was spoken");
        }
        if !started {
            started = true;
            state.set_state(BmoState::Speaking).await;
        }
    }
    // Always close the reply, even an empty one: the page holds its face
    // until it hears this.
    if client.send(ClientSpeech::End { id }).await.is_err() {
        anyhow::bail!("web client disconnected before the reply was spoken");
    }
    if !started {
        return first_error.map_or(Ok(()), Err);
    }

    let limit = Duration::from_millis(queued_ms) + CLIENT_GRACE;
    let acked = tokio::time::timeout(limit, async {
        while let Some(acked) = acks.recv().await {
            if acked == id {
                return true;
            }
        }
        false
    })
    .await;
    match acked {
        Ok(true) => {}
        Ok(false) => anyhow::bail!("web client disconnected while playing the reply"),
        Err(_) => anyhow::bail!("web client did not confirm playback within {limit:?}"),
    }
    first_error.map_or(Ok(()), Err)
}

/// Mouth the text with estimated timing when there is no audio to play.
async fn animate_without_audio(state: &AppState, text: &str) {
    let timeline = SpeechTimeline::from_text(text);
    state.publish_face_event(timeline.to_spoken_event_json(text));
    state.set_state(BmoState::Speaking).await;
    tokio::time::sleep(Duration::from_millis(u64::from(timeline.duration_ms))).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    fn sentences(texts: &[&str]) -> mpsc::UnboundedReceiver<String> {
        let (tx, rx) = mpsc::unbounded_channel();
        for text in texts {
            tx.send((*text).to_string()).expect("send");
        }
        rx
    }

    #[tokio::test]
    async fn client_reply_streams_sentences_then_waits_for_its_ack() {
        let state = AppState::default();
        let (client_tx, mut client_rx) = mpsc::channel(8);
        let (ack_tx, mut ack_rx) = mpsc::channel(8);
        // A stale ack from an older reply must not end this one.
        ack_tx.send(1).await.expect("ack");
        ack_tx.send(2).await.expect("ack");
        let result = speak_stream_to_client(
            &state,
            None,
            sentences(&["Hola.", "¿Qué tal?"]),
            &client_tx,
            &mut ack_rx,
            2,
        )
        .await;
        assert!(result.is_ok(), "{result:?}");
        let mut kinds = Vec::new();
        while let Ok(speech) = client_rx.try_recv() {
            kinds.push(match speech {
                ClientSpeech::Sentence { wav, .. } => {
                    assert!(wav.is_none(), "no TTS means no audio");
                    "sentence".to_string()
                }
                ClientSpeech::End { id } => format!("end {id}"),
            });
        }
        assert_eq!(kinds, ["sentence", "sentence", "end 2"]);
        assert_eq!(*state.bmo_state.read().await, BmoState::Idle);
    }

    #[tokio::test]
    async fn empty_client_reply_still_ends() {
        let state = AppState::default();
        let (client_tx, mut client_rx) = mpsc::channel(8);
        let (_ack_tx, mut ack_rx) = mpsc::channel(8);
        let result =
            speak_stream_to_client(&state, None, sentences(&[]), &client_tx, &mut ack_rx, 7).await;
        assert!(result.is_ok(), "{result:?}");
        assert!(matches!(
            client_rx.try_recv(),
            Ok(ClientSpeech::End { id: 7 })
        ));
    }

    /// State with default settings (chime on) unless `chime` is false;
    /// never reads the real `data/settings.json`.
    async fn state_with_chime(chime: bool) -> (AppState, std::path::PathBuf) {
        use crate::settings::{SettingsPatch, SettingsStore};
        let dir = std::env::temp_dir().join(format!("bmo-chime-test-{}", uuid::Uuid::new_v4()));
        let store = SettingsStore::load(dir.join("settings.json"));
        if !chime {
            let patch = SettingsPatch {
                confirm_chime: Some(false),
                ..SettingsPatch::default()
            };
            store.update(&patch).await.expect("valid patch");
        }
        let state = AppState::with_tools(
            std::sync::Arc::new(crate::tools::ToolRegistry::new()),
            std::sync::Arc::new(store),
        );
        (state, dir)
    }

    #[tokio::test]
    async fn silent_ack_reaches_the_client_as_a_chime() {
        let (state, dir) = state_with_chime(true).await;
        let (client_tx, mut client_rx) = mpsc::channel(8);
        let (ack_tx, mut ack_rx) = mpsc::channel(8);
        ack_tx.send(3).await.expect("ack");
        let result =
            speak_stream_to_client(&state, None, sentences(&["✓"]), &client_tx, &mut ack_rx, 3)
                .await;
        assert!(result.is_ok(), "{result:?}");
        match client_rx.try_recv() {
            Ok(ClientSpeech::Sentence {
                timeline,
                wav,
                text,
            }) => {
                assert_eq!(wav.as_deref(), Some(chime::wav()));
                assert_eq!(text, None, "no subtitle for the chime");
                assert_eq!(timeline.visemes, vec![(0, crate::lipsync::Viseme::Rest)]);
            }
            other => panic!("expected the chime, got {other:?}"),
        }
        assert!(matches!(
            client_rx.try_recv(),
            Ok(ClientSpeech::End { id: 3 })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn silent_ack_stays_silent_with_the_chime_off() {
        let (state, dir) = state_with_chime(false).await;
        let (client_tx, mut client_rx) = mpsc::channel(8);
        let (_ack_tx, mut ack_rx) = mpsc::channel(8);
        let result =
            speak_stream_to_client(&state, None, sentences(&["✓"]), &client_tx, &mut ack_rx, 4)
                .await;
        assert!(result.is_ok(), "{result:?}");
        assert!(matches!(
            client_rx.try_recv(),
            Ok(ClientSpeech::End { id: 4 })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn client_that_leaves_fails_the_reply() {
        let state = AppState::default();
        let (client_tx, client_rx) = mpsc::channel(8);
        drop(client_rx);
        let (_ack_tx, mut ack_rx) = mpsc::channel(8);
        let result = speak_stream_to_client(
            &state,
            None,
            sentences(&["Hola."]),
            &client_tx,
            &mut ack_rx,
            1,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(*state.bmo_state.read().await, BmoState::Idle);
    }
}
