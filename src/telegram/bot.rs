//! Telegram bot — long-polling loop. Thin orchestrator that wires:
//!
//! * `telegram::access`     — allowlist check
//! * `telegram::commands`   — fuzzy "enciende X" / "apaga X" dispatcher
//! * `telegram::transcribe` — voice/audio → text (gated on `whisper`)
//! * `crate::domotics`      — Zigbee / eWeLink device control
//! * `crate::llm::LlmEngine`— chat reply generation
//! * `crate::tts`           — voice note synthesis
//!
//! All real logic lives in those modules. This file is a state machine:
//! receive a message, classify the intent, dispatch, reply.

use std::sync::Arc;

use teloxide::{prelude::*, types::InputFile};

use crate::state::AppState;

use super::access::is_allowed;
use super::commands::parse_switch_command;
use super::transcribe::resolve_message_text;

/// Allowed Telegram user IDs. Users not in this list get rejected.
pub struct TelegramBot {
    state: Arc<AppState>,
    /// Path to the Whisper model used for voice transcription.
    whisper_model: std::path::PathBuf,
}

impl TelegramBot {
    pub fn new(state: Arc<AppState>) -> Self {
        let whisper_model = std::path::PathBuf::from(
            std::env::var("WHISPER_MODEL")
                .unwrap_or_else(|_| "/home/bmo/bmo-ai/models/ggml-small.bin".to_string()),
        );
        Self { state, whisper_model }
    }

    pub async fn run(self) -> anyhow::Result<()> {
        let token = std::env::var("BMO_TELEGRAM_TOKEN").unwrap_or_default();
        if token.is_empty() {
            tracing::info!("Telegram: no token, bot disabled");
            return Ok(());
        }

        let bot = Bot::new(&token);
        tracing::info!("Telegram bot polling...");

        let mut offset: i32 = 0;
        loop {
            let updates = match bot
                .get_updates()
                .offset(offset)
                .timeout(30)
                .limit(10)
                .send()
                .await
            {
                Ok(updates) => updates,
                Err(e) => {
                    tracing::warn!("Telegram getUpdates error: {e}");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    continue;
                }
            };

            for update in updates {
                use teloxide::types::UpdateKind;
                offset = (update.id.0 as i32).saturating_add(1);

                if let UpdateKind::Message(msg) = update.kind {
                    if let Err(e) =
                        self.handle_message(&bot, msg).await
                    {
                        tracing::warn!("Telegram: handle_message: {e}");
                    }
                }
            }
        }
    }

    /// Handle a single Telegram message: allowlist check, resolve text,
    /// route to (1) device control, (2) LLM, and respond with text +
    /// optional voice note.
    async fn handle_message(
        &self,
        bot: &Bot,
        msg: Message,
    ) -> anyhow::Result<()> {
        let chat_id = msg.chat.id;
        let user = msg.from().map(|u| u.id.0 as i64).unwrap_or(0);

        // Allowlist — reply early with denial if blocked.
        if !is_allowed(user) {
            tracing::warn!(
                "Telegram: blocked user {} (chat {})",
                user,
                chat_id.0
            );
            let _ = bot
                .send_message(chat_id, "Acceso denegado. Este bot es privado.")
                .await;
            return Ok(());
        }

        // Resolve text from message (text/caption) or voice transcription.
        let text = match resolve_message_text(bot, &msg, &self.whisper_model).await {
            Ok(Some(t)) => t,
            Ok(None) => {
                let _ = bot
                    .send_message(chat_id, "Tipo de mensaje no soportado.")
                    .await;
                return Ok(());
            }
            Err(e) => {
                tracing::warn!("Telegram: resolve_text error: {e}");
                let _ = bot
                    .send_message(chat_id, "Error procesando el audio. Intenta de nuevo.")
                    .await;
                return Ok(());
            }
        };

        tracing::info!(
            "Telegram msg from {}: {}",
            user,
            &text[..text.len().min(50)]
        );

        // Quick-help command.
        if text == "/start" {
            let _ = bot
                .send_message(chat_id, "¡Hola! Soy BMO. Pregúntame lo que quieras.")
                .await;
            return Ok(());
        }

        let _ = bot
            .send_chat_action(chat_id, teloxide::types::ChatAction::Typing)
            .await;

        // 1. Try direct domotic control (intercept before LLM).
        if let Some(domotics) = self.state.domotics.read().await.clone() {
            if let Some((on, name)) =
                parse_switch_command(&text, domotics.clone()).await
            {
                tracing::info!(
                    "Telegram device control: {} {}",
                    name,
                    if on { "on" } else { "off" }
                );
                match domotics.set(&name, on).await {
                    Ok(_) => {
                        let verb = if on { "Encendido" } else { "Apagado" };
                        let _ = bot
                            .send_message(chat_id, format!("✓ {verb}: {name}"))
                            .await;
                        return Ok(());
                    }
                    Err(e) => tracing::warn!("device control failed: {e}"),
                }
            }
        }

        // 2. Fall back to the LLM (with optional tool dispatch).
        //
        // We use `tools::dispatch::chat_with_tools` instead of the
        // direct `engine.chat(...)` so any tools the LLM asks for
        // (get_time, web_search, etc.) get executed. With an empty
        // tool registry this is identical to `engine.chat`.
        let response = if let Some(handle) = self.state.llm.read().await.as_ref() {
            let history = handle.conv.lock().unwrap().history().to_vec();
            let system_prompt = handle.conv.lock().unwrap().system_prompt().to_string();
            let user_msg = text.clone();
            match crate::tools::dispatch::chat_with_tools(
                handle.engine.clone(),
                self.state.tools.clone(),
                &system_prompt,
                &user_msg,
                &history,
            )
            .await
            {
                Ok(r) => {
                    let mut conv = handle.conv.lock().unwrap();
                    conv.add_user_message(text.clone());
                    conv.add_assistant_message(r.clone());
                    r
                }
                Err(e) => {
                    tracing::error!("LLM error: {e}");
                    "Error al procesar tu mensaje. Intenta de nuevo.".to_string()
                }
            }
        } else {
            "LLM no disponible.".to_string()
        };

        let _ = bot.send_message(chat_id, &response).await;

        // 3. Optional voice note.
        if let Some(tts) = self.state.tts.read().await.as_ref() {
            if let Ok(wav) = tts.synthesize(&response).await {
                let wav_path =
                    std::env::temp_dir().join(format!("tg_{}.wav", chat_id.0));
                let ogg_path = wav_path.with_extension("ogg");
                let _ = std::fs::write(&wav_path, &wav);
                let _ = std::process::Command::new("ffmpeg")
                    .args([
                        "-y",
                        "-v",
                        "error",
                        "-i",
                        wav_path.to_str().unwrap_or(""),
                        "-c:a",
                        "libopus",
                        "-b:a",
                        "16k",
                        ogg_path.to_str().unwrap_or(""),
                    ])
                    .output();
                if ogg_path.exists() {
                    let _ = bot.send_voice(chat_id, InputFile::file(&ogg_path)).await;
                    let _ = std::fs::remove_file(&ogg_path);
                }
                let _ = std::fs::remove_file(&wav_path);
            }
        }

        Ok(())
    }
}
