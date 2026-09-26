use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum SynthesisError {
    #[error("Text is empty or contains only whitespace")]
    EmptyText,

    #[error("Text-to-speech generation failed: {0}")]
    GenerationFailed(String),

    #[error("Voice conversion failed: {0}")]
    ConversionFailed(String),

    #[error("Synthesis timeout: {0}")]
    Timeout(String),
}
