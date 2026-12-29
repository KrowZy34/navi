use crate::desktop::error::DesktopError;
use crate::desktop::models::{NiriWindow, NiriWorkspace, WorkspaceMatch};
use crate::desktop::traits::NiriClient;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Minimal valid 1x1 opaque PNG (signature + IHDR + IDAT + IEND) used by `MockNiriClient`.
pub const MINIMAL_VALID_PNG_1X1: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N',
    b'D', 0xAE, 0x42, 0x60, 0x82,
];

const PNG_IEND_TRAILER: [u8; 12] = [
    0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
];

fn png_file_complete(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if meta.len() < 24 {
        return false;
    }
    let mut header = [0u8; 8];
    if file.read_exact(&mut header).is_err() || header != MINIMAL_VALID_PNG_1X1[..8] {
        return false;
    }
    if file.seek(SeekFrom::End(-12)).is_err() {
        return false;
    }
    let mut trailer = [0u8; 12];
    file.read_exact(&mut trailer).is_ok() && trailer == PNG_IEND_TRAILER
}

/// Resolves a workspace query using Niri 26.04's 3-tier hierarchy:
/// 1. Explicit workspace `name` (exact case-insensitive match first, then substring).
/// 2. 1-based workspace index `idx` (when query parses as an integer).
/// 3. Semantic window content (`app_id` or `title` substring match -> window's `workspace_id`).
pub fn resolve_workspace(
    workspaces: &[NiriWorkspace],
    windows: &[NiriWindow],
    query: &str,
) -> Option<WorkspaceMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();

    // Tier 1a: Exact case-insensitive workspace name match
    if let Some(ws) = workspaces
        .iter()
        .find(|w| w.name.as_deref().is_some_and(|n| n.to_lowercase() == lower))
    {
        return Some(WorkspaceMatch {
            workspace: ws.clone(),
            matched_by: "name".to_string(),
        });
    }

    // Tier 1b: Substring case-insensitive workspace name match
    if let Some(ws) = workspaces.iter().find(|w| {
        w.name
            .as_deref()
            .is_some_and(|n| n.to_lowercase().contains(&lower))
    }) {
        return Some(WorkspaceMatch {
            workspace: ws.clone(),
            matched_by: "name".to_string(),
        });
    }

    // Tier 2: Numeric workspace index `idx`
    if let Ok(idx) = trimmed.parse::<u8>() {
        let focused_output = workspaces
            .iter()
            .find(|w| w.is_focused)
            .and_then(|w| w.output.as_deref());

        if let Some(ws) = workspaces
            .iter()
            .find(|w| w.idx == idx && w.output.as_deref() == focused_output)
            .or_else(|| workspaces.iter().find(|w| w.idx == idx))
        {
            return Some(WorkspaceMatch {
                workspace: ws.clone(),
                matched_by: "index".to_string(),
            });
        }
    }

    // Tier 3: Semantic window content (`app_id` or `title`)
    let mut matching_windows: Vec<&NiriWindow> = windows
        .iter()
        .filter(|win| {
            let app_match = win
                .app_id
                .as_deref()
                .is_some_and(|a| a.to_lowercase().contains(&lower));
            let title_match = win
                .title
                .as_deref()
                .is_some_and(|t| t.to_lowercase().contains(&lower));
            app_match || title_match
        })
        .collect();

    // Prefer focused windows, then lowest workspace_id for deterministic selection
    matching_windows.sort_by_key(|w| (!w.is_focused, w.workspace_id.unwrap_or(u64::MAX), w.id));

    for win in matching_windows {
        if let Some(ws_id) = win.workspace_id
            && let Some(ws) = workspaces.iter().find(|ws| ws.id == ws_id)
        {
            return Some(WorkspaceMatch {
                workspace: ws.clone(),
                matched_by: "window_content".to_string(),
            });
        }
    }

    None
}

pub struct CliNiriClient;

impl Default for CliNiriClient {
    fn default() -> Self {
        Self::new()
    }
}

impl CliNiriClient {
    pub fn new() -> Self {
        Self
    }
}

impl NiriClient for CliNiriClient {
    async fn list_windows(&self) -> Result<Vec<NiriWindow>, DesktopError> {
        let output = tokio::process::Command::new("niri")
            .args(["msg", "--json", "windows"])
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::NiriIpcFailed(stderr.to_string()));
        }

        serde_json::from_slice(&output.stdout)
            .map_err(|e| DesktopError::NiriIpcFailed(format!("Malformed windows JSON: {}", e)))
    }

    async fn list_workspaces(&self) -> Result<Vec<NiriWorkspace>, DesktopError> {
        let output = tokio::process::Command::new("niri")
            .args(["msg", "--json", "workspaces"])
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::NiriIpcFailed(stderr.to_string()));
        }

        serde_json::from_slice(&output.stdout)
            .map_err(|e| DesktopError::NiriIpcFailed(format!("Malformed workspaces JSON: {}", e)))
    }

    async fn focus_window(&self, id: u64) -> Result<(), DesktopError> {
        let id_str = id.to_string();
        let output = tokio::process::Command::new("niri")
            .args(["msg", "action", "focus-window", "--id", &id_str])
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("not found") {
                return Err(DesktopError::WindowNotFound(id));
            }
            return Err(DesktopError::NiriIpcFailed(stderr.to_string()));
        }

        Ok(())
    }

    async fn switch_workspace(&self, workspace: u64) -> Result<(), DesktopError> {
        let ws_str = workspace.to_string();
        let output = tokio::process::Command::new("niri")
            .args(["msg", "action", "focus-workspace", &ws_str])
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            return Err(DesktopError::InvalidWorkspace(workspace));
        }

        Ok(())
    }

    async fn focus_workspace_by_name(&self, name: &str) -> Result<(), DesktopError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::NiriIpcFailed(
                "Workspace name must not be empty".to_string(),
            ));
        }

        let output = tokio::process::Command::new("niri")
            .args(["msg", "action", "focus-workspace", trimmed])
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::NiriIpcFailed(stderr.to_string()));
        }

        Ok(())
    }

    async fn set_workspace_name(
        &self,
        name: &str,
        workspace: Option<u64>,
    ) -> Result<(), DesktopError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::NiriIpcFailed(
                "Workspace name must not be empty".to_string(),
            ));
        }

        let mut cmd = tokio::process::Command::new("niri");
        cmd.args(["msg", "action", "set-workspace-name", trimmed]);
        if let Some(ws) = workspace {
            cmd.args(["--workspace", &ws.to_string()]);
        }

        let output = cmd
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::NiriIpcFailed(stderr.to_string()));
        }

        Ok(())
    }

    async fn screenshot_window(&self, id: Option<u64>, path: &Path) -> Result<(), DesktopError> {
        if !path.is_absolute() {
            return Err(DesktopError::NiriIpcFailed(format!(
                "Screenshot path '{}' must be absolute",
                path.display()
            )));
        }

        let path_str = path.to_string_lossy().to_string();
        let mut cmd = tokio::process::Command::new("niri");
        cmd.args([
            "msg",
            "action",
            "screenshot-window",
            "--write-to-disk",
            "true",
            "--path",
            &path_str,
        ]);
        if let Some(win_id) = id {
            cmd.args(["--id", &win_id.to_string()]);
        }

        let output = cmd
            .output()
            .await
            .map_err(|e| DesktopError::NiriIpcFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if let Some(win_id) = id
                && stderr.to_lowercase().contains("not found")
            {
                return Err(DesktopError::WindowNotFound(win_id));
            }
            return Err(DesktopError::NiriIpcFailed(stderr.to_string()));
        }

        // Niri writes the PNG asynchronously after IPC acknowledgment; wait briefly for complete IEND.
        for _ in 0..60 {
            if png_file_complete(path) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        Err(DesktopError::NiriIpcFailed(format!(
            "Timed out waiting for Niri screenshot PNG at '{}'",
            path.display()
        )))
    }
}

pub struct MockNiriClient {
    windows: Mutex<Vec<NiriWindow>>,
    workspaces: Mutex<Vec<NiriWorkspace>>,
    focused_ids: Mutex<Vec<u64>>,
    switched_workspaces: Mutex<Vec<u64>>,
    focused_workspace_names: Mutex<Vec<String>>,
    renamed_workspaces: Mutex<Vec<(String, Option<u64>)>>,
    captured_screenshots: Mutex<Vec<(Option<u64>, PathBuf)>>,
    screenshot_bytes: Mutex<Vec<u8>>,
    fail_next: Mutex<Option<DesktopError>>,
}

impl Default for MockNiriClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MockNiriClient {
    pub fn new() -> Self {
        Self {
            windows: Mutex::new(Vec::new()),
            workspaces: Mutex::new(Vec::new()),
            focused_ids: Mutex::new(Vec::new()),
            switched_workspaces: Mutex::new(Vec::new()),
            focused_workspace_names: Mutex::new(Vec::new()),
            renamed_workspaces: Mutex::new(Vec::new()),
            captured_screenshots: Mutex::new(Vec::new()),
            screenshot_bytes: Mutex::new(MINIMAL_VALID_PNG_1X1.to_vec()),
            fail_next: Mutex::new(None),
        }
    }

    pub fn with_windows(windows: Vec<NiriWindow>) -> Self {
        Self {
            windows: Mutex::new(windows),
            ..Self::new()
        }
    }

    pub fn with_state(windows: Vec<NiriWindow>, workspaces: Vec<NiriWorkspace>) -> Self {
        Self {
            windows: Mutex::new(windows),
            workspaces: Mutex::new(workspaces),
            ..Self::new()
        }
    }

    pub fn set_screenshot_bytes(&self, png_bytes: Vec<u8>) {
        *self.screenshot_bytes.lock().unwrap() = png_bytes;
    }

    pub fn captured_screenshots(&self) -> Vec<(Option<u64>, PathBuf)> {
        self.captured_screenshots.lock().unwrap().clone()
    }

    pub fn set_fail_next(&self, error: DesktopError) {
        *self.fail_next.lock().unwrap() = Some(error);
    }

    pub fn focused_ids(&self) -> Vec<u64> {
        self.focused_ids.lock().unwrap().clone()
    }

    pub fn switched_workspaces(&self) -> Vec<u64> {
        self.switched_workspaces.lock().unwrap().clone()
    }

    pub fn focused_workspace_names(&self) -> Vec<String> {
        self.focused_workspace_names.lock().unwrap().clone()
    }

    pub fn renamed_workspaces(&self) -> Vec<(String, Option<u64>)> {
        self.renamed_workspaces.lock().unwrap().clone()
    }
}

impl NiriClient for MockNiriClient {
    async fn list_windows(&self) -> Result<Vec<NiriWindow>, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        Ok(self.windows.lock().unwrap().clone())
    }

    async fn list_workspaces(&self) -> Result<Vec<NiriWorkspace>, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        Ok(self.workspaces.lock().unwrap().clone())
    }

    async fn focus_window(&self, id: u64) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        let mut windows = self.windows.lock().unwrap();
        let exists = windows.iter().any(|w| w.id == id);
        if !exists {
            return Err(DesktopError::WindowNotFound(id));
        }

        for w in windows.iter_mut() {
            w.is_focused = w.id == id;
        }

        self.focused_ids.lock().unwrap().push(id);
        Ok(())
    }

    async fn switch_workspace(&self, workspace: u64) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        self.switched_workspaces.lock().unwrap().push(workspace);
        Ok(())
    }

    async fn focus_workspace_by_name(&self, name: &str) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        self.focused_workspace_names
            .lock()
            .unwrap()
            .push(name.to_string());
        Ok(())
    }

    async fn set_workspace_name(
        &self,
        name: &str,
        workspace: Option<u64>,
    ) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        let mut wss = self.workspaces.lock().unwrap();
        if let Some(target_idx) = workspace {
            if let Some(ws) = wss.iter_mut().find(|w| w.idx as u64 == target_idx) {
                ws.name = Some(name.to_string());
            }
        } else if let Some(ws) = wss.iter_mut().find(|w| w.is_focused) {
            ws.name = Some(name.to_string());
        }

        self.renamed_workspaces
            .lock()
            .unwrap()
            .push((name.to_string(), workspace));
        Ok(())
    }

    async fn screenshot_window(&self, id: Option<u64>, path: &Path) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        if !path.is_absolute() {
            return Err(DesktopError::NiriIpcFailed(format!(
                "Screenshot path '{}' must be absolute",
                path.display()
            )));
        }
        if let Some(win_id) = id {
            let windows = self.windows.lock().unwrap();
            if !windows.is_empty() && !windows.iter().any(|w| w.id == win_id) {
                return Err(DesktopError::WindowNotFound(win_id));
            }
        }
        let bytes = self.screenshot_bytes.lock().unwrap().clone();
        std::fs::write(path, bytes).map_err(|e| {
            DesktopError::NiriIpcFailed(format!("Mock screenshot write failed: {e}"))
        })?;
        self.captured_screenshots
            .lock()
            .unwrap()
            .push((id, path.to_path_buf()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_mock_niri_list_windows() {
        let windows = vec![
            NiriWindow {
                id: 1,
                title: Some("Kitty".to_string()),
                app_id: Some("kitty".to_string()),
                pid: Some(4100),
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 2,
                title: Some("Firefox".to_string()),
                app_id: Some("firefox".to_string()),
                pid: Some(4200),
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let client = MockNiriClient::with_windows(windows);
        let listed = client.list_windows().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, 1);
        assert_eq!(listed[0].pid, Some(4100));
        assert!(listed[0].is_focused);
    }

    #[tokio::test]
    async fn test_mock_niri_focus_window_success() {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("Kitty".to_string()),
                app_id: Some("kitty".to_string()),
                pid: Some(1000),
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 20,
                title: Some("Editor".to_string()),
                app_id: Some("code".to_string()),
                pid: Some(2000),
                workspace_id: Some(1),
                is_focused: false,
            },
        ];

        let client = MockNiriClient::with_windows(windows);
        client.focus_window(20).await.unwrap();

        assert_eq!(client.focused_ids(), vec![20]);
        let updated = client.list_windows().await.unwrap();
        assert!(!updated[0].is_focused);
        assert!(updated[1].is_focused);
    }

    #[tokio::test]
    async fn test_mock_niri_focus_window_not_found() {
        let client = MockNiriClient::new();
        let err = client.focus_window(999).await.unwrap_err();
        assert_eq!(err, DesktopError::WindowNotFound(999));
    }

    #[tokio::test]
    async fn test_mock_niri_switch_workspace() {
        let client = MockNiriClient::new();
        client.switch_workspace(3).await.unwrap();
        assert_eq!(client.switched_workspaces(), vec![3]);
    }

    #[test]
    fn test_resolve_workspace_three_tiers() {
        let workspaces = vec![
            NiriWorkspace {
                id: 10,
                idx: 1,
                name: Some("dev".to_string()),
                output: Some("eDP-1".to_string()),
                is_active: true,
                is_focused: true,
                active_window_id: Some(1),
            },
            NiriWorkspace {
                id: 20,
                idx: 2,
                name: None,
                output: Some("eDP-1".to_string()),
                is_active: false,
                is_focused: false,
                active_window_id: Some(2),
            },
        ];
        let windows = vec![
            NiriWindow {
                id: 1,
                title: Some("navi — nvim".to_string()),
                app_id: Some("kitty".to_string()),
                pid: Some(111),
                workspace_id: Some(10),
                is_focused: true,
            },
            NiriWindow {
                id: 2,
                title: Some("YouTube — Zen Browser".to_string()),
                app_id: Some("zen".to_string()),
                pid: Some(222),
                workspace_id: Some(20),
                is_focused: false,
            },
        ];

        // Tier 1: Name
        let by_name = resolve_workspace(&workspaces, &windows, "DEV").unwrap();
        assert_eq!(by_name.workspace.id, 10);
        assert_eq!(by_name.matched_by, "name");

        // Tier 2: Index
        let by_idx = resolve_workspace(&workspaces, &windows, "2").unwrap();
        assert_eq!(by_idx.workspace.id, 20);
        assert_eq!(by_idx.matched_by, "index");

        // Tier 3: Semantic window content
        let by_content = resolve_workspace(&workspaces, &windows, "youtube").unwrap();
        assert_eq!(by_content.workspace.id, 20);
        assert_eq!(by_content.matched_by, "window_content");
    }

    #[tokio::test]
    async fn test_mock_niri_simulated_ipc_error() {
        let client = MockNiriClient::new();
        client.set_fail_next(DesktopError::NiriIpcFailed(
            "Socket disconnected".to_string(),
        ));
        let err = client.list_windows().await.unwrap_err();
        assert_eq!(
            err,
            DesktopError::NiriIpcFailed("Socket disconnected".to_string())
        );
    }
}
