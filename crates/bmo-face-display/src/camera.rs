//! Pictures on the face screen: the live camera (swipe left) and the photo
//! of a cat alert. JPEGs are decoded with zune-jpeg on worker threads.
//!
//! With several cameras (`/api/cameras`), the live view shows a row of
//! buttons along the bottom, one per camera; tapping one switches to it.

use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bmo_face::Color;
use serde_json::Value;
use tiny_skia::{FillRule, FilterQuality, IntSize, Pixmap, PixmapPaint, Transform};
use winit::event_loop::EventLoopProxy;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::api::Api;
use crate::link::Event;
use crate::painter::{Painter, solid};
use crate::text::Text;

/// Largest JPEG accepted (a 1080p frame is well under this).
pub const MAX_JPEG: u64 = 4 * 1024 * 1024;
/// The live view decodes at most this many frames per second.
const LIVE_FPS: f64 = 8.0;

/// Decode a JPEG into an opaque pixmap.
///
/// Decodes to RGB and adds the alpha channel here: the camera's frames are
/// RGB-coded JPEGs (Adobe marker, not the usual YCbCr), which zune-jpeg
/// cannot map to RGBA directly.
pub fn decode(jpeg: &[u8]) -> anyhow::Result<Pixmap> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(jpeg, options);
    let rgb = decoder
        .decode()
        .map_err(|e| anyhow::anyhow!("jpeg: {e:?}"))?;
    let (width, height) = decoder
        .dimensions()
        .ok_or_else(|| anyhow::anyhow!("jpeg: no size"))?;
    anyhow::ensure!(
        rgb.len() == width * height * 3,
        "jpeg: unexpected pixel format"
    );
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in rgb.chunks_exact(3) {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
    }
    let size = IntSize::from_wh(width as u32, height as u32)
        .ok_or_else(|| anyhow::anyhow!("jpeg: empty"))?;
    Pixmap::from_vec(rgba, size).ok_or_else(|| anyhow::anyhow!("jpeg: bad buffer"))
}

/// Paint `image` scaled to fit inside the view box rectangle
/// `(x, y, w, h)` (view units), centred.
pub fn draw_fit(painter: &mut Painter, image: &Pixmap, x: f64, y: f64, w: f64, h: f64) {
    let view = painter.view();
    let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
    let scale = (w / iw).min(h / ih);
    let (dx, dy) = (x + (w - iw * scale) / 2.0, y + (h - ih * scale) / 2.0);
    let transform = view.transform().pre_concat(Transform::from_row(
        scale as f32,
        0.0,
        0.0,
        scale as f32,
        dx as f32,
        dy as f32,
    ));
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    painter
        .pixmap_mut()
        .draw_pixmap(0, 0, image.as_ref(), &paint, transform, None);
}

/// Id of the main camera in `/api/cameras`.
pub const MAIN_ID: &str = "main";

/// One camera the face can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    /// Id used in the API (`main`, `cam2`…).
    pub id: String,
    /// Name shown on its button.
    pub name: String,
}

/// The cameras listed by `/api/cameras`; entries without an id are skipped.
pub fn parse_cameras(value: &Value) -> Vec<CameraInfo> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|camera| {
                    let id = camera.get("id")?.as_str()?.to_string();
                    let name = camera
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    Some(CameraInfo { id, name })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The MJPEG of camera `id`. The main one keeps the old path, which every
/// BMO version serves.
pub fn stream_path(id: &str) -> String {
    if id == MAIN_ID {
        "/api/camera.mjpeg".to_string()
    } else {
        format!("/api/cameras/{id}/camera.mjpeg")
    }
}

const BUTTON_H: f64 = 64.0;
const BUTTON_W: f64 = 230.0;
const BUTTON_GAP: f64 = 22.0;
const BUTTON_BOTTOM: f64 = 34.0;
const BUTTON: Color = Color::hex(0x2B4A3C);
const BUTTON_ON: Color = Color::hex(0x3BB4A5);
const BUTTON_TEXT: Color = Color::hex(0xFFFFFF);
const SOFT: Color = Color::hex(0xC9E4C3);

/// The camera list of the live view and which one is showing.
#[derive(Debug, Clone, Default)]
pub struct Switcher {
    cameras: Vec<CameraInfo>,
    current: String,
}

impl Switcher {
    /// Start on camera `current`, before the list has loaded.
    pub fn new(current: &str) -> Self {
        Self {
            cameras: Vec::new(),
            current: current.to_string(),
        }
    }

    /// The id of the camera showing.
    pub fn current(&self) -> &str {
        &self.current
    }

    /// Name of the camera showing, once the list is known.
    pub fn current_name(&self) -> Option<&str> {
        self.cameras
            .iter()
            .find(|camera| camera.id == self.current)
            .map(|camera| camera.name.as_str())
    }

    /// Take the loaded list. Returns the camera to show instead when the
    /// current one is not in it (removed since it was last chosen).
    pub fn set_cameras(&mut self, cameras: Vec<CameraInfo>) -> Option<String> {
        self.cameras = cameras;
        if self.cameras.is_empty() || self.cameras.iter().any(|c| c.id == self.current) {
            return None;
        }
        self.current = MAIN_ID.to_string();
        Some(self.current.clone())
    }

    /// True when there is something to choose from.
    pub fn several(&self) -> bool {
        self.cameras.len() > 1
    }

    /// Button rectangles `(x, y, w, h)` in view units, centred along the
    /// bottom and narrowed when many cameras must fit.
    fn buttons(&self) -> Vec<(f64, f64, f64, f64)> {
        if !self.several() {
            return Vec::new();
        }
        let n = self.cameras.len() as f64;
        let w = BUTTON_W.min((bmo_face::VIEW_W - 80.0 - BUTTON_GAP * (n - 1.0)) / n);
        let total = w * n + BUTTON_GAP * (n - 1.0);
        let x0 = (bmo_face::VIEW_W - total) / 2.0;
        let y = bmo_face::VIEW_H - BUTTON_BOTTOM - BUTTON_H;
        (0..self.cameras.len())
            .map(|i| (x0 + i as f64 * (w + BUTTON_GAP), y, w, BUTTON_H))
            .collect()
    }

    /// The camera whose button is at `(x, y)` (view units), if any.
    pub fn hit(&self, x: f64, y: f64) -> Option<&CameraInfo> {
        let slack = 10.0;
        self.buttons()
            .iter()
            .position(|&(bx, by, bw, bh)| {
                x >= bx - slack && x <= bx + bw + slack && y >= by - slack && y <= by + bh + slack
            })
            .and_then(|i| self.cameras.get(i))
    }

    /// Make `id` the camera showing.
    pub fn select(&mut self, id: &str) {
        self.current = id.to_string();
    }

    /// Paint the camera's name (top left) and the buttons over the video.
    pub fn draw(&self, painter: &mut Painter, text: &mut Text) {
        if !self.several() {
            return;
        }
        let view = painter.view();
        let transform = view.transform();
        let px = |size: f64| (size * view.scale) as f32;
        let buttons = self.buttons();
        for (camera, &(x, y, w, h)) in self.cameras.iter().zip(&buttons) {
            let color = if camera.id == self.current { BUTTON_ON } else { BUTTON };
            if let Some(path) = crate::panel::rounded(x, y, w, h, 22.0) {
                painter.pixmap_mut().fill_path(
                    &path,
                    &solid(color, 0.88),
                    FillRule::Winding,
                    transform,
                    None,
                );
            }
        }
        let pixmap = painter.pixmap_mut();
        for (camera, &(x, y, w, h)) in self.cameras.iter().zip(&buttons) {
            let size = 28.0;
            let label = crate::panel::fit(text, &camera.name, px(size), ((w - 24.0) * view.scale) as f32);
            let (cx, baseline) = view.to_px(x + w / 2.0, y + h / 2.0 + size * 0.36);
            text.draw_centered(pixmap, &label, px(size), cx, baseline, BUTTON_TEXT);
        }
    }

    /// Paint a one-line notice in the middle of the view (no picture yet,
    /// or the camera failed).
    pub fn draw_notice(&self, painter: &mut Painter, text: &mut Text, failed: bool) {
        let view = painter.view();
        let notice = match (failed, self.current_name()) {
            (true, Some(name)) => format!("No llega imagen de «{name}»"),
            (true, None) => "No llega imagen de la cámara".to_string(),
            (false, Some(name)) if self.several() => format!("Conectando con «{name}»…"),
            (false, _) => "Conectando con la cámara…".to_string(),
        };
        let (cx, y) = view.to_px(640.0, 370.0);
        text.draw_centered(painter.pixmap_mut(), &notice, (40.0 * view.scale) as f32, cx, y, SOFT);
    }
}

/// Live camera: a worker reads one camera's MJPEG until stopped.
pub struct Live {
    stop: Arc<AtomicBool>,
}

impl Live {
    /// Start streaming camera `id`; each decoded frame arrives as
    /// [`Event::CameraFrame`] tagged with that id, so a frame still on its
    /// way from a camera just switched away from is ignored.
    pub fn start(api: &Api, proxy: &EventLoopProxy<Event>, id: &str) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let id = id.to_string();
        api.spawn(proxy, {
            let proxy = proxy.clone();
            move |api| {
                if let Err(error) = stream(api, &proxy, &flag, &id) {
                    if flag.load(Ordering::Relaxed) {
                        return None;
                    }
                    tracing::warn!(%error, camera = id, "live camera stopped");
                    return Some(Event::CameraFailed(id));
                }
                None
            }
        });
        Self { stop }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn stream(
    api: &Api,
    proxy: &EventLoopProxy<Event>,
    stop: &AtomicBool,
    id: &str,
) -> anyhow::Result<()> {
    let mut reader = BufReader::new(api.get_stream(&stream_path(id))?);
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut line = String::new();
    while !stop.load(Ordering::Relaxed) {
        // Headers of one part, up to the blank line.
        let mut length: Option<u64> = None;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                anyhow::bail!("camera stream ended");
            }
            let header = line.trim();
            if header.is_empty() && length.is_some() {
                break;
            }
            if let Some(value) = header.strip_prefix("Content-Length:") {
                length = value.trim().parse().ok();
            }
        }
        let length = length.unwrap_or(0).min(MAX_JPEG);
        let mut jpeg = vec![0; length as usize];
        reader.read_exact(&mut jpeg)?;
        if last.elapsed().as_secs_f64() < 1.0 / LIVE_FPS {
            continue;
        }
        last = Instant::now();
        match decode(&jpeg) {
            Ok(frame) => {
                if proxy
                    .send_event(Event::CameraFrame(id.to_string(), Arc::new(frame)))
                    .is_err()
                {
                    return Ok(());
                }
            }
            Err(error) => tracing::warn!(%error, "skipping a camera frame"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `BMO_FACE_JPEG=frame.jpg cargo test -p bmo-face-display -- --ignored decodes_a_real_frame`
    #[test]
    #[ignore = "needs a JPEG from the camera"]
    fn decodes_a_real_frame() {
        let Ok(path) = std::env::var("BMO_FACE_JPEG") else {
            return;
        };
        let jpeg = std::fs::read(path).unwrap_or_default();
        match decode(&jpeg) {
            Ok(image) => println!("decoded {}x{}", image.width(), image.height()),
            Err(error) => panic!("{error}"),
        }
    }

    fn list() -> Vec<CameraInfo> {
        parse_cameras(&serde_json::json!([
            {"id": "main", "name": "Principal", "vision": true},
            {"id": "cam2", "name": "Yi", "vision": true},
            {"name": "sin id"}
        ]))
    }

    #[test]
    fn parses_the_camera_list() {
        let cameras = list();
        assert_eq!(cameras.len(), 2);
        assert_eq!(cameras[1], CameraInfo { id: "cam2".into(), name: "Yi".into() });
        assert!(parse_cameras(&serde_json::json!({"not": "a list"})).is_empty());
    }

    #[test]
    fn stream_paths() {
        assert_eq!(stream_path("main"), "/api/camera.mjpeg");
        assert_eq!(stream_path("cam2"), "/api/cameras/cam2/camera.mjpeg");
    }

    #[test]
    fn one_camera_draws_no_buttons() {
        let mut switcher = Switcher::new("main");
        switcher.set_cameras(list().into_iter().take(1).collect());
        assert!(!switcher.several());
        assert!(switcher.hit(640.0, 650.0).is_none());
    }

    #[test]
    fn buttons_switch_cameras() {
        let mut switcher = Switcher::new("main");
        assert_eq!(switcher.set_cameras(list()), None);
        let buttons = switcher.buttons();
        assert_eq!(buttons.len(), 2);
        let (x, y, w, h) = buttons[1];
        let hit = switcher.hit(x + w / 2.0, y + h / 2.0).map(|c| c.id.clone());
        assert_eq!(hit.as_deref(), Some("cam2"));
        // Above the buttons is the picture: no camera there (a tap closes).
        assert!(switcher.hit(640.0, 300.0).is_none());
        // Buttons stay inside the view.
        assert!(buttons[0].0 >= 0.0 && x + w <= bmo_face::VIEW_W);
        assert!(y + h <= bmo_face::VIEW_H);
    }

    #[test]
    fn a_removed_camera_falls_back_to_the_main_one() {
        let mut switcher = Switcher::new("cam5");
        assert_eq!(switcher.set_cameras(list()).as_deref(), Some("main"));
        assert_eq!(switcher.current(), "main");
    }

    #[test]
    fn many_cameras_still_fit() {
        let mut switcher = Switcher::new("main");
        switcher.set_cameras(
            (0..8)
                .map(|i| CameraInfo { id: format!("cam{i}"), name: format!("Cámara {i}") })
                .collect(),
        );
        let buttons = switcher.buttons();
        let last = buttons[buttons.len() - 1];
        assert!(buttons[0].0 >= 0.0 && last.0 + last.2 <= bmo_face::VIEW_W);
    }

    #[test]
    fn garbage_is_not_a_jpeg() {
        assert!(decode(b"not a jpeg").is_err());
    }
}
