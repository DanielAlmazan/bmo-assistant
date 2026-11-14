//! Pictures on the face screen: the live camera (swipe left) and the photo
//! of a cat alert. JPEGs are decoded with zune-jpeg on worker threads.

use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tiny_skia::{FilterQuality, IntSize, Pixmap, PixmapPaint, Transform};
use winit::event_loop::EventLoopProxy;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::api::Api;
use crate::link::Event;
use crate::painter::Painter;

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

/// Live camera: a worker reads `/api/camera.mjpeg` until stopped.
pub struct Live {
    stop: Arc<AtomicBool>,
}

impl Live {
    /// Start streaming; each decoded frame arrives as [`Event::CameraFrame`].
    pub fn start(api: &Api, proxy: &EventLoopProxy<Event>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        api.spawn(proxy, {
            let proxy = proxy.clone();
            move |api| {
                if let Err(error) = stream(api, &proxy, &flag) {
                    tracing::warn!(%error, "live camera stopped");
                    return Some(Event::CameraFailed);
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

fn stream(api: &Api, proxy: &EventLoopProxy<Event>, stop: &AtomicBool) -> anyhow::Result<()> {
    let mut reader = BufReader::new(api.get_stream("/api/camera.mjpeg")?);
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
                    .send_event(Event::CameraFrame(Arc::new(frame)))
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

    #[test]
    fn garbage_is_not_a_jpeg() {
        assert!(decode(b"not a jpeg").is_err());
    }
}
