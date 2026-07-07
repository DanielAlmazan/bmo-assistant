//! Axum HTTP + WebSocket server.

use crate::config::ServerConfig;
use crate::state::{AppState, BmoState};
use axum::{
    Router,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::IntoResponse,
    routing::get,
};
use futures::{SinkExt, StreamExt};
use std::sync::Arc;
use tokio::sync::broadcast;
use tower_http::services::ServeDir;

pub struct AppServer {
    config: ServerConfig,
    app_state: Arc<AppState>,
}

impl AppServer {
    pub fn new(config: ServerConfig, app_state: Arc<AppState>) -> Self {
        Self { config, app_state }
    }

    pub fn router(&self) -> Router {
        let state = self.app_state.clone();
        Router::new()
            .route("/api/state", get(get_state))
            .route("/ws", get(ws_handler))
            .with_state(state)
            .fallback_service(ServeDir::new(&self.config.web_dir))
    }

    pub async fn run(self) -> anyhow::Result<()> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        tracing::info!("Server listening on {addr}");
        axum::serve(listener, self.router()).await?;
        Ok(())
    }
}

async fn get_state(State(s): State<Arc<AppState>>) -> impl IntoResponse {
    let current = *s.bmo_state.read().await;
    format!("{current:?}")
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: Arc<AppState>) {
    let (mut sender, mut receiver) = socket.split();

    let mut rx = state.state_tx.subscribe();

    // Send current state
    let current = *state.bmo_state.read().await;
    let msg = serde_json::json!({"type": "state", "state": format!("{current:?}")}).to_string();
    let _ = sender.send(Message::Text(msg.into())).await;

    // Channel for chat responses from the receive task
    let (tx_out, mut rx_out) = tokio::sync::mpsc::channel::<String>(32);
    let tx_out2 = tx_out.clone();

    // Forward state changes and chat responses to WebSocket
    let mut send_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                Ok(new_state) = rx.recv() => {
                    let msg = serde_json::json!({"type": "state", "state": format!("{new_state:?}")}).to_string();
                    if sender.send(Message::Text(msg.into())).await.is_err() {
                        break;
                    }
                }
                Some(text) = rx_out.recv() => {
                    if sender.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Handle incoming chat messages
    let state2 = state.clone();
    let recv_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = receiver.next().await {
            if let Message::Text(text) = msg {
                if let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) {
                    if data.get("action").and_then(|v| v.as_str()) == Some("chat") {
                        if let Some(user_msg) = data.get("message").and_then(|v| v.as_str()) {
                            // Update state to Thinking
                            state2.set_state(BmoState::Thinking).await;
                            
                            let response = if let Some(handle) = state2.llm.read().await.as_ref() {
                                let conv_history = handle.conv.lock().unwrap().history().to_vec();
                                let mut engine = handle.engine.lock().unwrap();
                                match engine.chat(user_msg, &conv_history) {
                                    Ok(r) => {
                                        handle.conv.lock().unwrap().add_user_message(user_msg.to_string());
                                        handle.conv.lock().unwrap().add_assistant_message(r.clone());
                                        
                                        // Play TTS audio in background
                                        let tts_response = r.clone();
                                        let state_for_tts = state2.clone();
                                        tokio::spawn(async move {
                                            if let Some(tts) = state_for_tts.tts.read().await.as_ref() {
                                                if let Ok(wav) = tts.synthesize(&tts_response).await {
                                                    let tmp = std::env::temp_dir().join("bmo_chat.wav");
                                                    let _ = std::fs::write(&tmp, &wav);
                                                    let _ = std::process::Command::new("aplay")
                                                        .arg(tmp.to_string_lossy().as_ref())
                                                        .stdout(std::process::Stdio::null())
                                                        .stderr(std::process::Stdio::null())
                                                        .status();
                                                }
                                            }
                                        });
                                        
                                        r
                                    }
                                    Err(e) => format!("Error: {e}"),
                                }
                            } else {
                                "LLM no disponible".to_string()
                            };
                            
                            // Update state to Speaking
                            state2.set_state(BmoState::Speaking).await;
                            
                            let resp = serde_json::json!({"type": "chat", "message": response}).to_string();
                            let _ = tx_out2.send(resp).await;
                            
                            // Return to Idle after a moment
                            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                            state2.set_state(BmoState::Idle).await;
                        }
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => {},
        _ = recv_task => {},
    }
}
