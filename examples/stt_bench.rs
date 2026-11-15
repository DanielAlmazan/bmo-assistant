//! Whisper latency bench for short voice commands on the Pi.
//!
//! ```sh
//! cargo build --release --example stt_bench --features whisper
//! stt_bench models/ggml-small.bin command.wav        # every setting
//! stt_bench models/ggml-small.bin command.wav fast   # only what BMO uses
//! ```
//!
//! The WAV must be 16 kHz mono 16-bit. For each setting it prints the
//! transcription and how long it took, so the encoder-context trick
//! (`audio_ctx` sized to the clip instead of Whisper's fixed 30 s window)
//! and state reuse can be compared on real hardware.

#[cfg(feature = "whisper")]
fn main() -> anyhow::Result<()> {
    use std::time::Instant;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    let mut args = std::env::args().skip(1);
    let (Some(model), Some(wav)) = (args.next(), args.next()) else {
        anyhow::bail!("usage: stt_bench <model.bin> <audio.wav> [fast]");
    };
    let fast = args.next().is_some_and(|a| a == "fast");
    let mut reader = hound::WavReader::open(&wav)?;
    let spec = reader.spec();
    anyhow::ensure!(
        spec.sample_rate == 16_000 && spec.channels == 1,
        "need 16 kHz mono"
    );
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|s| f32::from(s) / f32::from(i16::MAX)))
        .collect::<Result<_, _>>()?;
    let seconds = samples.len() as f32 / 16_000.0;
    println!("audio: {seconds:.2} s");

    let started = Instant::now();
    let ctx = WhisperContext::new_with_params(&model, WhisperContextParameters::default())
        .map_err(|e| anyhow::anyhow!("load: {e}"))?;
    println!("load: {} ms", started.elapsed().as_millis());

    // Whisper's encoder sees 50 frames per second of audio.
    let fitted = ((seconds * 50.0).ceil() as i32 + 64).min(1500);
    let mut reused = ctx
        .create_state()
        .map_err(|e| anyhow::anyhow!("state: {e}"))?;
    for (label, audio_ctx, threads, reuse) in [
        ("default (30 s window), new state", 0, 4, false),
        ("default, reused state", 0, 4, true),
        ("audio_ctx fitted, reused state", fitted, 4, true),
        ("audio_ctx fitted, 3 threads", fitted, 3, true),
        ("audio_ctx fitted, again", fitted, 4, true),
    ] {
        if fast && audio_ctx == 0 {
            continue;
        }
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("es"));
        params.set_translate(false);
        params.set_n_threads(threads);
        params.set_no_context(true);
        params.set_single_segment(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        if audio_ctx > 0 {
            params.set_audio_ctx(audio_ctx);
        }
        let started = Instant::now();
        let mut fresh;
        let state = if reuse {
            &mut reused
        } else {
            fresh = ctx
                .create_state()
                .map_err(|e| anyhow::anyhow!("state: {e}"))?;
            &mut fresh
        };
        state
            .full(params, &samples)
            .map_err(|e| anyhow::anyhow!("full: {e}"))?;
        let mut text = String::new();
        for i in 0..state.full_n_segments() {
            if let Some(segment) = state.get_segment(i)
                && let Ok(t) = segment.to_str_lossy()
            {
                text.push_str(&t);
            }
        }
        println!(
            "{label:<36} ctx={audio_ctx:<4} {:>6} ms  {:?}",
            started.elapsed().as_millis(),
            text.trim()
        );
    }
    Ok(())
}

#[cfg(not(feature = "whisper"))]
fn main() {
    eprintln!("build with --features whisper");
}
