//! BMO's face, full screen on the Pi's own display.
//!
//! A light native alternative to a kiosk browser: a Wayland window
//! (winit + softbuffer) painted on the CPU with tiny-skia. The face model
//! is the shared `bmo-face` crate; this program only listens to BMO's
//! `/ws` like any web client and paints the frames.
//!
//! It only draws while something moves (blinks, glances, speech, thinking
//! dots, a finger on the screen); otherwise it sleeps until the next
//! scheduled blink or glance.
//!
//! Touch: labwc turns the touchscreen into pointer events
//! (`mouseEmulation`), so mouse buttons and real touch events both feed
//! the gesture recogniser.
//! - Tap: BMO blinks and, when idle, starts listening (as if it had heard
//!   «Bimo»), through `{"action":"listen"}` on `/ws`.
//! - Hold still 2.5 s: menu with «Ir al escritorio» (exits cleanly; the
//!   service only restarts after failures) and «Cancelar».
//!
//! Environment:
//! - `BMO_FACE_WS`: WebSocket URL (default `ws://127.0.0.1:8080/ws`).
//! - `BMO_FACE_LIPSYNC_MS`: speaker output latency to delay the mouth by
//!   (default 60, same as the web face's `?lipsync=`).
//! - `BMO_FACE_FONT`: font for menus (default bold DejaVu Sans).
//! - `BMO_FACE_WINDOWED=1`: a normal 800×450 window instead of full screen.

mod gesture;
mod link;
mod painter;
mod text;
mod ui;

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use bmo_face::{Face, State};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, StartCause, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Fullscreen, Window, WindowId};

use crate::gesture::{Gesture, Recognizer};
use crate::link::Event;
use crate::painter::{Painter, View};
use crate::text::Text;
use crate::ui::{Hit, Menu};

const DEFAULT_WS: &str = "ws://127.0.0.1:8080/ws";
const DEFAULT_LIPSYNC_MS: f64 = 60.0;
/// Contact id used for the mouse (touch ids come from the compositor).
const MOUSE: u64 = u64::MAX;

/// Window, softbuffer surface and painter, created once the event loop
/// is running.
struct Gfx {
    window: Rc<Window>,
    // Keeps the display connection alive for the surface.
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    painter: Option<Painter>,
}

struct App {
    clock: Instant,
    face: Face,
    lipsync_ms: f64,
    windowed: bool,
    gfx: Option<Gfx>,
    wake_at: Option<Instant>,
    gestures: Recognizer,
    cursor: PhysicalPosition<f64>,
    menu: Option<Menu>,
    text: Option<Text>,
    /// Requests for BMO (the connection thread sends them).
    outbox: link::Outbox,
    /// Set when the window could not be opened, so the process exits with
    /// an error and systemd retries (a clean exit means "go to desktop").
    failed: Option<anyhow::Error>,
}

impl App {
    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64() * 1000.0
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        let mut attributes = Window::default_attributes().with_title("BMO");
        attributes = if self.windowed {
            attributes.with_inner_size(LogicalSize::new(800.0, 450.0))
        } else {
            attributes.with_fullscreen(Some(Fullscreen::Borderless(None)))
        };
        let window = Rc::new(event_loop.create_window(attributes).context("create window")?);
        window.set_cursor_visible(false);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|e| anyhow::anyhow!("softbuffer context: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|e| anyhow::anyhow!("softbuffer surface: {e}"))?;
        window.request_redraw();
        self.gfx = Some(Gfx { window, _context: context, surface, painter: None });
        Ok(())
    }

    /// Window pixels to view units, using the current window size.
    fn to_view(&self, position: PhysicalPosition<f64>) -> (f64, f64) {
        let size = self.gfx.as_ref().map(|g| g.window.inner_size()).unwrap_or_default();
        View::fit(size.width.max(1), size.height.max(1)).to_view(position.x, position.y)
    }

    fn press(&mut self, id: u64, position: PhysicalPosition<f64>) {
        let (x, y) = self.to_view(position);
        let now = self.now();
        self.gestures.press(id, x, y, now);
        self.redraw();
    }

    fn moved(&mut self, id: u64, position: PhysicalPosition<f64>) {
        let (x, y) = self.to_view(position);
        self.gestures.moved(id, x, y);
    }

    fn release(&mut self, id: u64, position: PhysicalPosition<f64>, event_loop: &ActiveEventLoop) {
        let (x, y) = self.to_view(position);
        let now = self.now();
        if let Some(gesture) = self.gestures.release(id, x, y, now) {
            self.on_gesture(gesture, event_loop);
        }
        self.redraw();
    }

    fn on_gesture(&mut self, gesture: Gesture, event_loop: &ActiveEventLoop) {
        let now = self.now();
        tracing::debug!(?gesture, "gesture");
        if let Some(menu) = self.menu {
            if let Gesture::Tap { x, y } = gesture {
                match menu.hit(x, y) {
                    Hit::Desktop => {
                        tracing::info!("leaving to the desktop (touch menu)");
                        event_loop.exit();
                    }
                    Hit::Cancel | Hit::Outside => self.menu = None,
                    Hit::Panel => {}
                }
            }
            return;
        }
        match gesture {
            Gesture::Tap { .. } => {
                self.face.blink_now(now);
                if self.face.state() == State::Idle && self.outbox.send(link::LISTEN.to_string()).is_err() {
                    tracing::warn!("the BMO link thread is gone; cannot ask it to listen");
                }
            }
            Gesture::LongPress { .. } => self.menu = Some(Menu::open(now)),
            Gesture::Swipe(_) | Gesture::Stroke(_) => {}
        }
    }

    fn draw(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        let now = self.now();
        if let Some(gesture) = self.gestures.poll(now) {
            self.on_gesture(gesture, event_loop);
        }
        if self.menu.is_some_and(|m| now >= m.deadline()) {
            self.menu = None;
        }
        let frame = self.face.frame(now);
        let hold = self.gestures.hold(now);
        let Some(gfx) = self.gfx.as_mut() else { return Ok(()) };
        let size = gfx.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        if gfx.painter.as_ref().map(Painter::size) != Some((size.width, size.height)) {
            gfx.surface
                .resize(width, height)
                .map_err(|e| anyhow::anyhow!("resize surface: {e}"))?;
            gfx.painter = Painter::new(size.width, size.height);
        }
        let Some(painter) = gfx.painter.as_mut() else { return Ok(()) };
        painter.paint(&frame.scene);
        if let Some((x, y, progress)) = hold {
            ui::draw_hold_ring(painter, x, y, progress);
        }
        if let Some(menu) = &self.menu {
            menu.draw(painter, self.text.as_mut());
        }
        let mut buffer = gfx.surface.buffer_mut().map_err(|e| anyhow::anyhow!("buffer: {e}"))?;
        painter.copy_into(&mut buffer);
        gfx.window.pre_present_notify();
        buffer.present().map_err(|e| anyhow::anyhow!("present: {e}"))?;

        if frame.animating || hold.is_some() {
            // Throttled to the compositor's frame callbacks.
            gfx.window.request_redraw();
            self.wake_at = None;
        } else {
            let mut wake = frame.wake_at;
            if let Some(menu) = &self.menu {
                wake = wake.min(menu.deadline());
            }
            let wait = Duration::from_secs_f64(((wake - now) / 1000.0).max(0.0));
            self.wake_at = Some(Instant::now() + wait);
        }
        Ok(())
    }

    fn redraw(&self) {
        if let Some(gfx) = &self.gfx {
            gfx.window.request_redraw();
        }
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_none()
            && let Err(error) = self.create_window(event_loop)
        {
            tracing::error!(%error, "cannot open the face window");
            self.failed = Some(error);
            event_loop.exit();
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.wake_at = None;
            self.redraw();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: Event) {
        let now = self.now();
        match event {
            Event::State(state) => self.face.set_state(state, now),
            Event::Speak(timeline) => self.face.speak(timeline, self.lipsync_ms, now),
            Event::Disconnected => self.face.set_state(State::Offline, now),
        }
        self.redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) => self.redraw(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw(event_loop) {
                    tracing::warn!(%error, "face frame failed");
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                self.moved(MOUSE, position);
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => match state {
                ElementState::Pressed => self.press(MOUSE, self.cursor),
                ElementState::Released => self.release(MOUSE, self.cursor, event_loop),
            },
            WindowEvent::Touch(touch) => match touch.phase {
                TouchPhase::Started => self.press(touch.id, touch.location),
                TouchPhase::Moved => self.moved(touch.id, touch.location),
                TouchPhase::Ended => self.release(touch.id, touch.location, event_loop),
                TouchPhase::Cancelled => self.gestures.cancel(),
            },
            WindowEvent::Focused(false) => self.gestures.cancel(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A pending long press must fire even if nothing else happens.
        let due = self.gestures.long_press_due().map(|at| {
            let wait = ((at - self.now()) / 1000.0).max(0.0);
            Instant::now() + Duration::from_secs_f64(wait)
        });
        let wake = match (self.wake_at, due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        event_loop.set_control_flow(match wake {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }
}

fn main() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    // Plain text when the service appends to a log file.
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(ansi).init();

    let url = std::env::var("BMO_FACE_WS").unwrap_or_else(|_| DEFAULT_WS.to_string());
    let lipsync_ms = match std::env::var("BMO_FACE_LIPSYNC_MS") {
        Ok(value) => value.trim().parse().unwrap_or_else(|_| {
            tracing::warn!(value, "BMO_FACE_LIPSYNC_MS is not a number; using the default");
            DEFAULT_LIPSYNC_MS
        }),
        Err(_) => DEFAULT_LIPSYNC_MS,
    };
    let windowed = std::env::var("BMO_FACE_WINDOWED").is_ok_and(|v| v == "1");
    let font = std::env::var("BMO_FACE_FONT").map_or_else(|_| PathBuf::from(text::DEFAULT_FONT), PathBuf::from);
    let text = match Text::load(&font) {
        Ok(text) => Some(text),
        Err(error) => {
            tracing::warn!(%error, "menus will have no labels");
            None
        }
    };

    let event_loop = EventLoop::<Event>::with_user_event().build().context("event loop")?;
    let outbox = link::spawn(url, event_loop.create_proxy()).context("start the BMO link thread")?;

    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let clock = Instant::now();
    let mut face = Face::new(0.0, seed);
    // Shut eyes until BMO answers; the server sends its state on connect.
    face.set_state(State::Offline, 0.0);
    let mut app = App {
        clock,
        face,
        lipsync_ms,
        windowed,
        gfx: None,
        wake_at: None,
        gestures: Recognizer::default(),
        cursor: PhysicalPosition::new(0.0, 0.0),
        menu: None,
        text,
        outbox,
        failed: None,
    };
    event_loop.run_app(&mut app).context("event loop")?;
    match app.failed {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
