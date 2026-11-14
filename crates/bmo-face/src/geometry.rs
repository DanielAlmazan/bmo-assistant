//! Face geometry: the numbers and formulas of `web/face.js`, unchanged.
//!
//! Everything is in a 1280×720 view box. Renderers scale it to fit.

use crate::path::{Path, Segment};
use crate::timeline::Viseme;

/// View box width.
pub const VIEW_W: f64 = 1280.0;
/// View box height.
pub const VIEW_H: f64 = 720.0;
/// Mouth centre, x.
pub const CX: f64 = 640.0;
/// Mouth lip line, y.
pub const CY: f64 = 440.0;
/// Eye centres (left, right).
pub const EYES: [(f64, f64); 2] = [(333.5, 271.0), (945.5, 271.0)];
/// Eye half width.
pub const EYE_RX: f64 = 37.5;
/// Eye half height.
pub const EYE_RY: f64 = 43.0;
/// Point the head tilts around.
pub const HEAD_PIVOT: (f64, f64) = (640.0, 400.0);

/// Mouth parameters.
///
/// `w`: half width, `h`: opening below the lip line, `up`: how much the
/// upper lip lifts, `bow`: how far the centre sits below the corners
/// (smile), `round`: 0 = pointed corners, 1 = rounded, `teeth`/`low`:
/// upper/lower teeth, `tongue`: visibility, `tup`: tongue raised,
/// `shift`: horizontal offset.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct MouthShape {
    pub w: f64,
    pub h: f64,
    pub up: f64,
    pub bow: f64,
    pub round: f64,
    pub teeth: f64,
    pub low: f64,
    pub tongue: f64,
    pub tup: f64,
    pub shift: f64,
}

#[allow(clippy::too_many_arguments)]
const fn shape(
    w: f64,
    h: f64,
    up: f64,
    bow: f64,
    round: f64,
    teeth: f64,
    low: f64,
    tongue: f64,
    tup: f64,
) -> MouthShape {
    MouthShape { w, h, up, bow, round, teeth, low, tongue, tup, shift: 0.0 }
}

impl MouthShape {
    /// The resting mouth (viseme X): a closed smile.
    pub const REST: MouthShape = shape(116.0, 0.0, 0.0, 36.0, 0.5, 0.0, 0.0, 0.0, 0.0);

    /// The mouth for a viseme.
    pub const fn of(viseme: Viseme) -> MouthShape {
        match viseme {
            Viseme::X => Self::REST,
            Viseme::M => shape(92.0, 0.0, 0.0, 6.0, 0.5, 0.0, 0.0, 0.0, 0.0),
            Viseme::F => shape(98.0, 24.0, 0.0, 8.0, 0.3, 1.4, 0.0, 0.0, 0.0),
            Viseme::A => shape(104.0, 124.0, 4.0, 6.0, 0.85, 0.8, 0.0, 0.9, 0.0),
            Viseme::E => shape(118.0, 66.0, 2.0, 12.0, 0.45, 1.0, 0.0, 0.6, 0.0),
            Viseme::I => shape(126.0, 34.0, 0.0, 16.0, 0.25, 1.0, 0.7, 0.0, 0.0),
            Viseme::O => shape(62.0, 66.0, 44.0, 0.0, 1.0, 0.25, 0.0, 0.5, 0.0),
            Viseme::U => shape(34.0, 30.0, 22.0, 0.0, 1.0, 0.0, 0.0, 0.25, 0.0),
            Viseme::L => shape(96.0, 52.0, 2.0, 10.0, 0.5, 0.7, 0.0, 1.0, 1.0),
            Viseme::S => shape(112.0, 20.0, 0.0, 12.0, 0.2, 1.0, 1.0, 0.0, 0.0),
            Viseme::K => shape(92.0, 60.0, 2.0, 8.0, 0.6, 0.5, 0.0, 0.7, 0.0),
            Viseme::C => shape(64.0, 38.0, 12.0, 2.0, 0.85, 1.0, 0.8, 0.0, 0.0),
        }
    }

    fn values(&self) -> [f64; 10] {
        [
            self.w, self.h, self.up, self.bow, self.round, self.teeth, self.low, self.tongue,
            self.tup, self.shift,
        ]
    }

    fn values_mut(&mut self) -> [&mut f64; 10] {
        [
            &mut self.w,
            &mut self.h,
            &mut self.up,
            &mut self.bow,
            &mut self.round,
            &mut self.teeth,
            &mut self.low,
            &mut self.tongue,
            &mut self.tup,
            &mut self.shift,
        ]
    }

    /// Move every parameter a fraction `a` of the way to `goal`; true while
    /// any of them is still visibly away from it.
    pub(crate) fn approach(&mut self, goal: &MouthShape, a: f64) -> bool {
        let mut moving = false;
        for (value, goal) in self.values_mut().into_iter().zip(goal.values()) {
            moving |= crate::face::approach(value, goal, a);
        }
        moving
    }
}

/// The mouth while speaking a viseme at loudness `env` (0–1), and how far
/// the head bobs with it. Same formula as `setMouthFromSpeech`.
pub fn speech_mouth(viseme: Viseme, env: f64) -> (MouthShape, f64) {
    let base = MouthShape::of(viseme);
    let env = env.clamp(0.0, 1.0);
    let gain = if viseme == Viseme::M { 0.0 } else { 0.28 + 0.9 * env };
    let mut mouth = base;
    mouth.h = base.h * gain.min(1.15);
    mouth.w = base.w * (0.93 + 0.1 * env);
    (mouth, -env * 5.0)
}

/// An axis-aligned ellipse.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct Ellipse {
    pub cx: f64,
    pub cy: f64,
    pub rx: f64,
    pub ry: f64,
}

/// Everything drawn for one mouth.
#[derive(Clone, Debug, PartialEq)]
pub struct MouthPaths {
    /// Lip outline; also the clip for teeth and tongue.
    pub outline: Path,
    /// Upper teeth, when visible.
    pub teeth_top: Option<Path>,
    /// Lower teeth, when visible.
    pub teeth_low: Option<Path>,
    /// Tongue, clipped by the outline.
    pub tongue: Ellipse,
    /// How open the mouth is; the dark inside shows above 1.
    pub open: f64,
}

/// Build the mouth paths for a shape (`mouthPaths` in `face.js`).
pub fn mouth_paths(m: &MouthShape) -> MouthPaths {
    let cx = CX + m.shift;
    let x0 = cx - m.w;
    let x1 = cx + m.w;
    let y = CY;
    let k = 0.5 + 0.5 * m.round;
    let xa = cx - m.w * k;
    let xb = cx + m.w * k;
    // For a cubic with equal control heights, the midpoint height is
    // 0.25*end + 0.75*control; solve for the control height.
    let top_mid = y + m.bow - m.up;
    let bot_mid = y + m.bow + m.h.max(0.0);
    let ct = (top_mid - 0.25 * y) / 0.75;
    let cb = (bot_mid - 0.25 * y) / 0.75;
    let outline = Path(vec![
        Segment::Move(x0, y),
        Segment::Cubic(xa, ct, xb, ct, x1, y),
        Segment::Cubic(xb, cb, xa, cb, x0, y),
        Segment::Close,
    ]);

    let open = (m.h + m.up).max(0.0);
    let tt = m.teeth * (5.0 + open * 0.28).min(28.0);
    let teeth_top = (tt > 0.5).then(|| {
        Path(vec![
            Segment::Move(x0 - 4.0, y - 6.0),
            Segment::Cubic(xa, ct - 6.0, xb, ct - 6.0, x1 + 4.0, y - 6.0),
            Segment::Line(x1 + 4.0, y + tt),
            Segment::Cubic(xb, ct + tt, xa, ct + tt, x0 - 4.0, y + tt),
            Segment::Close,
        ])
    });
    let tl = m.low * (4.0 + open * 0.3).min(22.0);
    let teeth_low = (tl > 0.5).then(|| {
        Path(vec![
            Segment::Move(x0 - 4.0, y + 6.0),
            Segment::Cubic(xa, cb + 6.0, xb, cb + 6.0, x1 + 4.0, y + 6.0),
            Segment::Line(x1 + 4.0, y - tl),
            Segment::Cubic(xb, cb - tl, xa, cb - tl, x0 - 4.0, y - tl),
            Segment::Close,
        ])
    });
    let tongue = Ellipse {
        cx: cx + m.w * 0.12,
        cy: bot_mid - m.h * (0.1 + 0.35 * m.tup),
        rx: m.w * 0.62,
        ry: (m.h * 0.42 * m.tongue).max(0.0),
    };
    MouthPaths { outline, teeth_top, teeth_low, tongue, open }
}

/// The animated eye and head values (`current` in `face.js`).
///
/// `open`: eye openness, `size`: eye scale, `gx`/`gy`: gaze, `happy`:
/// ^^ eyes above 0.5, `brow_l`/`brow_r`: eyebrow lift (0 = hidden),
/// `tilt`: head roll in degrees, `bob`: vertical head offset.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct Expression {
    pub open: f64,
    pub size: f64,
    pub gx: f64,
    pub gy: f64,
    pub happy: f64,
    pub brow_l: f64,
    pub brow_r: f64,
    pub tilt: f64,
    pub bob: f64,
}

impl Default for Expression {
    fn default() -> Self {
        Self {
            open: 1.0,
            size: 1.0,
            gx: 0.0,
            gy: 0.0,
            happy: 0.0,
            brow_l: 0.0,
            brow_r: 0.0,
            tilt: 0.0,
            bob: 0.0,
        }
    }
}

/// Eye `i` (0 = left, 1 = right) as an ellipse; `blink` is 1 when open and
/// 0 when shut.
pub fn eye(i: usize, e: &Expression, blink: f64) -> Ellipse {
    let (x, y) = EYES[i.min(1)];
    let ry = EYE_RY * e.size * (e.open * blink).max(0.06);
    Ellipse {
        cx: x + e.gx,
        cy: y + e.gy + (1.0 - blink) * 10.0,
        rx: EYE_RX * e.size,
        ry: ry.max(3.5),
    }
}

/// The ^ arc that replaces eye `i` when happy.
pub fn happy_eye(i: usize, e: &Expression) -> Path {
    let (x, y) = EYES[i.min(1)];
    let hx = x + e.gx;
    let hy = y + e.gy + 8.0;
    Path(vec![
        Segment::Move(hx - 38.0, hy + 12.0),
        Segment::Quad(hx, hy - 46.0, hx + 38.0, hy + 12.0),
    ])
}

/// Eyebrow `i` and its opacity (hidden at lift 0, solid from 0.3).
pub fn brow(i: usize, e: &Expression) -> (Path, f64) {
    let (x, y) = EYES[i.min(1)];
    let lift = if i == 0 { e.brow_l } else { e.brow_r };
    let bx = x + e.gx * 0.4;
    let by = y - 78.0 - lift * 16.0 + e.gy * 0.3;
    let side = if i == 0 { -1.0 } else { 1.0 };
    let slant = side * (lift - 0.5) * 8.0;
    let path = Path(vec![
        Segment::Move(bx - 42.0, by + 8.0 - slant),
        Segment::Quad(bx, by - 14.0, bx + 42.0, by + 8.0 + slant),
    ]);
    let opacity = if lift > 0.3 { 1.0 } else { (lift / 0.3).max(0.0) };
    (path, opacity)
}

/// Eye `i` squeezed shut, Adventure Time style: «>» for the left eye and
/// «<» for the right, pointing at the nose.
pub fn squeezed_eye(i: usize, e: &Expression) -> Path {
    let (x, y) = EYES[i.min(1)];
    let (x, y) = (x + e.gx, y + e.gy);
    let side = if i == 0 { 1.0 } else { -1.0 };
    Path(vec![
        Segment::Move(x - side * 24.0, y - 24.0),
        Segment::Line(x + side * 20.0, y),
        Segment::Line(x - side * 24.0, y + 24.0),
    ])
}

/// A cross eyebrow over eye `i`: high at the outside, low at the nose.
pub fn angry_brow(i: usize, e: &Expression) -> Path {
    let (x, y) = EYES[i.min(1)];
    let bx = x + e.gx * 0.4;
    let by = y - 78.0 + e.gy * 0.3;
    let side = if i == 0 { 1.0 } else { -1.0 };
    Path(vec![Segment::Move(bx - side * 40.0, by - 12.0), Segment::Line(bx + side * 38.0, by + 10.0)])
}

/// Lips pressed together hard: a short wobbly line.
pub fn pressed_mouth() -> Path {
    let y = CY + 6.0;
    let mut path = vec![Segment::Move(CX - 78.0, y)];
    for (k, dy) in [-9.0, 9.0, -9.0, 9.0, -9.0].into_iter().enumerate() {
        path.push(Segment::Line(CX - 52.0 + 26.0 * k as f64, y + dy));
    }
    path.push(Segment::Line(CX + 78.0, y));
    Path(path)
}
