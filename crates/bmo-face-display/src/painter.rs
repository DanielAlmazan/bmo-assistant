//! Paints a [`Scene`] into a CPU pixel buffer with tiny-skia.

use bmo_face::{Color, Geom, Layer, Paint, Path, Scene, Segment, VIEW_H, VIEW_W};
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, PathBuilder, Pixmap, Rect, Stroke, Transform};

/// How the 1280×720 view box sits on the window: scaled to fit and
/// centred (SVG's `xMidYMid meet`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Pixels per view unit.
    pub scale: f64,
    /// Left offset in pixels.
    pub tx: f64,
    /// Top offset in pixels.
    pub ty: f64,
}

impl View {
    /// Fit the view box in a `width`×`height` window.
    pub fn fit(width: u32, height: u32) -> Self {
        let scale = (f64::from(width) / VIEW_W).min(f64::from(height) / VIEW_H);
        Self {
            scale,
            tx: (f64::from(width) - VIEW_W * scale) / 2.0,
            ty: (f64::from(height) - VIEW_H * scale) / 2.0,
        }
    }

    /// Window pixels to view units.
    pub fn to_view(self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.tx) / self.scale, (y - self.ty) / self.scale)
    }

    /// View units to window pixels.
    pub fn to_px(self, x: f64, y: f64) -> (f32, f32) {
        (
            (x * self.scale + self.tx) as f32,
            (y * self.scale + self.ty) as f32,
        )
    }

    /// The view-to-pixel transform for tiny-skia.
    pub fn transform(self) -> Transform {
        Transform::from_row(
            self.scale as f32,
            0.0,
            0.0,
            self.scale as f32,
            self.tx as f32,
            self.ty as f32,
        )
    }
}

/// A pixel buffer the size of the window, plus the mouth clip mask.
pub struct Painter {
    pixmap: Pixmap,
    mask: Mask,
}

impl Painter {
    /// A painter for a `width`×`height` window; `None` if either is 0.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        Some(Self {
            pixmap: Pixmap::new(width, height)?,
            mask: Mask::new(width, height)?,
        })
    }

    /// Current size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.pixmap.width(), self.pixmap.height())
    }

    /// Where the view box sits in this painter's pixels.
    pub fn view(&self) -> View {
        let (width, height) = self.size();
        View::fit(width, height)
    }

    /// The picture, for overlays drawn after the face.
    pub fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.pixmap
    }

    /// Draw `scene`, scaled to fit the window and centred (SVG's
    /// `xMidYMid meet`), with the background filling any letterbox.
    pub fn paint(&mut self, scene: &Scene) {
        self.pixmap.fill(color(scene.background, 1.0));
        let screen = self.view().transform();
        // SVG: rotate(tilt 640 400) translate(0 bob).
        let (px, py) = bmo_face::HEAD_PIVOT;
        let head = screen
            .pre_concat(Transform::from_rotate_at(
                scene.head_tilt as f32,
                px as f32,
                py as f32,
            ))
            .pre_concat(Transform::from_translate(0.0, scene.head_bob as f32));

        let mut mask_ready = false;
        for shape in &scene.shapes {
            let transform = match shape.layer {
                Layer::Screen => screen,
                Layer::Head | Layer::MouthInside => head,
            };
            let clip = if shape.layer == Layer::MouthInside {
                if !mask_ready {
                    self.mask.data_mut().fill(0);
                    if let Some(outline) = to_skia(&scene.mouth_clip).filter(|p| !is_flat(p)) {
                        self.mask.fill_path(&outline, FillRule::Winding, true, head);
                    }
                    mask_ready = true;
                }
                Some(&self.mask)
            } else {
                None
            };
            let path = match &shape.geom {
                Geom::Path(path) => to_skia(path),
                Geom::Ellipse(e) => Rect::from_xywh(
                    (e.cx - e.rx) as f32,
                    (e.cy - e.ry) as f32,
                    (2.0 * e.rx) as f32,
                    (2.0 * e.ry) as f32,
                )
                .and_then(PathBuilder::from_oval),
            };
            let Some(path) = path else { continue };
            match shape.paint {
                Paint::Fill(c) => {
                    // A fading shape (the tongue as the mouth closes) gets
                    // thinner than a hair: nothing to see, and tiny-skia
                    // logs a warning for every flat fill.
                    if is_flat(&path) {
                        continue;
                    }
                    let paint = solid(c, shape.opacity);
                    self.pixmap
                        .fill_path(&path, &paint, FillRule::Winding, transform, clip);
                }
                Paint::Stroke(c, width) => {
                    let paint = solid(c, shape.opacity);
                    let stroke = Stroke {
                        width: width as f32,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    self.pixmap
                        .stroke_path(&path, &paint, &stroke, transform, clip);
                }
            }
        }
    }

    /// Copy the picture into a softbuffer frame (`0x00RRGGBB` per pixel),
    /// scaled by `brightness` (`0..=1`; the panel has no backlight control,
    /// so dimming happens here). The background is opaque, so
    /// premultiplied RGBA is plain RGB here.
    pub fn copy_into(&self, out: &mut [u32], brightness: f64) {
        let pixels = out.iter_mut().zip(self.pixmap.data().chunks_exact(4));
        let scale = (brightness.clamp(0.0, 1.0) * 256.0).round() as u32;
        if scale >= 256 {
            for (dst, src) in pixels {
                *dst = (u32::from(src[0]) << 16) | (u32::from(src[1]) << 8) | u32::from(src[2]);
            }
        } else {
            let dim = |c: u8| (u32::from(c) * scale) >> 8;
            for (dst, src) in pixels {
                *dst = (dim(src[0]) << 16) | (dim(src[1]) << 8) | dim(src[2]);
            }
        }
    }
}

pub fn color(c: Color, opacity: f64) -> tiny_skia::Color {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, alpha)
}

pub fn solid(c: Color, opacity: f64) -> tiny_skia::Paint<'static> {
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(color(c, opacity));
    paint.anti_alias = true;
    paint
}

/// True when a path has no visible area to fill (view-box units).
fn is_flat(path: &tiny_skia::Path) -> bool {
    let bounds = path.bounds();
    bounds.width() < 0.01 || bounds.height() < 0.01
}

fn to_skia(path: &Path) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    for segment in &path.0 {
        match *segment {
            Segment::Move(x, y) => builder.move_to(x as f32, y as f32),
            Segment::Line(x, y) => builder.line_to(x as f32, y as f32),
            Segment::Quad(a, b, x, y) => builder.quad_to(a as f32, b as f32, x as f32, y as f32),
            Segment::Cubic(a, b, c, d, x, y) => {
                builder.cubic_to(a as f32, b as f32, c as f32, d as f32, x as f32, y as f32);
            }
            Segment::Close => builder.close(),
        }
    }
    builder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmo_face::{Face, State};

    fn pixel_at(painter: &Painter, x: u32, y: u32, brightness: f64) -> u32 {
        let (width, _) = painter.size();
        let mut out = vec![0u32; (painter.size().0 * painter.size().1) as usize];
        painter.copy_into(&mut out, brightness);
        out[(y * width + x) as usize]
    }

    fn pixel(painter: &Painter, x: u32, y: u32) -> u32 {
        pixel_at(painter, x, y, 1.0)
    }

    #[test]
    fn brightness_dims_every_channel() {
        let mut painter = Painter::new(4, 4).unwrap_or_else(|| panic!("pixmap"));
        painter
            .pixmap_mut()
            .fill(tiny_skia::Color::from_rgba8(200, 100, 50, 255));
        assert_eq!(pixel_at(&painter, 1, 1, 1.0), 0x00C8_6432);
        assert_eq!(pixel_at(&painter, 1, 1, 0.5), 0x0064_3219);
        assert_eq!(pixel_at(&painter, 1, 1, 0.0), 0);
    }

    #[test]
    fn paints_background_and_black_eyes() {
        let mut face = Face::new(0.0, 1);
        let mut frame = face.frame(0.0);
        for i in 1..200 {
            frame = face.frame(f64::from(i) * 16.0);
        }
        let mut painter = Painter::new(1280, 720).unwrap_or_else(|| panic!("pixmap"));
        painter.paint(&frame.scene);
        assert_eq!(pixel(&painter, 5, 5), 0x00C9_E4C3, "background");
        // Eye centres sit near (333.5, 271) and (945.5, 271) plus a small gaze.
        let dark = |x, y| pixel(&painter, x, y) & 0x00FF_FFFF < 0x0010_1010;
        assert!(
            dark(333, 271) || dark(340, 271) || dark(326, 271),
            "left eye"
        );
        assert!(
            dark(945, 271) || dark(952, 271) || dark(938, 271),
            "right eye"
        );
        assert_eq!(face.state(), State::Idle);
    }

    #[test]
    fn hair_thin_shapes_are_skipped_not_filled() {
        let flat = Rect::from_xywh(10.0, 476.0, 80.0, 0.0).and_then(PathBuilder::from_oval);
        assert!(flat.is_none_or(|p| is_flat(&p)));
        let thin = Rect::from_xywh(10.0, 476.0, 80.0, 0.001).and_then(PathBuilder::from_oval);
        assert!(thin.is_none_or(|p| is_flat(&p)));
        let tongue = Rect::from_xywh(10.0, 470.0, 80.0, 12.0).and_then(PathBuilder::from_oval);
        assert!(tongue.is_some_and(|p| !is_flat(&p)));
    }

    #[test]
    fn letterboxes_a_wider_screen_with_the_background() {
        let face_frame = Face::new(0.0, 1).frame(0.0);
        let mut painter = Painter::new(1600, 600).unwrap_or_else(|| panic!("pixmap"));
        painter.paint(&face_frame.scene);
        assert_eq!(pixel(&painter, 2, 300), 0x00C9_E4C3);
        assert_eq!(pixel(&painter, 1597, 300), 0x00C9_E4C3);
    }
}
