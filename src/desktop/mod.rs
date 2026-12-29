pub mod disambiguate;
pub mod error;
pub mod kitty;
pub mod models;
pub mod neovim;
pub mod niri;
pub mod traits;

pub use disambiguate::{TerminalDisambiguator, truncate_tail};
pub use error::DesktopError;
pub use kitty::{CliKittyClient, MockKittyClient, select_kitty_window};
pub use models::{
    KittyForegroundProcess, KittyOsWindow, KittyTab, KittyTerminalSummary, KittyWindow, NiriWindow,
    NiriWorkspace, ResolvedKittyTarget, WorkspaceMatch,
};
pub use neovim::{
    MockNeovimClient, MsgPackValue, NeovimBufferSnapshot, NeovimClient, NeovimDiagnostic,
    NeovimEditResult, NeovimScopedEdit, UnixNeovimClient, decode_msgpack, encode_msgpack,
    encode_rpc_request, extract_nvim_pid, parse_nvim_socket_name,
};
pub use niri::{CliNiriClient, MockNiriClient, resolve_workspace};
pub use traits::{KittyClient, NiriClient};
