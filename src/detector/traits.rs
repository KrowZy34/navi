use crate::detector::error::{VadError, WakeWordError};

/// Status returned by wake word inference.
#[derive(Debug, Clone, PartialEq)]
pub enum WakeWordStatus {
    Detected { confidence: f32 },
    NotDetected,
}

/// Trait defining the contract for wake word detection.
pub trait WakeWordDetector: Send {
    /// Ingests audio samples and evaluates whether the wake word was spoken.
    fn process_frame(&mut self, samples: &[f32]) -> Result<WakeWordStatus, WakeWordError>;

    /// Clears sliding buffers and internal inference state.
    fn reset(&mut self);
}

/// Status returned by VAD chunk inference.
#[derive(Debug, Clone, PartialEq)]
pub enum VadStatus {
    Speech {
        probability: f32,
    },
    Silence {
        duration_ms: u32,
        speech_ended: bool,
    },
}

/// Trait defining the contract for voice activity detection.
pub trait VadDetector: Send {
    /// Processes a 512-sample (32 ms @ 16 kHz) audio chunk and evaluates speech presence.
    fn process_chunk(&mut self, chunk: &[f32; 512]) -> Result<VadStatus, VadError>;

    /// Resets recurrent states and silence tracking counters.
    fn reset(&mut self);
}
