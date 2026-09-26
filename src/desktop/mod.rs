pub mod disambiguate;
pub mod error;
pub mod kitty;
pub mod models;
pub mod niri;
pub mod traits;

pub use disambiguate::TerminalDisambiguator;
pub use error::DesktopError;
pub use kitty::{CliKittyClient, MockKittyClient};
pub use models::{NiriWindow, NiriWorkspace};
pub use niri::{CliNiriClient, MockNiriClient};
pub use traits::{KittyClient, NiriClient};
