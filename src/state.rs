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

    /// Optional LLM engine + conversation manager for chat via Web UI.
    pub llm: RwLock<Option<LlmHandle>>,

    /// Optional TTS client for audio output.
    pub tts: RwLock<Option<TtsClient>>,

    /// Optional domotics layer (zigbee2mqtt + ewelink). Shared with the
    /// command tools, which are built before MQTT connects.
    pub domotics: DomoticsSlot,

    /// Device aliases, rooms and scenes for commands (web `/comandos`).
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
        Self {
            bmo_state: RwLock::new(BmoState::Idle),
            state_tx,
            face_tx,
            camera_frame_tx,
            llm: RwLock::new(None),
            tts: RwLock::new(None),
            domotics,
            catalog,
            tools,
            speaker_lock: tokio::sync::Mutex::new(()),
            settings,
            vision_available: AtomicBool::new(false),
        }
    }

    pub async fn set_state(&self, state: BmoState) {
        *self.bmo_state.write().await = state;
        // No subscribers just means no web face is open right now.
        let _ = self.state_tx.send(state);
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
