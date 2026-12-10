use crate::audio::error::AudioCaptureError;
use crate::audio::resampler::Resampler;
use ringbuf::HeapProd;
use ringbuf::traits::Producer;
use std::sync::Arc;
use tokio::sync::Notify;

/// Stream parameters reported by a raw audio capture source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioStreamInfo {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Represents an audio frame with raw or processed samples.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioFrame {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub channels: u16,
}

/// Trait abstracting an audio capture source pushing samples into a lock-free ring buffer.
pub trait AudioSource: Send + 'static {
    fn start(&mut self, tx: HeapProd<f32>) -> Result<(), AudioCaptureError>;
    fn stop(&mut self) -> Result<(), AudioCaptureError>;
}

/// Mock audio source for deterministic unit and integration testing without hardware.
pub struct MockAudioSource {
    pub rate: u32,
    pub channels: u16,
    pub chunks: Vec<Vec<f32>>,
    pub is_running: bool,
    pub dropped_frames: usize,
}

impl MockAudioSource {
    pub fn new(rate: u32, channels: u16, chunks: Vec<Vec<f32>>) -> Self {
        Self {
            rate,
            channels,
            chunks,
            is_running: false,
            dropped_frames: 0,
        }
    }

    /// Feeds all synthetic chunks through resampling and pushes into the producer.
    pub fn process_chunks(&mut self, tx: &mut HeapProd<f32>) -> Result<usize, AudioCaptureError> {
        if self.rate == 0 || self.channels == 0 {
            return Err(AudioCaptureError::UnsupportedFormat(format!(
                "Invalid sample rate {} or channels {}",
                self.rate, self.channels
            )));
        }

        let chunk_size = self
            .chunks
            .first()
            .map(|c| c.len() / self.channels as usize)
            .unwrap_or(480);

        let mut resampler = Resampler::new(self.rate, self.channels, chunk_size)?;
        let mut total_pushed = 0;

        for chunk in &self.chunks {
            let resampled = resampler.resample(chunk)?;
            let pushed = tx.push_slice(&resampled);
            total_pushed += pushed;
            if pushed < resampled.len() {
                self.dropped_frames += resampled.len() - pushed;
            }
        }

        Ok(total_pushed)
    }
}

impl AudioSource for MockAudioSource {
    fn start(&mut self, mut tx: HeapProd<f32>) -> Result<(), AudioCaptureError> {
        self.is_running = true;
        self.process_chunks(&mut tx)?;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioCaptureError> {
        self.is_running = false;
        Ok(())
    }
}

/// Audio capture source using CPAL for PipeWire / ALSA default audio devices.
pub struct CpalAudioSource {
    pub device: Option<String>,
    stream: Option<cpal::Stream>,
    pub is_running: bool,
}

impl CpalAudioSource {
    pub fn new(device: Option<String>) -> Self {
        Self {
            device,
            stream: None,
            is_running: false,
        }
    }

    /// Starts lock-free, allocation-free raw audio capture into `tx`, signaling `notify`
    /// whenever new interleaved PCM samples are pushed.
    ///
    /// Resampling and downmixing MUST happen on a consumer worker outside the real-time
    /// CPAL callback thread to avoid PipeWire xruns.
    pub fn start_raw(
        &mut self,
        mut tx: HeapProd<f32>,
        notify: Arc<Notify>,
    ) -> Result<AudioStreamInfo, AudioCaptureError> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let host = cpal::default_host();
        let device = if let Some(ref name) = self.device {
            host.input_devices()
                .map_err(|e| AudioCaptureError::DeviceUnavailable(e.to_string()))?
                .find(|d| d.name().map(|n| n == *name).unwrap_or(false))
                .ok_or_else(|| {
                    AudioCaptureError::DeviceUnavailable(format!("Device '{}' not found", name))
                })?
        } else {
            host.default_input_device().ok_or_else(|| {
                AudioCaptureError::DeviceUnavailable("No default input device found".to_string())
            })?
        };

        let default_config = device
            .default_input_config()
            .map_err(|e| AudioCaptureError::UnsupportedFormat(e.to_string()))?;

        let sample_rate = default_config.sample_rate().0;
        let channels = default_config.channels();

        if channels == 0 || sample_rate == 0 {
            return Err(AudioCaptureError::UnsupportedFormat(format!(
                "Invalid channels ({}) or sample rate ({})",
                channels, sample_rate
            )));
        }

        let err_fn = |err| {
            tracing::error!("CPAL audio input stream error: {}", err);
        };

        let stream_config: cpal::StreamConfig = default_config.into();

        // Real-time callback: wait-free ring buffer push + atomic Notify wakeup, ZERO heap allocations.
        let stream = device
            .build_input_stream(
                &stream_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let _ = tx.push_slice(data);
                    notify.notify_one();
                },
                err_fn,
                None,
            )
            .map_err(|e| AudioCaptureError::UnsupportedFormat(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioCaptureError::DeviceUnavailable(e.to_string()))?;

        self.stream = Some(stream);
        self.is_running = true;
        Ok(AudioStreamInfo {
            sample_rate,
            channels,
        })
    }
}

/// Recommended 10 ms input chunk size for `Resampler::new`.
pub fn recommended_chunk_size(sample_rate: u32) -> usize {
    match sample_rate {
        48_000 => 480,
        44_100 => 441,
        _ => (sample_rate / 100).max(1) as usize,
    }
}

// Safety: cpal::Stream contains a raw pointer marker preventing automatic Send across all platforms (e.g. wasm).
// On desktop Linux with ALSA/PipeWire, CpalAudioSource is safe to send between threads.
unsafe impl Send for CpalAudioSource {}

impl AudioSource for CpalAudioSource {
    fn start(&mut self, mut tx: HeapProd<f32>) -> Result<(), AudioCaptureError> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let host = cpal::default_host();
        let device = if let Some(ref name) = self.device {
            host.input_devices()
                .map_err(|e| AudioCaptureError::DeviceUnavailable(e.to_string()))?
                .find(|d| d.name().map(|n| n == *name).unwrap_or(false))
                .ok_or_else(|| {
                    AudioCaptureError::DeviceUnavailable(format!("Device '{}' not found", name))
                })?
        } else {
            host.default_input_device().ok_or_else(|| {
                AudioCaptureError::DeviceUnavailable("No default input device found".to_string())
            })?
        };

        let default_config = device
            .default_input_config()
            .map_err(|e| AudioCaptureError::UnsupportedFormat(e.to_string()))?;

        let sample_rate = default_config.sample_rate().0;
        let channels = default_config.channels();

        if channels == 0 || sample_rate == 0 {
            return Err(AudioCaptureError::UnsupportedFormat(format!(
                "Invalid channels ({}) or sample rate ({})",
                channels, sample_rate
            )));
        }

        let chunk_size = match sample_rate {
            48000 => 480,
            44100 => 441,
            _ => (sample_rate / 100).max(1) as usize,
        };

        let mut resampler = Resampler::new(sample_rate, channels, chunk_size)?;
        let err_fn = |err| {
            tracing::error!("CPAL audio input stream error: {}", err);
        };

        let stream_config: cpal::StreamConfig = default_config.into();

        let stream = device
            .build_input_stream(
                &stream_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    if let Ok(resampled) = resampler.resample(data) {
                        let _ = tx.push_slice(&resampled);
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| AudioCaptureError::UnsupportedFormat(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioCaptureError::DeviceUnavailable(e.to_string()))?;

        self.stream = Some(stream);
        self.is_running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioCaptureError> {
        self.stream = None;
        self.is_running = false;
        Ok(())
    }
}
