//! BMO's face, full screen on the Pi's own display.
//!
//! A light native alternative to a kiosk browser: a Wayland window
//! (winit + softbuffer) painted on the CPU with tiny-skia. The face model
//! is the shared `bmo-face` crate; this program listens to BMO's `/ws`
//! like any web client, calls its REST API from worker threads, and paints
//! only while something moves (otherwise it sleeps until the next blink,
//! glance or deadline).
//!
//! Touch (labwc turns the touchscreen into pointer events with
//! `mouseEmulation`, so mouse buttons and real touch both work):
//! - Tap: BMO blinks and, when idle, listens («tocar para hablar»). The
//!   listening waits [`DOUBLE_TAP_MS`] in case a second tap follows.
//! - Double tap anywhere on the face (eyes and mouth too): the screen turns off (HDMI output off) until
//!   the next touch or until BMO does something.
//! - Tap an eye: BMO winks that eye shut and frowns. Tap the mouth: BMO
//!   squeezes its eyes («> <») and presses its lips together.
//! - Drag up: clock and weather. Drag down: quick panel (routines,
//!   lights, settings). Drag left: live camera. The screen follows the
//!   finger and finishes opening past a threshold (see `slide`); dragging
//!   back, or a tap, closes it.
//! - In the quick panel, the «Volumen» slider sets the system volume
//!   (`/api/volume`) when the finger lifts, and the confirmation chime
//!   plays at the new level. The «Brillo» slider dims the picture while
//!   it moves and saves `face_brightness_percent` when the finger lifts
//!   (the panel has no backlight control, so the face dims its pixels).
//! - Drag right across the face: a pat (BMO is happy).
//! - Hold still 2.5 s: menu with «Ir al escritorio» (clean exit; the
//!   service only restarts after failures) and «Cancelar».
//! - At night (settings «Pantalla de BMO») BMO sleeps and, later, the
//!   HDMI output is switched off (`wlopm`, see `power`); any touch only
//!   wakes it for a few minutes.
//!
//! BMO's cat alerts show the photo for a few seconds with a surprised face.
//!
//! Environment:
//! - `BMO_FACE_WS`: WebSocket URL (default `ws://127.0.0.1:8080/ws`); the
//!   REST API is assumed next to it.
//! - `BMO_FACE_LIPSYNC_MS`: speaker output latency to delay the mouth by
//!   (default 60, same as the web face's `?lipsync=`).
//! - `BMO_FACE_FONT`: font for text (default bold DejaVu Sans).
//! - `BMO_FACE_WINDOWED=1`: a normal 800×450 window instead of full screen.
//! - `BMO_FACE_SUBTITLES=0`: never show subtitles, whatever the settings say.
//! - `BMO_FACE_WLOPM`: `wlopm` binary (default `/usr/bin/wlopm`).
//! - `BMO_FACE_OUTPUT`: output to switch off at night (default `*`, all).

mod api;
mod camera;
mod clock;
mod gesture;
mod link;
mod night;
mod painter;
mod panel;
mod power;
mod slide;
mod subtitle;
mod text;
mod ui;

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use bmo_face::{Face, Poke, Reaction, State};
use chrono::Timelike;
use tiny_skia::Pixmap;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, StartCause, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowId};

use crate::api::Api;
use crate::gesture::{Direction, Drag, Gesture, Recognizer};
use crate::link::Event;
use crate::night::{FaceSettings, Night, Screen};
use crate::painter::{Painter, View};
use crate::panel::{Action, Panel, PanelData, Slider};
use crate::power::Power;
use crate::slide::{Settled, Sheet, Slide};
use crate::subtitle::Subtitle;
use crate::text::Text;
use crate::ui::{Hit, Menu};

const DEFAULT_WS: &str = "ws://127.0.0.1:8080/ws";
const DEFAULT_LIPSYNC_MS: f64 = 60.0;
/// Contact id used for the mouse (touch ids come from the compositor).
const MOUSE: u64 = u64::MAX;
/// Settings are re-read this often, besides on every change event.
const SETTINGS_EVERY_MS: f64 = 5.0 * 60_000.0;
/// A cat photo stays up this long.
const CAT_MS: f64 = 6_000.0;
/// A second tap on the face within this long turns the screen off.
const DOUBLE_TAP_MS: f64 = 400.0;
/// Taps this close to an eye (view units) poke the eye.
const EYE_RADIUS: f64 = 95.0;
/// Taps within this box around the mouth (view units) poke the mouth.
const MOUTH_HALF_WIDTH: f64 = 140.0;
const MOUTH_HALF_HEIGHT: f64 = 80.0;

/// Window, softbuffer surface and painter, created once the event loop
/// is running.
struct Gfx {
    window: Rc<Window>,
    // Keeps the display connection alive for the surface.
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    painter: Option<Painter>,
    /// Off-screen layer for sliding sheets (clock, panel, camera).
    layer: Option<Painter>,
}

/// What covers the face, if anything. Only one at a time.
enum Overlay {
    None,
    Menu(Menu),
    Clock {
        until: f64,
        /// When it finished sliding in (its LEDs light up from then).
        opened: Option<f64>,
    },
    Panel(Panel),
    Camera {
        live: camera::Live,
        frame: Option<Arc<Pixmap>>,
        /// The cameras to choose from and which one is showing.
        switcher: camera::Switcher,
        /// The camera showing could not be read.
        failed: bool,
    },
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
    text: Option<Text>,
    /// Built-in dot-matrix font for the clock card.
    dots: Option<Text>,
    /// Requests for BMO (the connection thread sends them).
    outbox: link::Outbox,
    api: Api,
    proxy: EventLoopProxy<Event>,
    settings: FaceSettings,
    settings_due: f64,
    subtitles_allowed: bool,
    night: Night,
    screen: Screen,
    subtitle: Option<Subtitle>,
    overlay: Overlay,
    weather: Option<(f64, clock::Weather)>,
    cat: Option<(Arc<Pixmap>, f64)>,
    /// The sheet in motion (following the finger or settling), if any.
    slide: Option<Slide>,
    /// Window for a second tap (screen off) after a tap on the face: when
    /// it ends, and whether that single tap then asks BMO to listen (taps
    /// on an eye or the mouth only poke, at once).
    pending_tap: Option<(f64, bool)>,
    /// Contact holding one of the panel's sliders, if any.
    slider_drag: Option<(u64, Slider)>,
    /// Switches the HDMI output off while the screen is dark.
    power: Power,
    /// The camera the live view shows next time it opens (the last one
    /// chosen on the screen).
    camera_choice: String,
    last_draw: f64,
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
        let window = Rc::new(
            event_loop
                .create_window(attributes)
                .context("create window")?,
        );
        window.set_cursor_visible(false);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|e| anyhow::anyhow!("softbuffer context: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|e| anyhow::anyhow!("softbuffer surface: {e}"))?;
        window.request_redraw();
        self.gfx = Some(Gfx {
            window,
            _context: context,
            surface,
            painter: None,
            layer: None,
        });
        Ok(())
    }

    // ---- Background requests ------------------------------------------

    fn load_settings(&mut self) {
        self.settings_due = self.now() + SETTINGS_EVERY_MS;
        self.api
            .spawn(&self.proxy, |api| match api.get_json("/api/settings") {
                Ok(reply) => FaceSettings::from_api(&reply).map(Event::SettingsLoaded),
                Err(error) => {
                    tracing::debug!(%error, "could not load settings");
                    None
                }
            });
    }

    fn load_weather(&self) {
        self.api.spawn(&self.proxy, |api| {
            let weather = api
                .get_json("/api/weather")
                .ok()
                .and_then(|v| clock::Weather::from_api(&v));
            Some(Event::WeatherLoaded(weather))
        });
    }

    fn load_panel(&self) {
        self.api.spawn(&self.proxy, |api| {
            let catalog = api.get_json("/api/catalog");
            let settings = api.get_json("/api/settings");
            let volume = api
                .get_json("/api/volume")
                .inspect_err(|error| tracing::warn!(%error, "could not read the volume"))
                .ok();
            match (catalog, settings) {
                (Ok(catalog), Ok(settings)) => Some(Event::PanelLoaded(PanelData::from_api(
                    &catalog,
                    &settings,
                    volume.as_ref(),
                ))),
                (Err(error), _) | (_, Err(error)) => {
                    tracing::warn!(%error, "could not load the panel");
                    Some(Event::PanelResult("No he podido cargar el panel".into()))
                }
            }
        });
    }

    fn load_cameras(&self) {
        self.api.spawn(&self.proxy, |api| match api.get_json("/api/cameras") {
            Ok(list) => Some(Event::CamerasLoaded(camera::parse_cameras(&list))),
            Err(error) => {
                // An older BMO without the list: the main camera only.
                tracing::warn!(%error, "could not list the cameras");
                None
            }
        });
    }

    /// Show camera `id` in the open live view.
    fn switch_camera(&mut self, id: &str) {
        if let Overlay::Camera {
            live,
            frame,
            switcher,
            failed,
        } = &mut self.overlay
        {
            switcher.select(id);
            *live = camera::Live::start(&self.api, &self.proxy, id);
            *frame = None;
            *failed = false;
            self.camera_choice = id.to_string();
        }
    }

    fn load_cat_photo(&self) {
        self.api.spawn(&self.proxy, |api| {
            match api
                .get_bytes("/api/cat-photo", camera::MAX_JPEG)
                .and_then(|jpeg| camera::decode(&jpeg))
            {
                Ok(photo) => Some(Event::CatPhoto(Arc::new(photo))),
                Err(error) => {
                    tracing::warn!(%error, "could not load the cat photo");
                    None
                }
            }
        });
    }

    fn send(&self, request: String) {
        if self.outbox.send(request).is_err() {
            tracing::warn!("the BMO link thread is gone; request dropped");
        }
    }

    // ---- Touch --------------------------------------------------------

    /// Window pixels to view units, using the current window size.
    fn to_view(&self, position: PhysicalPosition<f64>) -> (f64, f64) {
        let size = self
            .gfx
            .as_ref()
            .map(|g| g.window.inner_size())
            .unwrap_or_default();
        View::fit(size.width.max(1), size.height.max(1)).to_view(position.x, position.y)
    }

    fn press(&mut self, id: u64, position: PhysicalPosition<f64>) {
        let (x, y) = self.to_view(position);
        let now = self.now();
        self.gestures.press(id, x, y, now);
        if let Overlay::Panel(panel) = &mut self.overlay
            && self.slide.is_none()
            && self.screen == Screen::Awake
            && let Some(slider) = panel.on_slider(x, y)
        {
            panel.slide(slider, x, now);
            self.slider_drag = Some((id, slider));
        }
        self.redraw();
    }

    /// The finger left a slider: apply the level it was left at.
    fn apply_slider(&mut self, slider: Slider) {
        let Overlay::Panel(panel) = &self.overlay else {
            return;
        };
        let Some(level) = panel.level(slider) else {
            return;
        };
        if slider == Slider::Brightness {
            // Keep it now; the settings reload after the save confirms it.
            self.settings.brightness = level;
            let percent = (level * 100.0).round() as u8;
            self.api.spawn(&self.proxy, move |api| {
                let body = serde_json::json!({ "face_brightness_percent": percent });
                match api.send_json("PATCH", "/api/settings", &body) {
                    Ok(_) => None,
                    Err(error) => {
                        tracing::warn!(%error, "could not save the brightness");
                        Some(Event::PanelResult("No he podido guardar el brillo".into()))
                    }
                }
            });
            return;
        }
        self.api.spawn(&self.proxy, move |api| {
            let body = serde_json::json!({ "volume": level, "preview": true });
            match api.send_json("PUT", "/api/volume", &body) {
                Ok(_) => None,
                Err(error) => {
                    tracing::warn!(%error, "could not set the volume");
                    Some(Event::PanelResult("No he podido cambiar el volumen".into()))
                }
            }
        });
    }

    fn moved(&mut self, id: u64, position: PhysicalPosition<f64>) {
        let (x, y) = self.to_view(position);
        self.gestures.moved(id, x, y);
        if let Some((held, slider)) = self.slider_drag
            && held == id
        {
            let now = self.now();
            if let Overlay::Panel(panel) = &mut self.overlay {
                panel.slide(slider, x, now);
            }
            self.redraw();
            return;
        }
        if let Some(drag) = self.gestures.drag() {
            self.on_drag(&drag);
        }
    }

    /// The sheet currently open (fully or partly), if any.
    fn sheet(&self) -> Option<Sheet> {
        match self.overlay {
            Overlay::Clock { .. } => Some(Sheet::Clock),
            Overlay::Panel(_) => Some(Sheet::Panel),
            Overlay::Camera { .. } => Some(Sheet::Camera),
            Overlay::None | Overlay::Menu(_) => None,
        }
    }

    /// Put `sheet`'s content in place (it is drawn hidden until it slides).
    fn prepare(&mut self, sheet: Sheet) {
        let now = self.now();
        self.overlay = match sheet {
            Sheet::Clock => {
                if self
                    .weather
                    .as_ref()
                    .is_none_or(|(at, _)| now - at > clock::WEATHER_MAX_AGE_MS)
                {
                    self.load_weather();
                }
                Overlay::Clock {
                    until: f64::INFINITY,
                    opened: None,
                }
            }
            Sheet::Panel => {
                self.load_panel();
                Overlay::Panel(Panel::open(now))
            }
            Sheet::Camera => {
                self.load_cameras();
                Overlay::Camera {
                    live: camera::Live::start(&self.api, &self.proxy, &self.camera_choice),
                    frame: None,
                    switcher: camera::Switcher::new(&self.camera_choice),
                    failed: false,
                }
            }
        };
    }

    /// A finger is dragging: start or move a sliding sheet.
    fn on_drag(&mut self, drag: &Drag) {
        if self.screen != Screen::Awake {
            return;
        }
        if self.slide.is_none() {
            let slide = match self.sheet() {
                None if matches!(self.overlay, Overlay::None) => {
                    Sheet::opened_by(drag).map(Slide::opening)
                }
                Some(sheet) if sheet.closed_by(drag) => Some(Slide::closing(sheet)),
                _ => None,
            };
            let Some(slide) = slide else { return };
            if self.sheet().is_none() {
                self.prepare(slide.sheet);
            }
            self.slide = Some(slide);
        }
        if let Some(slide) = self.slide.as_mut() {
            slide.follow(drag, bmo_face::VIEW_W, bmo_face::VIEW_H);
        }
        self.redraw();
    }

    /// Slide the open sheet away (tap, timeout).
    fn close_sheet(&mut self) {
        if let Some(sheet) = self.sheet()
            && self.slide.is_none()
        {
            self.slide = Some(Slide::close(sheet));
        }
    }

    fn release(&mut self, id: u64, position: PhysicalPosition<f64>, event_loop: &ActiveEventLoop) {
        let (x, y) = self.to_view(position);
        let now = self.now();
        let drag = self.gestures.drag();
        let gesture = self.gestures.release(id, x, y, now);
        if let Some((held, slider)) = self.slider_drag
            && held == id
        {
            self.slider_drag = None;
            if let Overlay::Panel(panel) = &mut self.overlay {
                panel.slide(slider, x, now);
            }
            self.apply_slider(slider);
            self.night.poke(now);
            self.redraw();
            return;
        }
        if let (Some(slide), Some(drag)) = (self.slide.as_mut(), drag)
            && slide.is_dragging()
        {
            // The sheet decides: finish opening, or fall back.
            slide.release(drag.t0, now);
            self.night.poke(now);
            self.redraw();
            return;
        }
        if let Some(gesture) = gesture {
            self.on_gesture(gesture, event_loop);
        }
        self.redraw();
    }

    fn on_gesture(&mut self, gesture: Gesture, event_loop: &ActiveEventLoop) {
        let now = self.now();
        tracing::debug!(?gesture, "gesture");
        if self.screen != Screen::Awake {
            // Asleep or dark: a touch only wakes BMO up.
            self.night.poke(now);
            self.face.set_sleeping(false);
            self.screen = Screen::Awake;
            self.power.set(true);
            return;
        }
        self.night.poke(now);
        match &mut self.overlay {
            Overlay::Menu(menu) => {
                if let Gesture::Tap { x, y } = gesture {
                    match menu.hit(x, y) {
                        Hit::Desktop => {
                            tracing::info!("leaving to the desktop (touch menu)");
                            event_loop.exit();
                        }
                        Hit::Cancel | Hit::Outside => self.overlay = Overlay::None,
                        Hit::Panel => {}
                    }
                }
            }
            Overlay::Panel(panel) => {
                if let Gesture::Tap { x, y } = gesture {
                    match panel.tap(x, y, now) {
                        Action::Close => self.close_sheet(),
                        Action::Nothing => {}
                        Action::Scene(name) => {
                            panel.set_message(format!("Activando «{name}»…"), now);
                            self.send(link::chat(&format!("Activa {name}")));
                        }
                        Action::Lights(room, on) => {
                            let order = panel::lights_order(room.as_deref(), on);
                            panel.set_message(format!("{order}…"), now);
                            self.send(link::chat(&order));
                        }
                        Action::Toggle(key, value) => {
                            panel.set_message("Guardando…", now);
                            self.api.spawn(&self.proxy, move |api| {
                                let body = serde_json::json!({ key: value });
                                Some(match api.send_json("PATCH", "/api/settings", &body) {
                                    Ok(_) => Event::PanelResult("Guardado ✓".into()),
                                    Err(error) => {
                                        Event::PanelResult(format!("No se pudo guardar: {error}"))
                                    }
                                })
                            });
                        }
                    }
                }
            }
            Overlay::Camera { switcher, .. } => {
                if let Gesture::Tap { x, y } = gesture {
                    // A camera button switches; anywhere else closes.
                    match switcher.hit(x, y).map(|camera| camera.id.clone()) {
                        Some(id) if id != switcher.current() => self.switch_camera(&id),
                        Some(_) => {}
                        None => self.close_sheet(),
                    }
                }
            }
            Overlay::Clock { .. } => {
                if matches!(gesture, Gesture::Tap { .. }) {
                    self.close_sheet();
                }
            }
            Overlay::None => match gesture {
                Gesture::Tap { x, y } => {
                    let eye = bmo_face::EYES
                        .iter()
                        .position(|(ex, ey)| (x - ex).hypot(y - ey) < EYE_RADIUS);
                    let on_mouth = (x - bmo_face::CX).abs() < MOUTH_HALF_WIDTH
                        && (y - bmo_face::CY).abs() < MOUTH_HALF_HEIGHT;
                    if self.pending_tap.take().is_some() {
                        // Double tap, anywhere on the face: lights out.
                        tracing::info!("screen off (double tap)");
                        self.night.turn_off();
                        return;
                    }
                    let listen = if let Some(eye) = eye {
                        self.face.poke(Poke::Eye(eye), now);
                        false
                    } else if on_mouth {
                        self.face.poke(Poke::Mouth, now);
                        false
                    } else {
                        self.face.blink_now(now);
                        true
                    };
                    self.pending_tap = Some((now + DOUBLE_TAP_MS, listen));
                }
                // A pat: dragging right across the face.
                Gesture::Stroke(Direction::Right) | Gesture::Swipe(Direction::Right) => {
                    self.face.react(Reaction::Delighted, now);
                }
                Gesture::LongPress { .. } => self.overlay = Overlay::Menu(Menu::open(now)),
                // Other drags open sheets through `on_drag`.
                Gesture::Stroke(_) | Gesture::Swipe(_) => {}
            },
        }
    }

    // ---- Drawing ------------------------------------------------------

    fn expire(&mut self, now: f64) {
        match &self.overlay {
            Overlay::Menu(menu) if now >= menu.deadline() => self.overlay = Overlay::None,
            Overlay::Clock { until, .. } if now >= *until => self.close_sheet(),
            Overlay::Panel(panel) if now >= panel.deadline() && self.slide.is_none() => {
                self.close_sheet()
            }
            _ => {}
        }
        if let Some((at, listen)) = self.pending_tap
            && now >= at
        {
            // A single tap after all: BMO listens (unless it poked).
            self.pending_tap = None;
            if listen && self.face.state() == State::Idle && self.screen == Screen::Awake {
                self.send(link::LISTEN.to_string());
            }
        }
        if self.subtitle.as_ref().is_some_and(|s| now >= s.deadline()) {
            self.subtitle = None;
        }
        if self.cat.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.cat = None;
        }
    }

    /// Earliest moment something on screen changes by itself.
    fn next_deadline(&self, face_wake: f64) -> f64 {
        let overlay = match &self.overlay {
            Overlay::Menu(menu) => menu.deadline(),
            Overlay::Clock { until, opened } => match opened {
                // The colon blinks while the card is up.
                Some(_) => until.min(
                    self.now() + clock::next_blink(chrono::Local::now().timestamp_subsec_millis()),
                ),
                None => *until,
            },
            Overlay::Panel(panel) => panel.deadline(),
            Overlay::Camera { .. } | Overlay::None => f64::INFINITY,
        };
        [
            face_wake,
            self.pending_tap.map_or(f64::INFINITY, |(at, _)| at),
            overlay,
            self.subtitle
                .as_ref()
                .map_or(f64::INFINITY, Subtitle::deadline),
            self.cat.as_ref().map_or(f64::INFINITY, |(_, until)| *until),
            self.night
                .next_change(&self.settings)
                .unwrap_or(f64::INFINITY),
            self.settings_due,
        ]
        .into_iter()
        .fold(f64::INFINITY, f64::min)
    }

    /// Advance the sheet animation; when it settles, open or drop the sheet.
    fn step_slide(&mut self, now: f64) {
        let dt = (now - self.last_draw).clamp(0.0, 100.0);
        let Some(settled) = self.slide.as_mut().and_then(|slide| slide.step(dt)) else {
            return;
        };
        self.slide = None;
        match settled {
            Settled::Closed => self.overlay = Overlay::None,
            Settled::Open => match &mut self.overlay {
                Overlay::Clock { until, opened } => {
                    *until = now + clock::CLOCK_MS;
                    *opened = Some(now);
                }
                Overlay::Panel(panel) => panel.touch(now),
                _ => {}
            },
        }
    }

    fn draw(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        let now = self.now();
        self.step_slide(now);
        self.last_draw = now;
        if let Some(gesture) = self.gestures.poll(now) {
            self.on_gesture(gesture, event_loop);
        }
        if now >= self.settings_due {
            self.load_settings();
        }
        self.expire(now);
        let local = chrono::Local::now();
        let minute = local.hour() * 60 + local.minute();
        let busy = !matches!(self.face.state(), State::Idle | State::Offline);
        self.screen = self.night.update(&self.settings, minute, busy, now);
        self.power.set(self.screen != Screen::Dark);
        self.face.set_sleeping(self.screen != Screen::Awake);
        if self.screen != Screen::Awake {
            self.overlay = Overlay::None;
            self.slide = None;
            self.cat = None;
        }

        let frame = self.face.frame(now);
        let hold = self.gestures.hold(now);
        let Some(gfx) = self.gfx.as_mut() else {
            return Ok(());
        };
        let size = gfx.window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        if gfx.painter.as_ref().map(Painter::size) != Some((size.width, size.height)) {
            gfx.surface
                .resize(width, height)
                .map_err(|e| anyhow::anyhow!("resize surface: {e}"))?;
            gfx.painter = Painter::new(size.width, size.height);
            gfx.layer = None;
        }
        let sheet_open = matches!(
            self.overlay,
            Overlay::Clock { .. } | Overlay::Panel(_) | Overlay::Camera { .. }
        );
        if sheet_open && gfx.layer.is_none() {
            gfx.layer = Painter::new(size.width, size.height);
        }
        let Some(painter) = gfx.painter.as_mut() else {
            return Ok(());
        };
        let mut sheet_animating = false;
        if self.screen == Screen::Dark {
            painter.pixmap_mut().fill(tiny_skia::Color::BLACK);
        } else {
            painter.paint(&frame.scene);
            if let (Some(subtitle), Some(text)) = (&self.subtitle, self.text.as_mut()) {
                subtitle.draw(painter, text);
            }
            if let Some((photo, _)) = &self.cat {
                camera::draw_fit(painter, photo, 380.0, 330.0, 520.0, 360.0);
            }
            if let Overlay::Menu(menu) = &self.overlay {
                menu.draw(painter, self.text.as_mut());
            }
            if let (true, Some(layer)) = (sheet_open, gfx.layer.as_mut()) {
                let reveal = clock::Reveal {
                    opened: match &self.overlay {
                        Overlay::Clock { opened, .. } => *opened,
                        _ => None,
                    },
                    weather_at: self.weather.as_ref().map(|(at, _)| *at),
                    now,
                };
                sheet_animating = draw_sheet(
                    layer,
                    &self.overlay,
                    self.text.as_mut(),
                    self.dots.as_mut(),
                    local,
                    self.weather.as_ref().map(|(_, w)| w),
                    &reveal,
                );
                let (dx, dy) = self
                    .slide
                    .map_or((0, 0), |slide| slide.offset(size.width, size.height));
                let paint = tiny_skia::PixmapPaint::default();
                painter.pixmap_mut().draw_pixmap(
                    dx,
                    dy,
                    layer.pixmap_mut().as_ref(),
                    &paint,
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            if let Some((x, y, progress)) = hold {
                ui::draw_hold_ring(painter, x, y, progress);
            }
        }
        let mut buffer = gfx
            .surface
            .buffer_mut()
            .map_err(|e| anyhow::anyhow!("buffer: {e}"))?;
        // While the brightness slider moves, preview its level.
        let brightness = match (&self.overlay, self.slider_drag) {
            (Overlay::Panel(panel), Some((_, Slider::Brightness))) => {
                panel.level(Slider::Brightness)
            }
            _ => None,
        }
        .unwrap_or(self.settings.brightness);
        painter.copy_into(&mut buffer, brightness);
        gfx.window.pre_present_notify();
        buffer
            .present()
            .map_err(|e| anyhow::anyhow!("present: {e}"))?;

        let animating = (frame.animating && self.screen != Screen::Dark)
            || hold.is_some()
            || self.slide.is_some()
            || sheet_animating;
        if animating {
            // Throttled to the compositor's frame callbacks.
            gfx.window.request_redraw();
            self.wake_at = None;
        } else {
            let wake = self.next_deadline(frame.wake_at);
            let wait = Duration::from_secs_f64(((wake - now) / 1000.0).clamp(0.0, 3600.0));
            self.wake_at = Some(Instant::now() + wait);
        }
        Ok(())
    }

    fn redraw(&self) {
        if let Some(gfx) = &self.gfx {
            gfx.window.request_redraw();
        }
    }

    fn subtitles_on(&self) -> bool {
        self.subtitles_allowed && self.settings.subtitles
    }
}

/// Paint the clock, panel or camera on `layer` (opaque, full window).
/// Returns true while the sheet animates by itself (the clock lighting up).
fn draw_sheet(
    layer: &mut Painter,
    overlay: &Overlay,
    text: Option<&mut Text>,
    dots: Option<&mut Text>,
    local: chrono::DateTime<chrono::Local>,
    weather: Option<&clock::Weather>,
    reveal: &clock::Reveal,
) -> bool {
    match overlay {
        Overlay::Clock { .. } => {
            layer.pixmap_mut().fill(tiny_skia::Color::BLACK);
            // The system font is the fallback if Doto did not load.
            if let Some(font) = dots.or(text) {
                return clock::draw(layer, font, local, weather, reveal);
            }
        }
        Overlay::Panel(panel) => {
            layer.pixmap_mut().fill(tiny_skia::Color::BLACK);
            panel.draw(layer, text);
        }
        Overlay::Camera {
            frame,
            switcher,
            failed,
            ..
        } => {
            layer.pixmap_mut().fill(tiny_skia::Color::BLACK);
            if let Some(frame) = frame {
                camera::draw_fit(layer, frame, 0.0, 0.0, bmo_face::VIEW_W, bmo_face::VIEW_H);
            }
            if let Some(text) = text {
                if frame.is_none() {
                    switcher.draw_notice(layer, text, *failed);
                }
                switcher.draw(layer, text);
            }
        }
        Overlay::None | Overlay::Menu(_) => {}
    }
    false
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
            Event::Connected | Event::SettingsChanged => self.load_settings(),
            Event::State(state) => self.face.set_state(state, now),
            Event::Speak(timeline, text) => {
                if self.subtitles_on() {
                    let duration = timeline.duration_ms + self.lipsync_ms;
                    if let Some(subtitle) = text.and_then(|t| Subtitle::said(&t, now, duration)) {
                        self.subtitle = Some(subtitle);
                    }
                }
                self.face.speak(timeline, self.lipsync_ms, now);
            }
            Event::Heard(text) => {
                if self.subtitles_on() {
                    self.subtitle = Subtitle::heard(&text, now);
                }
            }
            Event::Disconnected => self.face.set_state(State::Offline, now),
            Event::Reply(text) => {
                if let Overlay::Panel(panel) = &mut self.overlay {
                    panel.set_message(text, now);
                }
            }
            Event::SettingsLoaded(settings) => self.settings = settings,
            Event::WeatherLoaded(weather) => {
                if let Some(weather) = weather {
                    self.weather = Some((now, weather));
                }
            }
            Event::PanelLoaded(data) => {
                if let Overlay::Panel(panel) = &mut self.overlay {
                    // Keep the level under a finger that is still sliding.
                    let held = self
                        .slider_drag
                        .and_then(|(_, slider)| Some((slider, panel.level(slider)?)));
                    panel.set_data(data);
                    if let Some((slider, level)) = held {
                        panel.hold(slider, level);
                    }
                }
            }
            Event::PanelResult(message) => {
                if let Overlay::Panel(panel) = &mut self.overlay {
                    panel.set_message(message, now);
                    self.load_panel();
                }
            }
            Event::Cat => {
                if self.screen == Screen::Awake && matches!(self.overlay, Overlay::None) {
                    self.load_cat_photo();
                }
            }
            Event::CatPhoto(photo) => {
                if self.screen == Screen::Awake {
                    self.cat = Some((photo, now + CAT_MS));
                    self.face.react(Reaction::Surprised, now);
                }
            }
            Event::CameraFrame(id, next) => {
                if let Overlay::Camera {
                    frame,
                    switcher,
                    failed,
                    ..
                } = &mut self.overlay
                    && switcher.current() == id
                {
                    *frame = Some(next);
                    *failed = false;
                }
            }
            Event::CameraFailed(id) => {
                if let Overlay::Camera {
                    frame,
                    switcher,
                    failed,
                    ..
                } = &mut self.overlay
                    && switcher.current() == id
                {
                    if switcher.several() {
                        // Stay, so another camera can be picked.
                        *frame = None;
                        *failed = true;
                    } else {
                        self.close_sheet();
                    }
                }
            }
            Event::CamerasLoaded(list) => {
                if let Overlay::Camera { switcher, .. } = &mut self.overlay
                    && let Some(fallback) = switcher.set_cameras(list)
                {
                    self.switch_camera(&fallback);
                }
            }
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
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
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
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(ansi)
        .init();

    let url = std::env::var("BMO_FACE_WS").unwrap_or_else(|_| DEFAULT_WS.to_string());
    let lipsync_ms = match std::env::var("BMO_FACE_LIPSYNC_MS") {
        Ok(value) => value.trim().parse().unwrap_or_else(|_| {
            tracing::warn!(
                value,
                "BMO_FACE_LIPSYNC_MS is not a number; using the default"
            );
            DEFAULT_LIPSYNC_MS
        }),
        Err(_) => DEFAULT_LIPSYNC_MS,
    };
    let windowed = std::env::var("BMO_FACE_WINDOWED").is_ok_and(|v| v == "1");
    let subtitles_allowed = std::env::var("BMO_FACE_SUBTITLES").map_or(true, |v| v != "0");
    let font = std::env::var("BMO_FACE_FONT")
        .map_or_else(|_| PathBuf::from(text::DEFAULT_FONT), PathBuf::from);
    let text = match Text::load(&font) {
        Ok(text) => Some(text),
        Err(error) => {
            tracing::warn!(%error, "menus will have no labels");
            None
        }
    };

    let wlopm =
        std::env::var("BMO_FACE_WLOPM").unwrap_or_else(|_| power::DEFAULT_WLOPM.to_string());
    let output = std::env::var("BMO_FACE_OUTPUT").unwrap_or_else(|_| "*".to_string());
    let mut power = Power::spawn(wlopm, output);
    // A previous run may have died with the screen off.
    power.set(true);

    let dots = Text::dots()
        .inspect_err(|error| tracing::warn!(%error, "the clock falls back to the system font"))
        .ok();

    let event_loop = EventLoop::<Event>::with_user_event()
        .build()
        .context("event loop")?;
    let proxy = event_loop.create_proxy();
    let api = Api::from_ws_url(&url);
    let outbox = link::spawn(url, proxy.clone()).context("start the BMO link thread")?;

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
        text,
        dots,
        outbox,
        api,
        proxy,
        settings: FaceSettings::default(),
        settings_due: SETTINGS_EVERY_MS,
        subtitles_allowed,
        night: Night::default(),
        screen: Screen::Awake,
        subtitle: None,
        overlay: Overlay::None,
        weather: None,
        cat: None,
        slide: None,
        pending_tap: None,
        slider_drag: None,
        power,
        camera_choice: camera::MAIN_ID.to_string(),
        last_draw: 0.0,
        failed: None,
    };
    event_loop.run_app(&mut app).context("event loop")?;
    match app.failed {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
