use crate::domotics::Domotics;
use crate::llm::{ConversationManager, LlmEngine};
use crate::tools::ToolRegistry;
use crate::tts::TtsClient;
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, RwLock};

pub struct AppState {
    pub bmo_state: RwLock<BmoState>,
    pub state_tx: broadcast::Sender<BmoState>,
    pub conversation: RwLock<Vec<ChatMessage>>,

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
        Self {
            bmo_state: RwLock::new(BmoState::Idle),
            state_tx,
            conversation: RwLock::new(Vec::new()),
            llm: RwLock::new(None),
            tts: RwLock::new(None),
            domotics: RwLock::new(None),
            tools,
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
