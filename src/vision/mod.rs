//! Vision pipeline — camera capture + Hailo-10H NPU inference
//! Uses HailoRT C API via FFI bindings.
//! Placeholder — FFI and model integration pending.

#[cfg(feature = "hailo-vision")]
pub mod hailo;
// Only the vision runtime feeds the motion detector.
#[cfg_attr(not(feature = "hailo-vision"), allow(dead_code))]
pub mod motion;
#[cfg(feature = "hailo-vision")]
pub mod runtime;
