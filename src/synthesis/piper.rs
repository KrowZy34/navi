use crate::synthesis::error::SynthesisError;
use crate::synthesis::traits::{AudioBuffer, TtsEngine};
use std::sync::Mutex;

pub struct PiperTtsEngine {
    pub model_path: String,
    pub piper_bin: String,
    pub sample_rate: u32,
    pub length_scale: f32,
}

impl PiperTtsEngine {
    pub fn new(model_path: impl Into<String>) -> Self {
        Self {
            model_path: model_path.into(),
            piper_bin: "piper".to_string(),
            sample_rate: 22050,
            length_scale: 0.95,
        }
    }

    pub fn with_bin(mut self, piper_bin: impl Into<String>) -> Self {
        self.piper_bin = piper_bin.into();
        self
    }

    pub fn with_length_scale(mut self, length_scale: f32) -> Self {
        if length_scale.is_finite() && length_scale > 0.0 {
            self.length_scale = length_scale;
        }
        self
    }
}

impl TtsEngine for PiperTtsEngine {
    async fn synthesize(&self, text: &str) -> Result<AudioBuffer, SynthesisError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(SynthesisError::EmptyText);
        }

        let length_scale_str = format!("{:.2}", self.length_scale);
        let mut child = tokio::process::Command::new(&self.piper_bin)
            .args([
                "--model",
                &self.model_path,
                "--length-scale",
                &length_scale_str,
                "--output-raw",
            ])
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| SynthesisError::GenerationFailed(e.to_string()))?;

        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin
                .write_all(trimmed.as_bytes())
                .await
                .map_err(|e| SynthesisError::GenerationFailed(e.to_string()))?;
        }

        let output = child
            .wait_with_output()
            .await
            .map_err(|e| SynthesisError::GenerationFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SynthesisError::GenerationFailed(stderr.to_string()));
        }

        // Convert raw 16-bit signed PCM to f32 samples
        let raw_bytes = output.stdout;
        let mut samples = Vec::with_capacity(raw_bytes.len() / 2);
        let (chunks, _) = raw_bytes.as_chunks::<2>();
        for chunk in chunks {
            let s16 = i16::from_le_bytes(*chunk);
            samples.push(s16 as f32 / 32768.0);
        }

        Ok(AudioBuffer::new(samples, self.sample_rate, 1))
    }
}

pub struct MockTtsEngine {
    pub sample_rate: u32,
    pub channels: u16,
    canned_responses: Mutex<Vec<Result<AudioBuffer, SynthesisError>>>,
}

impl Default for MockTtsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MockTtsEngine {
    pub fn new() -> Self {
        Self {
            sample_rate: 22050,
            channels: 1,
            canned_responses: Mutex::new(Vec::new()),
        }
    }

    pub fn with_canned(responses: Vec<Result<AudioBuffer, SynthesisError>>) -> Self {
        Self {
            sample_rate: 22050,
            channels: 1,
            canned_responses: Mutex::new(responses),
        }
    }
}

impl TtsEngine for MockTtsEngine {
    async fn synthesize(&self, text: &str) -> Result<AudioBuffer, SynthesisError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(SynthesisError::EmptyText);
        }

        let mut queue = self.canned_responses.lock().unwrap();
        if !queue.is_empty() {
            return queue.remove(0);
        }

        // Generate synthetic speech sine wave proportional to text length
        let num_samples = (trimmed.len() * 500).max(1000);
        let mut samples = Vec::with_capacity(num_samples);
        for i in 0..num_samples {
            let t = i as f32 / self.sample_rate as f32;
            samples.push((2.0 * std::f32::consts::PI * 300.0 * t).sin() * 0.5);
        }

        Ok(AudioBuffer::new(samples, self.sample_rate, self.channels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_mock_tts_synthesize_success() {
        let engine = MockTtsEngine::new();
        let audio = engine.synthesize("¡Hola, soy Navi!").await.unwrap();
        assert!(!audio.is_empty());
        assert_eq!(audio.sample_rate, 22050);
        assert_eq!(audio.channels, 1);
        assert!(audio.duration_seconds() > 0.0);
    }

    #[tokio::test]
    async fn test_mock_tts_empty_text_rejection() {
        let engine = MockTtsEngine::new();
        let err = engine.synthesize("    ").await.unwrap_err();
        assert_eq!(err, SynthesisError::EmptyText);

        let err2 = engine.synthesize("").await.unwrap_err();
        assert_eq!(err2, SynthesisError::EmptyText);
    }

    #[tokio::test]
    async fn test_mock_tts_simulated_error() {
        let engine = MockTtsEngine::with_canned(vec![Err(SynthesisError::GenerationFailed(
            "Model file missing".to_string(),
        ))]);
        let err = engine.synthesize("Texto").await.unwrap_err();
        assert_eq!(
            err,
            SynthesisError::GenerationFailed("Model file missing".to_string())
        );
    }
}
