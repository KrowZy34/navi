pub mod disambiguate;
pub mod error;
pub mod kitty;
pub mod models;
pub mod niri;
pub mod traits;

pub use disambiguate::{TerminalDisambiguator, truncate_tail};
pub use error::DesktopError;
pub use kitty::{CliKittyClient, MockKittyClient, select_kitty_window};
pub use models::{
    KittyForegroundProcess, KittyOsWindow, KittyTab, KittyTerminalSummary, KittyWindow, NiriWindow,
    NiriWorkspace, ResolvedKittyTarget, WorkspaceMatch,
};
pub use niri::{CliNiriClient, MockNiriClient, resolve_workspace};
pub use traits::{KittyClient, NiriClient};
