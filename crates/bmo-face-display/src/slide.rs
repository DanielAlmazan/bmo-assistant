//! Screens that follow the finger: the camera, the clock and the panel
//! slide in from their edge as far as the finger has dragged, and on
//! release they either finish opening or fall back, depending on how far
//! (and how fast) the drag went.
//!
//! | Screen | Comes from | Opens with | Closes with |
//! |---|---|---|---|
//! | Camera | right | drag left | drag right |
//! | Clock | bottom | drag up | drag down |
//! | Panel | top | drag down | drag up |

use crate::gesture::{Axis, Drag};

/// Release with more than this much showing: it opens (or stays open).
pub const COMMIT: f64 = 0.35;
/// A quick flick needs only this much…
pub const FLICK_MIN: f64 = 0.08;
/// …if the whole drag took less than this.
pub const FLICK_MS: f64 = 350.0;
/// Time constant of the settle animation.
const SETTLE_TAU_MS: f64 = 70.0;
/// Close enough to the goal to stop animating.
const SETTLE_EPSILON: f64 = 0.004;

/// A full-screen sheet that slides over the face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    /// Live camera, from the right.
    Camera,
    /// Clock and weather, from the bottom.
    Clock,
    /// Quick panel, from the top.
    Panel,
}

impl Sheet {
    /// Which sheet a drag on the bare face starts opening.
    pub fn opened_by(drag: &Drag) -> Option<Self> {
        match drag.axis {
            Axis::Horizontal if drag.dx < 0.0 => Some(Sheet::Camera),
            Axis::Vertical if drag.dy < 0.0 => Some(Sheet::Clock),
            Axis::Vertical if drag.dy > 0.0 => Some(Sheet::Panel),
            _ => None,
        }
    }

    /// Whether `drag` on this open sheet goes the closing way.
    pub fn closed_by(self, drag: &Drag) -> bool {
        match self {
            Sheet::Camera => drag.axis == Axis::Horizontal && drag.dx > 0.0,
            Sheet::Clock => drag.axis == Axis::Vertical && drag.dy > 0.0,
            Sheet::Panel => drag.axis == Axis::Vertical && drag.dy < 0.0,
        }
    }

    /// How far a drag went in the opening direction, as a fraction of the
    /// screen (negative when it goes the closing way).
    fn travel(self, drag: &Drag, width: f64, height: f64) -> f64 {
        match self {
            Sheet::Camera => -drag.dx / width,
            Sheet::Clock => -drag.dy / height,
            Sheet::Panel => drag.dy / height,
        }
    }
}

/// How a slide ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// Fully open.
    Open,
    /// Fully hidden: drop the sheet.
    Closed,
}

/// A sheet in motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slide {
    /// Which sheet.
    pub sheet: Sheet,
    /// Started hidden (opening) or shown (closing).
    opening: bool,
    /// Fraction on screen, 0 (hidden) to 1 (full).
    visible: f64,
    /// Where it is settling to once the finger let go.
    goal: Option<f64>,
}

impl Slide {
    /// A sheet starting to open under the finger.
    pub fn opening(sheet: Sheet) -> Self {
        Self {
            sheet,
            opening: true,
            visible: 0.0,
            goal: None,
        }
    }

    /// An open sheet starting to close under the finger.
    pub fn closing(sheet: Sheet) -> Self {
        Self {
            sheet,
            opening: false,
            visible: 1.0,
            goal: None,
        }
    }

    /// An open sheet closing by itself (a tap, a timeout).
    pub fn close(sheet: Sheet) -> Self {
        Self {
            sheet,
            opening: false,
            visible: 1.0,
            goal: Some(0.0),
        }
    }

    /// Still under the finger.
    pub fn is_dragging(&self) -> bool {
        self.goal.is_none()
    }

    /// Follow the finger (`width`/`height`: the view size).
    pub fn follow(&mut self, drag: &Drag, width: f64, height: f64) {
        if self.goal.is_some() {
            return;
        }
        let travel = self.sheet.travel(drag, width, height);
        self.visible = if self.opening { travel } else { 1.0 + travel }.clamp(0.0, 1.0);
    }

    /// The finger let go at `now`: decide where to settle.
    pub fn release(&mut self, drag_started: f64, now: f64) {
        let fast = now - drag_started < FLICK_MS;
        let open = if self.opening {
            self.visible >= COMMIT || (fast && self.visible >= FLICK_MIN)
        } else {
            self.visible >= 1.0 - COMMIT && !(fast && self.visible <= 1.0 - FLICK_MIN)
        };
        self.goal = Some(if open { 1.0 } else { 0.0 });
    }

    /// Advance the settle animation by `dt_ms`; `Some` once it is done.
    pub fn step(&mut self, dt_ms: f64) -> Option<Settled> {
        let goal = self.goal?;
        let a = 1.0 - (-dt_ms.max(0.0) / SETTLE_TAU_MS).exp();
        self.visible += (goal - self.visible) * a;
        if (goal - self.visible).abs() >= SETTLE_EPSILON {
            return None;
        }
        self.visible = goal;
        Some(if goal >= 1.0 {
            Settled::Open
        } else {
            Settled::Closed
        })
    }

    /// Where to draw the sheet, in pixels, on a `width`×`height` window.
    pub fn offset(&self, width: u32, height: u32) -> (i32, i32) {
        let hidden = 1.0 - self.visible;
        match self.sheet {
            Sheet::Camera => ((hidden * f64::from(width)).round() as i32, 0),
            Sheet::Clock => (0, (hidden * f64::from(height)).round() as i32),
            Sheet::Panel => (0, -(hidden * f64::from(height)).round() as i32),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 1280.0;
    const H: f64 = 720.0;

    fn drag(axis: Axis, dx: f64, dy: f64) -> Drag {
        Drag {
            axis,
            dx,
            dy,
            t0: 0.0,
        }
    }

    #[test]
    fn each_direction_opens_its_sheet() {
        assert_eq!(
            Sheet::opened_by(&drag(Axis::Horizontal, -50.0, 0.0)),
            Some(Sheet::Camera)
        );
        assert_eq!(
            Sheet::opened_by(&drag(Axis::Vertical, 0.0, -50.0)),
            Some(Sheet::Clock)
        );
        assert_eq!(
            Sheet::opened_by(&drag(Axis::Vertical, 0.0, 50.0)),
            Some(Sheet::Panel)
        );
        assert_eq!(
            Sheet::opened_by(&drag(Axis::Horizontal, 50.0, 0.0)),
            None,
            "right is the pat"
        );
        assert!(Sheet::Camera.closed_by(&drag(Axis::Horizontal, 40.0, 0.0)));
        assert!(Sheet::Panel.closed_by(&drag(Axis::Vertical, 0.0, -40.0)));
        assert!(!Sheet::Clock.closed_by(&drag(Axis::Vertical, 0.0, -40.0)));
    }

    #[test]
    fn the_sheet_follows_the_finger() {
        let mut s = Slide::opening(Sheet::Camera);
        s.follow(&drag(Axis::Horizontal, -320.0, 0.0), W, H);
        assert!((s.visible - 0.25).abs() < 1e-9);
        assert_eq!(s.offset(800, 450), (600, 0));
        s.follow(&drag(Axis::Horizontal, 200.0, 0.0), W, H);
        assert_eq!(s.visible, 0.0, "never past hidden");
    }

    #[test]
    fn slow_short_drags_fall_back_and_long_ones_open() {
        let mut s = Slide::opening(Sheet::Panel);
        s.follow(&drag(Axis::Vertical, 0.0, 0.2 * H), W, H);
        s.release(0.0, 1_000.0);
        let mut settled = None;
        while settled.is_none() {
            settled = s.step(16.0);
        }
        assert_eq!(settled, Some(Settled::Closed));

        let mut s = Slide::opening(Sheet::Panel);
        s.follow(&drag(Axis::Vertical, 0.0, 0.4 * H), W, H);
        s.release(0.0, 1_000.0);
        while s.step(16.0).is_none() {}
        assert_eq!(s.visible, 1.0);
    }

    #[test]
    fn a_quick_flick_is_enough() {
        let mut s = Slide::opening(Sheet::Clock);
        s.follow(&drag(Axis::Vertical, 0.0, -0.1 * H), W, H);
        s.release(0.0, 200.0);
        while s.step(16.0).is_none() {}
        assert_eq!(s.visible, 1.0);

        let mut s = Slide::closing(Sheet::Clock);
        s.follow(&drag(Axis::Vertical, 0.0, 0.1 * H), W, H);
        s.release(0.0, 200.0);
        assert_eq!(
            loop {
                if let Some(done) = s.step(16.0) {
                    break done;
                }
            },
            Settled::Closed
        );
    }

    #[test]
    fn closing_a_little_and_letting_go_stays_open() {
        let mut s = Slide::closing(Sheet::Camera);
        s.follow(&drag(Axis::Horizontal, 0.2 * W, 0.0), W, H);
        assert!((s.visible - 0.8).abs() < 1e-9);
        s.release(0.0, 2_000.0);
        assert_eq!(
            loop {
                if let Some(done) = s.step(16.0) {
                    break done;
                }
            },
            Settled::Open
        );
    }
}
