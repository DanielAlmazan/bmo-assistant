//! Vision pipeline — camera capture + Hailo-10H NPU inference
//! Uses HailoRT C API via FFI bindings.
//! Placeholder — FFI and model integration pending.

use crate::config::VisionConfig;

#[cfg(feature = "hailo-vision")]
pub mod hailo;
#[cfg(feature = "hailo-vision")]
pub mod runtime;

pub struct VisionPipeline {
    config: VisionConfig,
}

impl VisionPipeline {
    pub fn new(config: VisionConfig) -> Self {
        Self { config }
    }

    pub fn detect_objects(&self, _frame: &[u8]) -> Vec<String> {
        Vec::new()
    }
}
