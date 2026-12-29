pub mod atspi;
pub mod audio;
pub mod desktop;
pub mod error;
pub mod memory;
pub mod neovim;
pub mod policy;
pub mod registry;
pub mod system;
pub mod traits;
pub mod vision;

pub use atspi::AtspiToolHandler;
pub use audio::{CliMusicRecognizer, MockMusicRecognizer, MusicRecognizer, MusicToolHandler};
pub use desktop::DesktopToolHandler;
pub use error::ToolError;
pub use memory::MemoryToolHandler;
pub use neovim::NeovimToolHandler;
pub use policy::{
    ConfirmationBroker, ConfirmationGate, ConfirmationOutcome, ConfirmationVerdict,
    FsmConfirmationGate, PendingConfirmation, PolicyDecision, PolicyEngine, PolicyLevel, RiskLevel,
    classify_voice_confirmation,
};
pub use registry::{LiveToolRegistry, MockToolRegistry};
pub use traits::{ToolRegistry, ToolSecurity};
pub use vision::VisionToolHandler;
