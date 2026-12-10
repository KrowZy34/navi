pub mod error;
pub mod piper;
pub mod rvc;
pub mod traits;

pub use error::SynthesisError;
pub use piper::{MockTtsEngine, PiperTtsEngine};
pub use rvc::{MockVoiceConverter, NoopVoiceConverter, RvcConverter};
pub use traits::{AudioBuffer, TtsEngine, VoiceConverter, VoiceSynthesisEngine};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_voice_synthesis_engine_happy_path() {
        let tts = Arc::new(MockTtsEngine::new());
        let rvc = Arc::new(MockVoiceConverter::new());
        let engine = VoiceSynthesisEngine::new(tts, rvc);

        let audio = engine.synthesize_speech("¡Hola, soy Navi!").await.unwrap();
        assert!(!audio.is_empty());
        assert_eq!(audio.sample_rate, 22050);
    }

    #[tokio::test]
    async fn test_voice_synthesis_engine_empty_text_rejected() {
        let tts = Arc::new(MockTtsEngine::new());
        let rvc = Arc::new(MockVoiceConverter::new());
        let engine = VoiceSynthesisEngine::new(tts, rvc);

        let err = engine.synthesize_speech("   ").await.unwrap_err();
        assert_eq!(err, SynthesisError::EmptyText);
    }

    #[tokio::test]
    async fn test_voice_synthesis_engine_rvc_fallback_on_error() {
        let tts = Arc::new(MockTtsEngine::new());
        let rvc = Arc::new(MockVoiceConverter::with_canned(vec![Err(
            SynthesisError::ConversionFailed("CUDA timeout".to_string()),
        )]));

        // Engine with fallback enabled (default)
        let engine = VoiceSynthesisEngine::new(tts, rvc);
        let audio = engine
            .synthesize_speech("Comando ejecutado con éxito")
            .await
            .unwrap();

        // Must return base audio rather than failing
        assert!(!audio.is_empty());
    }

    #[tokio::test]
    async fn test_voice_synthesis_engine_base_tts_failure_propagates() {
        let tts = Arc::new(MockTtsEngine::with_canned(vec![Err(
            SynthesisError::GenerationFailed("Piper crash".to_string()),
        )]));
        let rvc = Arc::new(MockVoiceConverter::new());
        let engine = VoiceSynthesisEngine::new(tts, rvc);

        let err = engine
            .synthesize_speech("Texto de prueba")
            .await
            .unwrap_err();
        assert_eq!(
            err,
            SynthesisError::GenerationFailed("Piper crash".to_string())
        );
    }
}
