use crate::llm::{ConversationManager, LlmEngine};
use crate::settings::SettingsStore;
use crate::tools::ToolRegistry;
use crate::tools::commands::{CatalogStore, DomoticsSlot};
use crate::tts::TtsClient;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tokio::sync::{RwLock, broadcast, watch};

pub struct AppState {
    pub bmo_state: RwLock<BmoState>,
    pub state_tx: broadcast::Sender<BmoState>,
    /// Serialized face events (e.g. the `speak` lip-sync timeline) for every
    /// connected web face, whichever client triggered the speech.
    pub face_tx: broadcast::Sender<Arc<str>>,
    /// Latest JPEG camera frame for local/Tailscale viewers.
    pub camera_frame_tx: watch::Sender<Option<Arc<[u8]>>>,
    /// Latest JPEG frame of each extra camera, by camera id
    /// (`/api/cameras/<id>/camera.mjpeg`).
    pub extra_frame_tx: std::collections::HashMap<String, watch::Sender<Option<Arc<[u8]>>>>,
    /// The cameras configured for this process (`BMO_CAMERA<N>_*`).
    pub cameras: Arc<crate::cameras::Cameras>,

    /// Optional LLM engine + conversation manager for chat via Web UI.
    pub llm: RwLock<Option<LlmHandle>>,

    /// Optional TTS client for audio output.
    pub tts: RwLock<Option<TtsClient>>,

    /// Optional domotics layer (zigbee2mqtt + ewelink). Shared with the
    /// command tools, which are built before MQTT connects.
    pub domotics: DomoticsSlot,

    /// Rooms, devices and routines for commands (web `/rutinas`).
    pub catalog: Arc<CatalogStore>,

    /// Tool registry shared across integrations (Telegram bot,
    /// orchestrator, web UI). Read-only access at runtime; tools get
    /// registered in `main.rs` at startup before any user-facing code
    /// runs. Stored as `Arc` (not `RwLock`) because registration is
    /// a startup-time event, not a per-message one.
    pub tools: Arc<ToolRegistry>,

    /// Serializes every playback on the HDMI output (BMO's replies and the
    /// browser walkie-talkie) so two sounds never overlap.
    pub(crate) speaker_lock: tokio::sync::Mutex<()>,

    /// User-editable feature toggles (web `/ajustes`, Telegram `/ajustes`).
    pub settings: Arc<SettingsStore>,

    /// Whether the vision runtime was started (compiled with `hailo-vision`
    /// and enabled in `config.toml`). Shown in the settings UI so a toggle
    /// that cannot take effect is not presented as working.
    pub vision_available: AtomicBool,

    /// The cat identifier's embedding worker, shared by the alerts and the
    /// web's «Gatos» page (one process, started on first use).
    pub cat_embedder: Arc<crate::cat_id::embedder::Embedder>,

    /// "Listen now" requests for the local voice loop (touching the face on
    /// the Pi's screen), as if BMO had heard «Bimo».
    pub listen: ListenTrigger,

    /// The weather tool, also used for the clock on the Pi's face
    /// (`/api/weather`). Set once at startup by `main.rs`.
    pub weather: std::sync::OnceLock<Arc<crate::tools::builtin::weather::GetWeather>>,
    /// Snapshot of the last cat alert, for the face (`/api/cat-photo`).
    pub last_cat_photo: RwLock<Option<Arc<[u8]>>>,
    /// The speech-to-text engine the voice loop uses, shared with the web
    /// chat's microphone (`/api/transcribe`). Set once at startup by `main.rs`.
    pub stt: std::sync::OnceLock<Arc<dyn crate::stt::SpeechToTextEngine>>,
}

/// Lets a client ask the local voice loop to start listening right away.
///
/// The audio pipeline runs on an OS thread (cpal is synchronous), so this
/// is a `std::sync::mpsc` channel; the orchestrator takes the receiving
/// end once, when it starts the pipeline.
pub struct ListenTrigger {
    tx: std::sync::mpsc::Sender<()>,
    rx: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    taken: AtomicBool,
}

impl ListenTrigger {
    /// A trigger whose receiver has not been taken yet.
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            tx,
            rx: Mutex::new(Some(rx)),
            taken: AtomicBool::new(false),
        }
    }

    /// Ask the pipeline to listen. False when no pipeline is running
    /// (never started, or its thread ended), so the caller can say so.
    pub fn request(&self) -> bool {
        self.taken.load(std::sync::atomic::Ordering::Acquire) && self.tx.send(()).is_ok()
    }

    /// Hand the receiving end to the audio pipeline (only the first call
    /// gets it).
    pub fn take_receiver(&self) -> Option<std::sync::mpsc::Receiver<()>> {
        let receiver = match self.rx.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => {
                tracing::warn!("listen trigger lock poisoned; taking the receiver anyway");
                poisoned.into_inner().take()
            }
        };
        if receiver.is_some() {
            self.taken.store(true, std::sync::atomic::Ordering::Release);
        }
        receiver
    }
}

impl Default for ListenTrigger {
    fn default() -> Self {
        Self::new()
    }
}

pub struct LlmHandle {
    pub engine: Arc<Mutex<dyn LlmEngine>>,
    pub conv: Mutex<ConversationManager>,
}

impl AppState {
    pub fn new() -> Self {
        Self::with_tools(
            Arc::new(ToolRegistry::new()),
            Arc::new(SettingsStore::load_default()),
        )
    }

    /// Construct with a pre-built tool registry and settings store. Tools
    /// are typically registered in `main.rs` before this is called; the
    /// default `new()` uses an empty registry (chat path is unchanged until
    /// tools are added) and the default settings file.
    pub fn with_tools(tools: Arc<ToolRegistry>, settings: Arc<SettingsStore>) -> Self {
        Self::with_parts(
            tools,
            settings,
            Arc::new(CatalogStore::load_default()),
            Arc::new(RwLock::new(None)),
        )
    }

    /// Construct with every shared piece built by `main.rs`: the tool
    /// registry, settings, command catalogue and the domotics slot the
    /// command tools also hold.
    pub fn with_parts(
        tools: Arc<ToolRegistry>,
        settings: Arc<SettingsStore>,
        catalog: Arc<CatalogStore>,
        domotics: DomoticsSlot,
    ) -> Self {
        let (state_tx, _) = broadcast::channel(32);
        let (face_tx, _) = broadcast::channel(16);
        let (camera_frame_tx, _) = watch::channel(None);
        let cameras = Arc::new(crate::cameras::Cameras::from_env());
        let extra_frame_tx = cameras
            .extra
            .iter()
            .map(|camera| (camera.id.clone(), watch::channel(None).0))
            .collect();
        Self {
            bmo_state: RwLock::new(BmoState::Idle),
            state_tx,
            face_tx,
            camera_frame_tx,
            extra_frame_tx,
            cameras,
            llm: RwLock::new(None),
            tts: RwLock::new(None),
            domotics,
            catalog,
            tools,
            speaker_lock: tokio::sync::Mutex::new(()),
            settings,
            vision_available: AtomicBool::new(false),
            cat_embedder: Arc::new(crate::cat_id::embedder::Embedder::from_env()),
            listen: ListenTrigger::new(),
            weather: std::sync::OnceLock::new(),
            last_cat_photo: RwLock::new(None),
            stt: std::sync::OnceLock::new(),
        }
    }

    pub async fn set_state(&self, state: BmoState) {
        *self.bmo_state.write().await = state;
        // No subscribers just means no web face is open right now.
        let _ = self.state_tx.send(state);
    }

    /// A cat alert: keep its photo for `/api/cat-photo` and tell the face,
    /// unless cat alerts are switched off.
    pub async fn show_cat(&self, jpeg: Arc<[u8]>) {
        *self.last_cat_photo.write().await = Some(jpeg);
        if self.settings.current().cat_alerts {
            self.publish_face_event(r#"{"type":"cat"}"#.to_string());
        }
    }

    /// The frame channel of camera `id`, if that camera exists.
    pub fn frame_tx(&self, id: &str) -> Option<&watch::Sender<Option<Arc<[u8]>>>> {
        if id == crate::cameras::MAIN_ID {
            Some(&self.camera_frame_tx)
        } else {
            self.extra_frame_tx.get(id)
        }
    }

    /// Broadcast a serialized face event to every connected web face.
    pub fn publish_face_event(&self, event: String) {
        if self.face_tx.send(Arc::from(event)).is_err() {
            tracing::debug!("face event dropped: no web face connected");
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BmoState {
    Idle,
    Listening,
    Thinking,
    Speaking,
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
}

#[cfg(test)]
mod tests {
    use super::ListenTrigger;

    #[test]
    fn listen_requests_need_a_running_pipeline() {
        let trigger = ListenTrigger::new();
        assert!(!trigger.request(), "nobody is listening yet");
        let receiver = trigger.take_receiver();
        assert!(receiver.is_some());
        assert!(
            trigger.take_receiver().is_none(),
            "only one pipeline gets it"
        );
        assert!(trigger.request());
        assert!(receiver.as_ref().is_some_and(|rx| rx.try_recv().is_ok()));
        drop(receiver);
        assert!(!trigger.request(), "the pipeline thread is gone");
    }
}
