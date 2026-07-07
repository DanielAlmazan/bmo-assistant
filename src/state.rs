use crate::domotics::Domotics;
use crate::llm::{ConversationManager, LlmEngine};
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
}

pub struct LlmHandle {
    pub engine: Arc<Mutex<dyn LlmEngine>>,
    pub conv: Mutex<ConversationManager>,
}

impl AppState {
    pub fn new() -> Self {
        let (state_tx, _) = broadcast::channel(32);
        Self {
            bmo_state: RwLock::new(BmoState::Idle),
            state_tx,
            conversation: RwLock::new(Vec::new()),
            llm: RwLock::new(None),
            tts: RwLock::new(None),
            domotics: RwLock::new(None),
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
