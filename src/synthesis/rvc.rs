use crate::synthesis::error::SynthesisError;
use crate::synthesis::traits::{AudioBuffer, VoiceConverter};
use std::sync::Mutex;
use std::time::Duration;

pub const DEFAULT_RVC_TIMEOUT: Duration = Duration::from_millis(1500);
pub const MAX_RVC_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// Validates an optional `[tts].rvc_endpoint` URL (`http://` or `https://` with non-empty host).
pub fn validate_rvc_endpoint(raw: &str) -> Result<String, SynthesisError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SynthesisError::ConversionFailed(
            "RVC endpoint URL must not be empty".to_string(),
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_ascii_whitespace())
    {
        return Err(SynthesisError::ConversionFailed(
            "RVC endpoint URL must not contain whitespace or control characters".to_string(),
        ));
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or_else(|| {
            SynthesisError::ConversionFailed(
                "RVC endpoint URL must start with http:// or https://".to_string(),
            )
        })?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.starts_with(':') || host.contains('@') {
        return Err(SynthesisError::ConversionFailed(
            "RVC endpoint URL must specify a valid host".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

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

fn build_rvc_http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

impl RvcConverter {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into().trim().to_string(),
            timeout: DEFAULT_RVC_TIMEOUT,
            client: build_rvc_http_client(DEFAULT_RVC_TIMEOUT),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        let safe_timeout = timeout.max(Duration::from_millis(50));
        self.timeout = safe_timeout;
        self.client = build_rvc_http_client(safe_timeout);
        self
    }
}

impl VoiceConverter for RvcConverter {
    async fn convert(&self, input: &AudioBuffer) -> Result<AudioBuffer, SynthesisError> {
        let endpoint = validate_rvc_endpoint(&self.endpoint)?;
        if input.samples.is_empty() {
            return Err(SynthesisError::ConversionFailed(
                "Cannot convert empty audio buffer".to_string(),
            ));
        }

        let mut pcm16 = Vec::with_capacity(input.samples.len() * 2);
        for &s in &input.samples {
            let clamped = s.clamp(-1.0, 1.0);
            let s16 = (clamped * 32767.0) as i16;
            pcm16.extend_from_slice(&s16.to_le_bytes());
        }

        let resp = self
            .client
            .post(&endpoint)
            .header("Content-Type", "application/octet-stream")
            .header("X-Audio-Sample-Rate", input.sample_rate.to_string())
            .header("X-Audio-Channels", input.channels.to_string())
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

        if let Some(len) = resp.content_length()
            && len as usize > MAX_RVC_RESPONSE_BYTES
        {
            return Err(SynthesisError::ConversionFailed(format!(
                "RVC response exceeded maximum size ({len} bytes)"
            )));
        }

        let out_rate = resp
            .headers()
            .get("x-audio-sample-rate")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|&r| (8_000..=192_000).contains(&r))
            .unwrap_or(input.sample_rate);
        let out_channels = resp
            .headers()
            .get("x-audio-channels")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&c| (1..=2).contains(&c))
            .unwrap_or(input.channels);

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| SynthesisError::ConversionFailed(e.to_string()))?;

        if bytes.is_empty() {
            return Err(SynthesisError::ConversionFailed(
                "RVC endpoint returned empty audio payload".to_string(),
            ));
        }
        if bytes.len() > MAX_RVC_RESPONSE_BYTES {
            return Err(SynthesisError::ConversionFailed(format!(
                "RVC response exceeded maximum size ({} bytes)",
                bytes.len()
            )));
        }
        if !bytes.len().is_multiple_of(2) {
            return Err(SynthesisError::ConversionFailed(format!(
                "RVC endpoint returned odd-length truncated PCM16 payload ({} bytes)",
                bytes.len()
            )));
        }
        let sample_count = bytes.len() / 2;
        if !sample_count.is_multiple_of(out_channels as usize) {
            return Err(SynthesisError::ConversionFailed(format!(
                "RVC endpoint returned misaligned PCM16 frame count ({sample_count} samples for {out_channels} channels)"
            )));
        }

        let mut samples = Vec::with_capacity(bytes.len() / 2);
        let (chunks, _) = bytes.as_chunks::<2>();
        for chunk in chunks {
            let s16 = i16::from_le_bytes(*chunk);
            samples.push(s16 as f32 / 32768.0);
        }

        Ok(AudioBuffer::new(samples, out_rate, out_channels))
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
