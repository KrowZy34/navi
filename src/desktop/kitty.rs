use crate::desktop::error::DesktopError;
use crate::desktop::traits::KittyClient;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub struct CliKittyClient;

impl Default for CliKittyClient {
    fn default() -> Self {
        Self::new()
    }
}

impl CliKittyClient {
    pub fn new() -> Self {
        Self
    }
}

impl KittyClient for CliKittyClient {
    async fn send_text(&self, window_id: u64, text: &str) -> Result<(), DesktopError> {
        let match_arg = format!("id:{}", window_id);
        let command_payload = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{}\n", text)
        };

        let output = tokio::process::Command::new("kitty")
            .args(["@", "send-text", "--match", &match_arg, &command_payload])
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

        // Give compositor a small grace period to register window
        tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
        Ok(pid as u64)
    }
}

pub struct MockKittyClient {
    sent_commands: Mutex<Vec<(u64, String)>>,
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
            sent_commands: Mutex::new(Vec::new()),
            spawned_count: AtomicUsize::new(0),
            next_spawn_id: AtomicU64::new(100),
            fail_next: Mutex::new(None),
        }
    }

    pub fn set_fail_next(&self, error: DesktopError) {
        *self.fail_next.lock().unwrap() = Some(error);
    }

    pub fn sent_commands(&self) -> Vec<(u64, String)> {
        self.sent_commands.lock().unwrap().clone()
    }

    pub fn spawned_count(&self) -> usize {
        self.spawned_count.load(Ordering::SeqCst)
    }
}

impl KittyClient for MockKittyClient {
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
}
