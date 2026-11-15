//! What a renderer paints for one frame.

use crate::geometry::Ellipse;
use crate::path::Path;

/// An opaque sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    /// Build a colour from `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Self {
        Self { r: (rgb >> 16) as u8, g: (rgb >> 8) as u8, b: rgb as u8 }
    }

    /// Screen background.
    pub const BG: Color = Color::hex(0xC9E4C3);
    /// Eyes, brows and lips.
    pub const INK: Color = Color::hex(0x000000);
    /// Inside of the mouth.
    pub const MOUTH: Color = Color::hex(0x396337);
    /// Tongue.
    pub const TONGUE: Color = Color::hex(0xA2B36A);
    /// Teeth.
    pub const TEETH: Color = Color::hex(0xFFFFFF);
}

/// The geometry of a shape.
#[derive(Clone, Debug, PartialEq)]
pub enum Geom {
    /// A filled or stroked ellipse.
    Ellipse(Ellipse),
    /// A filled or stroked path.
    Path(Path),
}

/// How a shape is painted. Strokes always use round caps and joins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// Solid fill.
    Fill(Color),
    /// Solid stroke of the given width (view-box units).
    Stroke(Color, f64),
}

/// Which coordinate space a shape lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// The plain view box (thought dots).
    Screen,
    /// Moves with the head: tilted around [`HEAD_PIVOT`](crate::HEAD_PIVOT)
    /// by [`Scene::head_tilt`], then shifted down by [`Scene::head_bob`].
    Head,
    /// Like [`Layer::Head`], and clipped to [`Scene::mouth_clip`].
    MouthInside,
}

/// One shape to paint, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// What to draw.
    pub geom: Geom,
    /// How to paint it.
    pub paint: Paint,
    /// 0 = invisible, 1 = solid.
    pub opacity: f64,
    /// Coordinate space and clipping.
    pub layer: Layer,
}

/// A full frame: background plus shapes, painted back to front.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// Fills the whole screen, including any letterbox.
    pub background: Color,
    /// Head roll in degrees (positive = clockwise).
    pub head_tilt: f64,
    /// Head vertical offset in view-box units, applied after the tilt.
    pub head_bob: f64,
    /// Lip outline that clips [`Layer::MouthInside`] shapes (head space).
    pub mouth_clip: Path,
    /// Shapes, back to front. Invisible ones are already left out.
    pub shapes: Vec<Shape>,
}
