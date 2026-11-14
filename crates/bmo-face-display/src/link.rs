//! Connection to BMO's `/ws`: turns its `state` and `speak` events into
//! face events, reconnecting forever.
//!
//! Runs on its own OS thread with a blocking WebSocket, and hands events
//! to the window's event loop through an [`EventLoopProxy`], which also
//! wakes the loop.

use std::thread;
use std::time::Duration;

use bmo_face::{Mood, State, Timeline, Viseme};
use serde_json::Value;
use tungstenite::Message;
use winit::event_loop::EventLoopProxy;

/// How long to wait before reconnecting after BMO goes away.
const RETRY: Duration = Duration::from_secs(3);

/// Something the face must react to.
#[derive(Debug)]
pub enum Event {
    /// BMO changed state.
    State(State),
    /// The Pi speaker just started a sentence.
    Speak(Timeline),
    /// Lost (or never got) the connection to BMO.
    Disconnected,
}

/// Start the connection thread.
pub fn spawn(url: String, proxy: EventLoopProxy<Event>) -> std::io::Result<()> {
    thread::Builder::new()
        .name("bmo-link".into())
        .spawn(move || run(&url, &proxy))
        .map(|_| ())
}

fn run(url: &str, proxy: &EventLoopProxy<Event>) {
    loop {
        match tungstenite::connect(url) {
            Ok((mut socket, _)) => {
                tracing::info!(url, "connected to BMO");
                loop {
                    match socket.read() {
                        Ok(Message::Text(text)) => {
                            let Some(event) = parse(text.as_str()) else { continue };
                            if proxy.send_event(event).is_err() {
                                return; // The window closed.
                            }
                        }
                        Ok(Message::Close(_)) => break,
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(%error, "lost the connection to BMO");
                            break;
                        }
                    }
                }
            }
            Err(error) => tracing::debug!(%error, url, "BMO is not reachable yet"),
        }
        if proxy.send_event(Event::Disconnected).is_err() {
            return;
        }
        thread::sleep(RETRY);
    }
}

/// Parse one WebSocket text frame. Only `state` and `speak` matter here:
/// `speak_audio` is a sentence played by some other client (a phone),
/// not by the Pi.
pub fn parse(text: &str) -> Option<Event> {
    let value: Value = serde_json::from_str(text).ok()?;
    match value.get("type")?.as_str()? {
        "state" => Some(Event::State(State::from_name(value.get("state")?.as_str()?))),
        "speak" => Some(Event::Speak(timeline(&value))),
        _ => None,
    }
}

fn timeline(value: &Value) -> Timeline {
    let env = value["env"]
        .as_array()
        .map(|frames| {
            frames
                .iter()
                .map(|v| v.as_f64().unwrap_or(0.0).clamp(0.0, 255.0) as u8)
                .collect()
        })
        .unwrap_or_default();
    let visemes = value["visemes"]
        .as_array()
        .map(|keys| {
            keys.iter()
                .filter_map(|key| {
                    let at = key.get(0)?.as_f64()?;
                    let viseme = Viseme::from_name(key.get(1)?.as_str()?);
                    Some((at, viseme))
                })
                .collect()
        })
        .unwrap_or_default();
    Timeline {
        duration_ms: value["duration_ms"].as_f64().unwrap_or(0.0),
        frame_ms: value["frame_ms"].as_f64().unwrap_or(20.0),
        env,
        visemes,
        mood: Mood::from_name(value["mood"].as_str().unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_server_state_names() {
        let event = parse(r#"{"type":"state","state":"Thinking"}"#);
        assert!(matches!(event, Some(Event::State(State::Thinking))));
    }

    #[test]
    fn reads_a_speak_timeline() {
        let json = r#"{"type":"speak","duration_ms":840,"frame_ms":20,"env":[0,12,300],
            "visemes":[[0,"X"],[120,"O"],[300,"L"]],"mood":"curious"}"#;
        let Some(Event::Speak(t)) = parse(json) else { panic!("not a speak event") };
        assert_eq!(t.duration_ms, 840.0);
        assert_eq!(t.env, vec![0, 12, 255]);
        assert_eq!(t.visemes, vec![(0.0, Viseme::X), (120.0, Viseme::O), (300.0, Viseme::L)]);
        assert_eq!(t.mood, Mood::Curious);
    }

    #[test]
    fn ignores_other_clients_audio_and_chat() {
        assert!(parse(r#"{"type":"speak_audio","audio":true,"visemes":[]}"#).is_none());
        assert!(parse(r#"{"type":"chat","message":"hola"}"#).is_none());
        assert!(parse("not json").is_none());
    }
}
