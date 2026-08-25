//! Vision pipeline — camera capture + Hailo-10H NPU inference
//! Uses HailoRT C API via FFI bindings.
//! Placeholder — FFI and model integration pending.

#[cfg(feature = "hailo-vision")]
pub mod hailo;
#[cfg(feature = "hailo-vision")]
pub mod runtime;
