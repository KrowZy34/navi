use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum IpcError {
    #[error("Socket I/O error: {0}")]
    Io(String),

    #[error("JSON serialization/deserialization error: {0}")]
    Serialization(String),

    #[error("Failed to bind socket at path '{path}': {reason}")]
    BindError { path: String, reason: String },

    #[error("Server not running or channel closed")]
    ChannelClosed,
}
