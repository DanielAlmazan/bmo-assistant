mod archive;
mod audio;
mod cameras;
mod cat_id;
mod health;
mod litter;
mod people;
mod config;
mod display;
mod domotics;
mod lipsync;
mod llm;
mod orchestrator;
mod paths;
mod pronunciation;
mod recording;
mod routines;
mod server;
// Alert gating and detection thresholds are only consumed by the vision
// runtime; builds without `hailo-vision` still need the store for the UI.
#[cfg_attr(not(feature = "hailo-vision"), allow(dead_code))]
mod settings;
mod state;
mod stt;
mod telegram;
mod tools;
mod tts;
mod vision;
mod volume;

use config::AppConfig;
use state::AppState;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    tracing::info!("Starting BMO Home AI Assistant");

    // Load runtime secrets/settings from `.env` relative to the current
    // working directory. Do not embed CARGO_MANIFEST_DIR here: cross-built
    // binaries may be compiled in a container whose path does not exist on
    // the target device.
    if let Err(error) = dotenvy::dotenv() {
        tracing::debug!(%error, "No .env loaded from the current directory");
    }

    let config = AppConfig::load()?;
    tracing::info!("Configuration loaded");

    // Build the tool registry at startup. Concrete tools (currently
    // `get_time`, more to follow in subsequent commits) are registered
    // here. With no tools registered the dispatch path is identical to
    // the pre-tools behaviour — so it's safe to register more tools
    // without touching call sites.
    // Command tools resolve text deterministically (see `tools::commands`)
    // and share the domotics slot that is filled once MQTT is up.
    let settings_store = Arc::new(settings::SettingsStore::load_default());
    let catalog_store = Arc::new(crate::tools::commands::CatalogStore::load_default());
    let domotics_slot: crate::tools::commands::DomoticsSlot =
        Arc::new(tokio::sync::RwLock::new(None));
    let mut tools_builder = crate::tools::ToolRegistry::new();
    tools_builder.register(Arc::new(crate::tools::builtin::get_time::GetTime));
    // Replies said on the Pi's speaker whoever asked (see `routines`).
    let (pi_voice, pi_voice_queue) = tokio::sync::mpsc::unbounded_channel::<String>();
    tools_builder.register(Arc::new(
        crate::tools::builtin::domotics::ControlDevice::new(domotics_slot.clone())
            .with_pi_voice(pi_voice.clone()),
    ));
    tools_builder.register(Arc::new(
        crate::tools::builtin::domotics::DeviceStatus::new(domotics_slot.clone()),
    ));
    tools_builder.register(Arc::new(
        crate::tools::builtin::bmo_settings::BmoSettings::new(settings_store.clone()),
    ));
    let weather = Arc::new(crate::tools::builtin::weather::GetWeather::new(
        config.weather.clone(),
    ));
    tools_builder.register(weather.clone());
    tools_builder.set_context_source(crate::tools::commands::ContextSource {
        catalog: catalog_store.clone(),
        domotics: domotics_slot.clone(),
    });
    let tools_registry: Arc<crate::tools::ToolRegistry> = Arc::new(tools_builder);
    // Surface the active tool set at boot so it's obvious from logs which
    // capabilities are wired. Updated every time a tool is registered.
    tracing::info!(
        "Tool registry: {} tool(s) registered: [{}]",
        tools_registry.len(),
        tools_registry.names().join(", ")
    );

    // User-editable feature toggles, persisted under `data/`.
    let app_state = Arc::new(AppState::with_parts(
        tools_registry,
        settings_store.clone(),
        catalog_store,
        domotics_slot,
    ));
    if app_state.weather.set(weather).is_err() {
        tracing::warn!("weather handle was already set");
    }

    // ── STT engine ──────────────────────────────────────────────────────
    let stt: Arc<dyn stt::SpeechToTextEngine> = {
        #[cfg(feature = "whisper")]
        {
            let model_path = std::env::var("WHISPER_MODEL")
                .unwrap_or_else(|_| paths::WHISPER_MODEL.to_string());
            tracing::info!("Loading Whisper model: {}", model_path);
            Arc::new(stt::whisper::WhisperStt::new(&model_path)?)
        }
        #[cfg(not(feature = "whisper"))]
        {
            tracing::warn!("Whisper not compiled — using noop STT");
            Arc::new(stt::NoopSttEngine)
        }
    };

    if app_state.stt.set(stt.clone()).is_err() {
        tracing::warn!("STT handle was already set");
    }

    // ── LLM engine ──────────────────────────────────────────────────────
    //
    // Engine selection at runtime via `LLM_ENGINE` env var. Build-time
    // feature gates decide which engines are even compiled in:
    //
    //   `--features llama`       → LlamaCppEngine available
    //   `--features hailo-llm`  → HailoLlmEngine available
    //   `--features llama,hailo-llm` → both, selectable at boot
    //
    //   LLM_ENGINE=hailo  → HailoLlmEngine (requires hailo-llm feature)
    //   LLM_ENGINE=cpu    → LlamaCppEngine (requires llama feature)
    //   unset / other     → LlamaCppEngine (CPU default)
    //
    // This indirection keeps the CPU path as the default in every
    // shipped binary: the hailo path is opt-in on both axes.
    let llm: Arc<std::sync::Mutex<dyn llm::LlmEngine>> = {
        let engine_choice = std::env::var("LLM_ENGINE").unwrap_or_else(|_| "cpu".to_string());

        // Build every "engine candidate" at compile time, pick at
        // runtime. Each branch is a separate typed expression so the
        // concrete `LlmEngine` type is visible to the compiler inside
        // its `#[cfg]` block.
        #[allow(clippy::collapsible_if)]
        if engine_choice == "hailo" {
            #[cfg(feature = "hailo-llm")]
            {
                let hef_path = std::env::var("HAILO_LLM_HEF")
                    .unwrap_or_else(|_| paths::HAILO_LLM_HEF.to_string());
                tracing::info!("Loading Hailo LLM: {}", hef_path);
                Arc::new(std::sync::Mutex::new(llm::hailo::HailoLlmEngine::new(
                    &hef_path,
                    config.llm.system_prompt.clone(),
                )?))
            }
            #[cfg(not(feature = "hailo-llm"))]
            {
                tracing::error!(
                    "LLM_ENGINE=hailo requested but binary was built \
                     without `--features hailo-llm`; falling back to noop"
                );
                Arc::new(std::sync::Mutex::new(llm::NoopLlmEngine))
            }
        } else {
            #[cfg(feature = "llama")]
            {
                let model_path = std::env::var("LLM_MODEL")
                    .unwrap_or_else(|_| config.llm.model_path.to_string_lossy().into_owned());
                tracing::info!("Loading CPU LLM ({}): {}", engine_choice, model_path);
                Arc::new(std::sync::Mutex::new(llm::llama_cpp::LlamaCppEngine::new(
                    &model_path,
                    config.llm.system_prompt.clone(),
                    config.llm.context_size,
                )?))
            }
            #[cfg(not(feature = "llama"))]
            {
                tracing::warn!("llama.cpp not compiled — using noop LLM");
                Arc::new(std::sync::Mutex::new(llm::NoopLlmEngine))
            }
        }
    };

    // Warm the engine up in the background so the first chat after a
    // restart is not slowed by model loading. A chat that arrives meanwhile
    // waits on the engine mutex, which is no slower than loading it itself.
    {
        let engine = llm.clone();
        tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            let result = match engine.lock() {
                Ok(mut eng) => eng.warm_up(),
                Err(_) => Err(llm::LlmError::InferenceFailed("LLM mutex poisoned".into())),
            };
            match result {
                Ok(()) => tracing::info!("LLM warmed up in {:?}", started.elapsed()),
                Err(error) => {
                    tracing::warn!(%error, "LLM warm-up failed; first chat will be slower")
                }
            }
        });
    }

    // Share LLM with web UI chat
    let conv = llm::ConversationManager::new(config.llm.system_prompt.clone());
    *app_state.llm.write().await = Some(state::LlmHandle {
        engine: llm.clone(),
        conv: std::sync::Mutex::new(conv),
    });

    // ── TTS client ──────────────────────────────────────────────────────
    // One client, cloned: clones share the phrase cache and its index.
    let tts = tts::TtsClient::new(config.tts.clone());
    *app_state.tts.write().await = Some(tts.clone());
    // Fill the phrase cache with predictable replies while BMO is idle.
    let _prewarm = tts::prewarm::spawn(app_state.clone());

    // ── Domotics: Zigbee2MQTT, Matter and eWeLink ─────────────────────
    let _domotics = build_domotics(&config.mqtt, &config.matter).await;
    if let Some(ref d) = _domotics {
        *app_state.domotics.write().await = Some(std::sync::Arc::new(d.clone()));
    }
    // Routines that run by themselves (time of day, device changes).
    routines::spawn_pi_voice(
        app_state.clone(),
        config
            .audio
            .output_device
            .clone()
            .unwrap_or_else(|| "hdmi_stereo".to_string()),
        pi_voice_queue,
    );
    routines::spawn(app_state.clone(), pi_voice);
    let server = server::AppServer::new(config.server.clone(), app_state.clone());
    let telegram = telegram::TelegramBot::new(app_state.clone());

    #[cfg(feature = "hailo-vision")]
    let (vision_task, cat_alert_task) = if config.vision.enabled {
        let (alert_tx, alert_rx) = tokio::sync::mpsc::channel(8);
        let cameras = app_state.cameras.clone();
        app_state
            .vision_available
            .store(true, std::sync::atomic::Ordering::Relaxed);
        // One detector per camera, each on its own blocking thread with its
        // own event catalogue; they share the alert channel. The main
        // camera's task owns `vision_available`.
        let main_input = vision::runtime::VisionInput::main(&cameras.main, cameras.several());
        let mut inputs = vec![(cameras.main.id.clone(), main_input)];
        for camera in cameras.extra.iter().filter(|camera| camera.vision) {
            tracing::info!(
                camera = camera.name,
                udp_port = camera.udp_port,
                "cat detection also runs on this camera"
            );
            inputs.push((camera.id.clone(), vision::runtime::VisionInput::relay(camera)));
        }
        let mut vision_tasks = Vec::new();
        for (id, input) in inputs {
            let vision_config = config.vision.clone();
            let Some(frame_tx) = app_state.frame_tx(&id).cloned() else {
                continue;
            };
            let vision_settings = settings_store.subscribe();
            let alert_tx = alert_tx.clone();
            let vision_state = app_state.clone();
            vision_tasks.push(tokio::task::spawn_blocking(move || {
                if let Err(error) =
                    vision::runtime::run(vision_config, input, frame_tx, alert_tx, vision_settings)
                {
                    tracing::error!(camera = id, %error, "vision runtime stopped");
                }
                if id == crate::cameras::MAIN_ID {
                    vision_state
                        .vision_available
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
            }));
        }
        drop(alert_tx);
        let vision_task = tokio::spawn(async move {
            for task in vision_tasks {
                if let Err(error) = task.await {
                    tracing::warn!(%error, "vision task panicked");
                }
            }
        });
        let telegram_token = config.telegram.bot_token.clone();
        let alert_settings = settings_store.subscribe();
        let cat_embedder = app_state.cat_embedder.clone();
        // Every cat alert also reaches the face on the Pi's screen.
        let (telegram_alert_tx, telegram_alert_rx) = tokio::sync::mpsc::channel(8);
        let face_state = app_state.clone();
        tokio::spawn(async move {
            let mut alert_rx = alert_rx;
            while let Some(alert) = alert_rx.recv().await {
                face_state.show_cat(alert.jpeg.clone()).await;
                if let Err(error) = telegram_alert_tx.try_send(alert) {
                    tracing::warn!(%error, "cat alert not forwarded to Telegram");
                }
            }
        });
        let cat_alert_task = tokio::spawn(async move {
            telegram::alerts::run_cat_alert_notifier(
                telegram_token,
                telegram_alert_rx,
                alert_settings,
                cat_embedder,
            )
            .await;
        });
        (Some(vision_task), Some(cat_alert_task))
    } else {
        tracing::info!("Vision runtime disabled in configuration");
        (None, None)
    };

    #[cfg(not(feature = "hailo-vision"))]
    if config.vision.enabled {
        tracing::warn!("Vision is enabled but the binary lacks the hailo-vision feature");
    }

    // ── Orchestrator (main loop) ───────────────────────────────────────
    let orchestrator =
        orchestrator::Orchestrator::new(config.clone(), app_state.clone(), stt, llm, tts);

    tracing::info!("All modules initialized. Starting orchestrator + server + telegram.");

    // Run orchestrator in background (may fail without mic, that's fine)
    let orchestrator_task = tokio::spawn(async move {
        if let Err(e) = orchestrator.run().await {
            tracing::error!("Orchestrator error: {e}");
        }
    });

    // Health watchdog: Telegram messages when a part of BMO stops working.
    let health_task = tokio::spawn(health::run(
        app_state.clone(),
        std::env::var("BMO_TELEGRAM_TOKEN").ok(),
    ));

    // Litter-box habits: hourly check, Telegram message on sharp changes.
    let litter_task = tokio::spawn(litter::run(
        app_state.clone(),
        std::env::var("BMO_TELEGRAM_TOKEN").ok(),
    ));

    // Person detections that show nobody: proposed as «BMO cree: nada».
    let people_task = tokio::spawn(people::run(app_state.clone()));

    // Run telegram bot in background
    let telegram_task = tokio::spawn(async move {
        if let Err(e) = telegram.run().await {
            tracing::error!("Telegram bot error: {e}");
        }
    });

    // Server blocks the main thread
    server.run().await?;

    // Cleanup on server exit
    orchestrator_task.abort();
    health_task.abort();
    litter_task.abort();
    people_task.abort();
    telegram_task.abort();
    #[cfg(feature = "hailo-vision")]
    {
        if let Some(task) = vision_task {
            task.abort();
        }
        if let Some(task) = cat_alert_task {
            task.abort();
        }
    }

    Ok(())
}

/// Build the domotics layer from the configured MQTT broker, the optional
/// Matter server and the optional eWeLink credentials in env vars.
async fn build_domotics(
    mqtt_config: &crate::config::MqttConfig,
    matter_config: &crate::config::MatterConfig,
) -> Option<domotics::Domotics> {
    // ── Zigbee2MQTT (local) ────────────────────────────────────────
    let mut zigbee =
        domotics::ZigbeeClient::new(&mqtt_config.host, mqtt_config.port, &mqtt_config.client_id);
    let zigbee_connected = zigbee
        .connect()
        .await
        .map_err(|e| tracing::warn!("zigbee2mqtt: {e}"))
        .is_ok();
    if zigbee_connected {
        tracing::info!(
            "zigbee2mqtt: connected to {}:{}",
            mqtt_config.host,
            mqtt_config.port
        );
    }
    let zigbee = Arc::new(zigbee);

    // ── eWeLink (cloud) ───────────────────────────────────────────
    let ewelink = if let (Some(email), Some(pass)) = (
        std::env::var("EWELINK_EMAIL").ok(),
        std::env::var("EWELINK_PASSWORD").ok(),
    ) {
        let region = std::env::var("EWELINK_REGION").unwrap_or_else(|_| "eu".into());
        tracing::info!("Initializing eWeLink client for {email}");
        let mut client = domotics::EwelinkClient::new(email, pass, region);
        if let Err(e) = client.login().await {
            tracing::warn!("eWeLink login failed: {e}");
            None
        } else {
            if let Ok(devices) = client.list_devices().await {
                tracing::info!("eWeLink: {} devices found", devices.len());
                for d in &devices {
                    tracing::info!(
                        "  • {} ({})",
                        d.name,
                        d.product_model.as_deref().unwrap_or("?"),
                    );
                }
            }
            Some(Arc::new(client))
        }
    } else {
        None
    };

    // ── Matter (local, python-matter-server) ──────────────────────
    // Connects (and reconnects) in the background; devices appear once
    // the server answers.
    let matter = matter_config.url().map(|url| {
        tracing::info!(%url, "Matter: connecting to the controller");
        domotics::MatterClient::start(url)
    });

    // ── Sony BRAVIA TV (local IP control) ─────────────────────────
    let tv = domotics::BraviaConfig::from_env().and_then(|config| {
        tracing::info!(host = %config.host, name = %config.name, "TV: BRAVIA control on");
        domotics::BraviaClient::start(config)
            .map_err(|e| tracing::warn!("TV: could not start the client: {e:#}"))
            .ok()
    });

    // Devices are discovered from MQTT messages after connecting, so the
    // list is still empty here: keep Zigbee whenever the broker answered.
    domotics::Domotics::new(
        zigbee_connected.then(|| (*zigbee).clone()),
        matter,
        ewelink.map(|a| (*a).clone()),
        tv,
    )
}
