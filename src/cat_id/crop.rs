//! Square cat crops cut from a packed RGB frame.
//!
//! The identifier works on fixed-size squares, so every crop is the
//! detection box grown to a square with some margin, centred on the cat and
//! resized (bilinear) to [`CROP_SIZE`]. Where the square runs past the
//! frame (a cat at the edge) it is filled with [`PAD`] grey instead of
//! sliding the square inwards, which used to fill the crop with background.
//! Boxes are normalised, so the same detection fits any frame of the scene
//! (the detector's stretched 640×640 input or the preview at the camera's
//! real aspect ratio).

/// Side of every stored crop, in pixels.
pub const CROP_SIZE: u32 = 224;

/// Extra room around the box on each side, as a fraction of its longer side.
const MARGIN: f32 = 0.15;

/// Fill for the parts of a crop outside the frame (the usual letterbox grey).
pub const PAD: u8 = 114;

/// A detection box in normalised coordinates (0.0 to 1.0).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NormBox {
    /// Left edge.
    pub x_min: f32,
    /// Top edge.
    pub y_min: f32,
    /// Right edge.
    pub x_max: f32,
    /// Bottom edge.
    pub y_max: f32,
}

/// Square `(left, top, side)` in pixels, centred on `bbox` on a
/// `width`×`height` frame; it may run past the frame's edges. `None` when
/// the frame or the box is empty.
pub fn square_region(bbox: NormBox, width: u32, height: u32) -> Option<(f32, f32, f32)> {
    if width == 0 || height == 0 {
        return None;
    }
    let (w, h) = (width as f32, height as f32);
    let x0 = bbox.x_min.clamp(0.0, 1.0) * w;
    let x1 = bbox.x_max.clamp(0.0, 1.0) * w;
    let y0 = bbox.y_min.clamp(0.0, 1.0) * h;
    let y1 = bbox.y_max.clamp(0.0, 1.0) * h;
    if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
        return None;
    }
    let side = (x1 - x0).max(y1 - y0) * (1.0 + 2.0 * MARGIN);
    Some(((x0 + x1 - side) / 2.0, (y0 + y1 - side) / 2.0, side))
}

/// Cut the square around `bbox` from a packed RGB frame and resize it to
/// [`CROP_SIZE`]². `None` when the frame is malformed or the box is empty.
pub fn square_crop(rgb: &[u8], width: u32, height: u32, bbox: NormBox) -> Option<Vec<u8>> {
    if rgb.len() != (width as usize) * (height as usize) * 3 {
        return None;
    }
    let (left, top, side) = square_region(bbox, width, height)?;
    let out = CROP_SIZE as usize;
    let mut crop = vec![PAD; out * out * 3];
    let scale = side / out as f32;
    let (max_x, max_y) = ((width - 1) as f32, (height - 1) as f32);
    let pixel = |x: usize, y: usize, channel: usize| -> f32 {
        f32::from(rgb[(y * width as usize + x) * 3 + channel])
    };
    for oy in 0..out {
        let sy = top + (oy as f32 + 0.5) * scale - 0.5;
        if !(-0.5..=max_y + 0.5).contains(&sy) {
            continue;
        }
        let sy = sy.clamp(0.0, max_y);
        let (y0, fy) = (sy.floor() as usize, sy.fract());
        let y1 = (y0 + 1).min(height as usize - 1);
        for ox in 0..out {
            let sx = left + (ox as f32 + 0.5) * scale - 0.5;
            if !(-0.5..=max_x + 0.5).contains(&sx) {
                continue;
            }
            let sx = sx.clamp(0.0, max_x);
            let (x0, fx) = (sx.floor() as usize, sx.fract());
            let x1 = (x0 + 1).min(width as usize - 1);
            for channel in 0..3 {
                let top_row = pixel(x0, y0, channel) * (1.0 - fx) + pixel(x1, y0, channel) * fx;
                let bottom_row = pixel(x0, y1, channel) * (1.0 - fx) + pixel(x1, y1, channel) * fx;
                let value = top_row * (1.0 - fy) + bottom_row * fy;
                crop[(oy * out + ox) * 3 + channel] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(crop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(x_min: f32, y_min: f32, x_max: f32, y_max: f32) -> NormBox {
        NormBox {
            x_min,
            y_min,
            x_max,
            y_max,
        }
    }

    #[test]
    fn region_is_a_centred_square_with_margin() {
        // 100×50 px box in the middle of a 640×360 frame.
        let bbox = norm(270.0 / 640.0, 155.0 / 360.0, 370.0 / 640.0, 205.0 / 360.0);
        let (x, y, side) = square_region(bbox, 640, 360).expect("region");
        assert!((side - 130.0).abs() < 0.01);
        assert!((x - 255.0).abs() < 0.01 && (y - 115.0).abs() < 0.01);
    }

    #[test]
    fn region_stays_centred_at_the_edges() {
        // A cat at the bottom edge: the square runs past the frame instead of sliding up.
        let (_, y, side) = square_region(norm(0.4, 0.8, 0.6, 1.0), 640, 360).expect("region");
        assert!(y + side > 360.0);
    }

    #[test]
    fn empty_boxes_and_frames_give_nothing() {
        assert_eq!(square_region(norm(0.5, 0.5, 0.5, 0.6), 640, 360), None);
        assert_eq!(square_region(norm(0.1, 0.1, 0.2, 0.2), 0, 360), None);
        assert_eq!(
            square_crop(&[0; 10], 640, 360, norm(0.1, 0.1, 0.2, 0.2)),
            None
        );
    }

    #[test]
    fn crop_has_the_fixed_size_and_the_source_colour() {
        let (width, height) = (64u32, 48u32);
        let mut rgb = vec![0u8; (width * height * 3) as usize];
        // Paint the right half red.
        for y in 0..height {
            for x in width / 2..width {
                rgb[((y * width + x) * 3) as usize] = 255;
            }
        }
        let crop = square_crop(&rgb, width, height, norm(0.75, 0.25, 0.95, 0.75)).expect("crop");
        assert_eq!(crop.len(), (CROP_SIZE * CROP_SIZE * 3) as usize);
        let centre = ((CROP_SIZE / 2 * CROP_SIZE + CROP_SIZE / 2) * 3) as usize;
        assert_eq!(&crop[centre..centre + 3], &[255, 0, 0]);
        // The square runs past the right edge: that strip is padding.
        let right = (((CROP_SIZE / 2 + 1) * CROP_SIZE - 1) * 3) as usize;
        assert_eq!(&crop[right..right + 3], &[PAD, PAD, PAD]);
    }
}
