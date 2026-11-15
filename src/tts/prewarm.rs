//! Fill the phrase cache ([`super::cache`]) with replies BMO can predict.
//!
//! The deterministic paths say a small set of fixed texts: the greetings,
//! the replies the user wrote for routines (device orders themselves are
//! silent) and the openers of failure replies ("¡Mecachis!", "No he hecho
//! nada.", each spoken as its own sentence). [`phrases`] lists them from the catalogue; [`spawn`]
//! synthesizes the ones not yet cached, one at a time and only while BMO
//! is idle, at startup and again whenever the catalogue changes.
//!
//! Anything else BMO says is cached the first time it is said, so the list
//! only has to cover what should already be instant the *first* time.
//! After a voice change (a new voice id) the cache starts empty and this
//! regenerates the list in the new voice.

use std::sync::Arc;
use std::time::Duration;

use crate::state::{AppState, BmoState};
use crate::tools::commands::{Catalog, as_sentence, oops};
use crate::tools::intents::GREETING_REPLIES;

/// Wait after startup, so the LLM warm-up and the first real requests go
/// first.
const STARTUP_DELAY: Duration = Duration::from_secs(60);
/// Pause between two pre-warm syntheses, leaving the sidecar free.
const PAUSE: Duration = Duration::from_millis(400);
/// Wait after a catalogue change, so a burst of edits pre-warms once.
const DEBOUNCE: Duration = Duration::from_secs(10);
/// How often BMO's state is checked while waiting for it to be idle.
const IDLE_POLL: Duration = Duration::from_secs(1);
/// Most phrases one run synthesizes.
const MAX_PHRASES: usize = 600;

/// Every predictable reply for `catalog`, in the exact form it is spoken,
/// without duplicates (compared like the cache key: case-insensitively).
pub fn phrases(catalog: &Catalog) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |text: String| {
        let text = as_sentence(&text);
        let key = text.to_lowercase();
        if !text.is_empty() && !out.iter().any(|p| p.to_lowercase() == key) {
            out.push(text);
        }
    };

    for reply in GREETING_REPLIES {
        push((*reply).to_string());
    }
    for word in oops::all_exclaimed() {
        push(word);
    }
    push("No he hecho nada.".to_string());
    for scene in &catalog.scenes {
        if let Some(reply) = &scene.reply {
            push(reply.clone());
        }
    }
    out
}

/// Start the background pre-warm task (see the module docs).
pub fn spawn(state: Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        let mut changes = state.catalog.subscribe();
        loop {
            let list = phrases(&changes.borrow_and_update().clone());
            warm(&state, &list).await;
            if changes.changed().await.is_err() {
                break;
            }
            tokio::time::sleep(DEBOUNCE).await;
        }
    })
}

/// Synthesize every phrase of `list` that is not cached yet.
async fn warm(state: &AppState, list: &[String]) {
    let Some(tts) = state.tts.read().await.clone() else {
        return;
    };
    let started = std::time::Instant::now();
    let mut made = 0usize;
    for phrase in list.iter().take(MAX_PHRASES) {
        if tts.is_cached(phrase).await {
            continue;
        }
        wait_until_idle(state).await;
        match tts.synthesize(phrase).await {
            Ok(_) => made += 1,
            Err(error) => {
                // The sidecar is down or busy; the next run (or real use)
                // fills the rest.
                tracing::warn!("TTS pre-warm stopped: {error:#}");
                break;
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
    let (cached, bytes) = tts.cache_stats().unwrap_or_default();
    tracing::info!(
        phrases = list.len(),
        made,
        cached,
        bytes,
        elapsed = ?started.elapsed(),
        "TTS cache pre-warmed"
    );
}

async fn wait_until_idle(state: &AppState) {
    while *state.bmo_state.read().await != BmoState::Idle {
        tokio::time::sleep(IDLE_POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::commands::catalog::Scene;

    #[test]
    fn phrases_are_greetings_and_routine_replies() {
        let catalog = Catalog {
            scenes: vec![
                Scene {
                    name: "dormir".into(),
                    reply: Some("¡buenas noches!".into()),
                    ..Scene::default()
                },
                Scene {
                    name: "modo cine".into(),
                    ..Scene::default()
                },
                Scene {
                    name: "otra".into(),
                    reply: Some("¡Buenas noches!".into()),
                    ..Scene::default()
                },
            ],
            ..Catalog::default()
        };
        let list = phrases(&catalog);
        assert_eq!(
            list.len(),
            GREETING_REPLIES.len() + oops::INTERJECTIONS.len() + 2,
            "{list:?}"
        );
        assert_eq!(list.last().map(String::as_str), Some("¡buenas noches!"));
    }
}
