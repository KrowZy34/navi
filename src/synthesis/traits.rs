use crate::synthesis::error::SynthesisError;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct AudioBuffer {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioBuffer {
    pub fn new(samples: Vec<f32>, sample_rate: u32, channels: u16) -> Self {
        Self {
            samples,
            sample_rate,
            channels,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn duration_seconds(&self) -> f32 {
        if self.sample_rate == 0 || self.channels == 0 {
            0.0
        } else {
            self.samples.len() as f32 / (self.sample_rate as f32 * self.channels as f32)
        }
    }
}

pub trait TtsEngine: Send + Sync {
    fn synthesize(
        &self,
        text: &str,
    ) -> impl std::future::Future<Output = Result<AudioBuffer, SynthesisError>> + Send;
}

pub trait VoiceConverter: Send + Sync {
    fn convert(
        &self,
        input: &AudioBuffer,
    ) -> impl std::future::Future<Output = Result<AudioBuffer, SynthesisError>> + Send;
}

pub struct VoiceSynthesisEngine<T: TtsEngine, V: VoiceConverter> {
    pub tts: Arc<T>,
    pub rvc: Arc<V>,
    pub fallback_on_error: bool,
}

impl<T: TtsEngine, V: VoiceConverter> VoiceSynthesisEngine<T, V> {
    pub fn new(tts: Arc<T>, rvc: Arc<V>) -> Self {
        Self {
            tts,
            rvc,
            fallback_on_error: true,
        }
    }

    pub fn with_fallback(tts: Arc<T>, rvc: Arc<V>, fallback_on_error: bool) -> Self {
        Self {
            tts,
            rvc,
            fallback_on_error,
        }
    }

    /// Converts response text into Spanish speech with Kasane Teto timbre, falling back to base TTS if RVC fails.
    pub async fn synthesize_speech(&self, text: &str) -> Result<AudioBuffer, SynthesisError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(SynthesisError::EmptyText);
        }

        // 1. Base Piper Spanish TTS synthesis (~50ms)
        let base_audio = self.tts.synthesize(trimmed).await?;

        // 2. Timbre conversion via Kasane Teto RVC (~100ms on GPU) with graceful fallback
        match self.rvc.convert(&base_audio).await {
            Ok(converted) => Ok(converted),
            Err(err) => {
                if self.fallback_on_error {
                    tracing::warn!(
                        "RVC voice conversion error: {}. Gracefully falling back to base TTS audio.",
                        err
                    );
                    Ok(base_audio)
                } else {
                    Err(err)
                }
            }
        }
    }
}
