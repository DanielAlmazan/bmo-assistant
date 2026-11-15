//! BMO's face model for the web page.
//!
//! `web/face.js` loads this as `web/bmo-face.wasm` and only paints: every
//! animation frame it calls [`bmo_frame`] and applies the returned scene to
//! its SVG. The logic is the same `bmo-face` crate the Pi's screen uses, so
//! both faces behave identically.
//!
//! The ABI is hand-written (no wasm-bindgen): plain numbers in, a JSON
//! scene out through linear memory. One face per page, kept in a
//! thread-local (wasm is single-threaded).
//!
//! Codes: states 0 idle, 1 listening, 2 thinking, 3 speaking, 4 offline;
//! moods 0 neutral, 1 happy, 2 curious; reactions 0 annoyed,
//! 1 delighted, 2 surprised; pokes 0 left eye, 1 right eye, 2 mouth.

use std::cell::RefCell;

use bmo_face::{Color, Face, Geom, Layer, Mood, Paint, Poke, Reaction, Scene, State, Timeline, Viseme, f1};

thread_local! {
    static FACE: RefCell<Face> = RefCell::new(Face::new(0.0, 1));
    static OUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn state_of(code: u32) -> State {
    match code {
        1 => State::Listening,
        2 => State::Thinking,
        3 => State::Speaking,
        4 => State::Offline,
        _ => State::Idle,
    }
}

/// Words of 8 bytes needed for `len` bytes (at least one).
fn words(len: usize) -> usize {
    len.div_ceil(8).max(1)
}

/// Reserve `len` bytes for the page to write arguments into, aligned to
/// 8 bytes so `f64` arrays can live there.
#[unsafe(no_mangle)]
pub extern "C" fn bmo_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u64>::with_capacity(words(len));
    let ptr = buffer.as_mut_ptr().cast::<u8>();
    std::mem::forget(buffer);
    ptr
}

/// Release memory from [`bmo_alloc`].
///
/// # Safety
/// `ptr` and `len` must come from one [`bmo_alloc`] call, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bmo_free(ptr: *mut u8, len: usize) {
    // SAFETY: the caller passes back exactly what `bmo_alloc` returned: a
    // `Vec<u64>` buffer of capacity `words(len)` and length 0, so
    // rebuilding that Vec is sound.
    drop(unsafe { Vec::<u64>::from_raw_parts(ptr.cast::<u64>(), 0, words(len)) });
}

/// Start a fresh face at `now` (ms, the page's clock).
#[unsafe(no_mangle)]
pub extern "C" fn bmo_init(now: f64, seed: f64) {
    FACE.with(|face| *face.borrow_mut() = Face::new(now, seed.to_bits()));
}

/// Switch state (see the module docs for codes).
#[unsafe(no_mangle)]
pub extern "C" fn bmo_set_state(code: u32, now: f64) {
    FACE.with(|face| face.borrow_mut().set_state(state_of(code), now));
}

/// Blink now (a touch).
#[unsafe(no_mangle)]
pub extern "C" fn bmo_blink(now: f64) {
    FACE.with(|face| face.borrow_mut().blink_now(now));
}

/// Show a reaction (0 annoyed, 1 delighted, 2 surprised).
#[unsafe(no_mangle)]
pub extern "C" fn bmo_react(code: u32, now: f64) {
    let reaction = match code {
        0 => Reaction::Annoyed,
        1 => Reaction::Delighted,
        _ => Reaction::Surprised,
    };
    FACE.with(|face| face.borrow_mut().react(reaction, now));
}

/// A touch on the face: 0 left eye, 1 right eye, 2 mouth.
#[unsafe(no_mangle)]
pub extern "C" fn bmo_poke(code: u32, now: f64) {
    let poke = match code {
        0 => Poke::Eye(0),
        1 => Poke::Eye(1),
        _ => Poke::Mouth,
    };
    FACE.with(|face| face.borrow_mut().poke(poke, now));
}

/// Sleep (1) or wake up (0).
#[unsafe(no_mangle)]
pub extern "C" fn bmo_sleep(on: u32) {
    FACE.with(|face| face.borrow_mut().set_sleeping(on != 0));
}

/// Lip-sync a sentence starting `offset_ms` after `now`.
///
/// `env`: `env_len` loudness bytes; `times`/`letters`: `count` keyframes
/// (start ms as f64, viseme as an ASCII letter).
///
/// # Safety
/// Each pointer must address at least its length of readable memory
/// (from [`bmo_alloc`]); null is allowed when the length is 0.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn bmo_speak(
    duration_ms: f64,
    frame_ms: f64,
    env: *const u8,
    env_len: usize,
    times: *const f64,
    letters: *const u8,
    count: usize,
    mood: u32,
    offset_ms: f64,
    now: f64,
) {
    // SAFETY: per the contract above, `env` has `env_len` bytes, and
    // `times`/`letters` have `count` items each, all initialised by the
    // page before the call.
    let (env, times, letters) = unsafe {
        (
            slice(env, env_len).to_vec(),
            slice(times, count),
            slice(letters, count),
        )
    };
    let visemes = times
        .iter()
        .zip(letters)
        .map(|(at, letter)| (*at, Viseme::from_name(&char::from(*letter).to_string())))
        .collect();
    let mood = match mood {
        1 => Mood::Happy,
        2 => Mood::Curious,
        _ => Mood::Neutral,
    };
    let timeline = Timeline { duration_ms, frame_ms, env, visemes, mood };
    FACE.with(|face| face.borrow_mut().speak(timeline, offset_ms, now));
}

/// A slice from a raw pointer, empty for null or zero length.
///
/// # Safety
/// When `len > 0`, `ptr` must point to `len` initialised `T`s.
unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if ptr.is_null() || len == 0 {
        return &[];
    }
    // SAFETY: guaranteed by the caller (see above).
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Advance to `now` and write the scene as JSON; returns its length in
/// bytes. Read it at [`bmo_out_ptr`].
#[unsafe(no_mangle)]
pub extern "C" fn bmo_frame(now: f64) -> usize {
    let frame = FACE.with(|face| face.borrow_mut().frame(now));
    OUT.with(|out| {
        let mut out = out.borrow_mut();
        out.clear();
        write_scene(&mut out, &frame.scene, frame.animating, frame.wake_at);
        out.len()
    })
}

/// Where the last [`bmo_frame`] JSON starts.
#[unsafe(no_mangle)]
pub extern "C" fn bmo_out_ptr() -> *const u8 {
    OUT.with(|out| out.borrow().as_ptr())
}

fn hex(color: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

/// `{"a":animating,"w":wake_at,"t":tilt,"b":bob,"c":"clip d","s":[shapes]}`
/// where each shape is `{"l":"h"|"i"|"s", "fill"|"stroke":"#rrggbb",
/// "sw":width, "o":opacity}` plus `"d"` (path) or `"cx","cy","rx","ry"`.
/// Layers: `h` head, `i` inside the mouth (clipped), `s` screen.
fn write_scene(out: &mut String, scene: &Scene, animating: bool, wake_at: f64) {
    out.push_str(&format!(
        r#"{{"a":{},"w":{},"t":{},"b":{},"c":"{}","s":["#,
        u8::from(animating),
        wake_at.round(),
        f1(scene.head_tilt),
        f1(scene.head_bob),
        scene.mouth_clip.to_svg()
    ));
    for (i, shape) in scene.shapes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let layer = match shape.layer {
            Layer::Head => "h",
            Layer::MouthInside => "i",
            Layer::Screen => "s",
        };
        let opacity = (shape.opacity * 100.0).round() / 100.0;
        out.push_str(&format!(r#"{{"l":"{layer}","o":{opacity}"#));
        out.push_str(&match shape.paint {
            Paint::Fill(color) => format!(r#","fill":"{}""#, hex(color)),
            Paint::Stroke(color, width) => format!(r#","stroke":"{}","sw":{}"#, hex(color), f1(width)),
        });
        out.push_str(&match &shape.geom {
            Geom::Path(path) => format!(r#","d":"{}"}}"#, path.to_svg()),
            Geom::Ellipse(e) => format!(
                r#","cx":{},"cy":{},"rx":{},"ry":{}}}"#,
                f1(e.cx),
                f1(e.cy),
                f1(e.rx),
                f1(e.ry)
            ),
        });
    }
    out.push_str("]}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(now: f64) -> String {
        let len = bmo_frame(now);
        OUT.with(|out| {
            let out = out.borrow();
            assert_eq!(out.len(), len);
            out.clone()
        })
    }

    #[test]
    fn frames_are_json_shaped_scenes() {
        bmo_init(0.0, 42.0);
        let first = json(0.0);
        assert!(first.starts_with(r#"{"a":"#) && first.ends_with("]}"), "{first}");
        assert!(first.contains(r#""l":"h""#) && first.contains(r##""fill":"#000000""##));
        assert_eq!(first.matches('{').count(), first.matches('}').count());
    }

    #[test]
    fn speaking_through_the_abi_opens_the_mouth() {
        bmo_init(0.0, 7.0);
        let env = [220u8; 40];
        let times = [0.0f64, 600.0];
        let letters = *b"AX";
        // SAFETY: the pointers address the local arrays above, with the
        // lengths passed.
        unsafe {
            bmo_speak(800.0, 20.0, env.as_ptr(), env.len(), times.as_ptr(), letters.as_ptr(), 2, 1, 0.0, 0.0);
        }
        let mut now = 0.0;
        let mut frame = String::new();
        while now < 300.0 {
            frame = json(now);
            now += 16.0;
        }
        assert!(frame.contains(r##""fill":"#396337""##), "mouth inside visible: {frame}");
        assert!(frame.contains(r#""l":"i""#), "teeth/tongue clipped inside the mouth");
    }

    #[test]
    fn alloc_and_free_round_trip() {
        let ptr = bmo_alloc(64);
        assert!(!ptr.is_null());
        assert_eq!(ptr as usize % 8, 0, "f64-aligned");
        // SAFETY: freeing exactly what was allocated, once.
        unsafe { bmo_free(ptr, 64) };
    }
}
