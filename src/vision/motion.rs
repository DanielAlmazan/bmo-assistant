//! Motion detection that ignores light changes.
//!
//! Counting changed pixels calls every lamp, cloud and exposure step
//! «motion». Here each frame is shrunk to a small grey grid and every cell
//! is expressed relative to its neighbourhood (minus the local mean, over
//! the local deviation), so a brighter or darker scene gives the same
//! numbers and only a change of *structure* stands out against a slowly
//! learned background.
//!
//! On top of that, something only counts as motion when:
//! - the changed cells form a compact blob of a plausible size
//!   ([`MIN_BLOB`]..[`MAX_BLOB`] of the frame) inside the watched zone;
//! - it lasts [`ENTER`]; a flicker never opens an event;
//! - it isn't most of the frame at once ([`SCENE_CHANGE`]: the camera
//!   switched to infrared, was moved, or a light went on): then the
//!   background is learned again and nothing is reported.
//!
//! An event ends after [`EXIT`] without motion. A change that stays put (a
//! thing left behind, a nudged camera) stops being motion after
//! [`STILL_RESET`] without anything actually moving, and no event outlives
//! [`MAX_EVENT`]; both take the current frame as the new background.
//!
//! The detector is pure logic over frames and timestamps: [`MotionDetector::observe`]
//! is fed by the vision runtime, and what an event *is* (a pet, which one,
//! nothing) is decided later by the identifier ([`crate::cat_id`]).

use std::time::Duration;

use crate::cat_id::crop::NormBox;

/// Width of the analysis grid, in cells; the height follows the frame.
const GRID_WIDTH: usize = 160;
/// Radius, in cells, of the neighbourhood a cell is normalised against.
const NORM_RADIUS: usize = 6;
/// Added to the local variance (grey levels²) so flat walls aren't all noise.
const VARIANCE_FLOOR: f32 = 25.0;
/// Difference, in local deviations, that makes a cell «changed».
const CHANGE_THRESHOLD: f32 = 0.9;
/// Smallest blob that counts, as a fraction of the frame.
pub const MIN_BLOB: f32 = 0.003;
/// Largest blob that counts, as a fraction of the frame.
pub const MAX_BLOB: f32 = 0.25;
/// Changed fraction of the frame that means the scene itself changed.
pub const SCENE_CHANGE: f32 = 0.35;
/// Cells that must differ from the previous frame for it to be «alive».
const LIVE_CELLS: usize = 12;
/// Smaller blobs this close (in cells) to the main one join its box.
const MERGE_DISTANCE: usize = 8;
/// Blobs smaller than this many cells are noise.
const NOISE_CELLS: usize = 6;

/// How long motion must last before it is an event.
pub const ENTER: Duration = Duration::from_secs(3);
/// Longest gap in a motion that is still starting.
const PENDING_GAP: Duration = Duration::from_millis(1500);
/// Quiet time that ends an event.
pub const EXIT: Duration = Duration::from_secs(8);
/// Time without anything moving after which a lasting change is scenery.
pub const STILL_RESET: Duration = Duration::from_secs(90);
/// Longest event.
pub const MAX_EVENT: Duration = Duration::from_secs(15 * 60);
/// Time the background is re-learned for after a scene change.
const SETTLE: Duration = Duration::from_secs(5);
/// Frames closer together than this are skipped.
const MIN_INTERVAL: Duration = Duration::from_millis(180);

/// Background learning time constants, in seconds.
const IDLE_TAU: f32 = 30.0;
const MOVING_TAU: f32 = 600.0;
const SETTLE_TAU: f32 = 1.0;

/// What one frame meant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionStep {
    /// Nothing to do.
    Nothing,
    /// Motion that may become an event. `best` marks the frame with the
    /// largest blob so far: the one worth keeping for the event's photo.
    Candidate {
        /// Where it is.
        bbox: NormBox,
        /// Whether this is the best view so far.
        best: bool,
    },
    /// The motion lasted: it is an event, and it began `began` ago.
    Started {
        /// Time since the motion was first seen.
        began: Duration,
    },
    /// The event goes on.
    Moving,
    /// The event is over; the last motion was `quiet_for` ago.
    Ended {
        /// Time since the last motion.
        quiet_for: Duration,
    },
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Idle,
    Pending { since: Duration, last_seen: Duration, best_cells: usize },
    Active { since: Duration, last_motion: Duration, last_live: Duration },
}

/// Motion detector for one camera.
#[derive(Debug)]
pub struct MotionDetector {
    grid: (usize, usize),
    background: Vec<f32>,
    previous: Vec<f32>,
    last_frame: Option<Duration>,
    settle_until: Duration,
    phase: Phase,
}

impl Default for MotionDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl MotionDetector {
    /// A detector that learns its background from the first frames.
    pub fn new() -> Self {
        Self {
            grid: (0, 0),
            background: Vec::new(),
            previous: Vec::new(),
            last_frame: None,
            settle_until: Duration::ZERO,
            phase: Phase::Idle,
        }
    }

    /// Whether an event is open.
    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Active { .. })
    }

    /// Forget any starting or open event without reporting its end (the
    /// caller knows better what is in front of the camera).
    pub fn cancel(&mut self) {
        self.phase = Phase::Idle;
    }

    /// Feed one packed RGB frame taken at `at` (any monotonic clock).
    /// `zone` is the horizontal span (0.0 to 1.0) a blob's centre must be
    /// in. Malformed frames are ignored.
    pub fn observe(&mut self, rgb: &[u8], size: (u32, u32), at: Duration, zone: (f32, f32)) -> MotionStep {
        if self.last_frame.is_some_and(|last| at.saturating_sub(last) < MIN_INTERVAL) {
            return MotionStep::Nothing;
        }
        let Some((grey, grid)) = grey_grid(rgb, size) else {
            return MotionStep::Nothing;
        };
        let frame = normalise(&grey, grid);
        let elapsed = self.last_frame.map_or(0.0, |last| at.saturating_sub(last).as_secs_f32());
        self.last_frame = Some(at);
        if self.grid != grid || self.background.len() != frame.len() {
            // First frame, or the stream changed size: start over.
            self.grid = grid;
            self.background = frame.clone();
            self.previous = frame;
            self.settle_until = at + SETTLE;
            return self.end_or_nothing(Duration::ZERO);
        }

        let changed: Vec<bool> = frame
            .iter()
            .zip(&self.background)
            .map(|(now, back)| (now - back).abs() > CHANGE_THRESHOLD)
            .collect();
        let live = frame
            .iter()
            .zip(&self.previous)
            .filter(|(now, before)| (*now - *before).abs() > CHANGE_THRESHOLD)
            .count()
            >= LIVE_CELLS;
        let cells = frame.len();
        let changed_cells = changed.iter().filter(|c| **c).count();
        self.previous.clone_from(&frame);

        if changed_cells as f32 > SCENE_CHANGE * cells as f32 {
            self.background = frame;
            self.settle_until = at + SETTLE;
            return self.end_or_nothing(Duration::ZERO);
        }
        if at < self.settle_until {
            self.learn(&frame, elapsed, SETTLE_TAU);
            return MotionStep::Nothing;
        }

        let blob = main_blob(&changed, grid).filter(|blob| {
            let fraction = blob.cells as f32 / cells as f32;
            let centre = (blob.bbox.x_min + blob.bbox.x_max) / 2.0;
            (MIN_BLOB..=MAX_BLOB).contains(&fraction) && (zone.0..=zone.1).contains(&centre)
        });
        let quiet = blob.is_none() && matches!(self.phase, Phase::Idle);
        self.learn(&frame, elapsed, if quiet { IDLE_TAU } else { MOVING_TAU });

        match (self.phase, blob) {
            (Phase::Idle, None) => MotionStep::Nothing,
            (Phase::Idle, Some(blob)) => {
                self.phase = Phase::Pending { since: at, last_seen: at, best_cells: blob.cells };
                MotionStep::Candidate { bbox: blob.bbox, best: true }
            }
            (Phase::Pending { since, last_seen, best_cells }, blob) => {
                let Some(blob) = blob else {
                    if at.saturating_sub(last_seen) > PENDING_GAP {
                        self.phase = Phase::Idle;
                    }
                    return MotionStep::Nothing;
                };
                if at.saturating_sub(since) >= ENTER {
                    self.phase = Phase::Active { since: at, last_motion: at, last_live: at };
                    return MotionStep::Started { began: at.saturating_sub(since) };
                }
                let best = blob.cells > best_cells;
                self.phase = Phase::Pending { since, last_seen: at, best_cells: best_cells.max(blob.cells) };
                MotionStep::Candidate { bbox: blob.bbox, best }
            }
            (Phase::Active { since, last_motion, last_live }, blob) => {
                let last_motion = if blob.is_some() { at } else { last_motion };
                let last_live = if live { at } else { last_live };
                if at.saturating_sub(last_motion) >= EXIT {
                    self.phase = Phase::Idle;
                    return MotionStep::Ended { quiet_for: at.saturating_sub(last_motion) };
                }
                let still = at.saturating_sub(last_live) >= STILL_RESET;
                if still || at.saturating_sub(since) >= MAX_EVENT {
                    // What is left is scenery now.
                    self.background = frame;
                    self.phase = Phase::Idle;
                    let quiet_for = if still { at.saturating_sub(last_live) } else { Duration::ZERO };
                    return MotionStep::Ended { quiet_for };
                }
                self.phase = Phase::Active { since, last_motion, last_live };
                MotionStep::Moving
            }
        }
    }

    fn end_or_nothing(&mut self, quiet_for: Duration) -> MotionStep {
        let was_active = self.active();
        self.phase = Phase::Idle;
        if was_active {
            MotionStep::Ended { quiet_for }
        } else {
            MotionStep::Nothing
        }
    }

    fn learn(&mut self, frame: &[f32], elapsed: f32, tau: f32) {
        let alpha = 1.0 - (-elapsed / tau).exp();
        for (back, now) in self.background.iter_mut().zip(frame) {
            *back += alpha * (now - *back);
        }
    }
}

/// Shrink a packed RGB frame to a grey grid [`GRID_WIDTH`] cells wide by
/// averaging square blocks. `None` for a malformed or tiny frame.
fn grey_grid(rgb: &[u8], (width, height): (u32, u32)) -> Option<(Vec<f32>, (usize, usize))> {
    let (width, height) = (width as usize, height as usize);
    if width == 0 || rgb.len() != width.checked_mul(height)?.checked_mul(3)? {
        return None;
    }
    let block = (width / GRID_WIDTH).max(1);
    let (columns, rows) = (width / block, height / block);
    if columns < 2 * NORM_RADIUS || rows < 2 * NORM_RADIUS {
        return None;
    }
    let mut sums = vec![0u32; columns * rows];
    for row in 0..rows * block {
        let line = &rgb[row * width * 3..(row + 1) * width * 3];
        let out = &mut sums[(row / block) * columns..(row / block + 1) * columns];
        for (column, cell) in out.iter_mut().enumerate() {
            for pixel in line[column * block * 3..(column + 1) * block * 3].chunks_exact(3) {
                // Integer luma (BT.601 weights out of 256).
                *cell += (77 * u32::from(pixel[0]) + 150 * u32::from(pixel[1]) + 29 * u32::from(pixel[2])) >> 8;
            }
        }
    }
    let area = (block * block) as f32;
    Some((sums.into_iter().map(|sum| sum as f32 / area).collect(), (columns, rows)))
}

/// Summed-area table of `values` (and of their squares), one row and column
/// larger than the grid.
fn integrals(values: &[f32], (columns, rows): (usize, usize)) -> (Vec<f64>, Vec<f64>) {
    let stride = columns + 1;
    let mut sum = vec![0f64; stride * (rows + 1)];
    let mut squares = vec![0f64; stride * (rows + 1)];
    for row in 0..rows {
        let (mut line, mut line_squares) = (0f64, 0f64);
        for column in 0..columns {
            let value = f64::from(values[row * columns + column]);
            line += value;
            line_squares += value * value;
            let index = (row + 1) * stride + column + 1;
            sum[index] = sum[index - stride] + line;
            squares[index] = squares[index - stride] + line_squares;
        }
    }
    (sum, squares)
}

/// Each cell minus its neighbourhood's mean, over its deviation: the same
/// scene under another light gives (nearly) the same numbers.
fn normalise(grey: &[f32], grid: (usize, usize)) -> Vec<f32> {
    let (columns, rows) = grid;
    let (sum, squares) = integrals(grey, grid);
    let stride = columns + 1;
    let window = |table: &[f64], x0: usize, y0: usize, x1: usize, y1: usize| {
        table[y1 * stride + x1] - table[y0 * stride + x1] - table[y1 * stride + x0] + table[y0 * stride + x0]
    };
    let mut out = Vec::with_capacity(grey.len());
    for row in 0..rows {
        let (y0, y1) = (row.saturating_sub(NORM_RADIUS), (row + NORM_RADIUS + 1).min(rows));
        for column in 0..columns {
            let (x0, x1) = (column.saturating_sub(NORM_RADIUS), (column + NORM_RADIUS + 1).min(columns));
            let count = ((x1 - x0) * (y1 - y0)) as f64;
            let mean = window(&sum, x0, y0, x1, y1) / count;
            let variance = (window(&squares, x0, y0, x1, y1) / count - mean * mean).max(0.0);
            let value = f64::from(grey[row * columns + column]);
            out.push(((value - mean) / (variance + f64::from(VARIANCE_FLOOR)).sqrt()) as f32);
        }
    }
    out
}

/// A group of changed cells.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Blob {
    cells: usize,
    bbox: NormBox,
}

/// The largest connected group of changed cells, grown with the smaller
/// groups right next to it (a cat is rarely one clean shape).
fn main_blob(changed: &[bool], (columns, rows): (usize, usize)) -> Option<Blob> {
    let mut seen = vec![false; changed.len()];
    // (cells, x0, y0, x1, y1), boxes inclusive in cells.
    let mut blobs: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..changed.len() {
        if !changed[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut blob = (0, usize::MAX, usize::MAX, 0, 0);
        while let Some(index) = stack.pop() {
            let (x, y) = (index % columns, index / columns);
            blob = (blob.0 + 1, blob.1.min(x), blob.2.min(y), blob.3.max(x), blob.4.max(y));
            for ny in y.saturating_sub(1)..=(y + 1).min(rows - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(columns - 1) {
                    let next = ny * columns + nx;
                    if changed[next] && !seen[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        if blob.0 >= NOISE_CELLS {
            blobs.push(blob);
        }
    }
    let largest = blobs.iter().copied().max_by_key(|blob| blob.0)?;
    let mut merged = largest;
    for blob in &blobs {
        let near = blob.1 <= largest.3 + MERGE_DISTANCE
            && largest.1 <= blob.3 + MERGE_DISTANCE
            && blob.2 <= largest.4 + MERGE_DISTANCE
            && largest.2 <= blob.4 + MERGE_DISTANCE;
        if near && *blob != largest {
            merged = (merged.0 + blob.0, merged.1.min(blob.1), merged.2.min(blob.2), merged.3.max(blob.3), merged.4.max(blob.4));
        }
    }
    Some(Blob {
        cells: merged.0,
        bbox: NormBox {
            x_min: merged.1 as f32 / columns as f32,
            y_min: merged.2 as f32 / rows as f32,
            x_max: (merged.3 + 1) as f32 / columns as f32,
            y_max: (merged.4 + 1) as f32 / rows as f32,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (320, 180);
    const ALL: (f32, f32) = (0.0, 1.0);

    /// A textured room: stripes and a dark box, at `gain` brightness.
    fn scene(gain: f32) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((SIZE.0 * SIZE.1 * 3) as usize);
        for y in 0..SIZE.1 {
            for x in 0..SIZE.0 {
                let mut value = 90.0 + 40.0 * (((x / 16) + (y / 16)) % 2) as f32;
                if (200..260).contains(&x) && (120..170).contains(&y) {
                    value = 40.0;
                }
                let value = (value * gain).clamp(0.0, 255.0) as u8;
                rgb.extend_from_slice(&[value, value, value]);
            }
        }
        rgb
    }

    /// Paint a patterned `w`×`h` «cat» at `(x, y)`.
    fn with_cat(mut rgb: Vec<u8>, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        for cy in y..(y + h).min(SIZE.1) {
            for cx in x..(x + w).min(SIZE.0) {
                let value = if (cx / 4 + cy / 4) % 2 == 0 { 235 } else { 15 };
                let index = ((cy * SIZE.0 + cx) * 3) as usize;
                rgb[index..index + 3].copy_from_slice(&[value, value, value]);
            }
        }
        rgb
    }

    fn at(tenths: u64) -> Duration {
        Duration::from_millis(tenths * 100)
    }

    /// Run frames at 5 fps from `from` and collect the steps that matter.
    fn run(
        detector: &mut MotionDetector,
        from: u64,
        frames: u64,
        frame: impl Fn(u64) -> Vec<u8>,
    ) -> Vec<MotionStep> {
        (0..frames)
            .map(|i| detector.observe(&frame(i), SIZE, at(from + i * 2), ALL))
            .filter(|step| !matches!(step, MotionStep::Nothing | MotionStep::Moving | MotionStep::Candidate { .. }))
            .collect()
    }

    fn warmed() -> MotionDetector {
        let mut detector = MotionDetector::new();
        assert!(run(&mut detector, 0, 50, |_| scene(1.0)).is_empty());
        detector
    }

    #[test]
    fn light_changes_are_not_motion() {
        let mut detector = warmed();
        // Dimmer, brighter, and a slow ramp between both.
        assert!(run(&mut detector, 100, 50, |_| scene(0.6)).is_empty());
        assert!(run(&mut detector, 200, 50, |_| scene(1.5)).is_empty());
        assert!(run(&mut detector, 300, 100, |i| scene(1.5 - i as f32 * 0.008)).is_empty());
    }

    #[test]
    fn a_moving_blob_starts_and_ends_an_event() {
        let mut detector = warmed();
        // A «cat» wanders for 10 s, then leaves.
        let steps = run(&mut detector, 100, 50, |i| with_cat(scene(1.0), 60 + (i as u32 % 5) * 4, 90, 40, 30));
        assert!(matches!(steps.as_slice(), [MotionStep::Started { began }] if *began >= ENTER), "{steps:?}");
        assert!(detector.active());
        let steps = run(&mut detector, 200, 60, |_| scene(1.0));
        assert!(matches!(steps.as_slice(), [MotionStep::Ended { quiet_for }] if *quiet_for >= EXIT));
        assert!(!detector.active());
    }

    #[test]
    fn the_same_blob_under_another_light_is_still_found() {
        let mut detector = warmed();
        let steps = run(&mut detector, 100, 30, |i| with_cat(scene(0.6), 60 + (i as u32 % 5) * 4, 90, 40, 30));
        assert!(matches!(steps.as_slice(), [MotionStep::Started { .. }]), "{steps:?}");
    }

    #[test]
    fn a_flicker_is_not_an_event() {
        let mut detector = warmed();
        // One second of something, then nothing.
        assert!(run(&mut detector, 100, 5, |_| with_cat(scene(1.0), 60, 90, 40, 30)).is_empty());
        assert!(run(&mut detector, 110, 50, |_| scene(1.0)).is_empty());
    }

    #[test]
    fn a_scene_change_is_relearned_quietly() {
        let mut detector = warmed();
        // The camera is nudged: everything shifts by half a stripe.
        let shifted = |_| {
            let base = scene(1.0);
            let mut moved = base.clone();
            let row = (SIZE.0 * 3) as usize;
            for y in 0..SIZE.1 as usize {
                moved[y * row + 24..(y + 1) * row].copy_from_slice(&base[y * row..(y + 1) * row - 24]);
            }
            moved
        };
        assert!(run(&mut detector, 100, 100, shifted).is_empty());
    }

    #[test]
    fn something_left_behind_becomes_scenery() {
        let mut detector = warmed();
        // A thing appears and never moves again.
        let steps = run(&mut detector, 100, 600, |_| with_cat(scene(1.0), 60, 90, 40, 30));
        assert!(
            matches!(steps.as_slice(), [MotionStep::Started { .. }, MotionStep::Ended { quiet_for }] if *quiet_for >= STILL_RESET),
            "{steps:?}"
        );
        // And it stays quiet afterwards.
        assert!(run(&mut detector, 1400, 100, |_| with_cat(scene(1.0), 60, 90, 40, 30)).is_empty());
    }

    #[test]
    fn blobs_outside_the_zone_or_too_big_are_ignored() {
        let mut detector = warmed();
        let steps: Vec<MotionStep> = (0..40)
            .map(|i| {
                let frame = with_cat(scene(1.0), 60 + (i as u32 % 5) * 4, 90, 40, 30);
                detector.observe(&frame, SIZE, at(100 + i * 2), (0.5, 1.0))
            })
            .filter(|step| *step != MotionStep::Nothing)
            .collect();
        assert!(steps.is_empty(), "{steps:?}");

        let mut detector = warmed();
        // Half the frame covered: a scene change, not a blob.
        assert!(run(&mut detector, 100, 40, |i| with_cat(scene(1.0), (i as u32 % 5) * 4, 0, 200, 180)).is_empty());
    }

    #[test]
    fn the_best_candidate_is_the_largest_view() {
        let mut detector = warmed();
        let small = detector.observe(&with_cat(scene(1.0), 60, 90, 24, 20), SIZE, at(100), ALL);
        assert!(matches!(small, MotionStep::Candidate { best: true, .. }));
        let big = detector.observe(&with_cat(scene(1.0), 60, 90, 48, 36), SIZE, at(102), ALL);
        let MotionStep::Candidate { bbox, best: true } = big else { panic!("{big:?}") };
        assert!(bbox.x_min < 0.25 && bbox.x_max > 0.3 && bbox.y_min < 0.55 && bbox.y_max > 0.6, "{bbox:?}");
        let smaller = detector.observe(&with_cat(scene(1.0), 60, 90, 24, 20), SIZE, at(104), ALL);
        assert!(matches!(smaller, MotionStep::Candidate { best: false, .. }));
    }

    #[test]
    fn malformed_frames_are_ignored() {
        let mut detector = MotionDetector::new();
        assert_eq!(detector.observe(&[0; 10], SIZE, at(0), ALL), MotionStep::Nothing);
        assert_eq!(detector.observe(&[], (0, 0), at(5), ALL), MotionStep::Nothing);
    }
}
