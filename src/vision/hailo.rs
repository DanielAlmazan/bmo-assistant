//! Hailo-10H inference through the vendor GStreamer plugin.

use std::path::Path;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use thiserror::Error;

const COCO_CLASS_COUNT: usize = 80;
const MAX_BOXES_PER_CLASS: usize = 100;
/// COCO class id for `person`.
pub const PERSON_CLASS_ID: u16 = 0;
/// COCO class id for `cat`.
pub const CAT_CLASS_ID: u16 = 15;
/// Classes kept from the NMS output: cats, plus people so the runtime can
/// discard "cats" that are really part of a person.
const KEPT_CLASS_IDS: [u16; 2] = [PERSON_CLASS_ID, CAT_CLASS_ID];
const BOX_FLOAT_COUNT: usize = 5;
const RGB_FRAME_SIZE: usize = 640 * 640 * 3;
const SAMPLE_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(10);

/// A normalized object detection returned by the Hailo NMS layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    /// Zero-based COCO class identifier.
    pub class_id: u16,
    /// Model confidence in the inclusive range 0.0 to 1.0.
    pub confidence: f32,
    /// Normalized top coordinate.
    pub y_min: f32,
    /// Normalized left coordinate.
    pub x_min: f32,
    /// Normalized bottom coordinate.
    pub y_max: f32,
    /// Normalized right coordinate.
    pub x_max: f32,
}

/// Errors produced while configuring or running Hailo inference.
#[derive(Debug, Error)]
pub enum HailoVisionError {
    #[error("GStreamer initialization failed: {0}")]
    Initialization(#[from] gst::glib::Error),
    #[error("GStreamer state change failed: {0}")]
    StateChange(#[from] gst::StateChangeError),
    #[error("GStreamer flow failed: {0}")]
    Flow(#[from] gst::FlowError),
    #[error("pipeline element '{0}' is missing or has an unexpected type")]
    MissingElement(&'static str),
    #[error("RGB frame has {actual} bytes; expected {expected}")]
    InvalidFrameSize { actual: usize, expected: usize },
    #[error("timed out waiting for Hailo inference output")]
    OutputTimeout,
    #[error("Hailo output sample has no buffer")]
    MissingBuffer,
    #[error("Hailo output memory sizes are {sizes:?}; expected one {expected}-byte NMS tensor")]
    UnexpectedTensorLayout { sizes: Vec<usize>, expected: usize },
    #[error("invalid Hailo NMS output: {0}")]
    InvalidOutput(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Owns a GStreamer pipeline backed by the official HailoRT plugin.
pub struct HailoYoloDetector {
    pipeline: gst::Pipeline,
    appsrc: gst_app::AppSrc,
    appsink: gst_app::AppSink,
}

/// HailoRT VDevice group used by `hailonet`, so the NPU is shared with the
/// LLM bridge process. Kept here because `examples/vision_cat_smoke.rs`
/// includes this file directly; a test in `config.rs` checks it matches
/// `crate::config::HAILO_VDEVICE_GROUP`.
pub const VDEVICE_GROUP: &str = "SHARED";

impl HailoYoloDetector {
    /// Load a YOLO HEF with one RGB input and an embedded NMS output.
    pub fn new(hef_path: impl AsRef<Path>) -> Result<Self, HailoVisionError> {
        gst::init()?;
        let hef_path = hef_path.as_ref().to_string_lossy();
        let escaped_path = hef_path.replace('\\', "\\\\").replace('"', "\\\"");
        let description = format!(
            "appsrc name=vision_source format=time is-live=false \
             caps=video/x-raw,format=RGB,width=640,height=640,framerate=1/1 ! \
             queue ! hailonet hef-path=\"{escaped_path}\" output-format-type=float32 \
             vdevice-group-id={group} ! \
             appsink name=vision_sink sync=false max-buffers=1 drop=false",
            group = VDEVICE_GROUP,
        );

        let pipeline = gst::parse::launch(&description)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| HailoVisionError::MissingElement("pipeline"))?;
        let appsrc = pipeline
            .by_name("vision_source")
            .and_then(|element| element.downcast::<gst_app::AppSrc>().ok())
            .ok_or(HailoVisionError::MissingElement("vision_source"))?;
        let appsink = pipeline
            .by_name("vision_sink")
            .and_then(|element| element.downcast::<gst_app::AppSink>().ok())
            .ok_or(HailoVisionError::MissingElement("vision_sink"))?;

        pipeline.set_state(gst::State::Playing)?;
        Ok(Self {
            pipeline,
            appsrc,
            appsink,
        })
    }

    /// Run one RGB frame and return the COCO cat and person detections.
    pub fn detect(&mut self, rgb_frame: &[u8]) -> Result<Vec<Detection>, HailoVisionError> {
        if rgb_frame.len() != RGB_FRAME_SIZE {
            return Err(HailoVisionError::InvalidFrameSize {
                actual: rgb_frame.len(),
                expected: RGB_FRAME_SIZE,
            });
        }

        let mut buffer = gst::Buffer::with_size(rgb_frame.len())
            .map_err(|_| HailoVisionError::InvalidOutput("cannot allocate input buffer".into()))?;
        buffer
            .get_mut()
            .ok_or_else(|| HailoVisionError::InvalidOutput("input buffer is shared".into()))?
            .copy_from_slice(0, rgb_frame)
            .map_err(|_| HailoVisionError::InvalidOutput("cannot copy input frame".into()))?;
        self.appsrc.push_buffer(buffer)?;

        let sample = self
            .appsink
            .try_pull_sample(SAMPLE_TIMEOUT)
            .ok_or(HailoVisionError::OutputTimeout)?;
        let buffer = sample.buffer().ok_or(HailoVisionError::MissingBuffer)?;

        let expected_tensor_size = nms_tensor_size();
        let tensors = buffer
            .iter_meta::<gst::ParentBufferMeta>()
            .filter_map(|meta| {
                let parent = meta.parent_owned();
                let mapping = parent.map_readable().ok()?;
                (mapping.size() == expected_tensor_size).then(|| mapping.as_slice().to_vec())
            })
            .collect::<Vec<_>>();
        let parent_sizes = buffer
            .iter_meta::<gst::ParentBufferMeta>()
            .filter_map(|meta| {
                let parent = meta.parent_owned();
                parent.map_readable().ok().map(|mapping| mapping.size())
            })
            .collect::<Vec<_>>();
        if tensors.len() != 1 {
            return Err(HailoVisionError::UnexpectedTensorLayout {
                sizes: parent_sizes,
                expected: expected_tensor_size,
            });
        }

        parse_detections(&tensors[0])
    }
}

impl Drop for HailoYoloDetector {
    fn drop(&mut self) {
        if let Err(error) = self.pipeline.set_state(gst::State::Null) {
            tracing::warn!(%error, "failed to stop Hailo vision pipeline");
        }
    }
}

fn nms_tensor_size() -> usize {
    COCO_CLASS_COUNT * (1 + MAX_BOXES_PER_CLASS * BOX_FLOAT_COUNT) * size_of::<f32>()
}

fn parse_detections(output: &[u8]) -> Result<Vec<Detection>, HailoVisionError> {
    let expected = nms_tensor_size();
    if output.len() != expected {
        return Err(HailoVisionError::InvalidOutput(format!(
            "expected {expected} bytes, received {}",
            output.len()
        )));
    }

    // HAILO_NMS_BY_CLASS is packed, not fixed-stride: each class count is
    // followed by exactly that many boxes, and the next class begins there.
    let mut offset = 0;
    let mut detections = Vec::new();
    for class_id in 0..COCO_CLASS_COUNT {
        let count_value = read_f32(output, offset)?;
        offset += size_of::<f32>();
        if !count_value.is_finite() || count_value < 0.0 || count_value.fract() != 0.0 {
            return Err(HailoVisionError::InvalidOutput(format!(
                "class {class_id} has invalid detection count {count_value}"
            )));
        }
        let count = count_value as usize;
        if count > MAX_BOXES_PER_CLASS {
            return Err(HailoVisionError::InvalidOutput(format!(
                "class {class_id} detection count {count} exceeds {MAX_BOXES_PER_CLASS}"
            )));
        }

        for index in 0..count {
            let values = [
                read_f32(output, offset)?,
                read_f32(output, offset + 4)?,
                read_f32(output, offset + 8)?,
                read_f32(output, offset + 12)?,
                read_f32(output, offset + 16)?,
            ];
            offset += BOX_FLOAT_COUNT * size_of::<f32>();
            if values.iter().any(|value| !value.is_finite()) {
                return Err(HailoVisionError::InvalidOutput(format!(
                    "class {class_id} detection {index} contains a non-finite value"
                )));
            }
            if !(0.0..=1.0).contains(&values[4]) {
                return Err(HailoVisionError::InvalidOutput(format!(
                    "class {class_id} detection {index} has confidence {} outside [0, 1]",
                    values[4]
                )));
            }
            if KEPT_CLASS_IDS.contains(&(class_id as u16)) {
                detections.push(Detection {
                    class_id: class_id as u16,
                    y_min: values[0],
                    x_min: values[1],
                    y_max: values[2],
                    x_max: values[3],
                    confidence: values[4],
                });
            }
        }
    }
    Ok(detections)
}

fn read_f32(buffer: &[u8], offset: usize) -> Result<f32, HailoVisionError> {
    let bytes = buffer
        .get(offset..offset + size_of::<f32>())
        .ok_or_else(|| HailoVisionError::InvalidOutput("truncated float".to_owned()))?;
    Ok(f32::from_ne_bytes(bytes.try_into().map_err(|_| {
        HailoVisionError::InvalidOutput("invalid float width".to_owned())
    })?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cat_class_from_packed_nms() {
        let mut output = vec![0_u8; nms_tensor_size()];
        let offset = usize::from(CAT_CLASS_ID) * size_of::<f32>();
        output[offset..offset + 4].copy_from_slice(&1.0_f32.to_ne_bytes());
        for (index, value) in [0.1_f32, 0.2, 0.8, 0.9, 0.95].into_iter().enumerate() {
            let start = offset + 4 + index * 4;
            output[start..start + 4].copy_from_slice(&value.to_ne_bytes());
        }

        let detections = parse_detections(&output).unwrap();
        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].class_id, 15);
        assert_eq!(detections[0].confidence, 0.95);
    }

    #[test]
    fn keeps_people_and_skips_other_classes() {
        // Class 0 (person) with one box, classes 1 (bicycle) and 15 (cat)
        // with one box each; every other class is empty.
        let mut floats = Vec::new();
        for class_id in 0..COCO_CLASS_COUNT {
            if matches!(class_id, 0 | 1 | 15) {
                floats.push(1.0_f32);
                floats.extend([0.1, 0.1, 0.9, 0.5, 0.7 + class_id as f32 / 100.0]);
            } else {
                floats.push(0.0);
            }
        }
        let mut output = vec![0_u8; nms_tensor_size()];
        for (index, value) in floats.into_iter().enumerate() {
            output[index * 4..index * 4 + 4].copy_from_slice(&value.to_ne_bytes());
        }

        let detections = parse_detections(&output).unwrap();
        let classes: Vec<u16> = detections.iter().map(|d| d.class_id).collect();
        assert_eq!(classes, vec![PERSON_CLASS_ID, CAT_CLASS_ID]);
    }

    #[test]
    fn rejects_detection_count_above_model_capacity() {
        let mut output = vec![0_u8; nms_tensor_size()];
        let offset = usize::from(CAT_CLASS_ID) * size_of::<f32>();
        output[offset..offset + 4].copy_from_slice(&101.0_f32.to_ne_bytes());

        assert!(parse_detections(&output).is_err());
    }

    #[test]
    fn rejects_non_finite_detection_values() {
        let mut output = vec![0_u8; nms_tensor_size()];
        let offset = usize::from(CAT_CLASS_ID) * size_of::<f32>();
        output[offset..offset + 4].copy_from_slice(&1.0_f32.to_ne_bytes());
        output[offset + 4..offset + 8].copy_from_slice(&f32::NAN.to_ne_bytes());

        assert!(parse_detections(&output).is_err());
    }
}
