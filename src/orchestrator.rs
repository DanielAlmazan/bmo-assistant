//! Main orchestrator — ties audio, STT, LLM, and TTS together.
//!
//! The pipeline loop:
//! ```text
//! Mic → VAD → Wake Word → STT (Whisper) → LLM (Qwen) → TTS (Piper) → Speaker
//! ```
//!
//! State transitions: Idle → Listening → Thinking → Speaking → Idle

use crate::audio::{self, AudioEvent, AudioPipeline};
use crate::config::{AppConfig, WakeWordEngineKind};
use crate::llm::{ConversationManager, LlmEngine};
use crate::state::{AppState, BmoState};
use crate::stt::{self, SpeechToTextEngine};
use crate::tts::TtsClient;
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
}

impl Orchestrator {
    pub fn new(
        config: AppConfig,
        state: Arc<AppState>,
        stt: Arc<dyn SpeechToTextEngine>,
        llm: Arc<std::sync::Mutex<dyn LlmEngine>>,
        tts: TtsClient,
    ) -> Self {
        let conversation = ConversationManager::new(config.llm.system_prompt.clone());
        Self {
            config,
            state,
            stt,
            llm,
            conversation,
            tts,
        }
    }

    /// Run the main assistant loop.
    pub async fn run(self) -> anyhow::Result<()> {
        let (event_tx, mut event_rx) = mpsc::channel::<AudioEvent>(32);

        // Spawn audio pipeline in a blocking thread (cpal is synchronous)
        let audio_config = self.config.audio.clone();
        let test_mode = std::env::var("BMO_TEST_MODE").unwrap_or_default() == "1";
        let test_file = std::env::var("BMO_TEST_FILE").ok();

        let wake_engine = Self::build_wake_engine(&self.config, test_mode)?;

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
                AudioEvent::WakeWordDetected { wake_word } => {
                    self.state.set_state(BmoState::Listening).await;
                    tracing::info!(
                        "Wake word '{}' detected; listening for the command",
                        wake_word.as_str()
                    );
                }
                AudioEvent::UtteranceReady { wake_word, audio } => {
                    tracing::info!(
                        "Command after '{}' ready, {} samples of audio",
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

                    // 2. LLM: generate response (with optional tool dispatch).
                    //
                    // Same path as the Telegram bot: a registry-aware
                    // dispatch that runs any tools the LLM emits a
                    // marker for. Empty registry = identical to the
                    // pre-tools behaviour.
                    let response = {
                        let system_prompt = self.conversation.system_prompt().to_string();
                        match crate::tools::dispatch::chat_with_tools(
                            self.llm.clone(),
                            self.state.tools.clone(),
                            &system_prompt,
                            &text,
                            &[],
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

                    // 3. TTS: synthesize speech
                    self.state.set_state(BmoState::Speaking).await;
                    match self.tts.synthesize(&response).await {
                        Ok(wav_bytes) => {
                            let cache_dir = std::path::Path::new("data/cache/tts");
                            let output_path = cache_dir.join("bmo_response.wav");
                            if let Err(error) = std::fs::create_dir_all(cache_dir) {
                                tracing::error!(%error, "failed to create TTS cache directory");
                            } else if let Err(error) = std::fs::write(&output_path, &wav_bytes) {
                                tracing::error!(%error, "failed to write TTS output");
                            } else {
                                tracing::info!(
                                    "TTS: {} bytes written to {}",
                                    wav_bytes.len(),
                                    output_path.display()
                                );
                                self.play_audio(&output_path);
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
        let output_device = self
            .config
            .audio
            .output_device
            .clone()
            .unwrap_or_else(|| "hdmi_stereo".to_string());
        std::thread::spawn(move || {
            if let Err(e) = std::process::Command::new("pw-play")
                .args(["--target", &output_device])
                .arg(&path_str)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                tracing::warn!("aplay failed: {e}");
            }
        });
    }

    fn build_wake_engine(
        config: &AppConfig,
        test_mode: bool,
    ) -> anyhow::Result<Box<dyn audio::wakeword::WakeWordEngine>> {
        if test_mode {
            tracing::info!("TEST MODE: wake word triggers on any speech");
            return Ok(Box::new(audio::wakeword::AlwaysOnEngine::new()));
        }

        match &config.wake_word.engine {
            WakeWordEngineKind::Disabled => {
                tracing::warn!(
                    "Wake-word engine is disabled; local microphone commands are unavailable"
                );
                Ok(Box::new(audio::wakeword::NoopEngine))
            }
            WakeWordEngineKind::OpenWakeWord => {
                let engine = audio::wakeword::OpenWakeWordEngine::new(
                    &config.wake_word.openwakeword_python_path,
                    &config.wake_word.openwakeword_worker_path,
                    &config.wake_word.openwakeword_model_path,
                    config.wake_word.sensitivity,
                )?;
                tracing::info!(
                    sensitivity = config.wake_word.sensitivity,
                    "Local OpenWakeWord detector enabled"
                );
                Ok(Box::new(engine))
            }
        }
    }
}
