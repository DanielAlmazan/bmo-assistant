//! Connection to BMO's `/ws`: turns its `state` and `speak` events into
//! face events, reconnecting forever.
//!
//! Runs on its own OS thread with a blocking WebSocket, and hands events
//! to the window's event loop through an [`EventLoopProxy`], which also
//! wakes the loop. Requests to BMO (e.g. "listen now") go the other way
//! through an [`Outbox`]; the socket reads with a short timeout so the
//! thread can send them in between.

use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Duration;

use bmo_face::{Mood, State, Timeline, Viseme};
use serde_json::Value;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};
use winit::event_loop::EventLoopProxy;

/// How long to wait before reconnecting after BMO goes away.
const RETRY: Duration = Duration::from_secs(3);
/// How often the thread looks for outgoing requests while BMO is quiet.
const POLL: Duration = Duration::from_millis(100);

/// Requests for BMO, as JSON text frames for `/ws`.
pub type Outbox = Sender<String>;

/// The request that makes BMO listen, as if it had heard «Bimo».
pub const LISTEN: &str = r#"{"action":"listen"}"#;

/// A chat order for BMO (answered on the Pi's speaker, like voice).
pub fn chat(message: &str) -> String {
    serde_json::json!({"action": "chat", "message": message, "audio": "bmo"}).to_string()
}

/// Something the face must react to: from BMO's `/ws`, or the result of
/// an API call made by a worker thread.
#[derive(Debug)]
pub enum Event {
    /// Connected (again) to BMO.
    Connected,
    /// BMO's reply to an order sent from this screen (the panel).
    Reply(String),
    /// Runtime settings changed: reload them.
    SettingsChanged,
    /// The camera saw a cat: fetch its photo.
    Cat,
    /// Face settings loaded from `/api/settings`.
    SettingsLoaded(crate::night::FaceSettings),
    /// Weather loaded (`None` when unavailable).
    WeatherLoaded(Option<crate::clock::Weather>),
    /// Panel data loaded.
    PanelLoaded(crate::panel::PanelData),
    /// A panel request finished, with a line to show.
    PanelResult(String),
    /// The photo of the last cat, decoded.
    CatPhoto(std::sync::Arc<tiny_skia::Pixmap>),
    /// One decoded frame of the live camera, with that camera's id.
    CameraFrame(String, std::sync::Arc<tiny_skia::Pixmap>),
    /// The live camera with this id could not be read.
    CameraFailed(String),
    /// The cameras BMO knows (`/api/cameras`).
    CamerasLoaded(Vec<crate::camera::CameraInfo>),
    /// BMO changed state.
    State(State),
    /// The Pi speaker just started a sentence (with its text, if sent).
    Speak(Timeline, Option<String>),
    /// What BMO understood from the microphone.
    Heard(String),
    /// Lost (or never got) the connection to BMO.
    Disconnected,
}

/// Start the connection thread; returns where to put requests for BMO.
pub fn spawn(url: String, proxy: EventLoopProxy<Event>) -> std::io::Result<Outbox> {
    let (outbox, requests) = std::sync::mpsc::channel();
    thread::Builder::new()
        .name("bmo-link".into())
        .spawn(move || run(&url, &proxy, &requests))?;
    Ok(outbox)
}

fn run(url: &str, proxy: &EventLoopProxy<Event>, requests: &Receiver<String>) {
    loop {
        match tungstenite::connect(url) {
            Ok((mut socket, _)) => {
                tracing::info!(url, "connected to BMO");
                // Taps made while BMO was away are stale now.
                while requests.try_recv().is_ok() {}
                if proxy.send_event(Event::Connected).is_err() {
                    return;
                }
                if let MaybeTlsStream::Plain(stream) = socket.get_mut()
                    && let Err(error) = stream.set_read_timeout(Some(POLL))
                {
                    tracing::warn!(%error, "cannot poll the BMO socket; requests may be delayed");
                }
                if !session(&mut socket, proxy, requests) {
                    return; // The window closed.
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

/// Serve one connection until it drops. False when the window is gone.
fn session(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    proxy: &EventLoopProxy<Event>,
    requests: &Receiver<String>,
) -> bool {
    loop {
        while let Ok(request) = requests.try_recv() {
            if let Err(error) = socket.send(Message::text(request)) {
                tracing::warn!(%error, "could not send a request to BMO");
                return true;
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                let Some(event) = parse(text.as_str()) else {
                    continue;
                };
                if proxy.send_event(event).is_err() {
                    return false;
                }
            }
            Ok(Message::Close(_)) => return true,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(error) => {
                tracing::warn!(%error, "lost the connection to BMO");
                return true;
            }
        }
    }
}

/// Parse one WebSocket text frame. Only `state` and `speak` matter here:
/// `speak_audio` is a sentence played by some other client (a phone),
/// not by the Pi.
pub fn parse(text: &str) -> Option<Event> {
    let value: Value = serde_json::from_str(text).ok()?;
    match value.get("type")?.as_str()? {
        "state" => Some(Event::State(State::from_name(
            value.get("state")?.as_str()?,
        ))),
        "speak" => Some(Event::Speak(
            timeline(&value),
            value.get("text").and_then(Value::as_str).map(str::to_owned),
        )),
        "heard" => Some(Event::Heard(value.get("text")?.as_str()?.to_owned())),
        "chat" => Some(Event::Reply(value.get("message")?.as_str()?.to_owned())),
        "settings" => Some(Event::SettingsChanged),
        "cat" => Some(Event::Cat),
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
        let Some(Event::Speak(t, text)) = parse(json) else {
            panic!("not a speak event")
        };
        assert_eq!(text, None);
        assert_eq!(t.duration_ms, 840.0);
        assert_eq!(t.env, vec![0, 12, 255]);
        assert_eq!(
            t.visemes,
            vec![(0.0, Viseme::X), (120.0, Viseme::O), (300.0, Viseme::L)]
        );
        assert_eq!(t.mood, Mood::Curious);
    }

    #[test]
    fn reads_subtitles() {
        let said = parse(r#"{"type":"speak","text":"Hola.","duration_ms":500,"visemes":[]}"#);
        assert!(matches!(said, Some(Event::Speak(_, Some(t))) if t == "Hola."));
        let heard = parse(r#"{"type":"heard","text":"qué hora es"}"#);
        assert!(matches!(heard, Some(Event::Heard(t)) if t == "qué hora es"));
    }

    #[test]
    fn ignores_other_clients_audio() {
        assert!(parse(r#"{"type":"speak_audio","audio":true,"visemes":[]}"#).is_none());
        assert!(
            matches!(parse(r#"{"type":"chat","message":"hola"}"#), Some(Event::Reply(m)) if m == "hola")
        );
        assert!(matches!(parse(r#"{"type":"cat"}"#), Some(Event::Cat)));
        assert!(parse("not json").is_none());
    }
}
