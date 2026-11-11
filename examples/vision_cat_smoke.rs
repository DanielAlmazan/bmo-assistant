#[cfg(feature = "hailo-vision")]
#[path = "../src/vision/hailo.rs"]
mod hailo;

#[cfg(feature = "hailo-vision")]
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let hef = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing HEF path"))?;
    let rgb = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing 640x640 RGB frame path"))?;
    anyhow::ensure!(args.next().is_none(), "unexpected extra arguments");

    let frame = std::fs::read(rgb)?;
    let mut detector = hailo::HailoYoloDetector::new(hef)?;
    let detections: Vec<_> = detector
        .detect(&frame)?
        .into_iter()
        .filter(|detection| detection.class_id == hailo::CAT_CLASS_ID)
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "class": "cat",
            "count": detections.len(),
            "detections": detections.iter().map(|d| serde_json::json!({
                "confidence": d.confidence,
                "bounding_box": {
                    "x_min": d.x_min,
                    "y_min": d.y_min,
                    "x_max": d.x_max,
                    "y_max": d.y_max,
                }
            })).collect::<Vec<_>>()
        }))?
    );
    Ok(())
}

#[cfg(not(feature = "hailo-vision"))]
fn main() {
    eprintln!("rebuild with --features hailo-vision");
    std::process::exit(2);
}
