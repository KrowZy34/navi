pub mod atspi;
pub mod disambiguate;
pub mod error;
pub mod kitty;
pub mod models;
pub mod neovim;
pub mod niri;
pub mod traits;

pub use atspi::{
    AtspiClient, AtspiInspectOptions, AtspiNode, AtspiStates, AtspiWindowSnapshot,
    BusctlAtspiClient, DEFAULT_ATSPI_MAX_DEPTH, DEFAULT_ATSPI_MAX_NODES,
    DEFAULT_ATSPI_MAX_SUMMARY_CHARS, MockAtspiClient, decode_atspi_state_bits, is_password_role,
    parse_busctl_accessible_props, parse_busctl_cache_items, parse_busctl_children,
    parse_busctl_state_bits, parse_busctl_string, parse_busctl_string_array, parse_busctl_u32,
    role_id_to_name, summarize_atspi_nodes,
};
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
