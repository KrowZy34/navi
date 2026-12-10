use crate::synthesis::error::SynthesisError;
use crate::synthesis::traits::{AudioBuffer, VoiceConverter};
use std::sync::Mutex;
use std::time::Duration;

/// Pass-through zero-VRAM voice converter returning base Piper TTS audio unmodified.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopVoiceConverter;

impl NoopVoiceConverter {
    pub fn new() -> Self {
        Self
    }
}

impl VoiceConverter for NoopVoiceConverter {
    async fn convert(&self, input: &AudioBuffer) -> Result<AudioBuffer, SynthesisError> {
        Ok(input.clone())
    }
}

pub struct RvcConverter {
    pub endpoint: String,
    pub timeout: Duration,
    client: reqwest::Client,
}

impl RvcConverter {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            timeout: Duration::from_millis(250),
            client: reqwest::Client::builder()
                .timeout(Duration::from_millis(250))
                .build()
                .unwrap_or_default(),
        }
    }
}

impl VoiceConverter for RvcConverter {
    async fn convert(&self, input: &AudioBuffer) -> Result<AudioBuffer, SynthesisError> {
        let mut pcm16 = Vec::with_capacity(input.samples.len() * 2);
        for &s in &input.samples {
            let clamped = s.clamp(-1.0, 1.0);
            let s16 = (clamped * 32767.0) as i16;
            pcm16.extend_from_slice(&s16.to_le_bytes());
        }

        let resp = self
            .client
            .post(&self.endpoint)
            .header("Content-Type", "application/octet-stream")
            .body(pcm16)
            .send()
            .await
            .map_err(|e| SynthesisError::ConversionFailed(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(SynthesisError::ConversionFailed(format!(
                "HTTP {}",
                resp.status()
            )));
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| SynthesisError::ConversionFailed(e.to_string()))?;

        let mut samples = Vec::with_capacity(bytes.len() / 2);
        let (chunks, _) = bytes.as_chunks::<2>();
        for chunk in chunks {
            let s16 = i16::from_le_bytes(*chunk);
            samples.push(s16 as f32 / 32768.0);
        }

        Ok(AudioBuffer::new(samples, input.sample_rate, input.channels))
    }
}

pub struct MockVoiceConverter {
    pub pitch_factor: f32,
    canned_responses: Mutex<Vec<Result<AudioBuffer, SynthesisError>>>,
}

impl Default for MockVoiceConverter {
    fn default() -> Self {
        Self::new()
    }
}

impl MockVoiceConverter {
    pub fn new() -> Self {
        Self {
            pitch_factor: 1.15,
            canned_responses: Mutex::new(Vec::new()),
        }
    }

    pub fn with_canned(responses: Vec<Result<AudioBuffer, SynthesisError>>) -> Self {
        Self {
            pitch_factor: 1.15,
            canned_responses: Mutex::new(responses),
        }
    }
}

impl VoiceConverter for MockVoiceConverter {
    async fn convert(&self, input: &AudioBuffer) -> Result<AudioBuffer, SynthesisError> {
        let mut queue = self.canned_responses.lock().unwrap();
        if !queue.is_empty() {
            return queue.remove(0);
        }

        // Simulate voice timbre shift by applying harmonic coloring
        let mut converted_samples = Vec::with_capacity(input.samples.len());
        for (i, &s) in input.samples.iter().enumerate() {
            let harmonic = ((i as f32 * 0.05).sin()) * 0.08;
            let sample = (s * self.pitch_factor + harmonic).clamp(-1.0, 1.0);
            converted_samples.push(sample);
        }

        Ok(AudioBuffer::new(
            converted_samples,
            input.sample_rate,
            input.channels,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_mock_rvc_conversion_success() {
        let rvc = MockVoiceConverter::new();
        let input = AudioBuffer::new(vec![0.5f32; 1000], 22050, 1);
        let converted = rvc.convert(&input).await.unwrap();

        assert_eq!(converted.samples.len(), 1000);
        assert_eq!(converted.sample_rate, 22050);
        assert_ne!(converted.samples[0], input.samples[0]); // Timbre modified
    }

    #[tokio::test]
    async fn test_mock_rvc_conversion_error() {
        let rvc = MockVoiceConverter::with_canned(vec![Err(SynthesisError::ConversionFailed(
            "GPU out of VRAM".to_string(),
        ))]);
        let input = AudioBuffer::new(vec![0.2f32; 500], 22050, 1);
        let err = rvc.convert(&input).await.unwrap_err();
        assert_eq!(
            err,
            SynthesisError::ConversionFailed("GPU out of VRAM".to_string())
        );
    }
}
