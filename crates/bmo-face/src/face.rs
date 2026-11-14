//! The face's state machine and frame loop (the animation half of
//! `web/face.js`).

use crate::geometry::{
    Ellipse, Expression, MouthShape, angry_brow, brow, eye, happy_eye, mouth_paths, pressed_mouth,
    speech_mouth, squeezed_eye,
};
use crate::path::{Path, Segment};
use crate::rng::Rng;
use crate::scene::{Color, Geom, Layer, Paint, Scene, Shape};
use crate::timeline::{Mood, Timeline, Viseme};

/// Lips move slightly before the sound they make.
const ANTICIPATION_MS: f64 = 35.0;
/// How long one blink takes.
const BLINK_MS: f64 = 150.0;
/// Fade time of the thought dots (CSS `transition: opacity .25s`).
const DOTS_FADE_S: f64 = 0.25;
/// Thought dots: centre and radius, smallest first.
const DOTS: [(f64, f64, f64); 3] = [(182.0, 168.0, 11.0), (130.0, 118.0, 15.0), (68.0, 70.0, 20.0)];
/// Mouth shapes cycled when the state says Speaking but no timeline came.
const BABBLE: [Viseme; 10] = [
    Viseme::A,
    Viseme::E,
    Viseme::O,
    Viseme::L,
    Viseme::A,
    Viseme::M,
    Viseme::I,
    Viseme::O,
    Viseme::S,
    Viseme::E,
];

/// What BMO is doing, as shown by the face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Waiting; glances around now and then.
    #[default]
    Idle,
    /// Heard the wake word; wide eyes, raised brows.
    Listening,
    /// Working on a reply; looks up, thought dots.
    Thinking,
    /// Talking; the mouth follows the timeline.
    Speaking,
    /// No connection to BMO; eyes shut.
    Offline,
}

impl State {
    /// Parse a state name as the server sends it (`"Idle"`, `"Speaking"`…),
    /// ignoring case. Unknown names are idle, like the web face.
    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "listening" => State::Listening,
            "thinking" => State::Thinking,
            "speaking" => State::Speaking,
            "offline" => State::Offline,
            _ => State::Idle,
        }
    }
}

/// A short expression on top of the current state: a reaction to being
/// touched, or to something BMO sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    /// Squinting, frowning: someone poked an eye.
    Annoyed,
    /// ^^ eyes and a big smile: a pat on the face.
    Delighted,
    /// Wide eyes, raised brows, «o» mouth: a cat!
    Surprised,
}

impl Reaction {
    fn duration_ms(self) -> f64 {
        match self {
            Reaction::Annoyed => 1_200.0,
            Reaction::Delighted => 2_200.0,
            Reaction::Surprised => 4_000.0,
        }
    }
}

fn reaction_pose(reaction: Reaction) -> Pose {
    let rest = MouthShape::REST;
    match reaction {
        Reaction::Annoyed => Pose {
            open: 0.55,
            size: 1.0,
            happy: 0.0,
            brow_l: 0.4,
            brow_r: 0.4,
            tilt: -3.0,
            mouth: MouthShape { w: 46.0, h: 0.0, bow: -8.0, ..rest },
        },
        Reaction::Delighted => Pose {
            open: 1.0,
            size: 1.05,
            happy: 1.0,
            brow_l: 0.9,
            brow_r: 0.9,
            tilt: 3.0,
            mouth: MouthShape { w: 110.0, h: 36.0, bow: 22.0, round: 0.6, teeth: 0.8, tongue: 0.4, ..rest },
        },
        Reaction::Surprised => Pose {
            open: 1.35,
            size: 1.18,
            happy: 0.0,
            brow_l: 1.5,
            brow_r: 1.5,
            tilt: 0.0,
            mouth: MouthShape { w: 40.0, h: 52.0, up: 30.0, bow: 0.0, round: 1.0, teeth: 0.0, tongue: 0.3, ..rest },
        },
    }
}

/// Where someone touched the face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poke {
    /// An eye (0 = left, 1 = right): that eye winks shut and BMO frowns.
    Eye(usize),
    /// The mouth: BMO squeezes its eyes and presses its lips together.
    Mouth,
}

impl Poke {
    fn duration_ms(self) -> f64 {
        match self {
            Poke::Eye(_) => 1_100.0,
            Poke::Mouth => 1_300.0,
        }
    }
}

fn poke_pose(poke: Poke) -> Pose {
    let rest = MouthShape::REST;
    match poke {
        // Brows are drawn separately (cross); the model ones stay hidden.
        Poke::Eye(i) => Pose {
            open: 0.8,
            size: 1.0,
            happy: 0.0,
            brow_l: 0.0,
            brow_r: 0.0,
            tilt: if i == 0 { -4.0 } else { 4.0 },
            mouth: MouthShape { w: 40.0, h: 0.0, bow: -10.0, ..rest },
        },
        Poke::Mouth => Pose {
            open: 1.0,
            size: 1.0,
            happy: 0.0,
            brow_l: 0.0,
            brow_r: 0.0,
            tilt: 0.0,
            mouth: MouthShape { w: 60.0, h: 0.0, bow: 0.0, ..rest },
        },
    }
}

/// Asleep (night mode): eyes shut, a small closed mouth.
fn sleeping_pose() -> Pose {
    Pose {
        open: 0.05,
        size: 1.0,
        happy: 0.0,
        brow_l: 0.0,
        brow_r: 0.0,
        tilt: 2.0,
        mouth: MouthShape { w: 50.0, bow: 6.0, ..MouthShape::REST },
    }
}

/// Whole-face pose for a state.
struct Pose {
    open: f64,
    size: f64,
    happy: f64,
    brow_l: f64,
    brow_r: f64,
    tilt: f64,
    mouth: MouthShape,
}

fn pose(state: State) -> Pose {
    let rest = MouthShape::REST;
    let neutral = Pose { open: 1.0, size: 1.0, happy: 0.0, brow_l: 0.0, brow_r: 0.0, tilt: 0.0, mouth: rest };
    match state {
        State::Idle | State::Speaking => neutral,
        State::Listening => Pose {
            open: 1.1,
            size: 1.08,
            brow_l: 1.0,
            brow_r: 1.0,
            tilt: -3.0,
            mouth: MouthShape {
                w: 58.0,
                h: 20.0,
                up: 8.0,
                bow: 10.0,
                round: 0.9,
                teeth: 0.3,
                tongue: 0.3,
                ..rest
            },
            ..neutral
        },
        State::Thinking => Pose {
            open: 0.92,
            brow_l: 0.5,
            brow_r: 1.3,
            tilt: 4.0,
            mouth: MouthShape { w: 44.0, h: 0.0, bow: -5.0, shift: 52.0, ..rest },
            ..neutral
        },
        State::Offline => Pose {
            open: 0.05,
            mouth: MouthShape { w: 70.0, bow: 4.0, ..rest },
            ..neutral
        },
    }
}

/// Mood overrides on top of the speaking pose: open, size, brow_l, brow_r, tilt.
fn mood_overrides(mood: Mood) -> [Option<f64>; 5] {
    match mood {
        Mood::Neutral => [None; 5],
        Mood::Happy => [Some(0.8), Some(1.04), Some(0.8), Some(0.8), None],
        Mood::Curious => [None, None, Some(0.5), Some(1.2), Some(-4.0)],
    }
}

/// Exponential smoothing step shared by every animated value: move a
/// fraction `a` of the way to `goal`; true while still visibly away.
pub(crate) fn approach(value: &mut f64, goal: f64, a: f64) -> bool {
    let delta = goal - *value;
    *value += delta * a;
    delta.abs() > 0.02
}

fn factor(dt: f64, tau: f64) -> f64 {
    1.0 - (-dt / tau).exp()
}

#[derive(Clone, Debug)]
struct Speech {
    t0: f64,
    dur: f64,
    frame: f64,
    env: Vec<u8>,
    vis: Vec<(f64, Viseme)>,
    idx: usize,
}

#[derive(Clone, Copy, Debug)]
struct Blink {
    start: f64,
    double: bool,
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    viseme: Viseme,
    env: f64,
}

/// One rendered frame and when the next one is due.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// What to paint.
    pub scene: Scene,
    /// True while something moves: draw again on the next display frame.
    pub animating: bool,
    /// When nothing moves, the time (same clock) of the next blink or
    /// glance; draw again then. Equals `now` while animating.
    pub wake_at: f64,
}

/// BMO's face: feed it states and timelines, ask it for frames.
#[derive(Clone, Debug)]
pub struct Face {
    state: State,
    mood: Mood,
    target: Expression,
    current: Expression,
    mouth_target: MouthShape,
    mouth: MouthShape,
    speech: Option<Speech>,
    blink: Option<Blink>,
    next_blink_at: f64,
    next_gaze_at: f64,
    last_frame: Option<f64>,
    thinking_since: f64,
    dots: f64,
    rng: Rng,
    reaction: Option<(Reaction, f64)>,
    poke: Option<(Poke, f64)>,
    sleeping: bool,
}

impl Face {
    /// A face at rest, at time `now`. `seed` drives blinks and glances.
    pub fn new(now: f64, seed: u64) -> Self {
        let mut face = Self {
            state: State::Idle,
            mood: Mood::Neutral,
            target: Expression::default(),
            current: Expression::default(),
            mouth_target: MouthShape::REST,
            mouth: MouthShape::REST,
            speech: None,
            blink: None,
            next_blink_at: 0.0,
            next_gaze_at: 0.0,
            last_frame: None,
            thinking_since: now,
            dots: 0.0,
            rng: Rng::new(seed),
            reaction: None,
            poke: None,
            sleeping: false,
        };
        face.apply_pose();
        face.current = face.target;
        face.schedule_blink(now);
        face.schedule_gaze(now);
        face
    }

    /// The current state.
    pub fn state(&self) -> State {
        self.state
    }

    /// Switch state (no-op if it is already the current one).
    pub fn set_state(&mut self, state: State, now: f64) {
        if state != self.state {
            self.enter(state, now);
        }
    }

    /// Start lip-syncing a sentence whose audio starts `offset_ms` from
    /// `now` (the speaker's output latency).
    pub fn speak(&mut self, timeline: Timeline, offset_ms: f64, now: f64) {
        self.speech = Some(Speech {
            t0: now + offset_ms,
            dur: timeline.duration_ms,
            frame: if timeline.frame_ms > 0.0 { timeline.frame_ms } else { 20.0 },
            env: timeline.env,
            vis: timeline.visemes,
            idx: 0,
        });
        self.mood = timeline.mood;
        self.enter(State::Speaking, now);
    }

    /// Blink right away, as a reaction to being touched. Ignored while
    /// offline, where the eyes are already shut.
    pub fn blink_now(&mut self, now: f64) {
        if self.state != State::Offline {
            self.blink = Some(Blink { start: now, double: false });
        }
    }

    /// Show `reaction` for a moment. Ignored while offline or asleep.
    pub fn react(&mut self, reaction: Reaction, now: f64) {
        if self.state == State::Offline || self.sleeping {
            return;
        }
        self.reaction = Some((reaction, now + reaction.duration_ms()));
        if reaction == Reaction::Annoyed {
            self.blink = Some(Blink { start: now, double: true });
        }
        self.apply_pose();
    }

    /// Someone touched an eye or the mouth (see [`Poke`]). Ignored while
    /// offline, asleep or talking.
    pub fn poke(&mut self, poke: Poke, now: f64) {
        if self.state == State::Offline || self.state == State::Speaking || self.sleeping {
            return;
        }
        self.poke = Some((poke, now + poke.duration_ms()));
        self.blink = None;
        self.apply_pose();
    }

    /// Night mode: asleep, BMO shuts its eyes and stops blinking and
    /// glancing; the frame shows a few «z».
    pub fn set_sleeping(&mut self, sleeping: bool) {
        if sleeping != self.sleeping {
            self.sleeping = sleeping;
            self.reaction = None;
            self.poke = None;
            self.blink = None;
            self.apply_pose();
        }
    }

    /// Whether the face is asleep.
    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    /// The pose the face rests in now: asleep, reacting or its state's.
    fn resting_pose(&self) -> Pose {
        if self.sleeping {
            sleeping_pose()
        } else if let Some((poke, _)) = self.poke {
            poke_pose(poke)
        } else if let Some((reaction, _)) = self.reaction {
            reaction_pose(reaction)
        } else {
            pose(self.state)
        }
    }

    fn enter(&mut self, state: State, now: f64) {
        if state == State::Thinking && self.state != State::Thinking {
            self.thinking_since = now;
        }
        self.state = state;
        if state != State::Speaking {
            self.mood = Mood::Neutral;
        }
        self.apply_pose();
        self.schedule_gaze(now);
        // A quick blink on most state changes reads as "noticing".
        if matches!(state, State::Listening | State::Thinking) {
            self.blink = Some(Blink { start: now, double: false });
        }
    }

    fn apply_pose(&mut self) {
        let pose = self.resting_pose();
        let plain = !self.sleeping && self.reaction.is_none() && self.poke.is_none();
        let mood = if plain && self.state == State::Speaking { mood_overrides(self.mood) } else { [None; 5] };
        self.target.open = mood[0].unwrap_or(pose.open);
        self.target.size = mood[1].unwrap_or(pose.size);
        self.target.happy = pose.happy;
        self.target.brow_l = mood[2].unwrap_or(pose.brow_l);
        self.target.brow_r = mood[3].unwrap_or(pose.brow_r);
        self.target.tilt = mood[4].unwrap_or(pose.tilt);
        self.mouth_target = pose.mouth;
        if self.sleeping {
            self.target.gx = 0.0;
            self.target.gy = 0.0;
        } else {
            self.pick_gaze();
        }
    }

    fn schedule_blink(&mut self, now: f64) {
        let (min, max) = if self.state == State::Thinking { (3500.0, 7000.0) } else { (2200.0, 6000.0) };
        self.next_blink_at = now + self.rng.range(min, max);
    }

    fn schedule_gaze(&mut self, now: f64) {
        let wait = if self.state == State::Thinking {
            self.rng.range(1400.0, 2600.0)
        } else {
            self.rng.range(2500.0, 7000.0)
        };
        self.next_gaze_at = now + wait;
    }

    fn pick_gaze(&mut self) {
        match self.state {
            State::Thinking => {
                let left = self.target.gx > 0.0;
                self.target.gx = if left { self.rng.range(-24.0, -14.0) } else { self.rng.range(12.0, 22.0) };
                self.target.gy = self.rng.range(-26.0, -18.0);
            }
            State::Listening | State::Speaking => {
                self.target.gx = self.rng.range(-5.0, 5.0);
                self.target.gy = self.rng.range(-4.0, 3.0);
            }
            State::Idle | State::Offline => {
                if self.rng.next() < 0.3 {
                    self.target.gx = 0.0;
                    self.target.gy = 0.0;
                } else {
                    self.target.gx = self.rng.range(-15.0, 15.0);
                    self.target.gy = self.rng.range(-9.0, 8.0);
                }
            }
        }
    }

    fn sample_speech(&mut self, now: f64) -> Option<Sample> {
        let speech = self.speech.as_mut()?;
        let at = now - speech.t0 + ANTICIPATION_MS;
        if at < 0.0 {
            return Some(Sample { viseme: Viseme::X, env: 0.0 });
        }
        if at > speech.dur + 150.0 {
            self.speech = None;
            return None;
        }
        let vis = &speech.vis;
        if speech.idx >= vis.len() || vis.get(speech.idx).is_some_and(|k| k.0 > at) {
            speech.idx = 0;
        }
        while speech.idx + 1 < vis.len() && vis[speech.idx + 1].0 <= at {
            speech.idx += 1;
        }
        let viseme = vis.get(speech.idx).map_or(Viseme::X, |k| k.1);
        let env = if speech.env.is_empty() {
            if viseme == Viseme::X { 0.0 } else { 0.6 + 0.3 * (at / 70.0).sin() }
        } else {
            let frame = ((now - speech.t0) / speech.frame).floor();
            if frame >= 0.0 {
                let i = (frame as usize).min(speech.env.len() - 1);
                f64::from(speech.env[i]) / 255.0
            } else {
                0.0
            }
        };
        Some(Sample { viseme, env })
    }

    fn babble(now: f64) -> Sample {
        let i = (now / 110.0).floor().rem_euclid(BABBLE.len() as f64) as usize;
        Sample { viseme: BABBLE[i.min(BABBLE.len() - 1)], env: 0.55 + 0.35 * (now / 95.0).sin().abs() }
    }

    fn blink_factor(&mut self, now: f64) -> f64 {
        let Some(blink) = self.blink else { return 1.0 };
        let p = (now - blink.start) / BLINK_MS;
        if p >= 1.0 {
            self.blink = blink.double.then_some(Blink { start: now + 90.0, double: false });
            return 1.0;
        }
        if p < 0.0 {
            return 1.0;
        }
        // Close fast, open a bit slower.
        if p < 0.4 { 1.0 - p / 0.4 } else { (p - 0.4) / 0.6 }
    }

    /// Advance the animation to `now` and describe what to paint.
    pub fn frame(&mut self, now: f64) -> Frame {
        let dt = ((now - self.last_frame.unwrap_or(now)) / 1000.0).clamp(0.001, 0.1);
        self.last_frame = Some(now);

        if self.reaction.is_some_and(|(_, until)| now >= until) {
            self.reaction = None;
            self.apply_pose();
        }
        if self.poke.is_some_and(|(_, until)| now >= until) {
            self.poke = None;
            self.apply_pose();
        }
        let awake = self.state != State::Offline && !self.sleeping && self.poke.is_none();
        if now >= self.next_blink_at {
            if awake {
                let double = self.rng.next() < 0.18;
                self.blink = Some(Blink { start: now, double });
            }
            self.schedule_blink(now);
        }
        if now >= self.next_gaze_at {
            if !self.sleeping {
                self.pick_gaze();
            }
            self.schedule_gaze(now);
        }

        let sample = self
            .sample_speech(now)
            .or_else(|| (self.state == State::Speaking).then(|| Self::babble(now)));
        if let Some(sample) = sample {
            let (mouth, bob) = speech_mouth(sample.viseme, sample.env);
            self.mouth_target = mouth;
            self.target.bob = bob;
        } else {
            self.target.bob = 0.0;
            self.mouth_target = self.resting_pose().mouth;
        }

        let talking = sample.is_some();
        let (c, t) = (&mut self.current, &self.target);
        let mouth_a = factor(dt, if talking { 0.032 } else { 0.09 });
        let mut moving = self.mouth.approach(&self.mouth_target, mouth_a);
        let a = factor(dt, 0.05);
        moving |= approach(&mut c.gx, t.gx, a) | approach(&mut c.gy, t.gy, a);
        let a = factor(dt, 0.11);
        moving |= approach(&mut c.open, t.open, a)
            | approach(&mut c.size, t.size, a)
            | approach(&mut c.happy, t.happy, a)
            | approach(&mut c.brow_l, t.brow_l, a)
            | approach(&mut c.brow_r, t.brow_r, a);
        let a = factor(dt, if talking { 0.06 } else { 0.3 });
        moving |= approach(&mut c.tilt, t.tilt, a) | approach(&mut c.bob, t.bob, a);

        let thinking = self.state == State::Thinking;
        let dots_goal = if thinking { 1.0 } else { 0.0 };
        let step = dt / DOTS_FADE_S;
        self.dots = if self.dots < dots_goal {
            (self.dots + step).min(dots_goal)
        } else {
            (self.dots - step).max(dots_goal)
        };
        let fading = self.dots > 0.0 && self.dots < 1.0;

        let blink = self.blink_factor(now);
        let scene = self.scene(blink, now);

        let animating = moving || talking || self.blink.is_some() || thinking || fading;
        let wake_at = if animating {
            now
        } else {
            self.last_frame = None;
            // Sleep until the next blink or glance.
            let reaction_ends = self.reaction.map_or(f64::INFINITY, |(_, until)| until);
            let poke_ends = self.poke.map_or(f64::INFINITY, |(_, until)| until);
            self.next_blink_at.min(self.next_gaze_at).min(reaction_ends).min(poke_ends).max(now + 16.0)
        };
        Frame { scene, animating, wake_at }
    }

    fn scene(&self, blink: f64, now: f64) -> Scene {
        let c = &self.current;
        let mut shapes = Vec::with_capacity(16);
        let mut add = |geom: Geom, paint: Paint, opacity: f64, layer: Layer| {
            if opacity > 0.0 {
                shapes.push(Shape { geom, paint, opacity: opacity.min(1.0), layer });
            }
        };

        // Swap eye shapes instead of cross-fading: half-transparent black
        // reads as grey.
        let happy = c.happy >= 0.5;
        let poke = self.poke.map(|(poke, _)| poke);
        let squeezed = |i: usize| poke == Some(Poke::Mouth) || poke == Some(Poke::Eye(i));
        for i in 0..2 {
            if squeezed(i) {
                add(Geom::Path(squeezed_eye(i, c)), Paint::Stroke(Color::INK, 14.0), 1.0, Layer::Head);
            } else {
                add(Geom::Ellipse(eye(i, c, blink)), Paint::Fill(Color::INK), if happy { 0.0 } else { 1.0 }, Layer::Head);
                add(Geom::Path(happy_eye(i, c)), Paint::Stroke(Color::INK, 15.0), if happy { 1.0 } else { 0.0 }, Layer::Head);
            }
        }
        for i in 0..2 {
            if poke.is_some() {
                add(Geom::Path(angry_brow(i, c)), Paint::Stroke(Color::INK, 13.0), 1.0, Layer::Head);
            } else {
                let (path, opacity) = brow(i, c);
                add(Geom::Path(path), Paint::Stroke(Color::INK, 13.0), opacity, Layer::Head);
            }
        }

        let mouth = mouth_paths(&self.mouth);
        if poke == Some(Poke::Mouth) {
            add(Geom::Path(pressed_mouth()), Paint::Stroke(Color::INK, 11.0), 1.0, Layer::Head);
            return self.finish_scene(shapes, mouth.outline, now);
        }
        let inside = if mouth.open > 1.0 { 1.0 } else { 0.0 };
        add(Geom::Path(mouth.outline.clone()), Paint::Fill(Color::MOUTH), inside, Layer::Head);
        if mouth.tongue.ry > 0.0 && mouth.tongue.rx > 0.0 {
            add(Geom::Ellipse(mouth.tongue), Paint::Fill(Color::TONGUE), 1.0, Layer::MouthInside);
        }
        for teeth in [mouth.teeth_top, mouth.teeth_low].into_iter().flatten() {
            add(Geom::Path(teeth), Paint::Fill(Color::TEETH), 1.0, Layer::MouthInside);
        }
        add(Geom::Path(mouth.outline.clone()), Paint::Stroke(Color::INK, 13.0), 1.0, Layer::Head);
        self.finish_scene(shapes, mouth.outline, now)
    }

    /// Screen-space extras (thought dots, sleep «z») and the scene itself.
    fn finish_scene(&self, mut shapes: Vec<Shape>, mouth_clip: Path, now: f64) -> Scene {
        let c = &self.current;
        let mut add = |geom: Geom, paint: Paint, opacity: f64, layer: Layer| {
            if opacity > 0.0 {
                shapes.push(Shape { geom, paint, opacity: opacity.min(1.0), layer });
            }
        };
        for (i, (cx, cy, r)) in DOTS.into_iter().enumerate() {
            let opacity = self.dots * dot_pulse(i, now - self.thinking_since);
            add(Geom::Ellipse(Ellipse { cx, cy, rx: r, ry: r }), Paint::Fill(Color::INK), opacity, Layer::Screen);
        }

        if self.sleeping {
            // «z Z Z» rising to the upper right.
            for (x, y, size) in [(1010.0, 190.0, 26.0), (1060.0, 135.0, 36.0), (1120.0, 70.0, 48.0)] {
                let z = Path(vec![
                    Segment::Move(x, y),
                    Segment::Line(x + size, y),
                    Segment::Line(x, y + size),
                    Segment::Line(x + size, y + size),
                ]);
                add(Geom::Path(z), Paint::Stroke(Color::INK, 8.0), 0.45, Layer::Screen);
            }
        }

        Scene { background: Color::BG, head_tilt: c.tilt, head_bob: c.bob, mouth_clip, shapes }
    }
}

/// Opacity of thought dot `i`, `elapsed_ms` after thinking started: the CSS
/// keyframes `0%,100% {.15} 40% {.9}`, 1.1 s, each dot 0.22 s after the
/// previous, eased in and out.
fn dot_pulse(i: usize, elapsed_ms: f64) -> f64 {
    let t = elapsed_ms / 1000.0 - i as f64 * 0.22;
    if t < 0.0 {
        return 0.15;
    }
    let p = (t % 1.1) / 1.1;
    let (from, to, q) = if p < 0.4 { (0.15, 0.9, p / 0.4) } else { (0.9, 0.15, (p - 0.4) / 0.6) };
    let eased = q * q * (3.0 - 2.0 * q);
    from + (to - from) * eased
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run frames at 60 fps from `from` until `to`; returns the last frame.
    fn run(face: &mut Face, from: f64, to: f64) -> Frame {
        let mut now = from;
        let mut last = face.frame(now);
        while now < to {
            now += 1000.0 / 60.0;
            last = face.frame(now);
        }
        last
    }

    fn mouth_fill_visible(scene: &Scene) -> bool {
        scene.shapes.iter().any(|s| s.paint == Paint::Fill(Color::MOUTH))
    }

    #[test]
    fn state_names_parse_like_the_server_sends_them() {
        assert_eq!(State::from_name("Speaking"), State::Speaking);
        assert_eq!(State::from_name("thinking"), State::Thinking);
        assert_eq!(State::from_name("offline"), State::Offline);
        assert_eq!(State::from_name("Raro"), State::Idle);
    }

    #[test]
    fn an_idle_face_settles_and_sleeps_until_the_next_blink() {
        let mut face = Face::new(0.0, 7);
        let mut now = 0.0;
        let mut slept = None;
        while now < 20_000.0 {
            let frame = face.frame(now);
            if !frame.animating {
                assert!(frame.wake_at > now);
                slept = Some(frame.wake_at);
                break;
            }
            now += 1000.0 / 60.0;
        }
        assert!(slept.is_some(), "an idle face must stop animating at some point");
    }

    #[test]
    fn speaking_opens_the_mouth_on_an_a_and_closes_it_after() {
        let mut face = Face::new(0.0, 1);
        let timeline = Timeline {
            duration_ms: 600.0,
            frame_ms: 20.0,
            env: vec![200; 30],
            visemes: vec![(0.0, Viseme::A), (500.0, Viseme::X)],
            mood: Mood::Happy,
        };
        face.speak(timeline, 0.0, 0.0);
        assert_eq!(face.state(), State::Speaking);
        let frame = run(&mut face, 0.0, 300.0);
        assert!(frame.animating);
        assert!(mouth_fill_visible(&frame.scene), "the inside of the mouth shows on an A");

        face.set_state(State::Idle, 900.0);
        let frame = run(&mut face, 900.0, 2500.0);
        assert!(!mouth_fill_visible(&frame.scene), "back to a closed smile");
    }

    #[test]
    fn babbles_when_speaking_without_a_timeline() {
        let mut face = Face::new(0.0, 3);
        face.set_state(State::Speaking, 0.0);
        let frame = run(&mut face, 0.0, 400.0);
        assert!(frame.animating);
    }

    #[test]
    fn thinking_shows_pulsing_dots_and_keeps_animating() {
        let mut face = Face::new(0.0, 5);
        face.set_state(State::Thinking, 0.0);
        let frame = run(&mut face, 0.0, 5000.0);
        assert!(frame.animating);
        let dots = frame.scene.shapes.iter().filter(|s| s.layer == Layer::Screen).count();
        assert_eq!(dots, 3);

        face.set_state(State::Idle, 5000.0);
        let frame = run(&mut face, 5000.0, 6000.0);
        assert!(frame.scene.shapes.iter().all(|s| s.layer != Layer::Screen));
    }

    #[test]
    fn reactions_show_and_wear_off() {
        let mut face = Face::new(0.0, 4);
        face.react(Reaction::Delighted, 0.0);
        let frame = run(&mut face, 0.0, 800.0);
        let happy_eyes = |scene: &Scene| {
            scene.shapes.iter().any(|s| s.paint == Paint::Stroke(Color::INK, 15.0))
        };
        assert!(happy_eyes(&frame.scene), "^^ eyes while delighted");
        let frame = run(&mut face, 800.0, 5000.0);
        assert!(!happy_eyes(&frame.scene), "back to normal eyes");
    }

    #[test]
    fn a_resting_reaction_wakes_the_loop_when_it_ends() {
        let mut face = Face::new(0.0, 4);
        face.react(Reaction::Surprised, 0.0);
        let mut now = 0.0;
        loop {
            let frame = face.frame(now);
            if !frame.animating {
                assert!(frame.wake_at <= Reaction::Surprised.duration_ms() + 1.0);
                break;
            }
            now += 1000.0 / 60.0;
            assert!(now < 4000.0, "should settle before the reaction ends");
        }
    }

    #[test]
    fn asleep_it_shows_zs_and_never_blinks() {
        let mut face = Face::new(0.0, 6);
        face.set_sleeping(true);
        assert!(face.is_sleeping());
        let mut now = 0.0;
        let mut zs = 0;
        while now < 20_000.0 {
            let frame = face.frame(now);
            assert!(face.blink.is_none());
            zs = frame.scene.shapes.iter().filter(|s| s.paint == Paint::Stroke(Color::INK, 8.0)).count();
            now += 50.0;
        }
        assert_eq!(zs, 3);
        face.react(Reaction::Annoyed, now);
        assert!(face.reaction.is_none(), "no reactions while asleep");
        face.set_sleeping(false);
        assert!(!run(&mut face, now, now + 3000.0).scene.shapes.iter().any(|s| s.paint == Paint::Stroke(Color::INK, 8.0)));
    }

    #[test]
    fn poking_an_eye_winks_only_that_eye() {
        let mut face = Face::new(0.0, 8);
        face.poke(Poke::Eye(1), 0.0);
        let frame = run(&mut face, 0.0, 500.0);
        let eyes = frame.scene.shapes.iter().filter(|s| matches!(s.geom, Geom::Ellipse(_)) && s.layer == Layer::Head).count();
        let winks = frame.scene.shapes.iter().filter(|s| s.paint == Paint::Stroke(Color::INK, 14.0)).count();
        assert_eq!((eyes, winks), (1, 1), "left eye open, right eye squeezed");
        let frame = run(&mut face, 500.0, 3000.0);
        let winks = frame.scene.shapes.iter().filter(|s| s.paint == Paint::Stroke(Color::INK, 14.0)).count();
        assert_eq!(winks, 0, "the wink wears off");
    }

    #[test]
    fn poking_the_mouth_squeezes_both_eyes_and_presses_the_lips() {
        let mut face = Face::new(0.0, 8);
        face.poke(Poke::Mouth, 0.0);
        let frame = run(&mut face, 0.0, 500.0);
        let winks = frame.scene.shapes.iter().filter(|s| s.paint == Paint::Stroke(Color::INK, 14.0)).count();
        let pressed = frame.scene.shapes.iter().filter(|s| s.paint == Paint::Stroke(Color::INK, 11.0)).count();
        let lips = frame.scene.shapes.iter().filter(|s| s.paint == Paint::Stroke(Color::INK, 13.0)).count();
        assert_eq!((winks, pressed), (2, 1));
        assert_eq!(lips, 2, "only the two cross brows, no normal lip line");
    }

    #[test]
    fn no_pokes_while_talking() {
        let mut face = Face::new(0.0, 8);
        face.set_state(State::Speaking, 0.0);
        face.poke(Poke::Mouth, 0.0);
        assert!(face.poke.is_none());
    }

    #[test]
    fn offline_never_blinks() {
        let mut face = Face::new(0.0, 9);
        face.set_state(State::Offline, 0.0);
        let mut now = 0.0;
        while now < 30_000.0 {
            face.frame(now);
            assert!(face.blink.is_none());
            now += 50.0;
        }
    }

    #[test]
    fn dots_pulse_between_their_css_limits() {
        for ms in (0..5000).step_by(37) {
            let o = dot_pulse(1, f64::from(ms));
            assert!((0.15..=0.9).contains(&o), "{o}");
        }
        assert!((dot_pulse(0, 440.0) - 0.9).abs() < 1e-9);
    }
}

#[cfg(test)]
mod parity {
    use super::*;
    use crate::geometry::mouth_paths;

    #[test]
    fn resting_mouth_of_each_state_matches_the_web_face() {
        let golden: serde_json::Value =
            match serde_json::from_str(include_str!("../tests/fixtures/face_js.json")) {
                Ok(value) => value,
                Err(error) => panic!("bad fixture: {error}"),
            };
        for (state, name) in [
            (State::Idle, "idle"),
            (State::Listening, "listening"),
            (State::Thinking, "thinking"),
            (State::Speaking, "speaking"),
            (State::Offline, "offline"),
        ] {
            let paths = mouth_paths(&pose(state).mouth);
            let want = golden["poses"][name]["outline"].as_str().unwrap_or_default();
            assert_eq!(paths.outline.to_svg(), want, "{name}");
        }
    }
}
