use cpal::{
    Device, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum CaptureError {
    #[error("Default input device not available")]
    NoDefaultDevice,
    #[error("Input device matching '{0}' was not found")]
    DeviceNotFound(String),
    #[error("CPAL build error: {0}")]
    CpalBuild(#[from] cpal::BuildStreamError),
    #[error("CPAL play error: {0}")]
    CpalPlay(#[from] cpal::PlayStreamError),
    #[error("Unsupported sample format")]
    UnsupportedFormat,
    #[error("The configured target sample rate must be positive")]
    InvalidTargetSampleRate,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Live microphone capture, converted to 16 kHz mono.
///
/// Every sample comes as a pair: `[detect, keep]`. `detect` is the average
/// of all input channels, a steady signal for voice-activity detection;
/// `keep` is the channel picked for recognition (or the same average when
/// none is picked). See [`downmix`].
pub struct MicCapture {
    _stream: Stream,
    buffer: Arc<Mutex<VecDeque<[i16; 2]>>>,
}

impl MicCapture {
    fn find_device(name_hint: &str) -> Option<Device> {
        let host = cpal::default_host();
        let devices = host.input_devices().ok()?;
        let hint = name_hint.to_lowercase();
        devices
            .filter(|d| {
                d.name()
                    .map(|n| n.to_lowercase().contains(&hint))
                    .unwrap_or(false)
            })
            .next()
    }

    fn start_default(
        max_samples: usize,
        target_sample_rate: u32,
        pick: Option<usize>,
    ) -> Result<Self, CaptureError> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or(CaptureError::NoDefaultDevice)?;
        Self::start(device, max_samples, target_sample_rate, pick)
    }

    /// Start the selected input device, or the system default when none is configured.
    ///
    /// `pick` keeps a single input channel instead of averaging them all;
    /// see [`downmix`].
    pub fn start_configured(
        device_hint: Option<&str>,
        max_samples: usize,
        target_sample_rate: u32,
        pick: Option<usize>,
    ) -> Result<Self, CaptureError> {
        match device_hint.filter(|hint| !hint.trim().is_empty()) {
            Some(hint) => Self::find_device(hint)
                .ok_or_else(|| CaptureError::DeviceNotFound(hint.to_string()))
                .and_then(|device| Self::start(device, max_samples, target_sample_rate, pick)),
            None => Self::start_default(max_samples, target_sample_rate, pick),
        }
    }

    /// Start capture and convert the selected device to mono at `target_sample_rate`.
    ///
    /// Whisper and wake-word models consume 16 kHz mono audio. USB microphones often
    /// expose 44.1 or 48 kHz stereo as their default format, so that conversion belongs
    /// at the capture boundary rather than being assumed by downstream modules.
    pub fn start(
        capture_device: Device,
        max_samples: usize,
        target_sample_rate: u32,
        pick: Option<usize>,
    ) -> Result<Self, CaptureError> {
        if target_sample_rate == 0 {
            return Err(CaptureError::InvalidTargetSampleRate);
        }
        let config = capture_device
            .default_input_config()
            .map_err(|_| CaptureError::UnsupportedFormat)?;
        let channels = config.channels() as usize;
        let source_sample_rate: u32 = config.sample_rate().0;
        let max_samples = max_samples.max(target_sample_rate as usize);

        tracing::info!(
            "Mic: {} ({} Hz, {} ch, {} samples / {:.1}s buffer)",
            capture_device.name().unwrap_or_default(),
            source_sample_rate,
            channels,
            max_samples,
            max_samples as f64 / target_sample_rate as f64,
        );
        match pick {
            Some(channel) if channel < channels => {
                tracing::info!("Mic: using input channel {channel} only");
            }
            Some(channel) => tracing::warn!(
                "Mic: channel {channel} does not exist ({channels} channels); averaging them all"
            ),
            None => {}
        }
        if source_sample_rate != target_sample_rate {
            tracing::info!(
                "Resampling microphone input from {} Hz to {} Hz",
                source_sample_rate,
                target_sample_rate
            );
        }

        let buffer: Arc<Mutex<VecDeque<[i16; 2]>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(max_samples)));
        let prod_buffer = buffer.clone();
        // One resampler per signal; fed the same lengths, they stay in step.
        let resampler = Arc::new(Mutex::new([
            LinearResampler::new(source_sample_rate, target_sample_rate),
            LinearResampler::new(source_sample_rate, target_sample_rate),
        ]));

        let sample_format = config.sample_format();
        let stream_config: StreamConfig = config.into();
        let error_callback = |err| tracing::error!("Mic capture error: {err}");
        let stream = match sample_format {
            SampleFormat::I16 => build_stream(
                &capture_device,
                &stream_config,
                channels,
                pick,
                max_samples,
                prod_buffer,
                resampler,
                |sample| sample,
                error_callback,
            )?,
            SampleFormat::U16 => build_stream(
                &capture_device,
                &stream_config,
                channels,
                pick,
                max_samples,
                prod_buffer,
                resampler,
                |sample: u16| (sample as i32 - i16::MAX as i32 - 1) as i16,
                error_callback,
            )?,
            SampleFormat::F32 => build_stream(
                &capture_device,
                &stream_config,
                channels,
                pick,
                max_samples,
                prod_buffer,
                resampler,
                |sample: f32| (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16,
                error_callback,
            )?,
            _ => return Err(CaptureError::UnsupportedFormat),
        };

        stream.play()?;

        Ok(Self {
            _stream: stream,
            buffer,
        })
    }

    /// Read up to `detect.len()` samples into both buffers (same length);
    /// returns how many were read.
    pub fn read_pair(&mut self, detect: &mut [i16], keep: &mut [i16]) -> usize {
        let Ok(mut q) = self.buffer.lock() else {
            return 0;
        };
        let n = q.len().min(detect.len()).min(keep.len());
        for (d, k) in detect.iter_mut().zip(keep.iter_mut()).take(n) {
            let [a, b] = q.pop_front().unwrap_or([0, 0]);
            *d = a;
            *k = b;
        }
        n
    }

    pub fn available(&self) -> usize {
        self.buffer.lock().map(|q| q.len()).unwrap_or(0)
    }
}

/// One mono sample from one multichannel frame: channel `pick` when it
/// exists, otherwise the average of all channels.
///
/// The average is always used to *detect* speech (it is louder and
/// steadier); the picked channel is what gets *recognised*.
///
/// The ReSpeaker XVF3800 sends two different processed signals rather
/// than left/right copies, so averaging them blurs speech. Measured on the
/// Pi (2026-11-14, Whisper small, three phrases played in the room):
/// channel 1, its ASR beam, transcribed «Enciende la luz del salón, por
/// favor» and «…todas las luces de la casa» correctly, while channel 0 and
/// the average garbled them.
pub(crate) fn downmix<T: Copy>(
    frame: &[T],
    pick: Option<usize>,
    convert: impl Fn(T) -> i16,
) -> i16 {
    if let Some(sample) = pick.and_then(|channel| frame.get(channel)) {
        return convert(*sample);
    }
    let sum: i64 = frame.iter().map(|sample| i64::from(convert(*sample))).sum();
    (sum / frame.len().max(1) as i64) as i16
}

fn build_stream<T>(
    device: &Device,
    config: &StreamConfig,
    channels: usize,
    pick: Option<usize>,
    max_samples: usize,
    buffer: Arc<Mutex<VecDeque<[i16; 2]>>>,
    resampler: Arc<Mutex<[LinearResampler; 2]>>,
    convert: impl Fn(T) -> i16 + Send + Sync + 'static,
    error_callback: impl Fn(cpal::StreamError) + Send + 'static,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
{
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut detect = Vec::with_capacity(data.len() / channels.max(1));
            let mut keep = Vec::with_capacity(data.len() / channels.max(1));
            for frame in data.chunks(channels.max(1)) {
                detect.push(downmix(frame, None, &convert));
                keep.push(downmix(frame, pick, &convert));
            }

            let Ok(mut resamplers) = resampler.lock() else {
                tracing::warn!("Microphone resampler lock poisoned; dropping audio callback");
                return;
            };
            let detect = resamplers[0].process(&detect);
            let keep = resamplers[1].process(&keep);
            drop(resamplers);

            let Ok(mut queue) = buffer.lock() else {
                tracing::warn!("Microphone buffer lock poisoned; dropping audio callback");
                return;
            };
            queue.extend(detect.into_iter().zip(keep).map(|(d, k)| [d, k]));
            while queue.len() > max_samples {
                let _discarded = queue.pop_front();
            }
        },
        error_callback,
        None,
    )
}

/// Streaming linear resampler for the capture boundary.
///
/// This intentionally favours predictable, low-overhead speech capture over
/// hi-fi playback quality. It keeps enough state between cpal callbacks to
/// avoid gaps or duplicated samples at callback boundaries.
struct LinearResampler {
    source_sample_rate: u32,
    target_sample_rate: u32,
    next_output_at: f64,
    input_index: u64,
    previous: Option<i16>,
}

impl LinearResampler {
    fn new(source_sample_rate: u32, target_sample_rate: u32) -> Self {
        Self {
            source_sample_rate,
            target_sample_rate,
            next_output_at: 0.0,
            input_index: 0,
            previous: None,
        }
    }

    fn process(&mut self, input: &[i16]) -> Vec<i16> {
        if self.source_sample_rate == self.target_sample_rate {
            self.input_index += input.len() as u64;
            self.previous = input.last().copied().or(self.previous);
            return input.to_vec();
        }

        let step = self.source_sample_rate as f64 / self.target_sample_rate as f64;
        let mut output = Vec::with_capacity(
            input.len() * self.target_sample_rate as usize / self.source_sample_rate as usize + 2,
        );
        for &current in input {
            let current_index = self.input_index as f64;
            if let Some(previous) = self.previous {
                while self.next_output_at <= current_index {
                    let fraction = (self.next_output_at - (current_index - 1.0)).clamp(0.0, 1.0);
                    let sample = previous as f64 + (current as f64 - previous as f64) * fraction;
                    output.push(sample.round() as i16);
                    self.next_output_at += step;
                }
            } else if self.next_output_at == 0.0 {
                output.push(current);
                self.next_output_at += step;
            }
            self.previous = Some(current);
            self.input_index += 1;
        }
        output
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn downmix_keeps_the_picked_channel_or_averages() {
        let frame = [100i16, 300];
        assert_eq!(super::downmix(&frame, Some(1), |s| s), 300);
        assert_eq!(super::downmix(&frame, Some(0), |s| s), 100);
        assert_eq!(super::downmix(&frame, None, |s| s), 200);
        // A channel the device does not have falls back to the average.
        assert_eq!(super::downmix(&frame, Some(5), |s| s), 200);
    }

    use super::LinearResampler;

    #[test]
    fn resamples_one_second_to_target_rate() {
        let input = vec![1_000i16; 44_100];
        let mut resampler = LinearResampler::new(44_100, 16_000);
        let output = resampler.process(&input);

        assert_eq!(output.len(), 16_000);
        assert!(output.iter().all(|sample| *sample == 1_000));
    }

    #[test]
    fn preserves_output_across_callback_boundaries() {
        let input: Vec<i16> = (0..4_410).map(|sample| sample as i16).collect();
        let mut one_chunk = LinearResampler::new(44_100, 16_000);
        let expected = one_chunk.process(&input);

        let mut split_chunks = LinearResampler::new(44_100, 16_000);
        let mut actual = split_chunks.process(&input[..1_234]);
        actual.extend(split_chunks.process(&input[1_234..]));

        assert_eq!(actual, expected);
    }
}

// ── File-based audio source for testing without hardware ────────────────────

/// WAV header parser helpers
fn read_u32_le<R: std::io::Read>(r: &mut R) -> Result<u32, std::io::Error> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u16_le<R: std::io::Read>(r: &mut R) -> Result<u16, std::io::Error> {
    let mut buf = [0u8; 2];
    r.read_exact(&mut buf)?;
    Ok(u16::from_le_bytes(buf))
}

/// Simulates microphone input from a WAV file.
///
/// Pre-loads the file into memory and feeds samples at the configured
/// sample rate. Used in test mode (`BMO_TEST_MODE=1`) when no
/// physical microphone is connected.
pub struct FileSource {
    buffer: Arc<Mutex<VecDeque<i16>>>,
}

impl FileSource {
    /// Load a WAV file (16-bit, mono, any sample rate) as an audio source.
    pub fn from_wav(path: &std::path::Path) -> Result<Self, CaptureError> {
        let mut file = std::fs::File::open(path)?;
        let mut reader = std::io::BufReader::new(&mut file);

        // Simple WAV parser (16-bit PCM only)
        use std::io::Read;
        let mut riff = [0u8; 4];
        reader.read_exact(&mut riff)?;
        if &riff != b"RIFF" {
            return Err(CaptureError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Not a WAV file",
            )));
        }
        let _file_size = read_u32_le(&mut reader)?;
        let mut wave = [0u8; 4];
        reader.read_exact(&mut wave)?;
        if &wave != b"WAVE" {
            return Err(CaptureError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Not a WAV file",
            )));
        }

        let mut sample_rate = 16000u32;
        let mut channels = 1u16;
        let mut bits_per_sample = 16u16;
        let mut samples: Vec<i16> = Vec::new();

        loop {
            let mut chunk_id = [0u8; 4];
            if reader.read_exact(&mut chunk_id).is_err() {
                break; // EOF
            }
            let chunk_size = read_u32_le(&mut reader)?;

            match &chunk_id {
                b"fmt " => {
                    let _format = read_u16_le(&mut reader)?;
                    channels = read_u16_le(&mut reader)?;
                    sample_rate = read_u32_le(&mut reader)?;
                    let _byte_rate = read_u32_le(&mut reader)?;
                    let _block_align = read_u16_le(&mut reader)?;
                    bits_per_sample = read_u16_le(&mut reader)?;
                    // Skip remaining fmt bytes if chunk > 16
                    let consumed = 16u32;
                    if chunk_size > consumed {
                        let mut skip = vec![0u8; (chunk_size - consumed) as usize];
                        reader.read_exact(&mut skip)?;
                    }
                }
                b"data" => {
                    match bits_per_sample {
                        16 => {
                            let mut raw = vec![0u8; chunk_size as usize];
                            reader.read_exact(&mut raw)?;
                            let all: Vec<i16> = raw
                                .chunks_exact(2)
                                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            if channels == 1 {
                                samples = all;
                            } else {
                                samples = all.chunks(channels as usize).map(|c| c[0]).collect();
                            }
                        }
                        8 => {
                            let mut raw = vec![0u8; chunk_size as usize];
                            reader.read_exact(&mut raw)?;
                            samples = raw.iter().map(|&b| (b as i16 - 128) * 256).collect();
                            if channels > 1 {
                                samples = samples.chunks(channels as usize).map(|c| c[0]).collect();
                            }
                        }
                        _ => {
                            // Skip unsupported formats
                            let mut skip = vec![0u8; chunk_size as usize];
                            reader.read_exact(&mut skip)?;
                            tracing::warn!("Unsupported WAV bit depth: {}", bits_per_sample);
                        }
                    }
                }
                _ => {
                    let mut skip = vec![0u8; chunk_size as usize];
                    reader.read_exact(&mut skip)?;
                }
            }
        }

        if samples.is_empty() {
            return Err(CaptureError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "No audio data found in WAV",
            )));
        }

        let buffer: VecDeque<i16> = samples.into();
        tracing::info!(
            "FileSource: {} ({} Hz, {} ch, {} samples, {:.1}s)",
            path.display(),
            sample_rate,
            channels,
            buffer.len(),
            buffer.len() as f64 / sample_rate as f64,
        );

        Ok(Self {
            buffer: Arc::new(Mutex::new(buffer)),
        })
    }

    pub fn read(&mut self, buf: &mut [i16]) -> usize {
        if let Ok(mut q) = self.buffer.lock() {
            let n = q.len().min(buf.len());
            for i in 0..n {
                buf[i] = q.pop_front().unwrap_or(0);
            }
            n
        } else {
            0
        }
    }

    pub fn available(&self) -> usize {
        self.buffer.lock().map(|q| q.len()).unwrap_or(0)
    }
}
