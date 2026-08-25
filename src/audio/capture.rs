use cpal::{
    Device, Stream, StreamConfig,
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
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct MicCapture {
    _stream: Stream,
    buffer: Arc<Mutex<VecDeque<i16>>>,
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

    fn start_default(max_samples: usize) -> Result<Self, CaptureError> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or(CaptureError::NoDefaultDevice)?;
        Self::start(device, max_samples)
    }

    /// Start the selected input device, or the system default when none is configured.
    pub fn start_configured(
        device_hint: Option<&str>,
        max_samples: usize,
    ) -> Result<Self, CaptureError> {
        match device_hint.filter(|hint| !hint.trim().is_empty()) {
            Some(hint) => Self::find_device(hint)
                .ok_or_else(|| CaptureError::DeviceNotFound(hint.to_string()))
                .and_then(|device| Self::start(device, max_samples)),
            None => Self::start_default(max_samples),
        }
    }

    pub fn start(capture_device: Device, max_samples: usize) -> Result<Self, CaptureError> {
        let config = capture_device
            .default_input_config()
            .map_err(|_| CaptureError::UnsupportedFormat)?;
        let channels = config.channels() as usize;
        let sample_rate: u32 = config.sample_rate().0;
        let max_samples = max_samples.max(sample_rate as usize);

        tracing::info!(
            "Mic: {} ({} Hz, {} ch, {} samples / {:.1}s buffer)",
            capture_device.name().unwrap_or_default(),
            sample_rate,
            channels,
            max_samples,
            max_samples as f64 / sample_rate as f64,
        );

        let buffer: Arc<Mutex<VecDeque<i16>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(max_samples)));
        let prod_buffer = buffer.clone();

        let stream_config: StreamConfig = config.into();
        let stream = capture_device.build_input_stream(
            &stream_config,
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                if let Ok(mut buf) = prod_buffer.lock() {
                    if channels == 1 {
                        // Mono input: push all samples directly
                        buf.extend(data.iter().copied());
                    } else {
                        // Multi-channel: downmix to mono (take first channel)
                        for chunk in data.chunks(channels) {
                            buf.push_back(chunk.first().copied().unwrap_or(0));
                        }
                    }
                    // Enforce max buffer size: drop oldest samples
                    while buf.len() > max_samples {
                        buf.pop_front();
                    }
                }
            },
            |err| {
                tracing::error!("Mic capture error: {err}");
            },
            None,
        )?;

        stream.play()?;

        Ok(Self {
            _stream: stream,
            buffer,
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
