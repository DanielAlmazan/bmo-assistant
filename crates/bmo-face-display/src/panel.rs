//! Quick panel (swipe down): routines, lights by room and a few settings,
//! as big buttons. Routines and lights are sent to BMO as chat orders, so
//! they go through the same resolver, chime and problem replies as voice;
//! settings are patched through `/api/settings`, the volume slider sets
//! the system volume through `/api/volume` and the brightness slider the
//! `face_brightness_percent` setting.

use bmo_face::Color;
use serde_json::Value;
use tiny_skia::{FillRule, PathBuilder, Rect, Transform};

use crate::painter::{Painter, solid};
use crate::text::Text;

/// The panel closes after this long without a touch.
pub const PANEL_IDLE_MS: f64 = 15_000.0;

const MAX_SCENES: usize = 6;
const MAX_ROOMS: usize = 5;

const BG: Color = Color::hex(0x10201A);
const BUTTON: Color = Color::hex(0x2B4A3C);
const ON: Color = Color::hex(0x3BB4A5);
const OFF: Color = Color::hex(0x55615B);
const TEXT: Color = Color::hex(0xFFFFFF);
const TITLE: Color = Color::hex(0xC9E4C3);
const KNOB: Color = Color::hex(0xFFFFFF);

/// Slider tracks, view units: left end, right end.
const SLIDER_X0: f64 = 985.0;
const SLIDER_X1: f64 = 1210.0;
/// How far above/below the track a press still grabs a slider (less than
/// half the gap between the two tracks).
const SLIDER_GRAB: f64 = 44.0;
/// Lowest brightness the slider allows (never a black screen).
pub const MIN_BRIGHTNESS: f64 = 0.1;

/// One of the panel's sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    /// System volume (`/api/volume`).
    Volume,
    /// Face brightness (`face_brightness_percent`).
    Brightness,
}

impl Slider {
    /// Centre line of the track, view units.
    fn y(self) -> f64 {
        match self {
            Self::Volume => 540.0,
            Self::Brightness => 630.0,
        }
    }

    fn label(self, level: f64) -> String {
        let percent = (level * 100.0).round();
        match self {
            Self::Volume => format!("Volumen {percent} %"),
            Self::Brightness => format!("Brillo {percent} %"),
        }
    }

    fn min(self) -> f64 {
        match self {
            Self::Volume => 0.0,
            Self::Brightness => MIN_BRIGHTNESS,
        }
    }
}

/// A toggle in the «Ajustes» column.
#[derive(Clone, Debug, PartialEq)]
pub struct Toggle {
    /// Field in `/api/settings`.
    pub key: &'static str,
    /// Label on the button.
    pub label: &'static str,
    /// Current value.
    pub on: bool,
}

/// What the panel shows, from `/api/catalog` and `/api/settings`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelData {
    /// Enabled routines, in catalogue order.
    pub scenes: Vec<String>,
    /// Rooms that have at least one light.
    pub rooms: Vec<String>,
    /// Settings toggles.
    pub toggles: Vec<Toggle>,
    /// System volume `0..=1`, `None` when it could not be read.
    pub volume: Option<f64>,
    /// Face brightness `0.1..=1`.
    pub brightness: f64,
}

impl PanelData {
    fn level(&self, slider: Slider) -> Option<f64> {
        match slider {
            Slider::Volume => self.volume,
            Slider::Brightness => Some(self.brightness),
        }
    }

    fn set_level(&mut self, slider: Slider, level: f64) {
        match slider {
            Slider::Volume => self.volume = Some(level),
            Slider::Brightness => self.brightness = level,
        }
    }
}

impl PanelData {
    /// Build from the API replies (`volume` is `GET /api/volume`, if it
    /// answered).
    pub fn from_api(catalog: &Value, settings: &Value, volume: Option<&Value>) -> Self {
        let catalog = &catalog["catalog"];
        let scenes = catalog["scenes"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|s| s.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                    .filter_map(|s| s.get("name")?.as_str().map(str::to_owned))
                    .take(MAX_SCENES)
                    .collect()
            })
            .unwrap_or_default();
        let lights: Vec<&Value> = catalog["devices"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|d| {
                        d.get("kind")
                            .and_then(Value::as_str)
                            .is_none_or(|k| k == "light")
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rooms = catalog["rooms"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter_map(|r| r.get("name")?.as_str())
                    .filter(|room| {
                        lights
                            .iter()
                            .any(|d| d.get("room").and_then(Value::as_str) == Some(room))
                    })
                    .map(str::to_owned)
                    .take(MAX_ROOMS)
                    .collect()
            })
            .unwrap_or_default();
        let settings = &settings["settings"];
        let toggle = |key: &'static str, label: &'static str| Toggle {
            key,
            label,
            on: settings.get(key).and_then(Value::as_bool).unwrap_or(false),
        };
        Self {
            scenes,
            rooms,
            toggles: vec![
                toggle("cat_detection", "Detectar gatos"),
                toggle("cat_alerts", "Avisos de gatos"),
                toggle("confirm_chime", "Sonido «tilín»"),
                toggle("face_subtitles", "Subtítulos"),
            ],
            volume: volume
                .and_then(|v| v.get("volume")?.as_f64())
                .map(|v| v.clamp(0.0, 1.0)),
            brightness: settings
                .get("face_brightness_percent")
                .and_then(Value::as_f64)
                .map_or(1.0, |p| (p / 100.0).clamp(MIN_BRIGHTNESS, 1.0)),
        }
    }
}

/// What a tap on the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Run a routine.
    Scene(String),
    /// Lights of a room, or all of them (`None`), on or off.
    Lights(Option<String>, bool),
    /// Flip a setting.
    Toggle(&'static str, bool),
    /// Tap outside the buttons: close.
    Close,
    /// Tap on the panel but not on a button.
    Nothing,
}

#[derive(Clone, Debug)]
struct Button {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    label: String,
    color: Color,
    action: Action,
}

/// The open panel.
#[derive(Clone, Debug)]
pub struct Panel {
    last_touch: f64,
    data: Option<PanelData>,
    message: Option<String>,
}

impl Panel {
    /// Open at `now`; data arrives later.
    pub fn open(now: f64) -> Self {
        Self {
            last_touch: now,
            data: None,
            message: None,
        }
    }

    /// Data arrived (or changed).
    pub fn set_data(&mut self, data: PanelData) {
        self.data = Some(data);
    }

    /// Show a short line at the bottom (BMO's reply, an error).
    pub fn set_message(&mut self, message: impl Into<String>, now: f64) {
        self.message = Some(message.into());
        self.last_touch = now;
    }

    /// The slider a press at view `(x, y)` grabs, if any.
    pub fn on_slider(&self, x: f64, y: f64) -> Option<Slider> {
        let data = self.data.as_ref()?;
        if !(SLIDER_X0 - 30.0..=SLIDER_X1 + 30.0).contains(&x) {
            return None;
        }
        [Slider::Volume, Slider::Brightness]
            .into_iter()
            .find(|s| data.level(*s).is_some() && (y - s.y()).abs() <= SLIDER_GRAB)
    }

    /// Move `slider` to view `x`; returns the new level (`0..=1`, in steps
    /// of 1 %, never under the slider's minimum).
    pub fn slide(&mut self, slider: Slider, x: f64, now: f64) -> Option<f64> {
        self.last_touch = now;
        let data = self.data.as_mut()?;
        let level = ((x - SLIDER_X0) / (SLIDER_X1 - SLIDER_X0)).clamp(slider.min(), 1.0);
        let level = (level * 100.0).round() / 100.0;
        data.set_level(slider, level);
        Some(level)
    }

    /// `slider`'s level, if known.
    pub fn level(&self, slider: Slider) -> Option<f64> {
        self.data.as_ref()?.level(slider)
    }

    /// Keep `level` on `slider` (fresh data arrived mid-slide).
    pub fn hold(&mut self, slider: Slider, level: f64) {
        if let Some(data) = self.data.as_mut() {
            data.set_level(slider, level);
        }
    }

    /// Restart the idle timer (it has just finished opening).
    pub fn touch(&mut self, now: f64) {
        self.last_touch = now;
    }

    /// When it closes by itself.
    pub fn deadline(&self) -> f64 {
        self.last_touch + PANEL_IDLE_MS
    }

    /// A tap at view `(x, y)`.
    pub fn tap(&mut self, x: f64, y: f64, now: f64) -> Action {
        self.last_touch = now;
        if !(20.0..=1260.0).contains(&x) || !(20.0..=700.0).contains(&y) {
            return Action::Close;
        }
        self.buttons()
            .into_iter()
            .find(|b| (b.x..=b.x + b.w).contains(&x) && (b.y..=b.y + b.h).contains(&y))
            .map_or(Action::Nothing, |b| b.action)
    }

    fn buttons(&self) -> Vec<Button> {
        let Some(data) = &self.data else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let (top, h, gap) = (130.0, 72.0, 12.0);
        for (i, scene) in data.scenes.iter().enumerate() {
            out.push(Button {
                x: 50.0,
                y: top + (h + gap) * i as f64,
                w: 360.0,
                h,
                label: scene.clone(),
                color: BUTTON,
                action: Action::Scene(scene.clone()),
            });
        }
        let rooms = std::iter::once(None).chain(data.rooms.iter().cloned().map(Some));
        for (i, room) in rooms.enumerate().take(MAX_ROOMS + 1) {
            let y = top + (h + gap) * i as f64 * 0.86;
            let label = room.clone().unwrap_or_else(|| "Todas".to_string());
            out.push(Button {
                x: 430.0,
                y,
                w: 180.0,
                h: h * 0.8,
                label,
                color: BG,
                action: Action::Nothing,
            });
            for (dx, on, text) in [(615.0, true, "Encender"), (775.0, false, "Apagar")] {
                out.push(Button {
                    x: dx,
                    y,
                    w: 150.0,
                    h: h * 0.8,
                    label: text.to_string(),
                    color: if on { ON } else { OFF },
                    action: Action::Lights(room.clone(), on),
                });
            }
        }
        for (i, toggle) in data.toggles.iter().enumerate() {
            out.push(Button {
                x: 945.0,
                y: top + (h + gap) * i as f64,
                w: 305.0,
                h,
                label: toggle.label.to_string(),
                color: if toggle.on { ON } else { OFF },
                action: Action::Toggle(toggle.key, !toggle.on),
            });
        }
        out
    }

    /// Draw the panel over the face.
    pub fn draw(&self, painter: &mut Painter, text: Option<&mut Text>) {
        let view = painter.view();
        let transform = view.transform();
        {
            let pixmap = painter.pixmap_mut();
            if let Some(all) =
                Rect::from_xywh(0.0, 0.0, pixmap.width() as f32, pixmap.height() as f32)
            {
                pixmap.fill_rect(all, &solid(BG, 1.0), Transform::identity(), None);
            }
        }
        let buttons = self.buttons();
        for b in &buttons {
            if b.color == BG {
                continue;
            }
            if let Some(path) = rounded(b.x, b.y, b.w, b.h, 18.0) {
                painter.pixmap_mut().fill_path(
                    &path,
                    &solid(b.color, 1.0),
                    FillRule::Winding,
                    transform,
                    None,
                );
            }
        }
        let sliders: Vec<(Slider, f64)> = [Slider::Volume, Slider::Brightness]
            .into_iter()
            .filter_map(|s| Some((s, self.level(s)?)))
            .collect();
        for (slider, level) in &sliders {
            draw_slider(painter, slider.y(), *level);
        }
        let Some(text) = text else { return };
        let px = |size: f64| (size * view.scale) as f32;
        let pixmap = painter.pixmap_mut();
        for (x, title) in [(230.0, "Rutinas"), (675.0, "Luces"), (1097.0, "Ajustes")] {
            let (cx, y) = view.to_px(x, 95.0);
            text.draw_centered(pixmap, title, px(34.0), cx, y, TITLE);
        }
        for b in &buttons {
            let size = if b.w <= 150.0 {
                23.0
            } else if b.w <= 180.0 {
                26.0
            } else {
                28.0
            };
            let max = (b.w - 20.0) * view.scale;
            let label = fit(text, &b.label, px(size), max as f32);
            let (cx, y) = view.to_px(b.x + b.w / 2.0, b.y + b.h / 2.0 + size * 0.36);
            text.draw_centered(pixmap, &label, px(size), cx, y, TEXT);
        }
        for (slider, level) in &sliders {
            let (cx, y) = view.to_px((SLIDER_X0 + SLIDER_X1) / 2.0, slider.y() - 30.0);
            text.draw_centered(pixmap, &slider.label(*level), px(26.0), cx, y, TITLE);
        }
        let status = match (&self.data, &self.message) {
            (None, _) => Some("Cargando…"),
            (_, Some(message)) => Some(message.as_str()),
            (Some(data), None) if data.scenes.is_empty() && data.rooms.is_empty() => {
                Some("No hay rutinas ni luces en el catálogo")
            }
            _ => None,
        };
        if let Some(status) = status {
            let label = fit(text, status, px(30.0), (1180.0 * view.scale) as f32);
            let (cx, y) = view.to_px(640.0, 690.0);
            text.draw_centered(pixmap, &label, px(30.0), cx, y, TITLE);
        }
    }
}

/// A slider track at `y`, filled up to `level`, with a round knob.
fn draw_slider(painter: &mut Painter, y: f64, level: f64) {
    let transform = painter.view().transform();
    let pixmap = painter.pixmap_mut();
    let (h, r) = (16.0, 8.0);
    let knob_x = SLIDER_X0 + (SLIDER_X1 - SLIDER_X0) * level;
    for (x0, x1, color) in [(SLIDER_X0, SLIDER_X1, OFF), (SLIDER_X0, knob_x, ON)] {
        if x1 - x0 < 1.0 {
            continue;
        }
        if let Some(path) = rounded(x0, y - h / 2.0, x1 - x0, h, r) {
            pixmap.fill_path(
                &path,
                &solid(color, 1.0),
                FillRule::Winding,
                transform,
                None,
            );
        }
    }
    if let Some(knob) = PathBuilder::from_circle(knob_x as f32, y as f32, 24.0) {
        pixmap.fill_path(&knob, &solid(KNOB, 1.0), FillRule::Winding, transform, None);
    }
}

/// `label`, shortened with «…» until it fits `max` pixels.
pub(crate) fn fit(text: &mut Text, label: &str, px: f32, max: f32) -> String {
    if text.width(label, px) <= max {
        return label.to_string();
    }
    let mut chars: Vec<char> = label.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        if text.width(&candidate, px) <= max {
            return candidate;
        }
    }
    "…".to_string()
}

/// A rounded rectangle path in view units.
pub(crate) fn rounded(x: f64, y: f64, w: f64, h: f64, r: f64) -> Option<tiny_skia::Path> {
    let (x0, y0, x1, y1, r) = (x as f32, y as f32, (x + w) as f32, (y + h) as f32, r as f32);
    let mut b = PathBuilder::new();
    b.move_to(x0 + r, y0);
    b.line_to(x1 - r, y0);
    b.quad_to(x1, y0, x1, y0 + r);
    b.line_to(x1, y1 - r);
    b.quad_to(x1, y1, x1 - r, y1);
    b.line_to(x0 + r, y1);
    b.quad_to(x0, y1, x0, y1 - r);
    b.line_to(x0, y0 + r);
    b.quad_to(x0, y0, x0 + r, y0);
    b.close();
    b.finish()
}

/// The chat order that switches lights, as BMO's resolver understands it.
pub fn lights_order(room: Option<&str>, on: bool) -> String {
    let verb = if on { "Enciende" } else { "Apaga" };
    match room {
        Some(room) => format!("{verb} las luces del {room}"),
        None => format!("{verb} todas las luces"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> PanelData {
        let catalog = serde_json::json!({"catalog": {
            "rooms": [{"name": "pasillo"}, {"name": "Despacho"}],
            "devices": [{"name": "luz pasillo", "room": "pasillo"}, {"name": "enchufe", "room": "Despacho", "kind": "plug"}],
            "scenes": [{"name": "Buenas noches"}, {"name": "Cine", "enabled": false}]
        }});
        let settings = serde_json::json!({"settings": {"cat_detection": true, "cat_alerts": false, "face_brightness_percent": 50}});
        let volume = serde_json::json!({"volume": 0.23, "muted": false});
        PanelData::from_api(&catalog, &settings, Some(&volume))
    }

    #[test]
    fn keeps_enabled_routines_and_rooms_with_lights() {
        let d = data();
        assert_eq!(d.scenes, vec!["Buenas noches"]);
        assert_eq!(d.rooms, vec!["pasillo"]);
        assert!(d.toggles[0].on && !d.toggles[1].on);
    }

    #[test]
    fn taps_map_to_actions() {
        let mut p = Panel::open(0.0);
        assert_eq!(p.tap(200.0, 160.0, 1.0), Action::Nothing, "no data yet");
        p.set_data(data());
        assert_eq!(
            p.tap(200.0, 160.0, 2.0),
            Action::Scene("Buenas noches".into())
        );
        assert_eq!(p.tap(700.0, 150.0, 3.0), Action::Lights(None, true));
        assert_eq!(p.tap(850.0, 150.0, 4.0), Action::Lights(None, false));
        assert_eq!(
            p.tap(1000.0, 230.0, 5.0),
            Action::Toggle("cat_alerts", true)
        );
        assert_eq!(p.tap(5.0, 5.0, 6.0), Action::Close);
        assert_eq!(p.deadline(), 6.0 + PANEL_IDLE_MS);
    }

    #[test]
    fn the_sliders_follow_the_finger() {
        let mut p = Panel::open(0.0);
        let (vol, bright) = (Slider::Volume.y(), Slider::Brightness.y());
        assert_eq!(p.on_slider(1100.0, vol), None, "no data yet");
        p.set_data(data());
        assert_eq!(p.level(Slider::Volume), Some(0.23));
        assert_eq!(p.level(Slider::Brightness), Some(0.5));
        assert_eq!(p.on_slider(1100.0, vol + 30.0), Some(Slider::Volume));
        assert_eq!(p.on_slider(1100.0, bright - 30.0), Some(Slider::Brightness));
        assert_eq!(p.on_slider(1100.0, 300.0), None, "the toggles are above");
        assert_eq!(p.slide(Slider::Volume, SLIDER_X0 - 40.0, 1.0), Some(0.0));
        assert_eq!(p.slide(Slider::Volume, SLIDER_X1 + 40.0, 2.0), Some(1.0));
        let middle = (SLIDER_X0 + SLIDER_X1) / 2.0;
        assert_eq!(p.slide(Slider::Volume, middle, 3.0), Some(0.5));
        assert_eq!(p.deadline(), 3.0 + PANEL_IDLE_MS);
        assert_eq!(
            p.slide(Slider::Brightness, SLIDER_X0 - 40.0, 4.0),
            Some(MIN_BRIGHTNESS),
            "never black"
        );
        let none = PanelData::from_api(&serde_json::json!({}), &serde_json::json!({}), None);
        assert_eq!(none.volume, None);
        assert_eq!(none.brightness, 1.0);
        // The toggles end above the first slider's grab zone.
        let last = 130.0 + 84.0 * 3.0 + 72.0;
        assert!(last < vol - SLIDER_GRAB);
        assert!(vol + SLIDER_GRAB < bright - SLIDER_GRAB);
    }

    #[test]
    fn light_orders_read_naturally() {
        assert_eq!(
            lights_order(Some("pasillo"), true),
            "Enciende las luces del pasillo"
        );
        assert_eq!(lights_order(None, false), "Apaga todas las luces");
    }
}
