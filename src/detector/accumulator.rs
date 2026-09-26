/// Fixed sample rate for audio processing (16 kHz).
pub const SAMPLE_RATE: usize = 16_000;

/// Default maximum speech buffer capacity (30 seconds @ 16 kHz = 480,000 samples).
pub const DEFAULT_MAX_SPEECH_SAMPLES: usize = 30 * SAMPLE_RATE;

/// Buffer accumulating voice activity audio frames with an upper ceiling to prevent unbounded memory growth.
#[derive(Debug, Clone)]
pub struct SpeechAccumulator {
    samples: Vec<f32>,
    pub max_samples: usize,
}

impl SpeechAccumulator {
    /// Creates a new speech accumulator with the given maximum sample capacity.
    pub fn new(max_samples: usize) -> Self {
        Self {
            samples: Vec::with_capacity(max_samples.min(16_000)),
            max_samples,
        }
    }

    /// Appends incoming audio samples, truncating at `max_samples` if capacity is reached.
    pub fn push_samples(&mut self, chunk: &[f32]) {
        if self.samples.len() >= self.max_samples {
            return;
        }

        let remaining = self.max_samples - self.samples.len();
        let to_take = chunk.len().min(remaining);
        self.samples.extend_from_slice(&chunk[..to_take]);
    }

    /// Flushes and returns all accumulated samples, resetting the internal buffer.
    pub fn flush(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.samples)
    }

    /// Returns the number of accumulated samples.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Returns whether the buffer contains no samples.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Returns whether the buffer has reached maximum capacity.
    pub fn is_full(&self) -> bool {
        self.samples.len() >= self.max_samples
    }

    /// Clears all accumulated samples without returning them.
    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

impl Default for SpeechAccumulator {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SPEECH_SAMPLES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_speech_accumulator_push_and_flush() {
        let mut acc = SpeechAccumulator::new(10_000);
        assert_eq!(acc.len(), 0);
        assert!(acc.is_empty());

        let chunk = vec![0.5f32; 1024];
        acc.push_samples(&chunk);
        assert_eq!(acc.len(), 1024);
        assert!(!acc.is_empty());

        let flushed = acc.flush();
        assert_eq!(flushed.len(), 1024);
        assert_eq!(flushed, chunk);
        assert_eq!(acc.len(), 0);
        assert!(acc.is_empty());
    }

    #[test]
    fn test_speech_accumulator_enforces_30s_cap() {
        let mut acc = SpeechAccumulator::new(DEFAULT_MAX_SPEECH_SAMPLES);
        assert_eq!(acc.max_samples, 480_000);

        let large_chunk = vec![0.1f32; 500_000];
        acc.push_samples(&large_chunk);

        assert_eq!(acc.len(), 480_000);
        assert!(acc.is_full());
    }

    #[test]
    fn test_speech_accumulator_clear() {
        let mut acc = SpeechAccumulator::new(10_000);
        acc.push_samples(&[0.1, 0.2, 0.3]);
        acc.clear();
        assert_eq!(acc.len(), 0);
        assert!(acc.is_empty());
    }
}
