use crate::audio::error::AudioCaptureError;
use rubato::{FftFixedInOut, Resampler as RubatoResampler};

/// Audio resampler wrapping rubato::FftFixedInOut to normalize any stream to 16,000 Hz mono f32.
pub struct Resampler {
    pub inner: Option<FftFixedInOut<f32>>,
    pub rate: u32,
    pub channels: u16,
    pub chunk_size: usize,
    buffer: Vec<f32>,
}

impl std::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resampler")
            .field("rate", &self.rate)
            .field("channels", &self.channels)
            .field("chunk_size", &self.chunk_size)
            .finish()
    }
}

impl Resampler {
    /// Creates a new resampler normalizing from `rate` and `channels` to 16,000 Hz mono.
    pub fn new(rate: u32, channels: u16, chunk_size: usize) -> Result<Self, AudioCaptureError> {
        if rate == 0 || channels == 0 || chunk_size == 0 {
            return Err(AudioCaptureError::UnsupportedFormat(format!(
                "Invalid audio configuration: rate={}, channels={}, chunk_size={}",
                rate, channels, chunk_size
            )));
        }

        let inner = if rate == 16000 {
            None
        } else {
            let resampler = FftFixedInOut::<f32>::new(rate as usize, 16000, chunk_size, 1)
                .map_err(|e| AudioCaptureError::ResampleError(e.to_string()))?;
            Some(resampler)
        };

        Ok(Self {
            inner,
            rate,
            channels,
            chunk_size,
            buffer: Vec::new(),
        })
    }

    /// Downmixes interleaved multi-channel samples to single-channel (mono) f32 PCM.
    pub fn downmix(channels: u16, interleaved: &[f32]) -> Vec<f32> {
        if channels <= 1 {
            interleaved.to_vec()
        } else {
            let ch = channels as usize;
            interleaved
                .chunks_exact(ch)
                .map(|frame| frame.iter().sum::<f32>() / ch as f32)
                .collect()
        }
    }

    /// Ingests interleaved samples, downmixes to mono, and resamples to 16,000 Hz mono f32 PCM.
    pub fn resample(&mut self, input: &[f32]) -> Result<Vec<f32>, AudioCaptureError> {
        let mono = Self::downmix(self.channels, input);

        if self.rate == 16000 {
            return Ok(mono);
        }

        let resampler = self.inner.as_mut().ok_or_else(|| {
            AudioCaptureError::ResampleError("Resampler not initialized".to_string())
        })?;

        self.buffer.extend_from_slice(&mono);
        let needed = resampler.input_frames_next();
        let mut output = Vec::new();

        while self.buffer.len() >= needed {
            let chunk: Vec<f32> = self.buffer.drain(..needed).collect();
            let res = resampler
                .process(&[&chunk], None)
                .map_err(|e| AudioCaptureError::ResampleError(e.to_string()))?;
            if let Some(ch0) = res.into_iter().next() {
                output.extend(ch0);
            }
        }

        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_downmix_stereo_to_mono() {
        let stereo = vec![1.0, 0.0, 0.5, 0.5, -1.0, 1.0];
        let mono = Resampler::downmix(2, &stereo);
        assert_eq!(mono, vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn test_resample_48k_stereo_to_16k_mono() {
        // 480 stereo frames = 960 interleaved samples (10 ms at 48kHz)
        let stereo_samples = vec![0.5f32; 960];
        let mut resampler = Resampler::new(48000, 2, 480).expect("Resampler init should succeed");
        let resampled = resampler
            .resample(&stereo_samples)
            .expect("Resampling should succeed");

        // 480 frames at 48kHz should produce exactly 160 samples at 16kHz
        assert_eq!(resampled.len(), 160);
    }

    #[test]
    fn test_resample_44k1_mono_to_16k_mono() {
        // 441 mono samples (10 ms at 44.1kHz)
        let mono_samples = vec![0.25f32; 441];
        let mut resampler = Resampler::new(44100, 1, 441).expect("Resampler init should succeed");
        let resampled = resampler
            .resample(&mono_samples)
            .expect("Resampling should succeed");

        // 441 frames at 44.1kHz should produce exactly 160 samples at 16kHz
        assert_eq!(resampled.len(), 160);
    }

    #[test]
    fn test_resample_16k_passthrough() {
        let samples = vec![0.1f32, 0.2, 0.3, 0.4];
        let mut resampler = Resampler::new(16000, 1, 160).expect("Resampler init should succeed");
        let resampled = resampler
            .resample(&samples)
            .expect("Passthrough should succeed");
        assert_eq!(resampled, samples);
    }

    #[test]
    fn test_resampler_invalid_config() {
        let err = Resampler::new(0, 1, 160).unwrap_err();
        match err {
            AudioCaptureError::UnsupportedFormat(_) => (),
            other => panic!("Expected UnsupportedFormat, got {:?}", other),
        }
    }
}
