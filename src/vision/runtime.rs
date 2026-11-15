//! Continuous CSI capture, JPEG preview, and cat-presence events.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::Utc;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use thiserror::Error;
use tokio::sync::{mpsc, watch};

use crate::{config::VisionConfig, settings::RuntimeSettings, telegram::alerts::CatAlert};

use super::hailo::{CAT_CLASS_ID, Detection, HailoVisionError, HailoYoloDetector, PERSON_CLASS_ID};

const FRAME_WIDTH: u32 = 640;
const FRAME_HEIGHT: u32 = 640;
const FRAME_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(5);
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
/// People below this confidence don't veto cat detections.
const PERSON_MIN_CONFIDENCE: f32 = 0.5;
/// A cat whose box has at least this fraction of its area inside a person's
/// box is treated as a false positive when the person filter is on.
const CAT_INSIDE_PERSON_RATIO: f32 = 0.6;
/// Colour (RGB) and thickness of the box drawn on alert photos.
const ALERT_BOX_COLOR: [u8; 3] = [255, 214, 0];
const ALERT_BOX_THICKNESS: usize = 4;

/// Errors raised by the continuous vision service.
#[derive(Debug, Error)]
pub enum VisionRuntimeError {
    #[error("GStreamer initialization failed: {0}")]
    Initialization(#[from] gst::glib::Error),
    #[error("GStreamer state change failed: {0}")]
    StateChange(#[from] gst::StateChangeError),
    #[error("GStreamer flow failed: {0}")]
    Flow(#[from] gst::FlowError),
    #[error("pipeline element '{0}' is missing or has an unexpected type")]
    MissingElement(&'static str),
    #[error("camera timed out while waiting for a frame")]
    CameraTimeout,
    #[error("camera sample has no readable buffer")]
    InvalidCameraSample,
    #[error("JPEG encoder timed out")]
    JpegTimeout,
    #[error("JPEG encoder returned no readable buffer")]
    InvalidJpegSample,
    #[error(transparent)]
    Hailo(#[from] HailoVisionError),
}

struct CameraCapture {
    pipeline: gst::Pipeline,
    sink: gst_app::AppSink,
}

/// Kernel receive buffer requested for the UDP relay. An H.264 keyframe at
/// 1920×1440 is ~200 KB; the 208 KB kernel default overflowed whenever
/// decoding stalled briefly, corrupting frames. Needs `net.core.rmem_max`
/// at least this large (see `/etc/sysctl.d/90-bmo-udp.conf`).
const UDP_RECEIVE_BUFFER_BYTES: u32 = 4 * 1024 * 1024;

/// GStreamer launch description for the capture pipeline.
///
/// `videorate` drops surplus frames right after decoding, so the colour
/// conversion and scaling only run at `fps` instead of the camera's full
/// rate. Decoding itself cannot be skipped: H.264 P-frames depend on the
/// frames before them.
fn pipeline_description(source: &str, fps: u32, camera_device: &str) -> String {
    let (input, rotation) = match source {
        "udp" => (
            format!(
                "udpsrc port=5600 buffer-size={UDP_RECEIVE_BUFFER_BYTES} \
                 caps=\"video/mpegts,systemstream=(boolean)true,packetsize=(int)188\" ! \
                 tsdemux ! h264parse ! avdec_h264"
            ),
            "",
        ),
        "v4l2" => (format!("v4l2src device={camera_device}"), ""),
        _ => (
            "libcamerasrc".to_string(),
            "videoflip video-direction=180 ! ",
        ),
    };
    format!(
        "{input} ! videorate drop-only=true ! video/x-raw,framerate={fps}/1 ! \
         videoconvert ! {rotation}videoscale ! \
         video/x-raw,format=RGB,width={FRAME_WIDTH},height={FRAME_HEIGHT} ! \
         appsink name=camera_sink sync=false max-buffers=1 drop=true"
    )
}

impl CameraCapture {
    fn new(fps: u32, camera_device: &str) -> Result<Self, VisionRuntimeError> {
        let source = std::env::var("BMO_CAMERA_SOURCE").unwrap_or_else(|_| "csi".to_string());
        let description = pipeline_description(&source, fps, camera_device);
        let pipeline = pipeline_from_description(&description)?;
        let sink = app_sink(&pipeline, "camera_sink")?;
        pipeline.set_state(gst::State::Playing)?;
        Ok(Self { pipeline, sink })
    }

    fn next_frame(&self) -> Result<Vec<u8>, VisionRuntimeError> {
        let sample = self
            .sink
            .try_pull_sample(FRAME_TIMEOUT)
            .ok_or(VisionRuntimeError::CameraTimeout)?;
        let buffer = sample
            .buffer()
            .ok_or(VisionRuntimeError::InvalidCameraSample)?;
        let mapping = buffer
            .map_readable()
            .map_err(|_| VisionRuntimeError::InvalidCameraSample)?;
        Ok(mapping.as_slice().to_vec())
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        if let Err(error) = self.pipeline.set_state(gst::State::Null) {
            tracing::warn!(%error, "failed to stop camera pipeline");
        }
    }
}

struct JpegEncoder {
    pipeline: gst::Pipeline,
    source: gst_app::AppSrc,
    sink: gst_app::AppSink,
}

impl JpegEncoder {
    fn new() -> Result<Self, VisionRuntimeError> {
        let description = format!(
            "appsrc name=jpeg_source format=time is-live=false \
             caps=video/x-raw,format=RGB,width={FRAME_WIDTH},height={FRAME_HEIGHT},framerate=1/1 ! \
             jpegenc quality=80 ! appsink name=jpeg_sink sync=false max-buffers=1 drop=true"
        );
        let pipeline = pipeline_from_description(&description)?;
        let source = app_source(&pipeline, "jpeg_source")?;
        let sink = app_sink(&pipeline, "jpeg_sink")?;
        pipeline.set_state(gst::State::Playing)?;
        Ok(Self {
            pipeline,
            source,
            sink,
        })
    }

    fn encode(&self, rgb: &[u8]) -> Result<Arc<[u8]>, VisionRuntimeError> {
        let mut buffer = gst::Buffer::with_size(rgb.len())
            .map_err(|_| VisionRuntimeError::InvalidCameraSample)?;
        buffer
            .get_mut()
            .ok_or(VisionRuntimeError::InvalidCameraSample)?
            .copy_from_slice(0, rgb)
            .map_err(|_| VisionRuntimeError::InvalidCameraSample)?;
        self.source.push_buffer(buffer)?;
        let sample = self
            .sink
            .try_pull_sample(FRAME_TIMEOUT)
            .ok_or(VisionRuntimeError::JpegTimeout)?;
        let buffer = sample
            .buffer()
            .ok_or(VisionRuntimeError::InvalidJpegSample)?;
        let mapping = buffer
            .map_readable()
            .map_err(|_| VisionRuntimeError::InvalidJpegSample)?;
        Ok(Arc::from(mapping.as_slice()))
    }
}

impl Drop for JpegEncoder {
    fn drop(&mut self) {
        if let Err(error) = self.pipeline.set_state(gst::State::Null) {
            tracing::warn!(%error, "failed to stop JPEG pipeline");
        }
    }
}

fn pipeline_from_description(description: &str) -> Result<gst::Pipeline, VisionRuntimeError> {
    gst::parse::launch(description)?
        .downcast::<gst::Pipeline>()
        .map_err(|_| VisionRuntimeError::MissingElement("pipeline"))
}

fn app_sink(
    pipeline: &gst::Pipeline,
    name: &'static str,
) -> Result<gst_app::AppSink, VisionRuntimeError> {
    pipeline
        .by_name(name)
        .and_then(|element| element.downcast::<gst_app::AppSink>().ok())
        .ok_or(VisionRuntimeError::MissingElement(name))
}

fn app_source(
    pipeline: &gst::Pipeline,
    name: &'static str,
) -> Result<gst_app::AppSrc, VisionRuntimeError> {
    pipeline
        .by_name(name)
        .and_then(|element| element.downcast::<gst_app::AppSrc>().ok())
        .ok_or(VisionRuntimeError::MissingElement(name))
}

#[derive(Debug)]
struct PresenceGate {
    present: bool,
    detected_frames: u32,
    absent_frames: u32,
    enter_frames: u32,
    exit_frames: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresenceTransition {
    Entered,
    Exited,
}

impl PresenceGate {
    fn new(enter_frames: u32, exit_frames: u32) -> Self {
        Self {
            present: false,
            detected_frames: 0,
            absent_frames: 0,
            enter_frames: enter_frames.max(1),
            exit_frames: exit_frames.max(1),
        }
    }

    fn observe(&mut self, detected: bool) -> Option<PresenceTransition> {
        if self.present {
            if detected {
                self.absent_frames = 0;
                return None;
            }

            self.absent_frames = self.absent_frames.saturating_add(1);
            if self.absent_frames < self.exit_frames {
                return None;
            }

            self.present = false;
            self.absent_frames = 0;
            return Some(PresenceTransition::Exited);
        }

        if !detected {
            self.detected_frames = 0;
            return None;
        }

        self.detected_frames = self.detected_frames.saturating_add(1);
        if self.detected_frames < self.enter_frames {
            return None;
        }

        self.present = true;
        self.detected_frames = 0;
        Some(PresenceTransition::Entered)
    }

    /// Forget any presence or partial streak, e.g. when detection is paused.
    fn reset(&mut self) {
        self.present = false;
        self.detected_frames = 0;
        self.absent_frames = 0;
    }
}

/// Run camera capture and inference until the process shuts down.
pub fn run(
    config: VisionConfig,
    frame_tx: watch::Sender<Option<Arc<[u8]>>>,
    alert_tx: mpsc::Sender<CatAlert>,
    settings: watch::Receiver<RuntimeSettings>,
) -> Result<(), VisionRuntimeError> {
    gst::init()?;
    let hef_path = config.model_dir.join(&config.object_model);
    let mut camera = CameraCapture::new(config.camera_fps, &config.camera_device)?;
    let jpeg_encoder = JpegEncoder::new()?;
    let mut detector = HailoYoloDetector::new(hef_path)?;
    let mut gate = PresenceGate::new(config.cat_enter_frames, config.cat_exit_frames);
    let event_root = crate::recording::event_root();
    let retention_hours = crate::recording::retention_hours();
    let mut events =
        crate::recording::list_retained_cat_events(&event_root, Utc::now(), retention_hours)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "failed to load persisted cat events");
                Vec::new()
            });
    // An event left open by a restart belongs to the prior process. Keep it
    // visible in the timeline, but never let a later exit close the wrong one.
    let mut active_event_id: Option<String> = None;
    let mut last_status_log = Instant::now() - Duration::from_secs(10);
    let mut last_catalogue_maintenance = Instant::now();
    let mut detection_enabled = settings.borrow().cat_detection;
    if !detection_enabled {
        tracing::info!("cat detection paused by runtime settings");
    }

    loop {
        let rgb = match camera.next_frame() {
            Ok(rgb) => rgb,
            Err(VisionRuntimeError::CameraTimeout) => {
                tracing::warn!(
                    retry_delay_seconds = RECONNECT_DELAY.as_secs(),
                    "camera stream timed out; reconnecting"
                );
                drop(camera);
                std::thread::sleep(RECONNECT_DELAY);
                camera = CameraCapture::new(config.camera_fps, &config.camera_device)?;
                tracing::info!("camera stream reconnected");
                continue;
            }
            Err(error) => return Err(error),
        };
        let jpeg = jpeg_encoder.encode(&rgb)?;
        frame_tx.send_replace(Some(jpeg.clone()));

        let wants_detection = settings.borrow().cat_detection;
        if wants_detection != detection_enabled {
            detection_enabled = wants_detection;
            if detection_enabled {
                tracing::info!("cat detection resumed by runtime settings");
            } else {
                tracing::info!("cat detection paused by runtime settings");
                gate.reset();
                // Close the open event: nothing will observe the cat leaving.
                if let Some(active_id) = active_event_id.take() {
                    if let Some(event) = events.iter_mut().find(|event| event.id == active_id) {
                        event.ended_at = Some(Utc::now());
                    }
                    if let Err(error) = crate::recording::save_cat_events(&event_root, &events) {
                        tracing::warn!(%error, "failed to persist cat event catalogue");
                    }
                }
            }
        }
        if !detection_enabled {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }

        let detections = detector.detect(&rgb)?;
        let (min_confidence, ignore_on_person) = {
            let current = settings.borrow();
            (current.cat_min_confidence(), current.ignore_cats_on_person)
        };
        let selection = select_cats(&detections, min_confidence, ignore_on_person);
        let confidence = highest_confidence(&selection.accepted, 0.0);
        if last_status_log.elapsed() >= Duration::from_secs(10) {
            tracing::info!(
                cats_seen = selection.seen,
                cats_accepted = selection.accepted.len(),
                cats_ignored_on_person = selection.ignored_on_person,
                max_seen_confidence = ?selection.max_seen_confidence,
                threshold = min_confidence,
                "vision cat detector status"
            );
            last_status_log = Instant::now();
        }
        if selection.ignored_on_person > 0 {
            tracing::debug!(
                count = selection.ignored_on_person,
                "cat detections discarded inside a person"
            );
        }
        if let Some(transition) = gate.observe(confidence.is_some()) {
            match transition {
                PresenceTransition::Entered => {
                    let confidence = confidence.unwrap_or(min_confidence);
                    let now = Utc::now();
                    let id = format!("cat-{}", now.timestamp_millis());
                    events.push(crate::recording::CatEvent {
                        id: id.clone(),
                        started_at: now,
                        ended_at: None,
                        confidence,
                    });
                    active_event_id = Some(id);
                    // Mark what the detector took for a cat, so false
                    // positives are obvious from the Telegram photo.
                    let mut annotated = rgb.clone();
                    draw_boxes(
                        &mut annotated,
                        FRAME_WIDTH as usize,
                        FRAME_HEIGHT as usize,
                        &selection.accepted,
                    );
                    let photo = match jpeg_encoder.encode(&annotated) {
                        Ok(photo) => photo,
                        Err(error) => {
                            tracing::warn!(%error, "failed to encode annotated alert photo; sending plain frame");
                            jpeg
                        }
                    };
                    let alert = CatAlert {
                        confidence,
                        jpeg: photo,
                    };
                    match alert_tx.try_send(alert) {
                        Ok(()) => tracing::info!(
                            confidence,
                            boxes = selection.accepted.len(),
                            "cat presence event queued for Telegram"
                        ),
                        Err(error) => {
                            tracing::warn!(%error, "dropping cat alert because notifier is unavailable")
                        }
                    }
                }
                PresenceTransition::Exited => {
                    if let Some(active_id) = active_event_id.take() {
                        if let Some(event) = events.iter_mut().find(|event| event.id == active_id) {
                            event.ended_at = Some(Utc::now());
                        }
                    }
                }
            }
            crate::recording::retain_and_sort_cat_events(&mut events, Utc::now(), retention_hours);
            if let Err(error) = crate::recording::save_cat_events(&event_root, &events) {
                tracing::warn!(%error, "failed to persist cat event catalogue");
            }
        }

        if last_catalogue_maintenance.elapsed() >= Duration::from_secs(300) {
            let previous_len = events.len();
            crate::recording::retain_and_sort_cat_events(&mut events, Utc::now(), retention_hours);
            if events.len() != previous_len {
                if let Err(error) = crate::recording::save_cat_events(&event_root, &events) {
                    tracing::warn!(%error, "failed to prune cat event catalogue");
                }
            }
            last_catalogue_maintenance = Instant::now();
        }

        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Cat detections that survived filtering for one frame.
#[derive(Debug, Default)]
struct CatSelection {
    /// Cats above the confidence threshold and not discarded as part of a person.
    accepted: Vec<Detection>,
    /// Cat detections of any confidence (before filtering).
    seen: usize,
    /// Highest cat confidence before filtering, for diagnostics.
    max_seen_confidence: Option<f32>,
    /// Cats above the threshold discarded because they lie inside a person.
    ignored_on_person: usize,
}

/// Keep cats with `confidence >= min_confidence`, optionally discarding
/// those that sit mostly inside a confidently detected person.
fn select_cats(
    detections: &[Detection],
    min_confidence: f32,
    ignore_on_person: bool,
) -> CatSelection {
    let people: Vec<&Detection> = detections
        .iter()
        .filter(|d| d.class_id == PERSON_CLASS_ID && d.confidence >= PERSON_MIN_CONFIDENCE)
        .collect();
    let mut selection = CatSelection::default();
    for cat in detections.iter().filter(|d| d.class_id == CAT_CLASS_ID) {
        selection.seen += 1;
        selection.max_seen_confidence = Some(
            selection
                .max_seen_confidence
                .map_or(cat.confidence, |max| max.max(cat.confidence)),
        );
        if cat.confidence < min_confidence {
            continue;
        }
        if ignore_on_person
            && people
                .iter()
                .any(|person| fraction_inside(cat, person) >= CAT_INSIDE_PERSON_RATIO)
        {
            selection.ignored_on_person += 1;
            continue;
        }
        selection.accepted.push(cat.clone());
    }
    selection
}

/// Fraction of `inner`'s area that lies inside `outer` (0.0 to 1.0).
fn fraction_inside(inner: &Detection, outer: &Detection) -> f32 {
    let width = (inner.x_max.min(outer.x_max) - inner.x_min.max(outer.x_min)).max(0.0);
    let height = (inner.y_max.min(outer.y_max) - inner.y_min.max(outer.y_min)).max(0.0);
    let area = (inner.x_max - inner.x_min).max(0.0) * (inner.y_max - inner.y_min).max(0.0);
    if area <= 0.0 {
        0.0
    } else {
        (width * height / area).min(1.0)
    }
}

/// Draw each detection's box outline on a packed RGB frame in place.
fn draw_boxes(rgb: &mut [u8], width: usize, height: usize, boxes: &[Detection]) {
    if width == 0 || height == 0 || rgb.len() < width * height * 3 {
        return;
    }
    let to_px = |value: f32, size: usize| -> usize {
        ((value.clamp(0.0, 1.0) * size as f32) as usize).min(size - 1)
    };
    let mut paint = |x: usize, y: usize| {
        let offset = (y * width + x) * 3;
        rgb[offset..offset + 3].copy_from_slice(&ALERT_BOX_COLOR);
    };
    for detection in boxes {
        let (x0, x1) = (to_px(detection.x_min, width), to_px(detection.x_max, width));
        let (y0, y1) = (
            to_px(detection.y_min, height),
            to_px(detection.y_max, height),
        );
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        for t in 0..ALERT_BOX_THICKNESS {
            let (top, bottom) = ((y0 + t).min(y1), y1.saturating_sub(t).max(y0));
            let (left, right) = ((x0 + t).min(x1), x1.saturating_sub(t).max(x0));
            for x in x0..=x1 {
                paint(x, top);
                paint(x, bottom);
            }
            for y in y0..=y1 {
                paint(left, y);
                paint(right, y);
            }
        }
    }
}

fn highest_confidence(detections: &[Detection], threshold: f32) -> Option<f32> {
    detections
        .iter()
        .map(|detection| detection.confidence)
        .filter(|confidence| *confidence >= threshold)
        .max_by(f32::total_cmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_gate_requires_configured_streaks() {
        let mut gate = PresenceGate::new(2, 3);
        assert_eq!(gate.observe(false), None);
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(true), Some(PresenceTransition::Entered));
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(false), None);
        assert_eq!(gate.observe(false), None);
        assert_eq!(gate.observe(false), Some(PresenceTransition::Exited));
    }

    fn det(class_id: u16, confidence: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> Detection {
        Detection {
            class_id,
            confidence,
            x_min: x0,
            y_min: y0,
            x_max: x1,
            y_max: y1,
        }
    }

    #[test]
    fn select_cats_applies_threshold() {
        let detections = [
            det(CAT_CLASS_ID, 0.40, 0.1, 0.1, 0.2, 0.2),
            det(CAT_CLASS_ID, 0.75, 0.5, 0.5, 0.7, 0.7),
        ];
        let selection = select_cats(&detections, 0.6, true);
        assert_eq!(selection.seen, 2);
        assert_eq!(selection.accepted.len(), 1);
        assert_eq!(selection.max_seen_confidence, Some(0.75));
    }

    #[test]
    fn select_cats_discards_cats_inside_people_only_when_enabled() {
        let detections = [
            det(PERSON_CLASS_ID, 0.9, 0.5, 0.2, 0.9, 1.0),
            // Mostly inside the person (the "legs" false positive).
            det(CAT_CLASS_ID, 0.8, 0.55, 0.6, 0.85, 0.95),
            // Elsewhere on the floor.
            det(CAT_CLASS_ID, 0.8, 0.05, 0.7, 0.25, 0.9),
        ];
        let filtered = select_cats(&detections, 0.6, true);
        assert_eq!(filtered.accepted.len(), 1);
        assert_eq!(filtered.ignored_on_person, 1);
        assert!(filtered.accepted[0].x_min < 0.3);

        let unfiltered = select_cats(&detections, 0.6, false);
        assert_eq!(unfiltered.accepted.len(), 2);
    }

    #[test]
    fn unsure_people_do_not_veto_cats() {
        let detections = [
            det(PERSON_CLASS_ID, 0.3, 0.0, 0.0, 1.0, 1.0),
            det(CAT_CLASS_ID, 0.8, 0.4, 0.4, 0.6, 0.6),
        ];
        assert_eq!(select_cats(&detections, 0.6, true).accepted.len(), 1);
    }

    #[test]
    fn fraction_inside_handles_partial_and_disjoint_boxes() {
        let outer = det(PERSON_CLASS_ID, 1.0, 0.0, 0.0, 0.5, 1.0);
        let half = det(CAT_CLASS_ID, 1.0, 0.25, 0.0, 0.75, 1.0);
        let outside = det(CAT_CLASS_ID, 1.0, 0.6, 0.0, 0.9, 1.0);
        assert!((fraction_inside(&half, &outer) - 0.5).abs() < 1e-6);
        assert_eq!(fraction_inside(&outside, &outer), 0.0);
    }

    #[test]
    fn draw_boxes_paints_outline_only() {
        let (width, height) = (20, 20);
        let mut rgb = vec![0_u8; width * height * 3];
        draw_boxes(
            &mut rgb,
            width,
            height,
            &[det(CAT_CLASS_ID, 0.9, 0.0, 0.0, 0.95, 0.95)],
        );
        let pixel = |x: usize, y: usize| &rgb[(y * width + x) * 3..(y * width + x) * 3 + 3];
        assert_eq!(pixel(0, 0), &ALERT_BOX_COLOR);
        assert_eq!(pixel(10, 0), &ALERT_BOX_COLOR);
        assert_eq!(pixel(10, 10), &[0, 0, 0]);
    }

    #[test]
    fn draw_boxes_tolerates_degenerate_input() {
        let mut rgb = vec![0_u8; 10];
        draw_boxes(
            &mut rgb,
            640,
            640,
            &[det(CAT_CLASS_ID, 0.9, 0.0, 0.0, 1.0, 1.0)],
        );
        let mut rgb = vec![0_u8; 4 * 4 * 3];
        draw_boxes(
            &mut rgb,
            4,
            4,
            &[det(CAT_CLASS_ID, 0.9, 0.8, 0.8, 0.2, 0.2)],
        );
        assert!(rgb.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn pipeline_drops_frames_before_conversion_and_scaling() {
        for source in ["udp", "v4l2", "csi"] {
            let description = pipeline_description(source, 2, "/dev/video0");
            let rate = description.find("videorate").expect("videorate present");
            let convert = description
                .find("videoconvert")
                .expect("videoconvert present");
            let scale = description.find("videoscale").expect("videoscale present");
            assert!(rate < convert && rate < scale, "{source}: {description}");
            assert!(
                description.contains("framerate=2/1"),
                "{source}: {description}"
            );
        }
    }

    #[test]
    fn udp_pipeline_requests_a_large_receive_buffer() {
        let description = pipeline_description("udp", 2, "/dev/video0");
        assert!(description.contains(&format!("buffer-size={UDP_RECEIVE_BUFFER_BYTES}")));
    }

    #[test]
    fn presence_gate_reset_requires_a_fresh_entry_streak() {
        let mut gate = PresenceGate::new(2, 2);
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(true), Some(PresenceTransition::Entered));
        gate.reset();
        assert_eq!(gate.observe(false), None);
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(true), Some(PresenceTransition::Entered));
    }

    #[test]
    fn presence_gate_resets_partial_streaks() {
        let mut gate = PresenceGate::new(3, 2);
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(false), None);
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(true), Some(PresenceTransition::Entered));
        assert_eq!(gate.observe(false), None);
        assert_eq!(gate.observe(true), None);
    }

    #[test]
    fn confidence_filter_uses_inclusive_threshold() {
        let detections = vec![Detection {
            class_id: 15,
            confidence: 0.6,
            y_min: 0.1,
            x_min: 0.1,
            y_max: 0.9,
            x_max: 0.9,
        }];
        assert_eq!(highest_confidence(&detections, 0.6), Some(0.6));
        assert_eq!(highest_confidence(&detections, 0.61), None);
    }
}
