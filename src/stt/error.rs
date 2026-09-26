use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum SttError {
    #[error("Audio buffer is empty or contains insufficient samples (<100ms)")]
    EmptyAudio,

    #[error("Transcription failed: {0}")]
    TranscriptionFailed(String),

    #[error("Speech-to-text service is unavailable: {0}")]
    ServiceUnavailable(String),
}
