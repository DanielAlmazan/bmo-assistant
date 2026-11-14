//! Turns raw presses and moves into gestures: tap, long press, swipe and
//! slow stroke.
//!
//! Coordinates are view-box units (1280×720), so the thresholds do not
//! depend on the screen resolution. Only one contact is tracked; extra
//! fingers are ignored. Pure logic, driven by a caller-supplied clock.

/// Movement (view units) under which a press still counts as "still".
pub const SLOP: f64 = 30.0;
/// Longest press that still counts as a tap.
pub const TAP_MAX_MS: f64 = 500.0;
/// How long to hold still for a long press.
pub const LONG_PRESS_MS: f64 = 2500.0;
/// Shortest travel for a swipe or a stroke.
pub const TRAVEL_MIN: f64 = 150.0;
/// A swipe is quicker than this; anything slower is a stroke.
pub const SWIPE_MAX_MS: f64 = 600.0;

/// Main direction of a swipe or stroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// Which way a drag goes, fixed once it leaves the [`SLOP`] circle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Left or right.
    Horizontal,
    /// Up or down.
    Vertical,
}

/// A finger being dragged, for screens that follow it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    /// Locked direction.
    pub axis: Axis,
    /// Movement since the press, view units.
    pub dx: f64,
    /// Movement since the press, view units.
    pub dy: f64,
    /// When the press started.
    pub t0: f64,
}

/// A recognised gesture, with positions in view units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    /// Short press without moving.
    Tap {
        /// Where it started.
        x: f64,
        /// Where it started.
        y: f64,
    },
    /// Held still for [`LONG_PRESS_MS`]; fires while still pressed.
    LongPress {
        /// Where it started.
        x: f64,
        /// Where it started.
        y: f64,
    },
    /// Quick flick.
    Swipe(Direction),
    /// Slow drag (a "pat" across the face).
    Stroke(Direction),
}

#[derive(Clone, Copy, Debug)]
struct Contact {
    id: u64,
    x0: f64,
    y0: f64,
    t0: f64,
    x: f64,
    y: f64,
    axis: Option<Axis>,
    moved_far: bool,
    long_fired: bool,
}

/// Gesture recogniser for a single contact at a time.
#[derive(Debug, Default)]
pub struct Recognizer {
    contact: Option<Contact>,
}

impl Recognizer {
    /// A finger or button went down.
    pub fn press(&mut self, id: u64, x: f64, y: f64, now: f64) {
        if self.contact.is_none() {
            self.contact = Some(Contact {
                id,
                x0: x,
                y0: y,
                t0: now,
                x,
                y,
                axis: None,
                moved_far: false,
                long_fired: false,
            });
        }
    }

    /// The contact moved.
    pub fn moved(&mut self, id: u64, x: f64, y: f64) {
        let Some(c) = self.contact.as_mut().filter(|c| c.id == id) else {
            return;
        };
        c.x = x;
        c.y = y;
        let (dx, dy) = (x - c.x0, y - c.y0);
        if dx.hypot(dy) > SLOP {
            c.moved_far = true;
            c.axis.get_or_insert(if dx.abs() >= dy.abs() {
                Axis::Horizontal
            } else {
                Axis::Vertical
            });
        }
    }

    /// The drag in progress, once the finger has left the [`SLOP`] circle
    /// (and not after a long press fired).
    pub fn drag(&self) -> Option<Drag> {
        let c = self.contact.as_ref().filter(|c| !c.long_fired)?;
        Some(Drag {
            axis: c.axis?,
            dx: c.x - c.x0,
            dy: c.y - c.y0,
            t0: c.t0,
        })
    }

    /// The contact lifted; returns the gesture it made, if any.
    pub fn release(&mut self, id: u64, x: f64, y: f64, now: f64) -> Option<Gesture> {
        let c = self.contact.filter(|c| c.id == id)?;
        self.contact = None;
        if c.long_fired {
            return None;
        }
        let (dx, dy) = (x - c.x0, y - c.y0);
        let travel = dx.hypot(dy);
        let elapsed = now - c.t0;
        if !c.moved_far && travel <= SLOP {
            return (elapsed <= TAP_MAX_MS).then_some(Gesture::Tap { x: c.x0, y: c.y0 });
        }
        if travel < TRAVEL_MIN {
            return None;
        }
        let direction = if dx.abs() >= dy.abs() {
            if dx > 0.0 {
                Direction::Right
            } else {
                Direction::Left
            }
        } else if dy > 0.0 {
            Direction::Down
        } else {
            Direction::Up
        };
        Some(if elapsed <= SWIPE_MAX_MS {
            Gesture::Swipe(direction)
        } else {
            Gesture::Stroke(direction)
        })
    }

    /// The system took the contact away (e.g. the window lost focus).
    pub fn cancel(&mut self) {
        self.contact = None;
    }

    /// Call every frame while pressed: fires the long press once it is due.
    pub fn poll(&mut self, now: f64) -> Option<Gesture> {
        let c = self.contact.as_mut()?;
        if c.moved_far || c.long_fired || now - c.t0 < LONG_PRESS_MS {
            return None;
        }
        c.long_fired = true;
        Some(Gesture::LongPress { x: c.x0, y: c.y0 })
    }

    /// While a still press may become a long press: where it is and how far
    /// along (0–1), for drawing a progress ring.
    pub fn hold(&self, now: f64) -> Option<(f64, f64, f64)> {
        let c = self.contact.as_ref()?;
        if c.moved_far || c.long_fired {
            return None;
        }
        Some((c.x0, c.y0, ((now - c.t0) / LONG_PRESS_MS).clamp(0.0, 1.0)))
    }

    /// When the pending long press is due, if one is pending.
    pub fn long_press_due(&self) -> Option<f64> {
        let c = self.contact.as_ref()?;
        (!c.moved_far && !c.long_fired).then_some(c.t0 + LONG_PRESS_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_still_press_is_a_tap() {
        let mut r = Recognizer::default();
        r.press(1, 600.0, 300.0, 0.0);
        r.moved(1, 610.0, 305.0);
        assert_eq!(
            r.release(1, 610.0, 305.0, 200.0),
            Some(Gesture::Tap { x: 600.0, y: 300.0 })
        );
    }

    #[test]
    fn a_slow_still_press_that_lets_go_early_is_nothing() {
        let mut r = Recognizer::default();
        r.press(1, 600.0, 300.0, 0.0);
        assert_eq!(r.poll(1500.0), None);
        assert_eq!(r.release(1, 600.0, 300.0, 1500.0), None);
    }

    #[test]
    fn holding_still_fires_one_long_press_and_no_tap() {
        let mut r = Recognizer::default();
        r.press(1, 100.0, 100.0, 0.0);
        assert_eq!(r.long_press_due(), Some(LONG_PRESS_MS));
        let (_, _, progress) = r.hold(1250.0).unwrap_or_default();
        assert!((progress - 0.5).abs() < 1e-9);
        assert_eq!(
            r.poll(LONG_PRESS_MS),
            Some(Gesture::LongPress { x: 100.0, y: 100.0 })
        );
        assert_eq!(r.poll(LONG_PRESS_MS + 100.0), None);
        assert!(r.hold(LONG_PRESS_MS + 100.0).is_none());
        assert_eq!(r.release(1, 100.0, 100.0, 4000.0), None);
    }

    #[test]
    fn moving_cancels_the_long_press() {
        let mut r = Recognizer::default();
        r.press(1, 100.0, 100.0, 0.0);
        r.moved(1, 200.0, 100.0);
        assert_eq!(r.poll(5000.0), None);
        assert!(r.long_press_due().is_none());
    }

    #[test]
    fn quick_flicks_are_swipes_and_slow_drags_are_strokes() {
        let mut r = Recognizer::default();
        r.press(1, 640.0, 40.0, 0.0);
        r.moved(1, 640.0, 300.0);
        assert_eq!(
            r.release(1, 640.0, 300.0, 250.0),
            Some(Gesture::Swipe(Direction::Down))
        );

        r.press(2, 300.0, 400.0, 1000.0);
        r.moved(2, 700.0, 420.0);
        assert_eq!(
            r.release(2, 700.0, 420.0, 2200.0),
            Some(Gesture::Stroke(Direction::Right))
        );
    }

    #[test]
    fn a_drag_locks_its_axis() {
        let mut r = Recognizer::default();
        r.press(1, 600.0, 300.0, 0.0);
        r.moved(1, 610.0, 305.0);
        assert!(r.drag().is_none(), "still inside the slop");
        r.moved(1, 560.0, 310.0);
        assert_eq!(r.drag().map(|d| d.axis), Some(Axis::Horizontal));
        // Wandering vertically later does not change the axis.
        r.moved(1, 540.0, 420.0);
        let drag = r.drag().unwrap_or(Drag {
            axis: Axis::Vertical,
            dx: 0.0,
            dy: 0.0,
            t0: 1.0,
        });
        assert_eq!(
            (drag.axis, drag.dx, drag.dy),
            (Axis::Horizontal, -60.0, 120.0)
        );
    }

    #[test]
    fn short_drags_and_other_fingers_are_ignored() {
        let mut r = Recognizer::default();
        r.press(1, 100.0, 100.0, 0.0);
        r.press(2, 900.0, 600.0, 10.0);
        assert_eq!(r.release(2, 900.0, 600.0, 50.0), None);
        r.moved(1, 180.0, 100.0);
        assert_eq!(r.release(1, 180.0, 100.0, 100.0), None);
    }
}
