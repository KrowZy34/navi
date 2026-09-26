use crate::desktop::error::DesktopError;
use crate::desktop::models::NiriWindow;
use crate::desktop::traits::NiriClient;
use std::sync::Mutex;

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

        let windows: Vec<NiriWindow> = serde_json::from_slice(&output.stdout)
            .map_err(|e| DesktopError::NiriIpcFailed(format!("Malformed JSON: {}", e)))?;

        Ok(windows)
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
}

pub struct MockNiriClient {
    windows: Mutex<Vec<NiriWindow>>,
    focused_ids: Mutex<Vec<u64>>,
    switched_workspaces: Mutex<Vec<u64>>,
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
            focused_ids: Mutex::new(Vec::new()),
            switched_workspaces: Mutex::new(Vec::new()),
            fail_next: Mutex::new(None),
        }
    }

    pub fn with_windows(windows: Vec<NiriWindow>) -> Self {
        Self {
            windows: Mutex::new(windows),
            focused_ids: Mutex::new(Vec::new()),
            switched_workspaces: Mutex::new(Vec::new()),
            fail_next: Mutex::new(None),
        }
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
}

impl NiriClient for MockNiriClient {
    async fn list_windows(&self) -> Result<Vec<NiriWindow>, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        Ok(self.windows.lock().unwrap().clone())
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
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 2,
                title: Some("Firefox".to_string()),
                app_id: Some("firefox".to_string()),
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let client = MockNiriClient::with_windows(windows);
        let listed = client.list_windows().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, 1);
        assert!(listed[0].is_focused);
    }

    #[tokio::test]
    async fn test_mock_niri_focus_window_success() {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("Kitty".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 20,
                title: Some("Editor".to_string()),
                app_id: Some("code".to_string()),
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
