//! Run the cat detector over many 640×640 RGB frames and print the best cat
//! confidence of each, one line per frame (`<file> <confidence|->`). Loads
//! the HEF once. Used to compare detector inputs on recorded footage:
//!
//! `cargo run --example vision_replay --features hailo-vision -- <hef> <frame.rgb>...`

#[cfg(feature = "hailo-vision")]
#[path = "../src/vision/hailo.rs"]
mod hailo;

#[cfg(feature = "hailo-vision")]
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let hef = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing HEF path"))?;
    let mut detector = hailo::HailoYoloDetector::new(hef)?;
    for path in args {
        let frame = std::fs::read(&path)?;
        let best = detector
            .detect(&frame)?
            .into_iter()
            .filter(|detection| detection.class_id == hailo::CAT_CLASS_ID)
            .map(|detection| detection.confidence)
            .fold(None, |best: Option<f32>, c| Some(best.map_or(c, |b| b.max(c))));
        match best {
            Some(confidence) => println!("{} {confidence:.3}", path.to_string_lossy()),
            None => println!("{} -", path.to_string_lossy()),
        }
    }
    Ok(())
}

#[cfg(not(feature = "hailo-vision"))]
fn main() {
    eprintln!("rebuild with --features hailo-vision");
    std::process::exit(2);
}
