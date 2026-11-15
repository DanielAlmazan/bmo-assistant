//! Parity with `web/face.js`: the Rust geometry must produce exactly the
//! same SVG paths as the JavaScript face for the same inputs.
//!
//! The reference values come from `tests/golden/golden.js`, which runs the
//! real functions of the original JavaScript face in Node. Since the web
//! page switched to this crate (WebAssembly), that face is kept frozen as
//! `tests/golden/face-legacy.js`, so these tests guard against the Rust
//! face drifting from the look everyone knew:
//!
//! ```sh
//! node crates/bmo-face/tests/golden/golden.js crates/bmo-face/tests/golden/face-legacy.js \
//!   > crates/bmo-face/tests/fixtures/face_js.json
//! ```

use bmo_face::{Expression, MouthShape, Viseme, brow, eye, f1, happy_eye, mouth_paths, speech_mouth};
use serde_json::Value;

fn golden() -> Value {
    match serde_json::from_str(include_str!("fixtures/face_js.json")) {
        Ok(value) => value,
        Err(error) => panic!("bad fixture: {error}"),
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("expected a string, got {value}"))
}

fn num(value: &Value) -> f64 {
    value.as_f64().unwrap_or_else(|| panic!("expected a number, got {value}"))
}

fn check_mouth(label: &str, mouth: &MouthShape, expected: &Value) {
    let paths = mouth_paths(mouth);
    assert_eq!(paths.outline.to_svg(), text(&expected["outline"]), "{label}: outline");
    let top = paths.teeth_top.map(|p| p.to_svg()).unwrap_or_default();
    assert_eq!(top, text(&expected["teethTop"]), "{label}: upper teeth");
    let low = paths.teeth_low.map(|p| p.to_svg()).unwrap_or_default();
    assert_eq!(low, text(&expected["teethLow"]), "{label}: lower teeth");
    let tongue = &expected["tongue"];
    for (got, key) in [
        (paths.tongue.cx, "cx"),
        (paths.tongue.cy, "cy"),
        (paths.tongue.rx, "rx"),
        (paths.tongue.ry, "ry"),
    ] {
        assert!((got - num(&tongue[key])).abs() < 1e-9, "{label}: tongue {key}");
    }
    assert!((paths.open - num(&expected["open"])).abs() < 1e-9, "{label}: open");
}

#[test]
fn every_viseme_mouth_matches_the_web_face() {
    let golden = golden();
    for viseme in Viseme::ALL {
        check_mouth(viseme.name(), &MouthShape::of(viseme), &golden["mouths"][viseme.name()]);
    }
}

#[test]
fn speech_mouths_match_the_web_face() {
    let golden = golden();
    let cases = golden["speech"].as_array().map_or(&[][..], Vec::as_slice);
    assert!(!cases.is_empty());
    for case in cases {
        let viseme = Viseme::from_name(text(&case["viseme"]));
        let env = num(&case["env"]);
        let (mouth, bob) = speech_mouth(viseme, env);
        let label = format!("{} at {env}", viseme.name());
        assert!((bob - num(&case["bob"])).abs() < 1e-9, "{label}: bob");
        check_mouth(&label, &mouth, &case["paths"]);
    }
}

#[test]
fn eyes_and_brows_match_the_web_face() {
    let golden = golden();
    let cases = golden["render"].as_array().map_or(&[][..], Vec::as_slice);
    assert!(!cases.is_empty());
    for case in cases {
        let x = &case["expr"];
        let e = Expression {
            open: num(&x["open"]),
            size: num(&x["size"]),
            gx: num(&x["gx"]),
            gy: num(&x["gy"]),
            happy: num(&x["happy"]),
            brow_l: num(&x["browL"]),
            brow_r: num(&x["browR"]),
            tilt: num(&x["tilt"]),
            bob: num(&x["bob"]),
        };
        let blink = num(&x["b"]);
        let head = format!("rotate({} 640 400) translate(0 {})", f1(e.tilt), f1(e.bob));
        assert_eq!(head, text(&case["head"]));
        for i in 0..2 {
            let want = &case["eyes"][i];
            let got = eye(i, &e, blink);
            assert_eq!(f1(got.cx), text(&want["cx"]), "eye {i} cx");
            assert_eq!(f1(got.cy), text(&want["cy"]), "eye {i} cy");
            assert_eq!(f1(got.rx), text(&want["rx"]), "eye {i} rx");
            assert_eq!(f1(got.ry), text(&want["ry"]), "eye {i} ry");
            assert_eq!(happy_eye(i, &e).to_svg(), text(&want["happy"]), "happy eye {i}");
            let (path, opacity) = brow(i, &e);
            assert_eq!(path.to_svg(), text(&want["brow"]), "brow {i}");
            assert_eq!(f1(opacity), text(&want["browOpacity"]), "brow {i} opacity");
        }
    }
}
