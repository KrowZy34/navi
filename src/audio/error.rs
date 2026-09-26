use thiserror::Error;

/// Errors that can occur during audio capture, resampling, or buffering.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AudioCaptureError {
    #[error("Device unavailable: {0}")]
    DeviceUnavailable(String),

    #[error("Unsupported format: {0}")]
    UnsupportedFormat(String),

    #[error("Buffer overrun: {0} frames dropped")]
    BufferOverrun(usize),

    #[error("Resampling error: {0}")]
    ResampleError(String),
}
