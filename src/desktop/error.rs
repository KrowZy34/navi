use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum DesktopError {
    #[error("Niri IPC error: {0}")]
    NiriIpcFailed(String),

    #[error("Window with ID {0} not found")]
    WindowNotFound(u64),

    #[error("Workspace {0} is invalid or not found")]
    InvalidWorkspace(u64),

    #[error("Kitty remote control injection failed: {0}")]
    KittyInjectionFailed(String),

    #[error("Target terminal window unavailable: {0}")]
    TargetUnavailable(String),

    #[error("Failed to spawn Kitty instance: {0}")]
    SpawnFailed(String),

    #[error("Neovim RPC error: {0}")]
    NeovimRpcFailed(String),

    #[error("No active Neovim RPC socket found: {0}")]
    NeovimNotFound(String),

    #[error("AT-SPI2 accessibility unavailable for target window: {0}")]
    AtspiUnavailable(String),

    #[error("AT-SPI2 inspection error: {0}")]
    AtspiFailed(String),
}
