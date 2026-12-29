pub mod desktop;
pub mod error;
pub mod policy;
pub mod registry;
pub mod system;
pub mod traits;

pub use desktop::DesktopToolHandler;
pub use error::ToolError;
pub use policy::{
    ConfirmationGate, ConfirmationOutcome, ConfirmationVerdict, PendingConfirmation,
    PolicyDecision, PolicyEngine, PolicyLevel, RiskLevel, classify_voice_confirmation,
};
pub use registry::{LiveToolRegistry, MockToolRegistry};
pub use traits::{ToolRegistry, ToolSecurity};
