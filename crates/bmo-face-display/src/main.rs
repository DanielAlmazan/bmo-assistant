//! BMO's face, full screen on the Pi's own display.
//!
//! A light native alternative to a kiosk browser: a Wayland window
//! (winit + softbuffer) painted on the CPU with tiny-skia. The face model
//! is the shared `bmo-face` crate; this program only listens to BMO's
//! `/ws` like any web client and paints the frames.
//!
//! It only draws while something moves (blinks, glances, speech, thinking
//! dots); otherwise it sleeps until the next scheduled blink or glance.
//!
//! Environment:
//! - `BMO_FACE_WS`: WebSocket URL (default `ws://127.0.0.1:8080/ws`).
//! - `BMO_FACE_LIPSYNC_MS`: speaker output latency to delay the mouth by
//!   (default 60, same as the web face's `?lipsync=`).
//! - `BMO_FACE_WINDOWED=1`: a normal 800×450 window instead of full screen.

mod link;
mod painter;

use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use bmo_face::{Face, State};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Fullscreen, Window, WindowId};

use crate::link::Event;
use crate::painter::Painter;

const DEFAULT_WS: &str = "ws://127.0.0.1:8080/ws";
const DEFAULT_LIPSYNC_MS: f64 = 60.0;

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

    fn draw(&mut self) -> anyhow::Result<()> {
        let now = self.now();
        let frame = self.face.frame(now);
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
        let mut buffer = gfx.surface.buffer_mut().map_err(|e| anyhow::anyhow!("buffer: {e}"))?;
        painter.copy_into(&mut buffer);
        gfx.window.pre_present_notify();
        buffer.present().map_err(|e| anyhow::anyhow!("present: {e}"))?;

        if frame.animating {
            // Throttled to the compositor's frame callbacks.
            gfx.window.request_redraw();
            self.wake_at = None;
        } else {
            let wait = Duration::from_secs_f64(((frame.wake_at - now) / 1000.0).max(0.0));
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
                if let Err(error) = self.draw() {
                    tracing::warn!(%error, "face frame failed");
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(match self.wake_at {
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

    let event_loop = EventLoop::<Event>::with_user_event().build().context("event loop")?;
    link::spawn(url, event_loop.create_proxy()).context("start the BMO link thread")?;

    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let clock = Instant::now();
    let mut face = Face::new(0.0, seed);
    // Shut eyes until BMO answers; the server sends its state on connect.
    face.set_state(State::Offline, 0.0);
    let mut app = App { clock, face, lipsync_ms, windowed, gfx: None, wake_at: None };
    event_loop.run_app(&mut app).context("event loop")?;
    Ok(())
}
