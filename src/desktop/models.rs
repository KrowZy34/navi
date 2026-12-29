use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NiriWindow {
    pub id: u64,
    pub title: Option<String>,
    pub app_id: Option<String>,
    #[serde(default)]
    pub pid: Option<i32>,
    pub workspace_id: Option<u64>,
    pub is_focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NiriWorkspace {
    pub id: u64,
    pub idx: u8,
    pub name: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    pub is_active: bool,
    pub is_focused: bool,
    #[serde(default)]
    pub active_window_id: Option<u64>,
}

/// Result of 3-tier Niri workspace resolution (`name` -> `idx` -> `window_content`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMatch {
    pub workspace: NiriWorkspace,
    pub matched_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KittyForegroundProcess {
    pub pid: i32,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub cmdline: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KittyWindow {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pid: i32,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub in_alternate_screen: bool,
    #[serde(default)]
    pub foreground_processes: Vec<KittyForegroundProcess>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KittyTab {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub windows: Vec<KittyWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KittyOsWindow {
    pub id: u64,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub tabs: Vec<KittyTab>,
}

/// Resolved terminal target bridging Niri's window/PID domain to Kitty's socket/internal window ID domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedKittyTarget {
    pub niri_window_id: u64,
    pub niri_pid: Option<i32>,
    pub socket_path: Option<String>,
    pub kitty_window_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KittyTerminalSummary {
    pub niri_window_id: u64,
    pub niri_pid: Option<i32>,
    pub workspace_id: Option<u64>,
    pub socket_path: Option<String>,
    pub kitty_window_id: Option<u64>,
    pub title: String,
    pub cwd: String,
    pub foreground_cmd: String,
    #[serde(default)]
    pub foreground_pids: Vec<i32>,
    pub is_focused: bool,
}
