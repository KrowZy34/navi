use thiserror::Error;

/// Errors arising during wake word model loading, initialization, or inference.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WakeWordError {
    #[error("Model load failed: {0}")]
    ModelLoadFailed(String),

    #[error("Inference error: {0}")]
    InferenceError(String),
}

/// Errors arising during voice activity detection model loading, initialization, or inference.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VadError {
    #[error("Model load failed: {0}")]
    ModelLoadFailed(String),

    #[error("Inference error: {0}")]
    InferenceError(String),
}
