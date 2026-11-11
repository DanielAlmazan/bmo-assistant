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

use std::{process::Stdio, sync::Arc};

use teloxide::{
    prelude::*,
    types::{CallbackQuery, InputFile, ReplyParameters},
};

use crate::state::AppState;

/// Strip end-of-turn tokens and stray markers that should never reach
/// the user. The Hailo FC-v1 HEF emits `<|im_end|>` (Qwen ChatML)
/// and the legacy CPU path emits `<|endoftext|>` (GPT-2 style); both
/// are decoded as literal strings when the LLM doesn't trip the tool
/// extractor and gets passed straight through to Telegram. Same goes
/// for the surrounding `<<<...>>>` brackets if the model emits them.
///
/// Centralised here so every reply_text / reply_voice path gets the
/// same cleaning — cheaper than trusting every call-site.
fn clean_user_visible(text: &str) -> String {
    let cleaned = text
        .replace("<|im_end|>", "")
        .replace("<|endoftext|>", "")
        .replace("<|im_start|>", "")
        .trim()
        .to_string();
    cleaned
}

use super::access::is_allowed;
use super::commands::parse_switch_command;
use super::media::TelegramMediaFiles;
use super::settings_menu::{self, SettingsCommand};
use super::transcribe::resolve_message_text;

/// Send `text` as a reply that Telegram renders cited on `msg`.
///
/// Centralises the `reply_parameters(...)` plumbing so every bot reply
/// appears as a quote of the user's message — easier to follow in a
/// busy chat, and the Telegram client groups the conversation pair
/// visually. Without this, replies show up as plain standalone
/// messages and the user has to scroll up to see what BMO is
/// answering.
///
/// `allow_sending_without_reply` defaults to true at the Telegram
/// level: if the original message is somehow unknown (race with
/// delete, very long polling delay), we still want the reply to
/// reach the user.
async fn reply_text(bot: &Bot, msg: &Message, text: impl Into<String>) -> ResponseResult<Message> {
    bot.send_message(msg.chat.id, text)
        .reply_parameters(ReplyParameters::new(msg.id))
        .await
}

/// Same as [`reply_text`] but for voice notes — the reply-quote also
/// applies to the audio clip, so the conversational pair stays
/// visually grouped.
async fn reply_voice(
    bot: &Bot,
    msg: &Message,
    ogg_path: &std::path::Path,
) -> ResponseResult<Message> {
    bot.send_voice(msg.chat.id, InputFile::file(ogg_path))
        .reply_parameters(ReplyParameters::new(msg.id))
        .await
}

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
        Self {
            state,
            whisper_model,
        }
    }

    pub async fn run(self) -> anyhow::Result<()> {
        let token = std::env::var("BMO_TELEGRAM_TOKEN").unwrap_or_default();
        if token.is_empty() {
            tracing::info!("Telegram: no token, bot disabled");
            return Ok(());
        }

        // This host advertises IPv6 but currently has no working IPv6 route
        // to Telegram. Keep the bot responsive by binding its client to IPv4.
        let client = teloxide::net::default_reqwest_settings()
            .local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
            .timeout(std::time::Duration::from_secs(40))
            .build()?;
        let bot = Bot::with_client(&token, client);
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

                match update.kind {
                    UpdateKind::Message(msg) => {
                        if let Err(e) = self.handle_message(&bot, msg).await {
                            tracing::warn!("Telegram: handle_message: {e}");
                        }
                    }
                    UpdateKind::CallbackQuery(query) => {
                        if let Err(e) = self.handle_callback(&bot, query).await {
                            tracing::warn!("Telegram: handle_callback: {e}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn vision_available(&self) -> bool {
        self.state
            .vision_available
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Show the settings menu, or apply `/horario` / `/intervalo` and then
    /// show it. Errors are reported to the user, never propagated.
    async fn handle_settings_command(
        &self,
        bot: &Bot,
        msg: &Message,
        command: Result<SettingsCommand, String>,
    ) {
        let command = match command {
            Ok(command) => command,
            Err(message) => {
                if let Err(error) = reply_text(bot, msg, message).await {
                    tracing::warn!(%error, "failed to send Telegram settings usage");
                }
                return;
            }
        };
        let settings = match settings_menu::command_patch(&command, &self.state.settings.current())
        {
            None => self.state.settings.current(),
            Some(patch) => match self.state.settings.update(&patch).await {
                Ok(settings) => settings,
                Err(error) => {
                    tracing::warn!(%error, "Telegram settings update rejected");
                    if let Err(error) =
                        reply_text(bot, msg, format!("No se pudo guardar: {error}")).await
                    {
                        tracing::warn!(%error, "failed to send Telegram settings error");
                    }
                    return;
                }
            },
        };
        if let Err(error) = bot
            .send_message(
                msg.chat.id,
                settings_menu::summary_text(&settings, self.vision_available()),
            )
            .reply_parameters(ReplyParameters::new(msg.id))
            .reply_markup(settings_menu::keyboard(&settings))
            .await
        {
            tracing::warn!(%error, "failed to send Telegram settings menu");
        }
    }

    /// Apply a settings button press and refresh the menu in place.
    async fn handle_callback(&self, bot: &Bot, query: CallbackQuery) -> anyhow::Result<()> {
        let user = query.from.id.0 as i64;
        if !is_allowed(user) {
            tracing::warn!("Telegram: blocked callback from user {user}");
            bot.answer_callback_query(query.id.clone())
                .text("Acceso denegado.")
                .await?;
            return Ok(());
        }
        let Some(patch) = query
            .data
            .as_deref()
            .and_then(|data| settings_menu::callback_patch(data, &self.state.settings.current()))
        else {
            bot.answer_callback_query(query.id.clone()).await?;
            return Ok(());
        };
        let settings = match self.state.settings.update(&patch).await {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "Telegram settings button rejected");
                bot.answer_callback_query(query.id.clone())
                    .text(format!("No se pudo guardar: {error}"))
                    .show_alert(true)
                    .await?;
                return Ok(());
            }
        };
        tracing::info!(user, "runtime settings changed from Telegram");
        bot.answer_callback_query(query.id.clone())
            .text("Guardado ✓")
            .await?;
        if let Some(message) = &query.message {
            if let Err(error) = bot
                .edit_message_text(
                    message.chat().id,
                    message.id(),
                    settings_menu::summary_text(&settings, self.vision_available()),
                )
                .reply_markup(settings_menu::keyboard(&settings))
                .await
            {
                tracing::warn!(%error, "failed to refresh Telegram settings menu");
            }
        }
        Ok(())
    }

    /// Handle a single Telegram message: allowlist check, resolve text,
    /// route to (1) device control, (2) LLM, and respond with text +
    /// optional voice note.
    async fn handle_message(&self, bot: &Bot, msg: Message) -> anyhow::Result<()> {
        let chat_id = msg.chat.id;
        let user = msg.from.as_ref().map(|user| user.id.0 as i64).unwrap_or(0);

        tracing::info!("Telegram update from {} in chat {}", user, chat_id.0);

        // Allowlist — reply early with denial if blocked.
        if !is_allowed(user) {
            tracing::warn!("Telegram: blocked user {} (chat {})", user, chat_id.0);
            if let Err(error) = reply_text(bot, &msg, "Acceso denegado. Este bot es privado.").await
            {
                tracing::warn!(%error, "failed to send Telegram access denial");
            }
            return Ok(());
        }

        // Resolve text from message (text/caption) or voice transcription.
        let text = match resolve_message_text(bot, &msg, &self.whisper_model).await {
            Ok(Some(t)) => t,
            Ok(None) => {
                if let Err(error) = reply_text(bot, &msg, "Tipo de mensaje no soportado.").await {
                    tracing::warn!(%error, "failed to send Telegram unsupported-message reply");
                }
                return Ok(());
            }
            Err(e) => {
                tracing::warn!("Telegram: resolve_text error: {e}");
                if let Err(error) =
                    reply_text(bot, &msg, "Error procesando el audio. Intenta de nuevo.").await
                {
                    tracing::warn!(%error, "failed to send Telegram audio-error reply");
                }
                return Ok(());
            }
        };

        tracing::info!(
            "Telegram msg from {} in chat {}: {}",
            user,
            chat_id.0,
            &text[..text.len().min(50)]
        );

        // Quick-help command.
        if text == "/start" || text == "/start@bmo_ejemplo_bot" {
            if let Err(error) =
                reply_text(bot, &msg, "¡Hola! Soy BMO. Pregúntame lo que quieras.").await
            {
                tracing::warn!(%error, "failed to send Telegram greeting");
            }
            return Ok(());
        }

        // Runtime settings commands (`/ajustes`, `/horario`, `/intervalo`).
        if let Some(command) = settings_menu::parse_settings_command(&text) {
            self.handle_settings_command(bot, &msg, command).await;
            return Ok(());
        }

        if let Err(error) = bot
            .send_chat_action(chat_id, teloxide::types::ChatAction::Typing)
            .await
        {
            tracing::warn!(%error, "failed to send Telegram typing action");
        }

        // 1. Try direct domotic control (intercept before LLM).
        if let Some(domotics) = self.state.domotics.read().await.clone() {
            if let Some((on, name)) = parse_switch_command(&text, domotics.clone()).await {
                tracing::info!(
                    "Telegram device control: {} {}",
                    name,
                    if on { "on" } else { "off" }
                );
                match domotics.set(&name, on).await {
                    Ok(_) => {
                        let verb = if on { "Encendido" } else { "Apagado" };
                        if let Err(error) = reply_text(bot, &msg, format!("✓ {verb}: {name}")).await
                        {
                            tracing::warn!(%error, "failed to send Telegram device-control reply");
                        }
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
            let system_prompt = {
                match handle.conv.lock() {
                    Ok(conversation) => Ok(conversation.system_prompt().to_string()),
                    Err(error) => Err(error.to_string()),
                }
            };
            match system_prompt {
                Ok(system_prompt) => {
                    let user_msg = text.clone();
                    match crate::tools::dispatch::chat_with_tools(
                        handle.engine.clone(),
                        self.state.tools.clone(),
                        &system_prompt,
                        &user_msg,
                        &[],
                    )
                    .await
                    {
                        Ok(r) => r,
                        Err(error) => {
                            tracing::error!(%error, "LLM error");
                            "Error al procesar tu mensaje. Intenta de nuevo.".to_string()
                        }
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "Telegram stateless context lock poisoned");
                    "Error interno de conversación. Intenta de nuevo.".to_string()
                }
            }
        } else {
            "LLM no disponible.".to_string()
        };

        if let Err(error) = reply_text(bot, &msg, clean_user_visible(&response)).await {
            tracing::warn!(%error, "failed to send Telegram text reply");
        }

        // 3. Optional voice note.
        if let Some(tts) = self.state.tts.read().await.as_ref() {
            match tts.synthesize(&response).await {
                Ok(wav) => {
                    let media = TelegramMediaFiles::new("outgoing", chat_id.0, msg.id.0)
                        .await
                        .map_err(|error| anyhow::anyhow!("create Telegram media cache: {error}"))?;
                    if let Err(error) = tokio::fs::write(media.wav_path(), &wav).await {
                        tracing::warn!(%error, "failed to write Telegram TTS WAV");
                        return Ok(());
                    }

                    match tokio::process::Command::new("ffmpeg")
                        .arg("-y")
                        .arg("-v")
                        .arg("error")
                        .arg("-i")
                        .arg(media.wav_path())
                        .arg("-c:a")
                        .arg("libopus")
                        .arg("-b:a")
                        .arg("16k")
                        .arg(media.ogg_path())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .await
                    {
                        Ok(status) if status.success() => {
                            if let Err(error) = reply_voice(bot, &msg, media.ogg_path()).await {
                                tracing::warn!(%error, "failed to send Telegram voice reply");
                            }
                        }
                        Ok(status) => tracing::warn!(
                            %status,
                            "ffmpeg failed to encode Telegram voice reply"
                        ),
                        Err(error) => {
                            tracing::warn!(%error, "failed to launch ffmpeg for Telegram voice reply")
                        }
                    }
                }
                Err(error) => tracing::warn!(%error, "Telegram TTS synthesis failed"),
            }
        }

        Ok(())
    }
}
