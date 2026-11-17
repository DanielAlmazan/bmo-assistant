//! Overlays drawn on top of the face: the long-press progress ring and
//! the long-press menu. Layout is in view units (1280×720).

use bmo_face::Color;
use tiny_skia::{FillRule, LineCap, PathBuilder, Rect, Stroke};

use crate::painter::{Painter, solid};
use crate::text::Text;

/// The menu closes by itself after this long without a choice.
pub const MENU_TIMEOUT_MS: f64 = 10_000.0;

const PANEL: Area = Area {
    x: 290.0,
    y: 150.0,
    w: 700.0,
    h: 420.0,
};
const DESKTOP_BUTTON: Area = Area {
    x: 350.0,
    y: 270.0,
    w: 580.0,
    h: 120.0,
};
const CANCEL_BUTTON: Area = Area {
    x: 350.0,
    y: 415.0,
    w: 580.0,
    h: 120.0,
};

const PANEL_BG: Color = Color::hex(0xF4FBF2);
const TITLE: Color = Color::hex(0x1B2B22);
const PRIMARY: Color = Color::hex(0x396337);
const PRIMARY_TEXT: Color = Color::hex(0xFFFFFF);
const SECONDARY: Color = Color::hex(0xDCEBD8);

/// What a tap on the open menu hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// «Ir al escritorio».
    Desktop,
    /// «Cancelar».
    Cancel,
    /// The panel, between buttons: ignore.
    Panel,
    /// Outside the panel: close.
    Outside,
}

#[derive(Clone, Copy, Debug)]
struct Area {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Area {
    fn contains(&self, x: f64, y: f64) -> bool {
        (self.x..=self.x + self.w).contains(&x) && (self.y..=self.y + self.h).contains(&y)
    }
}

/// The long-press menu.
#[derive(Clone, Copy, Debug)]
pub struct Menu {
    opened_at: f64,
}

impl Menu {
    /// Open the menu at `now`.
    pub fn open(now: f64) -> Self {
        Self { opened_at: now }
    }

    /// When it closes by itself.
    pub fn deadline(&self) -> f64 {
        self.opened_at + MENU_TIMEOUT_MS
    }

    /// What a tap at view position `(x, y)` hit.
    pub fn hit(&self, x: f64, y: f64) -> Hit {
        if DESKTOP_BUTTON.contains(x, y) {
            Hit::Desktop
        } else if CANCEL_BUTTON.contains(x, y) {
            Hit::Cancel
        } else if PANEL.contains(x, y) {
            Hit::Panel
        } else {
            Hit::Outside
        }
    }

    /// Draw the dimmed backdrop, the panel and both buttons.
    pub fn draw(&self, painter: &mut Painter, text: Option<&mut Text>) {
        let view = painter.view();
        let transform = view.transform();
        let pixmap = painter.pixmap_mut();
        let (w, h) = (pixmap.width() as f32, pixmap.height() as f32);
        if let Some(backdrop) = Rect::from_xywh(0.0, 0.0, w, h) {
            pixmap.fill_rect(
                backdrop,
                &solid(Color::INK, 0.45),
                tiny_skia::Transform::identity(),
                None,
            );
        }
        for (area, radius, fill) in [
            (PANEL, 40.0, PANEL_BG),
            (DESKTOP_BUTTON, 28.0, PRIMARY),
            (CANCEL_BUTTON, 28.0, SECONDARY),
        ] {
            if let Some(path) = rounded_rect(area, radius) {
                pixmap.fill_path(&path, &solid(fill, 1.0), FillRule::Winding, transform, None);
            }
        }
        let Some(text) = text else { return };
        let label = |area: Area| view.to_px(area.x + area.w / 2.0, area.y + area.h / 2.0 + 15.0);
        let size = (42.0 * view.scale) as f32;
        let (cx, baseline) = view.to_px(PANEL.x + PANEL.w / 2.0, PANEL.y + 78.0);
        text.draw_centered(pixmap, "¿Qué quieres hacer?", size, cx, baseline, TITLE);
        let (cx, baseline) = label(DESKTOP_BUTTON);
        text.draw_centered(pixmap, "Ir al escritorio", size, cx, baseline, PRIMARY_TEXT);
        let (cx, baseline) = label(CANCEL_BUTTON);
        text.draw_centered(pixmap, "Cancelar", size, cx, baseline, TITLE);
    }
}

/// Progress ring around a finger held still: fills clockwise from the top
/// while the long press builds up. Hidden for the first moments so plain
/// taps never flash it.
pub fn draw_hold_ring(painter: &mut Painter, x: f64, y: f64, progress: f64) {
    const SHOW_AFTER: f64 = 0.15;
    if progress < SHOW_AFTER {
        return;
    }
    let p = (progress - SHOW_AFTER) / (1.0 - SHOW_AFTER);
    let transform = painter.view().transform();
    let radius = 72.0;
    let steps = ((p * 64.0).ceil() as usize).max(1);
    let mut builder = PathBuilder::new();
    for i in 0..=steps {
        let angle =
            -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * p * i as f64 / steps as f64;
        let (px, py) = (
            (x + radius * angle.cos()) as f32,
            (y + radius * angle.sin()) as f32,
        );
        if i == 0 {
            builder.move_to(px, py)
        } else {
            builder.line_to(px, py)
        }
    }
    let Some(path) = builder.finish() else { return };
    let stroke = Stroke {
        width: 14.0,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    painter
        .pixmap_mut()
        .stroke_path(&path, &solid(Color::INK, 0.55), &stroke, transform, None);
}

fn rounded_rect(a: Area, r: f64) -> Option<tiny_skia::Path> {
    let (x0, y0, x1, y1) = (
        a.x as f32,
        a.y as f32,
        (a.x + a.w) as f32,
        (a.y + a.h) as f32,
    );
    let r = r as f32;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_land_on_the_right_button() {
        let menu = Menu::open(0.0);
        assert_eq!(menu.hit(640.0, 330.0), Hit::Desktop);
        assert_eq!(menu.hit(640.0, 475.0), Hit::Cancel);
        assert_eq!(menu.hit(640.0, 200.0), Hit::Panel);
        assert_eq!(menu.hit(100.0, 100.0), Hit::Outside);
        assert_eq!(menu.deadline(), MENU_TIMEOUT_MS);
    }

    /// Renders the menu over the face into a PPM image for a visual check:
    /// `BMO_FACE_PREVIEW=/path/menu.ppm cargo test -p bmo-face-display -- --ignored`.
    #[test]
    #[ignore = "writes a preview image"]
    fn preview_menu() {
        let Ok(path) = std::env::var("BMO_FACE_PREVIEW") else {
            return;
        };
        let mut painter = Painter::new(800, 450).unwrap_or_else(|| panic!("pixmap"));
        painter.paint(&bmo_face::Face::new(0.0, 1).frame(0.0).scene);
        draw_hold_ring(&mut painter, 200.0, 560.0, 0.6);
        let mut text = Text::load(std::path::Path::new(crate::text::DEFAULT_FONT)).ok();
        Menu::open(0.0).draw(&mut painter, text.as_mut());
        let (w, h) = painter.size();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for px in painter.pixmap_mut().data().chunks_exact(4) {
            ppm.extend_from_slice(&px[..3]);
        }
        if let Err(error) = std::fs::write(&path, ppm) {
            panic!("write {path}: {error}");
        }
    }

    /// Renders every overlay into PPM images for a visual check:
    /// `BMO_FACE_PREVIEW_DIR=/tmp/x cargo test -p bmo-face-display -- --ignored`.
    #[test]
    #[ignore = "writes preview images"]
    fn preview_screens() {
        use crate::{clock, panel, subtitle::Subtitle};
        use chrono::Timelike;
        let Ok(dir) = std::env::var("BMO_FACE_PREVIEW_DIR") else {
            return;
        };
        let mut text = Text::load(std::path::Path::new(crate::text::DEFAULT_FONT))
            .unwrap_or_else(|e| panic!("{e}"));
        let save = |name: &str, painter: &mut Painter| {
            let (w, h) = painter.size();
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for px in painter.pixmap_mut().data().chunks_exact(4) {
                ppm.extend_from_slice(&px[..3]);
            }
            if let Err(error) = std::fs::write(format!("{dir}/{name}.ppm"), ppm) {
                panic!("write {name}: {error}");
            }
        };
        let face_after = |setup: &dyn Fn(&mut bmo_face::Face)| {
            let mut face = bmo_face::Face::new(0.0, 3);
            setup(&mut face);
            let mut frame = face.frame(0.0);
            for i in 1..40 {
                frame = face.frame(f64::from(i) * 16.0);
            }
            frame.scene
        };
        let mut painter = Painter::new(800, 450).unwrap_or_else(|| panic!("pixmap"));

        painter.paint(&face_after(&|_| {}));
        if let Some(s) = Subtitle::said(
            "Son las cinco y veinte de la tarde. ¿Quieres que encienda la luz del salón?",
            0.0,
            3000.0,
        ) {
            s.draw(&mut painter, &mut text);
        }
        save("subtitle", &mut painter);

        let weather = clock::Weather::from_api(
            &serde_json::json!({"now": 19, "sky": "Hay algunas nubes", "max": 22, "min": 12, "rain": 40}),
        );
        // The clock lighting up, frame by frame, at the Pi's 1024×600.
        let mut dots = Text::dots().unwrap_or_else(|e| panic!("{e}"));
        let mut big = Painter::new(1024, 600).unwrap_or_else(|| panic!("pixmap"));
        let at = chrono::Local::now()
            .with_nanosecond(100_000_000)
            .unwrap_or_else(chrono::Local::now);
        for (name, opened, ms) in [
            ("clock-0-sliding", None, 0.0),
            ("clock-1-150ms", Some(0.0), 150.0),
            ("clock-2-400ms", Some(0.0), 400.0),
            ("clock-3-800ms", Some(0.0), 800.0),
            ("clock-4-done", Some(0.0), 3000.0),
        ] {
            let reveal = clock::Reveal {
                opened,
                weather_at: Some(0.0),
                now: ms,
            };
            clock::draw(&mut big, &mut dots, at, weather.as_ref(), &reveal);
            save(name, &mut big);
        }

        let catalog = serde_json::json!({"catalog": {
            "rooms": [{"name": "pasillo"}, {"name": "salón"}, {"name": "despacho"}],
            "devices": [{"name": "luz pasillo", "room": "pasillo"}, {"name": "lámpara", "room": "salón"}, {"name": "flexo", "room": "despacho"}],
            "scenes": [{"name": "Buenas noches"}, {"name": "Modo cine"}, {"name": "Me voy de casa"}]
        }});
        let settings = serde_json::json!({"settings": {"cat_detection": true, "cat_alerts": true, "confirm_chime": false, "face_subtitles": true}});
        let mut p = panel::Panel::open(0.0);
        p.set_data(panel::PanelData::from_api(
            &catalog,
            &settings,
            Some(&serde_json::json!({"volume": 0.23})),
        ));
        p.set_message("He encendido las luces del pasillo.", 0.0);
        painter.paint(&face_after(&|_| {}));
        p.draw(&mut painter, Some(&mut text));
        save("panel", &mut painter);

        // Panel and camera half-way in, as while following a finger.
        for (name, sheet, drag) in [
            (
                "slide-panel",
                crate::slide::Sheet::Panel,
                crate::gesture::Drag {
                    axis: crate::gesture::Axis::Vertical,
                    dx: 0.0,
                    dy: 300.0,
                    t0: 0.0,
                },
            ),
            (
                "slide-camera",
                crate::slide::Sheet::Camera,
                crate::gesture::Drag {
                    axis: crate::gesture::Axis::Horizontal,
                    dx: -500.0,
                    dy: 0.0,
                    t0: 0.0,
                },
            ),
        ] {
            let mut slide = crate::slide::Slide::opening(sheet);
            slide.follow(&drag, bmo_face::VIEW_W, bmo_face::VIEW_H);
            let mut layer = Painter::new(800, 450).unwrap_or_else(|| panic!("pixmap"));
            layer.pixmap_mut().fill(tiny_skia::Color::BLACK);
            if sheet == crate::slide::Sheet::Panel {
                p.draw(&mut layer, Some(&mut text));
            } else {
                let view = layer.view();
                let (cx, y) = view.to_px(640.0, 370.0);
                text.draw_centered(
                    layer.pixmap_mut(),
                    "Conectando con la cámara…",
                    (40.0 * view.scale) as f32,
                    cx,
                    y,
                    bmo_face::Color::hex(0xC9E4C3),
                );
            }
            painter.paint(&face_after(&|_| {}));
            let (dx, dy) = slide.offset(800, 450);
            let paint = tiny_skia::PixmapPaint::default();
            painter.pixmap_mut().draw_pixmap(
                dx,
                dy,
                layer.pixmap_mut().as_ref(),
                &paint,
                tiny_skia::Transform::identity(),
                None,
            );
            save(name, &mut painter);
        }

        painter.paint(&face_after(&|f| f.set_sleeping(true)));
        save("sleeping", &mut painter);
        painter.paint(&face_after(&|f| {
            f.react(bmo_face::Reaction::Surprised, 0.0)
        }));
        save("surprised", &mut painter);
        painter.paint(&face_after(&|f| f.react(bmo_face::Reaction::Annoyed, 0.0)));
        save("annoyed", &mut painter);
        painter.paint(&face_after(&|f| {
            f.react(bmo_face::Reaction::Delighted, 0.0)
        }));
        save("delighted", &mut painter);
        painter.paint(&face_after(&|f| f.poke(bmo_face::Poke::Eye(0), 0.0)));
        save("poke-eye", &mut painter);
        painter.paint(&face_after(&|f| f.poke(bmo_face::Poke::Mouth, 0.0)));
        save("poke-mouth", &mut painter);
    }
}
