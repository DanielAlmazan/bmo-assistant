//! Resolve a Telegram message to text.
//!
//! Plain text and captions are returned verbatim. Voice/audio messages
//! are downloaded, ffmpeg-decoded to 16 kHz mono WAV and transcribed by
//! Whisper (only when the `whisper` feature is enabled; otherwise the
//! function returns `Ok(None)` and the bot falls back to its
//! "unsupported message type" reply).
//!
//! All the I/O concerns live in this file: file downloading, ffmpeg
//! invocation, and the WAV → f32 → Whisper transcription pipeline. The
//! orchestrator (`bot.rs`) only sees `Option<String>`.

use std::path::Path;

#[cfg(feature = "whisper")]
use std::process::Stdio;

use teloxide::prelude::*;

#[cfg(feature = "whisper")]
use teloxide::{net::Download, types::File as TgFile};
#[cfg(feature = "whisper")]
use tokio::io::AsyncWriteExt;

#[cfg(feature = "whisper")]
use crate::stt::SpeechToTextEngine;
#[cfg(feature = "whisper")]
use crate::stt::whisper::WhisperStt;

#[cfg(feature = "whisper")]
use super::media::TelegramMediaFiles;

/// Resolve a Telegram `msg` to text.
#[cfg(feature = "whisper")]
pub async fn resolve_message_text(
    bot: &Bot,
    msg: &Message,
    whisper_model: &Path,
) -> Result<Option<String>, String> {
    if let Some(t) = msg.text().or(msg.caption()) {
        return Ok(Some(t.to_string()));
    }

    // Voice and Audio are different teloxide types; each `.file.id`
    // carries the Telegram-side identifier we need for the download.
    let file_id: String = if let Some(v) = msg.voice() {
        v.file.id.clone()
    } else if let Some(a) = msg.audio() {
        a.file.id.clone()
    } else {
        // Diagnostic: this branch is reachable only when the message
        // has no text, no caption, no voice and no audio. If we see
        // it firing on what the user clearly sent as plain text, the
        // bug is in teloxide's view of the update kind (or we missed
        // a new variant) — that lets us localise it quickly next
        // time instead of guessing from 'the bot said unsupported'.
        tracing::warn!(
            "resolve_message_text: no extractable content;              msg id={} chat={} from={:?} kind={:?}",
            msg.id.0,
            msg.chat.id,
            msg.from.as_ref().map(|user| user.id.0),
            msg.kind,
        );
        return Ok(None);
    };

    let tg_file: TgFile = bot
        .get_file(file_id)
        .send()
        .await
        .map_err(|e| format!("tg get_file: {e}"))?;

    let media = TelegramMediaFiles::new("incoming", msg.chat.id.0, msg.id.0)
        .await
        .map_err(|e| format!("create Telegram media cache: {e}"))?;
    let ogg_path = media.ogg_path();
    let wav_path = media.wav_path();

    let mut ogg_file = tokio::fs::File::create(&ogg_path)
        .await
        .map_err(|e| format!("create ogg: {e}"))?;
    bot.download_file(&tg_file.path, &mut ogg_file)
        .await
        .map_err(|e| format!("download: {e}"))?;
    ogg_file
        .flush()
        .await
        .map_err(|e| format!("flush ogg: {e}"))?;
    drop(ogg_file);

    let ffmpeg_status = tokio::process::Command::new("ffmpeg")
        .arg("-y")
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(ogg_path)
        .arg("-ar")
        .arg("16000")
        .arg("-ac")
        .arg("1")
        .arg("-f")
        .arg("wav")
        .arg(wav_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !ffmpeg_status.success() {
        return Err(format!("ffmpeg failed with status {ffmpeg_status}"));
    }

    let stt = WhisperStt::new(whisper_model).map_err(|e| format!("whisper init: {e}"))?;

    let mut reader = hound::WavReader::open(&wav_path).map_err(|e| format!("wav open: {e}"))?;
    let samples: Vec<i16> = reader
        .samples::<i16>()
        .collect::<Result<_, _>>()
        .map_err(|e| format!("wav samples: {e}"))?;
    let samples_f32: Vec<f32> = samples
        .iter()
        .map(|s| *s as f32 / i16::MAX as f32)
        .collect();
    let text = stt
        .transcribe(&samples_f32, Some("es"))
        .map_err(|e| format!("whisper: {e}"))?;

    tracing::info!("Telegram: transcribed voice → {text:?}");
    Ok(Some(text))
}

/// Without the `whisper` feature, text and captions remain available;
/// only voice and audio messages are unsupported.
#[cfg(not(feature = "whisper"))]
pub async fn resolve_message_text(
    _bot: &Bot,
    msg: &Message,
    _whisper_model: &Path,
) -> Result<Option<String>, String> {
    // Text commands must work regardless of whether the optional Whisper
    // feature is compiled in. Only voice and audio require Whisper.
    if let Some(text) = msg.text().or(msg.caption()) {
        return Ok(Some(text.to_owned()));
    }
    Ok(None)
}
