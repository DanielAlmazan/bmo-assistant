//! Main orchestrator — ties audio, STT, LLM, and TTS together.
//!
//! The pipeline loop:
//! ```text
//! Mic → VAD → Wake Word → STT (Whisper) → LLM (Qwen) → TTS (Piper) → Speaker
//! ```
//!
//! State transitions: Idle → Listening → Thinking → Speaking → Idle

use crate::audio::{self, AudioEvent, AudioPipeline};
use crate::config::{AppConfig, LlmConfig};
use crate::llm::{ConversationManager, LlmEngine};
use crate::state::{AppState, BmoState};
use crate::stt::{self, SpeechToTextEngine};
use crate::tts::TtsClient;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing;

pub struct Orchestrator {
    config: AppConfig,
    state: Arc<AppState>,
    stt: Arc<dyn SpeechToTextEngine>,
    llm: Arc<std::sync::Mutex<dyn LlmEngine>>,
    conversation: ConversationManager,
    tts: TtsClient,
    model_dir: PathBuf,
}

impl Orchestrator {
    pub fn new(
        config: AppConfig,
        state: Arc<AppState>,
        stt: Arc<dyn SpeechToTextEngine>,
        llm: Arc<std::sync::Mutex<dyn LlmEngine>>,
        tts: TtsClient,
    ) -> Self {
        let conversation = ConversationManager::from_env(config.llm.system_prompt.clone());
        let model_dir = config
            .llm
            .model_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/tmp/bmo-ai/models"));

        Self {
            config,
            state,
            stt,
            llm,
            conversation,
            tts,
            model_dir,
        }
    }

    /// Run the main assistant loop.
    pub async fn run(mut self) -> anyhow::Result<()> {
        let (event_tx, mut event_rx) = mpsc::channel::<AudioEvent>(32);

        // Spawn audio pipeline in a blocking thread (cpal is synchronous)
        let audio_config = self.config.audio.clone();
        let test_mode = std::env::var("BMO_TEST_MODE").unwrap_or_default() == "1";
        let test_file = std::env::var("BMO_TEST_FILE").ok();

        let wake_engine: Box<dyn audio::wakeword::WakeWordEngine> = if test_mode {
            tracing::info!("TEST MODE: wake word triggers on any speech");
            Box::new(audio::wakeword::AlwaysOnEngine::new())
        } else {
            Box::new(audio::wakeword::NoopEngine)
        };

        std::thread::spawn(move || {
            let mut pipeline = AudioPipeline::new(audio_config, event_tx);

            let result = if let Some(ref path) = test_file {
                let p = std::path::Path::new(path);
                tracing::info!("Using file source: {}", p.display());
                pipeline.run_file(p, wake_engine)
            } else {
                pipeline.run(wake_engine)
            };

            if let Err(e) = result {
                tracing::error!("Audio pipeline error: {e}");
            }
        });

        tracing::info!("Orchestrator running — waiting for wake word...");

        while let Some(event) = event_rx.recv().await {
            match event {
                AudioEvent::SpeechStarted => {
                    self.state.set_state(BmoState::Listening).await;
                    tracing::debug!("State → Listening");
                }
                AudioEvent::SpeechEnded => {
                    self.state.set_state(BmoState::Idle).await;
                    tracing::debug!("State → Idle");
                }
                AudioEvent::WakeWordDetected { wake_word, audio } => {
                    tracing::info!(
                        "Wake word '{}' detected, {} samples of audio",
                        wake_word.as_str(),
                        audio.len()
                    );
                    self.state.set_state(BmoState::Thinking).await;

                    // 1. STT: convert audio to text
                    let f32_audio = stt::i16_to_f32(&audio);
                    let text = match self.stt.transcribe(&f32_audio, Some("es")) {
                        Ok(t) if t.is_empty() => {
                            tracing::warn!("STT returned empty — nothing transcribed");
                            self.state.set_state(BmoState::Idle).await;
                            continue;
                        }
                        Ok(t) => {
                            tracing::info!("STT: \"{}\"", t);
                            t
                        }
                        Err(e) => {
                            tracing::error!("STT failed: {e}");
                            self.state.set_state(BmoState::Idle).await;
                            continue;
                        }
                    };

                    self.conversation.add_user_message(text.clone());

                    // 2. LLM: generate response (with optional tool dispatch).
                    //
                    // Same path as the Telegram bot: a registry-aware
                    // dispatch that runs any tools the LLM emits a
                    // marker for. Empty registry = identical to the
                    // pre-tools behaviour.
                    let response = {
                        let history = self.conversation.history().to_vec();
                        let system_prompt = self.conversation.system_prompt().to_string();
                        match crate::tools::dispatch::chat_with_tools(
                            self.llm.clone(),
                            self.state.tools.clone(),
                            &system_prompt,
                            &text,
                            &history,
                        )
                        .await
                        {
                            Ok(r) if r.is_empty() => {
                                tracing::warn!("LLM returned empty response");
                                "Lo siento, no he podido procesar eso.".to_string()
                            }
                            Ok(r) => {
                                tracing::info!("LLM: \"{}\"", &r[..r.len().min(100)]);
                                r
                            }
                            Err(e) => {
                                tracing::error!("LLM failed: {e}");
                                "Ha ocurrido un error al procesar tu mensaje.".to_string()
                            }
                        }
                    };

                    self.conversation.add_assistant_message(response.clone());

                    // 3. TTS: synthesize speech
                    self.state.set_state(BmoState::Speaking).await;
                    match self.tts.synthesize(&response).await {
                        Ok(wav_bytes) => {
                            // Write to temp file and play
                            let tmp_path = std::env::temp_dir().join("bmo_response.wav");
                            if let Err(e) = std::fs::write(&tmp_path, &wav_bytes) {
                                tracing::error!("Failed to write TTS output: {e}");
                            } else {
                                tracing::info!(
                                    "TTS: {} bytes written to {}",
                                    wav_bytes.len(),
                                    tmp_path.display()
                                );
                                self.play_audio(&tmp_path);
                            }
                        }
                        Err(e) => {
                            tracing::error!("TTS failed: {e}");
                        }
                    }

                    self.state.set_state(BmoState::Idle).await;
                    tracing::debug!("State → Idle");
                }
            }
        }

        Ok(())
    }

    fn play_audio(&self, path: &std::path::Path) {
        // Simple playback via aplay (POSIX)
        let path_str = path.to_string_lossy().to_string();
        std::thread::spawn(move || {
            if let Err(e) = std::process::Command::new("pw-play")
                .args(["--target", "hdmi_stereo"])
                .arg(&path_str)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                tracing::warn!("aplay failed: {e}");
            }
        });
    }
}
