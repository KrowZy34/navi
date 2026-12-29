use crate::desktop::error::DesktopError;
use crate::desktop::models::{KittyOsWindow, KittyWindow};
use crate::desktop::traits::KittyClient;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Selects the best internal Kitty window from a `kitty @ ls` hierarchy.
/// Priority:
/// 1. Context keyword match across title, cwd, or foreground process cmdline.
/// 2. Focused window inside a focused/active OS window & tab.
/// 3. Active window, then first available window.
pub fn select_kitty_window<'a>(
    os_windows: &'a [KittyOsWindow],
    context: Option<&str>,
) -> Option<&'a KittyWindow> {
    let query = context
        .map(|c| c.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    if let Some(ref q) = query {
        for os_win in os_windows {
            for tab in &os_win.tabs {
                for win in &tab.windows {
                    let title_hit = win.title.to_lowercase().contains(q);
                    let cwd_hit = win.cwd.to_lowercase().contains(q);
                    let proc_hit = win.foreground_processes.iter().any(|p| {
                        p.cwd.to_lowercase().contains(q)
                            || p.cmdline.iter().any(|arg| arg.to_lowercase().contains(q))
                    });
                    if title_hit || cwd_hit || proc_hit {
                        return Some(win);
                    }
                }
            }
        }
    }

    // Prefer focused window in focused/active tab & OS window
    for os_win in os_windows.iter().filter(|w| w.is_focused || w.is_active) {
        for tab in os_win.tabs.iter().filter(|t| t.is_focused || t.is_active) {
            if let Some(win) = tab.windows.iter().find(|w| w.is_focused) {
                return Some(win);
            }
            if let Some(win) = tab.windows.iter().find(|w| w.is_active) {
                return Some(win);
            }
        }
    }

    // Fallback: any focused/active window, then first window
    os_windows
        .iter()
        .flat_map(|o| o.tabs.iter())
        .flat_map(|t| t.windows.iter())
        .find(|w| w.is_focused || w.is_active)
        .or_else(|| {
            os_windows
                .iter()
                .flat_map(|o| o.tabs.iter())
                .flat_map(|t| t.windows.iter())
                .next()
        })
}

pub struct CliKittyClient {
    socket_prefix: String,
}

impl Default for CliKittyClient {
    fn default() -> Self {
        Self::new()
    }
}

impl CliKittyClient {
    pub fn new() -> Self {
        Self {
            socket_prefix: "/tmp/kitty-".to_string(),
        }
    }

    pub fn with_socket_prefix(prefix: impl Into<String>) -> Self {
        Self {
            socket_prefix: prefix.into(),
        }
    }

    pub fn socket_prefix(&self) -> &str {
        &self.socket_prefix
    }
}

fn sanitize_extent(extent: &str) -> &str {
    match extent.trim() {
        "screen" | "all" | "last_cmd_output" | "first_cmd_output_on_screen" => extent.trim(),
        _ => "screen",
    }
}

impl KittyClient for CliKittyClient {
    fn resolve_socket_for_pid(&self, pid: i32) -> Option<String> {
        if pid <= 0 {
            return None;
        }
        let candidate = format!("{}{}", self.socket_prefix, pid);
        Path::new(&candidate).exists().then_some(candidate)
    }

    async fn list_windows(&self, socket_path: &str) -> Result<Vec<KittyOsWindow>, DesktopError> {
        let to_arg = format!("unix:{}", socket_path);
        let output = tokio::process::Command::new("kitty")
            .args(["@", "--to", &to_arg, "ls"])
            .output()
            .await
            .map_err(|e| DesktopError::KittyInjectionFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::KittyInjectionFailed(stderr.to_string()));
        }

        serde_json::from_slice(&output.stdout).map_err(|e| {
            DesktopError::KittyInjectionFailed(format!("Malformed Kitty ls JSON: {e}"))
        })
    }

    async fn get_text(
        &self,
        socket_path: &str,
        kitty_window_id: u64,
        extent: &str,
    ) -> Result<String, DesktopError> {
        let to_arg = format!("unix:{}", socket_path);
        let match_arg = format!("id:{}", kitty_window_id);
        let safe_extent = sanitize_extent(extent);

        let output = tokio::process::Command::new("kitty")
            .args([
                "@",
                "--to",
                &to_arg,
                "get-text",
                "--match",
                &match_arg,
                "--extent",
                safe_extent,
            ])
            .output()
            .await
            .map_err(|e| DesktopError::KittyInjectionFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::KittyInjectionFailed(stderr.to_string()));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    async fn send_text_to_socket(
        &self,
        socket_path: &str,
        kitty_window_id: u64,
        text: &str,
    ) -> Result<(), DesktopError> {
        let to_arg = format!("unix:{}", socket_path);
        let match_arg = format!("id:{}", kitty_window_id);
        let command_payload = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{}\n", text)
        };

        let output = tokio::process::Command::new("kitty")
            .args([
                "@",
                "--to",
                &to_arg,
                "send-text",
                "--match",
                &match_arg,
                "--",
                &command_payload,
            ])
            .output()
            .await
            .map_err(|e| DesktopError::KittyInjectionFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::KittyInjectionFailed(stderr.to_string()));
        }

        Ok(())
    }

    async fn send_text(&self, window_id: u64, text: &str) -> Result<(), DesktopError> {
        let match_arg = format!("id:{}", window_id);
        let command_payload = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{}\n", text)
        };

        let output = tokio::process::Command::new("kitty")
            .args([
                "@",
                "send-text",
                "--match",
                &match_arg,
                "--",
                &command_payload,
            ])
            .output()
            .await
            .map_err(|e| DesktopError::KittyInjectionFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(DesktopError::KittyInjectionFailed(stderr.to_string()));
        }

        Ok(())
    }

    async fn spawn_kitty(&self) -> Result<u64, DesktopError> {
        let child = tokio::process::Command::new("kitty")
            .spawn()
            .map_err(|e| DesktopError::SpawnFailed(e.to_string()))?;

        let pid = child
            .id()
            .ok_or_else(|| DesktopError::SpawnFailed("No process ID returned".to_string()))?;

        tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
        Ok(pid as u64)
    }
}

pub struct MockKittyClient {
    pid_sockets: Mutex<HashMap<i32, String>>,
    socket_windows: Mutex<HashMap<String, Vec<KittyOsWindow>>>,
    screen_texts: Mutex<HashMap<(String, u64), String>>,
    sent_commands: Mutex<Vec<(u64, String)>>,
    sent_socket_commands: Mutex<Vec<(String, u64, String)>>,
    spawned_count: AtomicUsize,
    next_spawn_id: AtomicU64,
    fail_next: Mutex<Option<DesktopError>>,
}

impl Default for MockKittyClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MockKittyClient {
    pub fn new() -> Self {
        Self {
            pid_sockets: Mutex::new(HashMap::new()),
            socket_windows: Mutex::new(HashMap::new()),
            screen_texts: Mutex::new(HashMap::new()),
            sent_commands: Mutex::new(Vec::new()),
            sent_socket_commands: Mutex::new(Vec::new()),
            spawned_count: AtomicUsize::new(0),
            next_spawn_id: AtomicU64::new(100),
            fail_next: Mutex::new(None),
        }
    }

    pub fn register_pid_socket(
        &self,
        pid: i32,
        socket_path: impl Into<String>,
        os_windows: Vec<KittyOsWindow>,
    ) {
        let sock = socket_path.into();
        self.pid_sockets.lock().unwrap().insert(pid, sock.clone());
        self.socket_windows.lock().unwrap().insert(sock, os_windows);
    }

    pub fn set_screen_text(
        &self,
        socket_path: impl Into<String>,
        kitty_window_id: u64,
        text: impl Into<String>,
    ) {
        self.screen_texts
            .lock()
            .unwrap()
            .insert((socket_path.into(), kitty_window_id), text.into());
    }

    pub fn set_fail_next(&self, error: DesktopError) {
        *self.fail_next.lock().unwrap() = Some(error);
    }

    pub fn sent_commands(&self) -> Vec<(u64, String)> {
        self.sent_commands.lock().unwrap().clone()
    }

    pub fn sent_socket_commands(&self) -> Vec<(String, u64, String)> {
        self.sent_socket_commands.lock().unwrap().clone()
    }

    pub fn spawned_count(&self) -> usize {
        self.spawned_count.load(Ordering::SeqCst)
    }
}

impl KittyClient for MockKittyClient {
    fn resolve_socket_for_pid(&self, pid: i32) -> Option<String> {
        self.pid_sockets.lock().unwrap().get(&pid).cloned()
    }

    async fn list_windows(&self, socket_path: &str) -> Result<Vec<KittyOsWindow>, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        self.socket_windows
            .lock()
            .unwrap()
            .get(socket_path)
            .cloned()
            .ok_or_else(|| {
                DesktopError::TargetUnavailable(format!("Kitty socket '{}' not found", socket_path))
            })
    }

    async fn get_text(
        &self,
        socket_path: &str,
        kitty_window_id: u64,
        _extent: &str,
    ) -> Result<String, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        Ok(self
            .screen_texts
            .lock()
            .unwrap()
            .get(&(socket_path.to_string(), kitty_window_id))
            .cloned()
            .unwrap_or_default())
    }

    async fn send_text_to_socket(
        &self,
        socket_path: &str,
        kitty_window_id: u64,
        text: &str,
    ) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        let formatted = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{}\n", text)
        };

        self.sent_socket_commands.lock().unwrap().push((
            socket_path.to_string(),
            kitty_window_id,
            formatted.clone(),
        ));
        self.sent_commands
            .lock()
            .unwrap()
            .push((kitty_window_id, formatted));
        Ok(())
    }

    async fn send_text(&self, window_id: u64, text: &str) -> Result<(), DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        let formatted = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{}\n", text)
        };

        self.sent_commands
            .lock()
            .unwrap()
            .push((window_id, formatted));
        Ok(())
    }

    async fn spawn_kitty(&self) -> Result<u64, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        self.spawned_count.fetch_add(1, Ordering::SeqCst);
        let id = self.next_spawn_id.fetch_add(1, Ordering::SeqCst);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::models::{KittyForegroundProcess, KittyTab};

    #[tokio::test]
    async fn test_mock_kitty_send_text_appends_newline() {
        let client = MockKittyClient::new();
        client.send_text(42, "cargo check").await.unwrap();

        let sent = client.sent_commands();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, 42);
        assert_eq!(sent[0].1, "cargo check\n");
    }

    #[tokio::test]
    async fn test_mock_kitty_spawn() {
        let client = MockKittyClient::new();
        let id1 = client.spawn_kitty().await.unwrap();
        let id2 = client.spawn_kitty().await.unwrap();

        assert_eq!(id1, 100);
        assert_eq!(id2, 101);
        assert_eq!(client.spawned_count(), 2);
    }

    #[tokio::test]
    async fn test_mock_kitty_injection_failure() {
        let client = MockKittyClient::new();
        client.set_fail_next(DesktopError::KittyInjectionFailed(
            "Socket closed".to_string(),
        ));
        let err = client.send_text(42, "ls").await.unwrap_err();
        assert_eq!(
            err,
            DesktopError::KittyInjectionFailed("Socket closed".to_string())
        );
    }

    #[test]
    fn test_select_kitty_window_prefers_context_then_focused() {
        let os_wins = vec![KittyOsWindow {
            id: 1,
            is_active: true,
            is_focused: true,
            tabs: vec![KittyTab {
                id: 1,
                title: "main".to_string(),
                is_active: true,
                is_focused: true,
                windows: vec![
                    KittyWindow {
                        id: 1,
                        title: "zsh".to_string(),
                        pid: 5001,
                        cwd: "/home/user/Proyectos/navi".to_string(),
                        is_active: true,
                        is_focused: true,
                        in_alternate_screen: false,
                        foreground_processes: vec![KittyForegroundProcess {
                            pid: 5010,
                            cwd: "/home/user/Proyectos/navi".to_string(),
                            cmdline: vec!["cargo".to_string(), "test".to_string()],
                        }],
                    },
                    KittyWindow {
                        id: 2,
                        title: "nvim init.lua".to_string(),
                        pid: 5002,
                        cwd: "/home/user/.config/nvim".to_string(),
                        is_active: false,
                        is_focused: false,
                        in_alternate_screen: true,
                        foreground_processes: vec![KittyForegroundProcess {
                            pid: 5020,
                            cwd: "/home/user/.config/nvim".to_string(),
                            cmdline: vec!["nvim".to_string(), "init.lua".to_string()],
                        }],
                    },
                ],
            }],
        }];

        assert_eq!(select_kitty_window(&os_wins, None).unwrap().id, 1);
        assert_eq!(select_kitty_window(&os_wins, Some("nvim")).unwrap().id, 2);
    }
}
