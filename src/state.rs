use crate::domotics::Domotics;
use crate::llm::{ConversationManager, LlmEngine};
use crate::tools::ToolRegistry;
use crate::tts::TtsClient;
use std::sync::{Arc, Mutex};
use tokio::sync::{RwLock, broadcast, watch};

pub struct AppState {
    pub bmo_state: RwLock<BmoState>,
    pub state_tx: broadcast::Sender<BmoState>,
    pub conversation: RwLock<Vec<ChatMessage>>,
    /// Latest JPEG camera frame for local/Tailscale viewers.
    pub camera_frame_tx: watch::Sender<Option<Arc<[u8]>>>,

    /// Optional LLM engine + conversation manager for chat via Web UI.
    pub llm: RwLock<Option<LlmHandle>>,

    /// Optional TTS client for audio output.
    pub tts: RwLock<Option<TtsClient>>,

    /// Optional domotics layer (zigbee2mqtt + ewelink).
    pub domotics: RwLock<Option<Arc<Domotics>>>,

    /// Tool registry shared across integrations (Telegram bot,
    /// orchestrator, web UI). Read-only access at runtime; tools get
    /// registered in `main.rs` at startup before any user-facing code
    /// runs. Stored as `Arc` (not `RwLock`) because registration is
    /// a startup-time event, not a per-message one.
    pub tools: Arc<ToolRegistry>,

    /// Serializes browser walkie-talkie playback on the HDMI output.
    pub(crate) walkie_talkie_lock: tokio::sync::Mutex<()>,
}

pub struct LlmHandle {
    pub engine: Arc<Mutex<dyn LlmEngine>>,
    pub conv: Mutex<ConversationManager>,
}

impl AppState {
    pub fn new() -> Self {
        Self::with_tools(Arc::new(ToolRegistry::new()))
    }

    /// Construct with a pre-built tool registry. Tools are typically
    /// registered in `main.rs` before this is called; the default
    /// `new()` uses an empty registry (chat path is unchanged until
    /// tools are added).
    pub fn with_tools(tools: Arc<ToolRegistry>) -> Self {
        let (state_tx, _) = broadcast::channel(32);
        let (camera_frame_tx, _) = watch::channel(None);
        Self {
            bmo_state: RwLock::new(BmoState::Idle),
            state_tx,
            conversation: RwLock::new(Vec::new()),
            camera_frame_tx,
            llm: RwLock::new(None),
            tts: RwLock::new(None),
            domotics: RwLock::new(None),
            tools,
            walkie_talkie_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub async fn set_state(&self, state: BmoState) {
        *self.bmo_state.write().await = state;
        let _ = self.state_tx.send(state);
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
    System,
}
