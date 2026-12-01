//! Run the motion detector over recorded video, to tune it on real footage.
//!
//! ```sh
//! ffmpeg -loglevel error -i clip.ts -vf fps=5,scale=640:360 -f rawvideo -pix_fmt rgb24 - \
//!   | cargo run --example motion_scan -- 640 360 5
//! ```
//!
//! Reads packed RGB frames of the given size and rate from stdin and prints
//! when each motion event starts and ends, in seconds from the first frame.

use std::{io::Read, time::Duration};

#[path = "../src/cat_id"]
mod cat_id {
    #[allow(dead_code)]
    #[path = "crop.rs"]
    pub mod crop;
}
#[allow(dead_code)]
#[path = "../src/vision/motion.rs"]
mod motion;

use motion::{MotionDetector, MotionStep};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(args.len() == 3, "usage: motion_scan <width> <height> <fps>  (RGB frames on stdin)");
    let (width, height, fps): (u32, u32, f64) = (args[0].parse()?, args[1].parse()?, args[2].parse()?);
    anyhow::ensure!(width > 0 && height > 0 && fps > 0.0, "width, height and fps must be positive");
    let mut frame = vec![0u8; width as usize * height as usize * 3];
    let mut detector = MotionDetector::new();
    let mut stdin = std::io::stdin().lock();
    let (mut index, mut candidates) = (0u64, 0u64);
    while stdin.read_exact(&mut frame).is_ok() {
        let at = Duration::from_secs_f64(index as f64 / fps);
        match detector.observe(&frame, (width, height), at, (0.0, 1.0)) {
            MotionStep::Candidate { bbox, best } => {
                candidates += 1;
                if best {
                    println!("{:8.1}s candidate {bbox:?}", at.as_secs_f64());
                }
            }
            MotionStep::Started { began } => {
                println!("{:8.1}s STARTED (began {:.1}s earlier)", at.as_secs_f64(), began.as_secs_f64())
            }
            MotionStep::Ended { quiet_for } => {
                println!("{:8.1}s ENDED (last motion {:.1}s earlier)", at.as_secs_f64(), quiet_for.as_secs_f64())
            }
            MotionStep::Moving | MotionStep::Nothing => {}
        }
        index += 1;
    }
    println!("{index} frames, {candidates} candidate frames");
    Ok(())
}
