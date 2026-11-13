//! Fill the phrase cache ([`super::cache`]) with replies BMO can predict.
//!
//! The deterministic paths answer with a small set of texts built from
//! templates: the greetings, a routine's reply, and "He encendido / He
//! apagado" plus the name of a room or device. [`phrases`] expands those
//! templates against the catalogue; [`spawn`] synthesizes the ones not yet
//! cached, one at a time and only while BMO is idle, at startup and again
//! whenever the catalogue changes.
//!
//! Anything else BMO says is cached the first time it is said, so the list
//! only has to cover what should already be instant the *first* time.
//! After a voice change (a new voice id) the cache starts empty and this
//! regenerates the list in the new voice.

use std::sync::Arc;
use std::time::Duration;

use crate::state::{AppState, BmoState};
use crate::tools::commands::{Catalog, DeviceKind, as_sentence};
use crate::tools::intents::{GREETING_REPLIES, normalize};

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
    for scene in &catalog.scenes {
        match &scene.reply {
            Some(reply) => push(reply.clone()),
            None => push(format!("He activado «{}».", scene.name)),
        }
        // "activa el modo noche" → "He activado el modo noche."
        for name in std::iter::once(&scene.name).chain(&scene.aliases) {
            push(format!("He activado el {name}."));
            push(format!("He activado la {name}."));
        }
    }

    // What "enciende el despacho" / "apaga la entrada" confirm with. The
    // user's own article is kept in the reply, so both are warmed.
    let mut names: Vec<String> = Vec::new();
    for room in &catalog.rooms {
        names.push(room.name.clone());
        names.extend(room.aliases.iter().cloned());
    }
    for device in &catalog.devices {
        names.push(device.name.clone());
        names.extend(device.aliases.iter().cloned());
        // "enchufe monitor" also answers to "el monitor".
        let stripped: Vec<&str> = device.name.split_whitespace().filter(|w| DeviceKind::from_word(&normalize(w)).is_none()).collect();
        if !stripped.is_empty() && stripped.len() < device.name.split_whitespace().count() {
            names.push(stripped.join(" "));
        }
    }
    for verb in ["He encendido", "He apagado"] {
        for whole in ["las luces", "todas las luces", "todo", "los enchufes"] {
            push(format!("{verb} {whole}."));
        }
        for name in &names {
            push(format!("{verb} el {name}."));
            push(format!("{verb} la {name}."));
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
    let Some(tts) = state.tts.read().await.clone() else { return };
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
    use crate::tools::commands::catalog::{DeviceEntry, Room, Scene};

    #[test]
    fn phrases_cover_greetings_routines_rooms_and_devices() {
        let catalog = Catalog {
            rooms: vec![Room { name: "despacho".into(), aliases: vec!["estudio".into()] }],
            devices: vec![DeviceEntry {
                name: "enchufe monitor".into(),
                aliases: vec!["pantalla".into()],
                room: Some("despacho".into()),
                kind: Some(DeviceKind::Plug),
                ..DeviceEntry::default()
            }],
            scenes: vec![
                Scene { name: "dormir".into(), reply: Some("¡Buenas noches!".into()), ..Scene::default() },
                Scene { name: "modo cine".into(), ..Scene::default() },
            ],
        };
        let list = phrases(&catalog);
        for expected in [
            GREETING_REPLIES[0],
            "¡Buenas noches!",
            "He activado «modo cine».",
            "He activado el modo cine.",
            "He encendido el despacho.",
            "He apagado el estudio.",
            "He encendido el monitor.",
            "He apagado la pantalla.",
            "He apagado las luces.",
        ] {
            assert!(list.iter().any(|p| p == expected), "missing «{expected}» in {list:?}");
        }
        let lower: Vec<String> = list.iter().map(|p| p.to_lowercase()).collect();
        let mut unique = lower.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), lower.len(), "no duplicates");
    }

    #[test]
    fn phrases_match_what_control_device_says() {
        use crate::tools::Tool;
        use crate::tools::builtin::domotics::{ControlArgs, ControlDevice};
        use crate::tools::commands::{ClauseMatch, ResolveContext, split_clauses};
        let catalog = Catalog {
            rooms: vec![Room { name: "despacho".into(), aliases: vec![] }],
            devices: vec![DeviceEntry { name: "luz techo".into(), room: Some("despacho".into()), ..DeviceEntry::default() }],
            scenes: vec![],
        };
        let ctx = ResolveContext { catalog: catalog.clone(), devices: vec![] };
        let tool = ControlDevice::new(Arc::new(tokio::sync::RwLock::new(None)));
        let list = phrases(&catalog);
        for text in ["Enciende el despacho", "apaga la luz techo", "apaga las luces"] {
            let ClauseMatch::Call(json) = tool.match_clause(&split_clauses(text).remove(0), &ctx) else {
                panic!("«{text}» should be a command");
            };
            let args: ControlArgs = serde_json::from_str(&json).expect("args");
            let spoken = as_sentence(&args.reply);
            assert!(list.contains(&spoken), "«{spoken}» is not pre-warmed");
        }
    }
}
