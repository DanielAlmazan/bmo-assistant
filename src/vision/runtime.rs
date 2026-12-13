//! Continuous CSI capture, JPEG preview, and cat-presence events.

use std::{
    path::PathBuf,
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
use super::motion::{MotionDetector, MotionStep};

/// Side of the detector's square input. The frame is scaled to this height
/// at its own aspect ratio and a square of it is cropped ([`square_window`]),
/// so cats keep their shape instead of being squashed into the square.
const DETECTOR_SIDE: u32 = 640;
const FRAME_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(5);
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
/// People below this confidence don't veto cat detections.
const PERSON_MIN_CONFIDENCE: f32 = 0.5;
/// Grey of the bars around a letterboxed frame (YOLO's usual padding).
const LETTERBOX_GREY: u8 = 114;
/// A cat whose box has at least this fraction of its area inside a person's
/// box is treated as a false positive when the person filter is on.
const CAT_INSIDE_PERSON_RATIO: f32 = 0.6;
/// Time a person must be seen on the whole frame before a person event
/// opens: short, because someone peeking at the camera stays a second or two.
const PERSON_ENTER: Duration = Duration::from_secs(1);
/// Time without a person before the person event closes.
const PERSON_EXIT: Duration = Duration::from_secs(8);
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
    preview: gst_app::AppSink,
}

/// Width of the preview frames (MJPEG and alert photos). Their height
/// follows the camera's own aspect ratio: 480 for the 4:3 CSI, 360 for a
/// 16:9 camera.
const PREVIEW_WIDTH: u32 = 640;

/// One captured frame in the two shapes the runtime needs.
struct Frame {
    /// RGB frame [`DETECTOR_SIDE`] high at the camera's aspect ratio; the
    /// detector gets a square crop of it.
    rgb: Vec<u8>,
    /// Size of `rgb` in pixels.
    rgb_size: (u32, u32),
    /// RGB frame at the camera's aspect ratio, for people to look at.
    preview: Vec<u8>,
    /// Size of `preview` in pixels.
    preview_size: (u32, u32),
}

/// Environment variable with the address the UDP relays are read on.
const UDP_ADDRESS_ENV: &str = "BMO_VISION_UDP_ADDRESS";
/// The recorders send to this machine, so only it is listened to by default:
/// nobody else on the network can feed frames to the detector.
const DEFAULT_UDP_ADDRESS: &str = "127.0.0.1";

/// Address the UDP relays are read on: `BMO_VISION_UDP_ADDRESS` (an IP, for
/// recorders on another machine) or [`DEFAULT_UDP_ADDRESS`].
fn udp_address() -> String {
    match std::env::var(UDP_ADDRESS_ENV) {
        Ok(value) => match value.trim().parse::<std::net::IpAddr>() {
            Ok(address) => address.to_string(),
            Err(_) => {
                tracing::warn!(value, "invalid {UDP_ADDRESS_ENV}; listening on {DEFAULT_UDP_ADDRESS}");
                DEFAULT_UDP_ADDRESS.to_string()
            }
        },
        Err(_) => DEFAULT_UDP_ADDRESS.to_string(),
    }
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
///
/// After that a `tee` feeds two branches, both at the camera's aspect ratio
/// (`pixel-aspect-ratio=1/1` with one side fixed lets `videoscale` pick the
/// other): the detector's frame, [`DETECTOR_SIDE`] pixels high, from which
/// the runtime crops the square the model takes; and a preview
/// [`PREVIEW_WIDTH`] wide for the live view and the alert photos.
fn pipeline_description(source: &str, udp_port: u16, fps: u32, camera_device: &str) -> String {
    let address = udp_address();
    let (input, rotation) = match source {
        "udp" => (
            format!(
                "udpsrc address={address} port={udp_port} buffer-size={UDP_RECEIVE_BUFFER_BYTES} \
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
         videoconvert ! video/x-raw,format=RGB ! {rotation}tee name=split \
         split. ! queue max-size-buffers=2 leaky=downstream ! videoscale ! \
         video/x-raw,format=RGB,height={DETECTOR_SIDE},pixel-aspect-ratio=1/1 ! \
         appsink name=camera_sink sync=false max-buffers=1 drop=true \
         split. ! queue max-size-buffers=2 leaky=downstream ! videoscale ! \
         video/x-raw,format=RGB,width={PREVIEW_WIDTH},pixel-aspect-ratio=1/1 ! \
         appsink name=preview_sink sync=false max-buffers=1 drop=true"
    )
}

/// Which camera one vision instance watches and where it keeps its events.
#[derive(Debug, Clone)]
pub struct VisionInput {
    /// Pipeline source: `udp` (a recorder's relay), `v4l2` or `csi`.
    pub source: String,
    /// Local UDP port of the relay when `source` is `udp`.
    pub udp_port: u16,
    /// Folder of this camera's `cat-events.json`; each instance owns its
    /// own, so two cameras never overwrite each other's catalogue.
    pub event_root: PathBuf,
    /// Camera name for alerts, when several cameras are configured.
    pub label: Option<Arc<str>>,
    /// Camera id ([`crate::cameras::MAIN_ID`], `cam2`…) for links in alerts.
    pub camera_id: Arc<str>,
}

impl VisionInput {
    /// The main camera: `BMO_CAMERA_SOURCE` (default `csi`), relay on 5600.
    pub fn main(camera: &crate::cameras::Camera, label: bool) -> Self {
        Self {
            source: std::env::var("BMO_CAMERA_SOURCE").unwrap_or_else(|_| "csi".to_string()),
            udp_port: camera.udp_port,
            event_root: camera.event_root.clone(),
            label: label.then(|| Arc::from(camera.name.as_str())),
            camera_id: Arc::from(camera.id.as_str()),
        }
    }

    /// A camera recorded by its own RTSP recorder, read from its relay.
    pub fn relay(camera: &crate::cameras::Camera) -> Self {
        Self {
            source: "udp".to_string(),
            udp_port: camera.udp_port,
            event_root: camera.event_root.clone(),
            label: Some(Arc::from(camera.name.as_str())),
            camera_id: Arc::from(camera.id.as_str()),
        }
    }
}

impl CameraCapture {
    fn new(input: &VisionInput, fps: u32, camera_device: &str) -> Result<Self, VisionRuntimeError> {
        let description = pipeline_description(&input.source, input.udp_port, fps, camera_device);
        let pipeline = pipeline_from_description(&description)?;
        let sink = app_sink(&pipeline, "camera_sink")?;
        let preview = app_sink(&pipeline, "preview_sink")?;
        pipeline.set_state(gst::State::Playing)?;
        Ok(Self {
            pipeline,
            sink,
            preview,
        })
    }

    fn next_frame(&self) -> Result<Frame, VisionRuntimeError> {
        let sample = self
            .sink
            .try_pull_sample(FRAME_TIMEOUT)
            .ok_or(VisionRuntimeError::CameraTimeout)?;
        let (rgb, pts) = sample_bytes(&sample)?;
        let rgb_size = sample_size(&sample)?;
        let rgb = unpad_rows(rgb, rgb_size).ok_or(VisionRuntimeError::InvalidCameraSample)?;
        // Both branches see every frame; take the preview of the same one
        // (or the next), so alert boxes land where the detector saw them.
        let mut preview = None;
        for _ in 0..3 {
            let sample = self
                .preview
                .try_pull_sample(FRAME_TIMEOUT)
                .ok_or(VisionRuntimeError::CameraTimeout)?;
            let (bytes, preview_pts) = sample_bytes(&sample)?;
            let size = sample_size(&sample)?;
            let behind = matches!((preview_pts, pts), (Some(p), Some(f)) if p < f);
            preview = Some((bytes, size));
            if !behind {
                break;
            }
        }
        let (preview, preview_size) = preview.ok_or(VisionRuntimeError::InvalidCameraSample)?;
        if preview.len() != (preview_size.0 * preview_size.1 * 3) as usize {
            return Err(VisionRuntimeError::InvalidCameraSample);
        }
        Ok(Frame {
            rgb,
            rgb_size,
            preview,
            preview_size,
        })
    }
}

/// The bytes and timestamp of a sample's buffer.
fn sample_bytes(sample: &gst::Sample) -> Result<(Vec<u8>, Option<gst::ClockTime>), VisionRuntimeError> {
    let buffer = sample
        .buffer()
        .ok_or(VisionRuntimeError::InvalidCameraSample)?;
    let mapping = buffer
        .map_readable()
        .map_err(|_| VisionRuntimeError::InvalidCameraSample)?;
    Ok((mapping.as_slice().to_vec(), buffer.pts()))
}

/// Drop the padding GStreamer adds to each row of an RGB frame whose rows
/// are not a multiple of 4 bytes long (a 1138-wide frame has 3414-byte rows
/// stored 3416 apart). `None` when the buffer doesn't fit the size.
fn unpad_rows(rgb: Vec<u8>, (width, height): (u32, u32)) -> Option<Vec<u8>> {
    let (row, height) = (width as usize * 3, height as usize);
    if rgb.len() == row * height {
        return Some(rgb);
    }
    let stride = rgb.len().checked_div(height)?;
    if stride < row || stride * height != rgb.len() {
        return None;
    }
    Some(rgb.chunks_exact(stride).flat_map(|line| &line[..row]).copied().collect())
}

/// Width and height from a raw video sample's caps.
fn sample_size(sample: &gst::Sample) -> Result<(u32, u32), VisionRuntimeError> {
    let structure = sample
        .caps()
        .and_then(|caps| caps.structure(0))
        .ok_or(VisionRuntimeError::InvalidCameraSample)?;
    let width = structure
        .get::<i32>("width")
        .map_err(|_| VisionRuntimeError::InvalidCameraSample)?;
    let height = structure
        .get::<i32>("height")
        .map_err(|_| VisionRuntimeError::InvalidCameraSample)?;
    match (u32::try_from(width), u32::try_from(height)) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err(VisionRuntimeError::InvalidCameraSample),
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
    size: (u32, u32),
}

/// A JPEG encoder for whatever size the preview frames have, rebuilt only
/// if that size changes (e.g. the camera restarts with another mode).
#[derive(Default)]
struct Jpegs {
    encoder: Option<JpegEncoder>,
}

impl Jpegs {
    fn encode(&mut self, rgb: &[u8], size: (u32, u32)) -> Result<Arc<[u8]>, VisionRuntimeError> {
        if self.encoder.as_ref().is_none_or(|encoder| encoder.size != size) {
            self.encoder = None;
            self.encoder = Some(JpegEncoder::new(size)?);
        }
        self.encoder
            .as_ref()
            .ok_or(VisionRuntimeError::MissingElement("jpeg encoder"))?
            .encode(rgb)
    }
}

impl JpegEncoder {
    fn new((width, height): (u32, u32)) -> Result<Self, VisionRuntimeError> {
        let description = format!(
            "appsrc name=jpeg_source format=time is-live=false \
             caps=video/x-raw,format=RGB,width={width},height={height},framerate=1/1 ! \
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
            size: (width, height),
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
    input: VisionInput,
    frame_tx: watch::Sender<Option<Arc<[u8]>>>,
    alert_tx: mpsc::Sender<CatAlert>,
    settings: watch::Receiver<RuntimeSettings>,
) -> Result<(), VisionRuntimeError> {
    gst::init()?;
    let _span = tracing::info_span!(
        "vision",
        camera = input.label.as_deref().unwrap_or(crate::cameras::MAIN_ID)
    )
    .entered();
    let hef_path = config.model_dir.join(&config.object_model);
    let mut camera = CameraCapture::new(&input, config.camera_fps, &config.camera_device)?;
    let mut jpegs = Jpegs::default();
    // A second encoder for the fixed-size cat crops, so neither one has to
    // rebuild its pipeline when the size changes.
    let mut crop_jpegs = Jpegs::default();
    let cat_archive = crate::cat_id::CatArchive::from_env();
    let mut detector = HailoYoloDetector::new(hef_path)?;
    let mut gate = PresenceGate::new(config.cat_enter_frames, config.cat_exit_frames);
    let mut motion = MotionWatch::new();
    let mut people = PersonWatch::new(config.camera_fps);
    let event_root = input.event_root.clone();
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
    let mut detection_enabled = settings.borrow().cat_detection_for(&input.camera_id);
    if !detection_enabled {
        tracing::info!("cat detection paused by runtime settings");
    }

    loop {
        let frame = match camera.next_frame() {
            Ok(frame) => frame,
            Err(VisionRuntimeError::CameraTimeout) => {
                tracing::warn!(
                    retry_delay_seconds = RECONNECT_DELAY.as_secs(),
                    "camera stream timed out; reconnecting"
                );
                drop(camera);
                std::thread::sleep(RECONNECT_DELAY);
                camera = CameraCapture::new(&input, config.camera_fps, &config.camera_device)?;
                tracing::info!("camera stream reconnected");
                continue;
            }
            Err(error) => return Err(error),
        };
        let jpeg = jpegs.encode(&frame.preview, frame.preview_size)?;
        frame_tx.send_replace(Some(jpeg.clone()));

        let wants_detection = settings.borrow().cat_detection_for(&input.camera_id);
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
        let motion_scene = {
            let current = settings.borrow();
            MotionScene {
                enabled: current.motion_detection_for(&input.camera_id),
                cat_min_confidence: current.cat_min_confidence_for(&input.camera_id),
                ignore_cats_on_person: current.ignore_cats_on_person,
                zone: detector_zone(frame.rgb_size, current.detect_position_for(&input.camera_id)),
                camera_id: &input.camera_id,
            }
        };
        // People are looked for on the whole frame, not just the cat square,
        // so someone anywhere in view (even right at the lens) is recorded.
        let person_in_view =
            people.step(&frame, &jpeg, &motion_scene, &mut detector, &cat_archive, &mut crop_jpegs);
        if !detection_enabled {
            motion.step(&frame, &motion_scene, person_in_view, &mut detector, &cat_archive, &mut jpegs, &mut crop_jpegs);
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }

        let (min_confidence, ignore_on_person, position) = {
            let current = settings.borrow();
            (
                current.cat_min_confidence_for(&input.camera_id),
                current.ignore_cats_on_person,
                current.detect_position_for(&input.camera_id),
            )
        };
        let Some((square, window)) = square_window(&frame.rgb, frame.rgb_size, position) else {
            tracing::warn!(size = ?frame.rgb_size, "detector frame is not {DETECTOR_SIDE} high and landscape; skipping it");
            continue;
        };
        let detections: Vec<Detection> = detector
            .detect(&square)?
            .iter()
            .map(|detection| window.to_frame(detection))
            .collect();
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
        let transition = gate.observe(confidence.is_some());
        // A cat or a person the detector sees is the detector's event, not a
        // motion one.
        let cat_in_view = confidence.is_some() || gate.present;
        motion.step(
            &frame,
            &motion_scene,
            cat_in_view || person_in_view,
            &mut detector,
            &cat_archive,
            &mut jpegs,
            &mut crop_jpegs,
        );
        if let Some(transition) = transition {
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
                    active_event_id = Some(id.clone());
                    // Mark what the detector took for a cat, so false
                    // positives are obvious from the Telegram photo.
                    // Boxes are normalised, so they fit the preview too.
                    let mut annotated = frame.preview.clone();
                    draw_boxes(
                        &mut annotated,
                        frame.preview_size.0 as usize,
                        frame.preview_size.1 as usize,
                        &selection.accepted,
                    );
                    let plain = jpeg.clone();
                    let photo = match jpegs.encode(&annotated, frame.preview_size) {
                        Ok(photo) => photo,
                        Err(error) => {
                            tracing::warn!(%error, "failed to encode annotated alert photo; sending plain frame");
                            jpeg
                        }
                    };
                    let subjects: Vec<_> = selection
                        .accepted
                        .iter()
                        .map(|cat| {
                            let bbox = crate::cat_id::crop::NormBox {
                                x_min: cat.x_min,
                                y_min: cat.y_min,
                                x_max: cat.x_max,
                                y_max: cat.y_max,
                            };
                            (bbox, cat.confidence)
                        })
                        .collect();
                    let sighting_id = archive_event(
                        &cat_archive,
                        &mut crop_jpegs,
                        &frame.preview,
                        frame.preview_size,
                        &plain,
                        EventDraft {
                            event_id: &id,
                            camera_id: &input.camera_id,
                            trigger: crate::cat_id::archive::Trigger::Detector,
                            kind: None,
                            subjects: &subjects,
                            started_at: now,
                        },
                    );
                    let alert = CatAlert {
                        confidence,
                        jpeg: photo,
                        sighting_id,
                        camera: input.label.clone(),
                        camera_id: input.camera_id.clone(),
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
                        let now = Utc::now();
                        if let Some(event) = events.iter_mut().find(|event| event.id == active_id) {
                            event.ended_at = Some(now);
                        }
                        let sighting_id = format!("{}-{active_id}", input.camera_id);
                        if let Err(error) = cat_archive.set_ended(&sighting_id, now) {
                            tracing::warn!(%error, "failed to record when the cat left");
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

/// An event about to be archived: its id, what fired it and where each
/// subject is on the frame (box and confidence).
struct EventDraft<'a> {
    event_id: &'a str,
    camera_id: &'a str,
    trigger: crate::cat_id::archive::Trigger,
    /// The type, when it is already known; `None` takes the trigger's default.
    kind: Option<crate::cat_id::archive::EventType>,
    subjects: &'a [(crate::cat_id::crop::NormBox, f32)],
    started_at: chrono::DateTime<Utc>,
}

/// Store the event (plain frame + one crop per subject) for the cat
/// identifier and return its id, or `None` if it couldn't be stored: the
/// alert still goes out, it just can't be corrected.
fn archive_event(
    archive: &crate::cat_id::CatArchive,
    crop_jpegs: &mut Jpegs,
    preview: &[u8],
    (width, height): (u32, u32),
    plain_jpeg: &[u8],
    draft: EventDraft<'_>,
) -> Option<Arc<str>> {
    use crate::cat_id::crop::{CROP_SIZE, square_crop};
    let taken_at = draft.started_at;
    let mut crops = Vec::with_capacity(draft.subjects.len());
    for &(bbox, confidence) in draft.subjects {
        let Some(rgb) = square_crop(preview, width, height, bbox) else {
            tracing::warn!(?bbox, "box gives no crop; skipping it");
            continue;
        };
        match crop_jpegs.encode(&rgb, (CROP_SIZE, CROP_SIZE)) {
            Ok(jpeg) => crops.push((bbox, confidence, jpeg)),
            Err(error) => tracing::warn!(%error, "failed to encode crop"),
        }
    }
    let new = crate::cat_id::archive::NewEvent {
        event_id: draft.event_id,
        camera_id: draft.camera_id,
        started_at: taken_at,
        trigger: draft.trigger,
        kind: draft.kind,
        frame_jpeg: plain_jpeg,
        crops: crops.iter().map(|(bbox, confidence, jpeg)| (*bbox, *confidence, &jpeg[..])).collect(),
    };
    let sighting = match archive.save(new) {
        Ok(sighting) => sighting,
        Err(error) => {
            tracing::warn!(%error, "failed to archive camera event");
            return None;
        }
    };
    match archive.prune(taken_at) {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "expired unlabelled cat sightings pruned"),
        Err(error) => tracing::warn!(%error, "failed to prune cat sightings"),
    }
    tracing::info!(id = %sighting.id, trigger = ?sighting.trigger, crops = sighting.crops.len(), "camera event archived");
    Some(Arc::from(sighting.id))
}

/// What the motion watch needs to know about its camera right now.
struct MotionScene<'a> {
    /// Whether motion events are recorded ([`RuntimeSettings::motion_detection_for`]).
    enabled: bool,
    /// Horizontal span of the frame that is watched (the detector's square).
    zone: (f32, f32),
    /// The cat detector's threshold and person filter, for the look at the
    /// whole frame when a motion starts.
    cat_min_confidence: f32,
    ignore_cats_on_person: bool,
    camera_id: &'a str,
}

/// Time motion is ignored for after the detector saw a cat or a person:
/// their last steps out of the frame belong to the detector's event.
const MOTION_HOLD_AFTER_SUBJECT: Duration = Duration::from_secs(10);

/// Turns [`MotionDetector`] steps into archived [`crate::cat_id::archive::Event`]s
/// with the motion trigger. It never alerts. When a motion starts the model
/// looks at the whole frame once ([`motion_subjects`]): a person makes it a
/// person event; otherwise the identifier decides later whether it was a pet.
struct MotionWatch {
    detector: MotionDetector,
    clock: Instant,
    /// Best view of a motion that is still starting: preview frame and box.
    best: Option<(Vec<u8>, (u32, u32), crate::cat_id::crop::NormBox)>,
    /// Archive id of the open event.
    open: Option<Arc<str>>,
    hold_until: Option<Instant>,
}

impl MotionWatch {
    fn new() -> Self {
        Self {
            detector: MotionDetector::new(),
            clock: Instant::now(),
            best: None,
            open: None,
            hold_until: None,
        }
    }

    fn step(
        &mut self,
        frame: &Frame,
        scene: &MotionScene<'_>,
        subject_in_view: bool,
        detector: &mut HailoYoloDetector,
        archive: &crate::cat_id::CatArchive,
        jpegs: &mut Jpegs,
        crop_jpegs: &mut Jpegs,
    ) {
        if !scene.enabled {
            if let Some(id) = self.open.take() {
                self.close(archive, &id, Duration::ZERO);
            }
            if self.detector.active() || self.best.is_some() {
                self.detector = MotionDetector::new();
                self.best = None;
            }
            return;
        }
        let step = self.detector.observe(&frame.preview, frame.preview_size, self.clock.elapsed(), scene.zone);
        if subject_in_view {
            self.hold_until = Some(Instant::now() + MOTION_HOLD_AFTER_SUBJECT);
        }
        if self.hold_until.is_some_and(|until| Instant::now() < until) {
            // The detector's own event covers this; drop ours if one is open.
            self.detector.cancel();
            self.best = None;
            if let Some(id) = self.open.take() {
                match archive.remove(&id) {
                    Ok(()) => tracing::info!(%id, "motion event dropped: the detector saw a cat or a person"),
                    Err(error) => tracing::warn!(%error, %id, "failed to drop a motion event"),
                }
            }
            return;
        }
        match step {
            MotionStep::Candidate { bbox, best: true } => {
                self.best = Some((frame.preview.clone(), frame.preview_size, bbox));
            }
            MotionStep::Started { began } => {
                let Some((preview, size, bbox)) = self.best.take() else { return };
                let now = Utc::now() - chrono::Duration::from_std(began).unwrap_or_default();
                let event_id = format!("motion-{}", now.timestamp_millis());
                let plain = match jpegs.encode(&preview, size) {
                    Ok(jpeg) => jpeg,
                    Err(error) => {
                        tracing::warn!(%error, "failed to encode a motion event's frame");
                        return;
                    }
                };
                // The blob only says that something moved inside the watched
                // square. One look at the whole frame says what: a cat, else
                // a person, else just that movement.
                let seen = whole_frame_detections(detector, &preview, size).unwrap_or_else(|error| {
                    tracing::warn!(%error, "whole-frame detection failed; motion event keeps its blob");
                    Vec::new()
                });
                let (kind, subjects) =
                    motion_subjects(&seen, scene.cat_min_confidence, scene.ignore_cats_on_person, bbox);
                self.open = archive_event(
                    archive,
                    crop_jpegs,
                    &preview,
                    size,
                    &plain,
                    EventDraft {
                        event_id: &event_id,
                        camera_id: scene.camera_id,
                        trigger: crate::cat_id::archive::Trigger::Motion,
                        kind,
                        subjects: &subjects,
                        started_at: now,
                    },
                );
            }
            MotionStep::Ended { quiet_for } => {
                self.best = None;
                if let Some(id) = self.open.take() {
                    self.close(archive, &id, quiet_for);
                }
            }
            MotionStep::Candidate { best: false, .. } | MotionStep::Moving | MotionStep::Nothing => {}
        }
    }

    fn close(&self, archive: &crate::cat_id::CatArchive, id: &str, quiet_for: Duration) {
        let ended = Utc::now() - chrono::Duration::from_std(quiet_for).unwrap_or_default();
        match archive.set_ended(id, ended) {
            Ok(()) => tracing::info!(id, "motion event ended"),
            Err(error) => tracing::warn!(%error, id, "failed to record when the motion ended"),
        }
    }
}

/// Number of frames at `fps` that covers `duration`, at least one.
fn frames_for(duration: Duration, fps: u32) -> u32 {
    (duration.as_secs_f32() * fps.max(1) as f32).ceil().max(1.0) as u32
}

/// Opens a person event when the detector sees a person on the whole frame
/// for [`PERSON_ENTER`], and closes it after [`PERSON_EXIT`] without one.
/// It follows the camera's motion switch and never alerts. The cat detector
/// only looks at its square (the litter-box zone), so this is the pass that
/// catches someone anywhere in view, even with a face filling the lens.
struct PersonWatch {
    gate: PresenceGate,
    /// Archive id of the open person event.
    open: Option<Arc<str>>,
    /// Whether the last whole-frame pass found an error, so it is logged once.
    failing: bool,
}

impl PersonWatch {
    fn new(fps: u32) -> Self {
        Self {
            gate: PresenceGate::new(frames_for(PERSON_ENTER, fps), frames_for(PERSON_EXIT, fps)),
            open: None,
            failing: false,
        }
    }

    /// Look for people on `frame` and open or close the person event.
    /// Returns whether a person is in view (seen now or still present).
    fn step(
        &mut self,
        frame: &Frame,
        plain_jpeg: &[u8],
        scene: &MotionScene<'_>,
        detector: &mut HailoYoloDetector,
        archive: &crate::cat_id::CatArchive,
        crop_jpegs: &mut Jpegs,
    ) -> bool {
        if !scene.enabled {
            self.gate.reset();
            if let Some(id) = self.open.take() {
                close_event(archive, &id, Utc::now());
            }
            return false;
        }
        let detections = match whole_frame_detections(detector, &frame.preview, frame.preview_size) {
            Ok(detections) => {
                self.failing = false;
                detections
            }
            Err(error) => {
                if !self.failing {
                    tracing::warn!(%error, "whole-frame detection failed; no person events until it works");
                }
                self.failing = true;
                Vec::new()
            }
        };
        let person = main_person(&detections);
        match self.gate.observe(person.is_some()) {
            Some(PresenceTransition::Entered) => {
                // The gate only enters on a frame with a person.
                if let Some(person) = person {
                    let now = Utc::now();
                    let event_id =
                        format!("{}{}", crate::cat_id::archive::PERSON_EVENT_PREFIX, now.timestamp_millis());
                    self.open = archive_event(
                        archive,
                        crop_jpegs,
                        &frame.preview,
                        frame.preview_size,
                        plain_jpeg,
                        EventDraft {
                            event_id: &event_id,
                            camera_id: scene.camera_id,
                            trigger: crate::cat_id::archive::Trigger::Detector,
                            kind: Some(crate::cat_id::archive::EventType::Person),
                            subjects: &[(norm_box(person), person.confidence)],
                            started_at: now,
                        },
                    );
                }
            }
            Some(PresenceTransition::Exited) => {
                // The person left when the gate's exit streak began.
                if let Some(id) = self.open.take() {
                    let ended = Utc::now() - chrono::Duration::from_std(PERSON_EXIT).unwrap_or_default();
                    close_event(archive, &id, ended);
                }
            }
            None => {}
        }
        person.is_some() || self.gate.present
    }
}

/// Record when the archived person event `id` ended.
fn close_event(archive: &crate::cat_id::CatArchive, id: &str, ended: chrono::DateTime<Utc>) {
    match archive.set_ended(id, ended) {
        Ok(()) => tracing::info!(id, "person event ended"),
        Err(error) => tracing::warn!(%error, id, "failed to record when the person left"),
    }
}

/// The largest confident person among `detections`.
fn main_person(detections: &[Detection]) -> Option<&Detection> {
    let area = |d: &Detection| (d.x_max - d.x_min) * (d.y_max - d.y_min);
    detections
        .iter()
        .filter(|d| d.class_id == PERSON_CLASS_ID && d.confidence >= PERSON_MIN_CONFIDENCE)
        .max_by(|a, b| area(a).total_cmp(&area(b)))
}

/// A detection's box as the archive stores it.
fn norm_box(d: &Detection) -> crate::cat_id::crop::NormBox {
    crate::cat_id::crop::NormBox {
        x_min: d.x_min,
        y_min: d.y_min,
        x_max: d.x_max,
        y_max: d.y_max,
    }
}

/// Why a whole-frame detection pass gave nothing.
#[derive(Debug, Error)]
enum WholeFrameError {
    #[error("preview is {0:?}, not {DETECTOR_SIDE} wide and landscape")]
    Shape((u32, u32)),
    #[error(transparent)]
    Hailo(#[from] HailoVisionError),
}

/// Run the detector over a whole preview frame, letterboxed into its square,
/// with the boxes mapped back to the frame.
fn whole_frame_detections(
    detector: &mut HailoYoloDetector,
    preview: &[u8],
    size: (u32, u32),
) -> Result<Vec<Detection>, WholeFrameError> {
    let (square, bars) = letterbox(preview, size).ok_or(WholeFrameError::Shape(size))?;
    Ok(detector.detect(&square)?.iter().map(|detection| bars.to_frame(detection)).collect())
}

/// Where a letterboxed frame sits inside the detector's square: its first
/// row and its height, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Letterbox {
    top: u32,
    height: u32,
}

impl Letterbox {
    /// Map a detection on the square back to the frame's own coordinates.
    fn to_frame(self, detection: &Detection) -> Detection {
        let side = DETECTOR_SIDE as f32;
        let map = |y: f32| ((y * side - self.top as f32) / self.height as f32).clamp(0.0, 1.0);
        Detection {
            y_min: map(detection.y_min),
            y_max: map(detection.y_max),
            ..detection.clone()
        }
    }
}

/// Centre a landscape RGB frame [`DETECTOR_SIDE`] wide in the detector's
/// square, with grey bars above and below. `None` for any other shape.
fn letterbox(rgb: &[u8], (width, height): (u32, u32)) -> Option<(Vec<u8>, Letterbox)> {
    if width != DETECTOR_SIDE || height == 0 || height > width || rgb.len() != (width * height * 3) as usize {
        return None;
    }
    let side = DETECTOR_SIDE as usize;
    let top = (DETECTOR_SIDE - height) / 2;
    let mut square = vec![LETTERBOX_GREY; side * side * 3];
    let start = top as usize * side * 3;
    square[start..start + rgb.len()].copy_from_slice(rgb);
    Some((square, Letterbox { top, height }))
}

/// What a motion event shows, from one detection pass over the whole frame,
/// in order of priority: the cats the detector accepts (the type stays the
/// trigger's default, since the identifier names them later), else the
/// largest confident person (a person event), else the moving `blob`.
fn motion_subjects(
    detections: &[Detection],
    cat_min_confidence: f32,
    ignore_cats_on_person: bool,
    blob: crate::cat_id::crop::NormBox,
) -> (Option<crate::cat_id::archive::EventType>, Vec<(crate::cat_id::crop::NormBox, f32)>) {
    let cats = select_cats(detections, cat_min_confidence, ignore_cats_on_person).accepted;
    if !cats.is_empty() {
        return (None, cats.iter().map(|cat| (norm_box(cat), cat.confidence)).collect());
    }
    match main_person(detections) {
        Some(person) => (
            Some(crate::cat_id::archive::EventType::Person),
            vec![(norm_box(person), person.confidence)],
        ),
        None => (None, vec![(blob, 0.0)]),
    }
}

/// Horizontal span (0.0 to 1.0) of the frame the detector's square covers,
/// for a frame of `size` and the square at `position` (see [`square_window`]).
fn detector_zone((width, height): (u32, u32), position: f32) -> (f32, f32) {
    if width <= height || width == 0 {
        return (0.0, 1.0);
    }
    let left = (width - height) as f32 * position.clamp(0.0, 1.0);
    (left / width as f32, (left + height as f32) / width as f32)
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
/// Where the detector's square sits in the detector frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    /// Left edge of the square, in pixels.
    left: u32,
    /// Side of the square (the frame's height).
    side: u32,
    /// Width of the whole frame.
    width: u32,
}

impl Window {
    /// A detection normalised to the square, normalised to the whole frame
    /// instead (the height is the same, so only x changes).
    fn to_frame(&self, detection: &Detection) -> Detection {
        let width = self.width as f32;
        let x = |value: f32| (self.left as f32 + value * self.side as f32) / width;
        Detection {
            x_min: x(detection.x_min),
            x_max: x(detection.x_max),
            ..detection.clone()
        }
    }
}

/// Crop the square the detector takes from a landscape RGB frame
/// [`DETECTOR_SIDE`] high: `position` 0.0 is its left edge, 1.0 its right
/// edge, 0.5 the centre. `None` for any other shape.
fn square_window(rgb: &[u8], (width, height): (u32, u32), position: f32) -> Option<(Vec<u8>, Window)> {
    if height != DETECTOR_SIDE || width < height || rgb.len() != (width * height * 3) as usize {
        return None;
    }
    let spare = width - height;
    let left = ((spare as f32) * position.clamp(0.0, 1.0)).round() as u32;
    let left = left.min(spare);
    let (row, start, side_bytes) = (width as usize * 3, left as usize * 3, height as usize * 3);
    let mut square = Vec::with_capacity(side_bytes * height as usize);
    for line in rgb.chunks_exact(row) {
        square.extend_from_slice(&line[start..start + side_bytes]);
    }
    Some((
        square,
        Window {
            left,
            side: height,
            width,
        },
    ))
}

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
            let description = pipeline_description(source, 5600, 2, "/dev/video0");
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
    fn square_window_crops_without_squashing() {
        // A 16:9 frame 640 high, each pixel's red channel = its column / 4.
        let (width, height) = (1136u32, DETECTOR_SIDE);
        let rgb: Vec<u8> = (0..height)
            .flat_map(|_| (0..width).flat_map(|x| [(x / 4) as u8, 0, 0]))
            .collect();
        for (position, left) in [(0.0, 0), (0.5, 248), (1.0, 496), (7.0, 496)] {
            let (square, window) = square_window(&rgb, (width, height), position).expect("square");
            assert_eq!(square.len(), (DETECTOR_SIDE * DETECTOR_SIDE * 3) as usize);
            assert_eq!(window, Window { left, side: DETECTOR_SIDE, width });
            assert_eq!(square[0], (left / 4) as u8, "first column of row 0");
            let last_row = (DETECTOR_SIDE as usize - 1) * DETECTOR_SIDE as usize * 3;
            assert_eq!(square[last_row], (left / 4) as u8, "first column of the last row");
        }
        assert!(square_window(&rgb, (width, 480), 0.5).is_none());
        assert!(square_window(&[0; 640 * 640 * 3], (640, 640), 0.5).is_some());
        assert!(square_window(&[0; 360 * 640 * 3], (360, 640), 0.5).is_none(), "portrait");
    }

    #[test]
    fn padded_rows_are_unpacked() {
        // Width 3 → 9-byte rows stored 12 apart.
        let padded: Vec<u8> = (0..2u8).flat_map(|r| (0..12u8).map(move |i| r * 100 + i)).collect();
        let rows = unpad_rows(padded, (3, 2)).expect("fits");
        assert_eq!(rows.len(), 18);
        assert_eq!(&rows[9..11], &[100, 101]);
        assert_eq!(unpad_rows(vec![0; 18], (3, 2)).map(|v| v.len()), Some(18));
        assert_eq!(unpad_rows(vec![0; 17], (3, 2)), None);
    }

    #[test]
    fn detections_map_back_to_the_whole_frame() {
        let window = Window { left: 248, side: 640, width: 1136 };
        let mapped = window.to_frame(&det(CAT_CLASS_ID, 0.9, 0.0, 0.25, 1.0, 0.75));
        assert!((mapped.x_min - 248.0 / 1136.0).abs() < 1e-6);
        assert!((mapped.x_max - 888.0 / 1136.0).abs() < 1e-6);
        assert_eq!((mapped.y_min, mapped.y_max), (0.25, 0.75));
    }

    #[test]
    fn letterbox_centres_the_frame_and_maps_boxes_back() {
        let (width, height) = (DETECTOR_SIDE, 360u32);
        let rgb = vec![7u8; (width * height * 3) as usize];
        let (square, bars) = letterbox(&rgb, (width, height)).expect("letterbox");
        assert_eq!(bars, Letterbox { top: 140, height: 360 });
        let row = DETECTOR_SIDE as usize * 3;
        assert_eq!(square[139 * row], LETTERBOX_GREY);
        assert_eq!(square[140 * row], 7);
        assert_eq!(square[499 * row], 7);
        assert_eq!(square[500 * row], LETTERBOX_GREY);
        // The frame's top and bottom edges, as the model sees them.
        let mapped = bars.to_frame(&det(PERSON_CLASS_ID, 0.9, 0.2, 140.0 / 640.0, 0.6, 500.0 / 640.0));
        assert!(mapped.y_min.abs() < 1e-6 && (mapped.y_max - 1.0).abs() < 1e-6);
        assert_eq!((mapped.x_min, mapped.x_max), (0.2, 0.6));
        assert!(letterbox(&rgb, (width, 361)).is_none(), "wrong length");
        assert!(letterbox(&[0; 320 * 180 * 3], (320, 180)).is_none(), "not the detector's width");
    }

    #[test]
    fn a_motion_event_shows_a_cat_before_a_person_before_the_blob() {
        use crate::cat_id::archive::EventType;
        let blob = crate::cat_id::crop::NormBox { x_min: 0.1, y_min: 0.4, x_max: 0.3, y_max: 0.8 };
        let person = det(PERSON_CLASS_ID, 0.8, 0.5, 0.0, 1.0, 1.0);
        let small_person = det(PERSON_CLASS_ID, 0.9, 0.0, 0.0, 0.1, 0.2);
        let cat = det(CAT_CLASS_ID, 0.7, 0.1, 0.5, 0.3, 0.8);

        let (kind, subjects) = motion_subjects(&[person.clone(), cat.clone()], 0.5, true, blob);
        assert_eq!(kind, None, "a cat keeps the trigger's default type");
        assert_eq!(subjects.len(), 1);
        assert_eq!((subjects[0].0.x_min, subjects[0].1), (0.1, 0.7));

        let (kind, subjects) = motion_subjects(&[small_person, person.clone()], 0.5, true, blob);
        assert_eq!(kind, Some(EventType::Person));
        assert_eq!((subjects[0].0.x_min, subjects[0].1), (0.5, 0.8), "the largest person");

        let unsure = det(PERSON_CLASS_ID, 0.3, 0.5, 0.0, 1.0, 1.0);
        let weak_cat = det(CAT_CLASS_ID, 0.2, 0.1, 0.5, 0.3, 0.8);
        let (kind, subjects) = motion_subjects(&[unsure, weak_cat], 0.5, true, blob);
        assert_eq!(kind, None);
        assert_eq!(subjects, vec![(blob, 0.0)]);
    }

    #[test]
    fn main_person_is_the_largest_confident_one() {
        let close = det(PERSON_CLASS_ID, 0.6, 0.2, 0.0, 0.8, 1.0);
        let far = det(PERSON_CLASS_ID, 0.95, 0.0, 0.0, 0.1, 0.3);
        let unsure_huge = det(PERSON_CLASS_ID, 0.3, 0.0, 0.0, 1.0, 1.0);
        let cat = det(CAT_CLASS_ID, 0.9, 0.0, 0.0, 1.0, 1.0);
        let seen = [far, unsure_huge.clone(), close, cat.clone()];
        assert_eq!(main_person(&seen).map(|d| d.x_min), Some(0.2));
        assert!(main_person(&[unsure_huge, cat]).is_none());
    }

    #[test]
    fn person_gate_opens_within_a_second_and_closes_after_the_exit_time() {
        assert_eq!(frames_for(PERSON_ENTER, 2), 2);
        assert_eq!(frames_for(PERSON_EXIT, 2), 16);
        assert_eq!(frames_for(Duration::from_millis(100), 0), 1, "never zero frames");
        // A face at the lens for ~2 s at 2 fps (as on 2026-12-08) opens an event.
        let mut gate = PresenceGate::new(frames_for(PERSON_ENTER, 2), frames_for(PERSON_EXIT, 2));
        assert_eq!(gate.observe(true), None);
        assert_eq!(gate.observe(true), Some(PresenceTransition::Entered));
        for _ in 0..15 {
            assert_eq!(gate.observe(false), None);
        }
        assert_eq!(gate.observe(false), Some(PresenceTransition::Exited));
    }

    #[test]
    fn whole_frame_detection_rejects_other_shapes() {
        assert!(letterbox(&[0; 10], (640, 360)).is_none(), "wrong buffer length");
        assert!(letterbox(&vec![0; 320 * 180 * 3], (320, 180)).is_none(), "not detector-wide");
    }

    #[test]
    fn udp_pipeline_requests_a_large_receive_buffer() {
        let description = pipeline_description("udp", 5600, 2, "/dev/video0");
        assert!(description.contains(&format!("buffer-size={UDP_RECEIVE_BUFFER_BYTES}")));
    }

    #[test]
    fn pipeline_keeps_the_aspect_ratio_in_both_branches() {
        for source in ["udp", "v4l2", "csi"] {
            let description = pipeline_description(source, 5600, 2, "/dev/video0");
            assert!(description.contains(&format!(
                "height={DETECTOR_SIDE},pixel-aspect-ratio=1/1 ! appsink name=camera_sink"
            )));
            assert!(description.contains(&format!(
                "width={PREVIEW_WIDTH},pixel-aspect-ratio=1/1 ! appsink name=preview_sink"
            )));
            let tee = description.find("tee name=split").expect("tee present");
            assert!(description.find("videorate").expect("videorate") < tee);
        }
        // The CSI flip happens once, before the split.
        let csi = pipeline_description("csi", 5600, 2, "/dev/video0");
        assert!(csi.find("videoflip").expect("flip") < csi.find("tee").expect("tee"));
    }

    #[test]
    fn udp_pipeline_reads_the_camera_port() {
        assert!(pipeline_description("udp", 5600, 2, "/dev/video0").contains("udpsrc address=127.0.0.1 port=5600 "));
        assert!(pipeline_description("udp", 5601, 2, "/dev/video0").contains("udpsrc address=127.0.0.1 port=5601 "));
    }

    #[test]
    fn detector_zone_follows_the_square() {
        assert_eq!(detector_zone((640, 640), 0.5), (0.0, 1.0));
        let (left, right) = detector_zone((1280, 640), 0.0);
        assert!(left.abs() < 1e-6 && (right - 0.5).abs() < 1e-6);
        let (left, right) = detector_zone((1280, 640), 0.5);
        assert!((left - 0.25).abs() < 1e-6 && (right - 0.75).abs() < 1e-6);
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
