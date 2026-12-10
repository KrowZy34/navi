use crate::playback::{AudioSink, PlaybackError, PlaybackStatus};
use crate::synthesis::traits::AudioBuffer;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rubato::{FftFixedInOut, Resampler as RubatoResampler};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio_util::sync::CancellationToken;

pub struct CpalAudioSink {
    pub device_name: Option<String>,
}

impl Default for CpalAudioSink {
    fn default() -> Self {
        Self::new()
    }
}

impl CpalAudioSink {
    pub fn new() -> Self {
        Self { device_name: None }
    }

    pub fn with_device(name: impl Into<String>) -> Self {
        Self {
            device_name: Some(name.into()),
        }
    }
}

/// Resamples mono `f32` audio from `src_rate` to `dst_rate` using FFT resampling (`rubato`)
/// with linear interpolation fallback for very short clips.
pub fn resample_audio(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if src_rate == dst_rate || samples.is_empty() || src_rate == 0 || dst_rate == 0 {
        return samples.to_vec();
    }

    let chunk_size = ((src_rate as usize) / 50).max(256);
    if samples.len() >= chunk_size
        && let Ok(mut fft) =
            FftFixedInOut::<f32>::new(src_rate as usize, dst_rate as usize, chunk_size, 1)
    {
        let needed = fft.input_frames_next();
        let expected_len =
            ((samples.len() as f64) * (dst_rate as f64) / (src_rate as f64)).round() as usize;
        let mut out = Vec::with_capacity(expected_len + needed);
        let mut pos = 0;

        while pos < samples.len() {
            let end = (pos + needed).min(samples.len());
            let mut block = Vec::with_capacity(needed);
            block.extend_from_slice(&samples[pos..end]);
            if block.len() < needed {
                block.resize(needed, 0.0);
            }
            match fft.process(&[&block], None) {
                Ok(mut res) => {
                    if let Some(ch0) = res.pop() {
                        out.extend(ch0);
                    }
                }
                Err(_) => return resample_linear(samples, src_rate, dst_rate),
            }
            pos += needed;
        }
        out.truncate(expected_len);
        return out;
    }

    resample_linear(samples, src_rate, dst_rate)
}

fn resample_linear(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    let ratio = src_rate as f64 / dst_rate as f64;
    let dst_len = (samples.len() as f64 / ratio).round() as usize;
    let mut out = Vec::with_capacity(dst_len);
    for i in 0..dst_len {
        let src_idx = i as f64 * ratio;
        let idx0 = src_idx.floor() as usize;
        let frac = (src_idx - idx0 as f64) as f32;
        let s0 = samples[idx0.min(samples.len() - 1)];
        let s1 = samples[(idx0 + 1).min(samples.len() - 1)];
        out.push(s0 + frac * (s1 - s0));
    }
    out
}

impl AudioSink for CpalAudioSink {
    async fn play(
        &self,
        audio: AudioBuffer,
        cancel: CancellationToken,
    ) -> Result<PlaybackStatus, PlaybackError> {
        if audio.is_empty() {
            return Ok(PlaybackStatus::Completed);
        }

        let host = cpal::default_host();
        let device = if let Some(ref name) = self.device_name {
            host.output_devices()
                .map_err(|e| PlaybackError::DeviceUnavailable(e.to_string()))?
                .find(|d| d.name().map(|n| n == *name).unwrap_or(false))
                .ok_or_else(|| {
                    PlaybackError::DeviceUnavailable(format!("Device '{}' not found", name))
                })?
        } else {
            host.default_output_device().ok_or_else(|| {
                PlaybackError::DeviceUnavailable("No default output device found".to_string())
            })?
        };

        let default_config = device
            .default_output_config()
            .map_err(|e| PlaybackError::DeviceUnavailable(e.to_string()))?;

        let channels = default_config.channels() as usize;
        let target_rate = default_config.sample_rate().0;
        let stream_config: cpal::StreamConfig = default_config.into();

        let playback_samples = if audio.sample_rate != 0 && audio.sample_rate != target_rate {
            resample_audio(&audio.samples, audio.sample_rate, target_rate)
        } else {
            audio.samples
        };

        let (tx, rx) = tokio::sync::oneshot::channel();
        let cancel_thread = cancel.clone();

        std::thread::spawn(move || {
            let samples = Arc::new(playback_samples);
            let sample_idx = Arc::new(AtomicUsize::new(0));
            let finished = Arc::new(AtomicBool::new(false));

            let samples_cb = Arc::clone(&samples);
            let idx_cb = Arc::clone(&sample_idx);
            let finished_cb = Arc::clone(&finished);

            let err_fn = |err| {
                tracing::error!("CPAL audio output stream error: {}", err);
            };

            let stream = match device.build_output_stream(
                &stream_config,
                move |output: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    for frame in output.chunks_mut(channels) {
                        let current_idx = idx_cb.fetch_add(1, Ordering::SeqCst);
                        let sample = if current_idx < samples_cb.len() {
                            samples_cb[current_idx]
                        } else {
                            finished_cb.store(true, Ordering::SeqCst);
                            0.0
                        };
                        for out in frame.iter_mut() {
                            *out = sample;
                        }
                    }
                },
                err_fn,
                None,
            ) {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(Err(PlaybackError::StreamError(e.to_string())));
                    return;
                }
            };

            if let Err(e) = stream.play() {
                let _ = tx.send(Err(PlaybackError::PlaybackFailed(e.to_string())));
                return;
            }

            let total_samples = samples.len();
            loop {
                if cancel_thread.is_cancelled() {
                    drop(stream);
                    let _ = tx.send(Ok(PlaybackStatus::Cancelled));
                    return;
                }
                if finished.load(Ordering::SeqCst)
                    || sample_idx.load(Ordering::SeqCst) >= total_samples
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }

            // Graceful hardware DAC buffer drain (~40ms) so final syllables are not clipped,
            // while remaining immediately cancellable on barge-in.
            for _ in 0..20 {
                if cancel_thread.is_cancelled() {
                    drop(stream);
                    let _ = tx.send(Ok(PlaybackStatus::Cancelled));
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }

            drop(stream);
            let _ = tx.send(Ok(PlaybackStatus::Completed));
        });

        tokio::select! {
            _ = cancel.cancelled() => Ok(PlaybackStatus::Cancelled),
            res = rx => res.unwrap_or(Ok(PlaybackStatus::Cancelled)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::MockAudioSink;
    use std::time::Instant;

    #[tokio::test]
    async fn test_mock_audio_sink_play_to_completion() {
        let sink = MockAudioSink::new();
        let audio = AudioBuffer::new(vec![0.5f32; 1000], 22050, 1);
        let cancel = CancellationToken::new();

        let status = sink.play(audio, cancel).await.unwrap();
        assert_eq!(status, PlaybackStatus::Completed);
        assert_eq!(sink.completed_count(), 1);
        assert_eq!(sink.cancelled_count(), 0);
        assert_eq!(sink.played_buffers().len(), 1);
    }

    #[tokio::test]
    async fn test_mock_audio_sink_instant_cancellation() {
        let sink = MockAudioSink::new();
        let audio = AudioBuffer::new(vec![0.5f32; 1000], 22050, 1);
        let cancel = CancellationToken::new();

        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            cancel_trigger.cancel();
        });

        let start = Instant::now();
        let status = sink.play(audio, cancel).await.unwrap();
        let elapsed = start.elapsed();

        assert_eq!(status, PlaybackStatus::Cancelled);
        assert_eq!(sink.cancelled_count(), 1);
        assert!(
            elapsed < std::time::Duration::from_millis(30),
            "Cancellation took too long: {:?}",
            elapsed
        );
    }

    #[tokio::test]
    async fn test_mock_audio_sink_empty_audio_completes_immediately() {
        let sink = MockAudioSink::new();
        let empty_audio = AudioBuffer::new(Vec::new(), 22050, 1);
        let cancel = CancellationToken::new();

        let status = sink.play(empty_audio, cancel).await.unwrap();
        assert_eq!(status, PlaybackStatus::Completed);
        assert_eq!(sink.played_buffers().len(), 0);
    }

    #[tokio::test]
    async fn test_mock_audio_sink_device_unavailable_error() {
        let sink = MockAudioSink::new();
        sink.set_fail_next(PlaybackError::DeviceUnavailable(
            "ALSA audio output missing".to_string(),
        ));
        let audio = AudioBuffer::new(vec![0.1f32; 500], 22050, 1);
        let cancel = CancellationToken::new();

        let err = sink.play(audio, cancel).await.unwrap_err();
        assert_eq!(
            err,
            PlaybackError::DeviceUnavailable("ALSA audio output missing".to_string())
        );
    }
}
