//! BMO's animated face as pure data.
//!
//! This crate is the face's single source of truth: the poses of each
//! state, the twelve Spanish mouth shapes, blinking, gaze, smoothing and
//! the lip-sync sampling of the `speak` timelines the server sends. It is a
//! port of the model in `web/face.js` and draws nothing itself: every
//! [`Face::frame`] returns a [`Scene`], a list of shapes in a 1280×720
//! view box, and each renderer (the native Pi display, later the web page
//! through WebAssembly) paints that list its own way.
//!
//! Time is always a caller-supplied monotonic clock in milliseconds, so the
//! model is deterministic and easy to test.

mod face;
mod geometry;
mod path;
mod rng;
mod scene;
mod timeline;

pub use face::{Face, Frame, Poke, Reaction, State};
pub use geometry::{
    CX, CY, EYE_RX, EYE_RY, EYES, Ellipse, Expression, HEAD_PIVOT, MouthPaths, MouthShape, VIEW_H,
    VIEW_W, angry_brow, brow, eye, happy_eye, mouth_paths, pressed_mouth, speech_mouth, squeezed_eye,
};
pub use path::{Path, Segment, f1};
pub use scene::{Color, Geom, Layer, Paint, Scene, Shape};
pub use timeline::{Mood, Timeline, Viseme};
