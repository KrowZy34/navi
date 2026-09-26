use crate::desktop::error::DesktopError;
use crate::desktop::traits::{KittyClient, NiriClient};
use std::sync::Arc;

/// Three-tier terminal disambiguation engine selecting target Kitty instances.
pub struct TerminalDisambiguator<N: NiriClient, K: KittyClient> {
    niri: Arc<N>,
    kitty: Arc<K>,
}

impl<N: NiriClient, K: KittyClient> TerminalDisambiguator<N, K> {
    pub fn new(niri: Arc<N>, kitty: Arc<K>) -> Self {
        Self { niri, kitty }
    }

    /// Resolves the target Kitty window ID using the three-tier hierarchy:
    /// - Tier 1: Currently focused Kitty window.
    /// - Tier 2: Unfocused Kitty window whose title contains context keyword.
    /// - Tier 3: Kitty window on lowest-indexed workspace.
    /// - Fallback: Spawns a new Kitty instance if zero terminals exist.
    pub async fn resolve_target(&self, context: Option<&str>) -> Result<u64, DesktopError> {
        let windows = self.niri.list_windows().await?;

        let kitty_windows: Vec<_> = windows
            .into_iter()
            .filter(|w| {
                w.app_id
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains("kitty")
            })
            .collect();

        if kitty_windows.is_empty() {
            // Fallback: spawn new instance
            return self.kitty.spawn_kitty().await;
        }

        // Tier 1: Compositor-focused Kitty window
        if let Some(focused) = kitty_windows.iter().find(|w| w.is_focused) {
            return Ok(focused.id);
        }

        // Tier 2: Window title match against context keyword
        if let Some(ctx) = context {
            let query = ctx.trim().to_lowercase();
            if !query.is_empty() {
                for w in &kitty_windows {
                    if w.title
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&query)
                    {
                        return Ok(w.id);
                    }
                }
            }
        }

        // Tier 3: Lowest workspace ID tie-breaker
        let mut sorted = kitty_windows;
        sorted.sort_by_key(|w| (w.workspace_id.unwrap_or(u64::MAX), w.id));

        Ok(sorted[0].id)
    }

    /// Injects a terminal command string into the resolved target Kitty window.
    pub async fn execute_command(
        &self,
        cmd: &str,
        context: Option<&str>,
    ) -> Result<String, DesktopError> {
        let target_id = self.resolve_target(context).await?;
        self.kitty.send_text(target_id, cmd).await?;
        Ok(format!(
            "Comando '{}' enviado a Kitty (ID {})",
            cmd, target_id
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::kitty::MockKittyClient;
    use crate::desktop::models::NiriWindow;
    use crate::desktop::niri::MockNiriClient;

    #[tokio::test]
    async fn test_disambiguate_tier1_focused_kitty() {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("Kitty WS1".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(1),
                is_focused: true, // Focused!
            },
            NiriWindow {
                id: 20,
                title: Some("Kitty WS2".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty.clone());

        let target = disambiguator.resolve_target(None).await.unwrap();
        assert_eq!(target, 10);
    }

    #[tokio::test]
    async fn test_disambiguate_tier2_title_context_match() {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("dotfiles — zsh".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(1),
                is_focused: false,
            },
            NiriWindow {
                id: 20,
                title: Some("teto-assistant — nvim".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty.clone());

        // Context matches window 20
        let target = disambiguator
            .resolve_target(Some("teto-assistant"))
            .await
            .unwrap();
        assert_eq!(target, 20);
    }

    #[tokio::test]
    async fn test_disambiguate_tier3_lowest_workspace_tie_breaker() {
        let windows = vec![
            NiriWindow {
                id: 30,
                title: Some("Terminal".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(3),
                is_focused: false,
            },
            NiriWindow {
                id: 20,
                title: Some("Terminal".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(1), // Lowest workspace!
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty.clone());

        let target = disambiguator.resolve_target(None).await.unwrap();
        assert_eq!(target, 20);
    }

    #[tokio::test]
    async fn test_disambiguate_fallback_spawns_when_no_kitty() {
        // No kitty windows, only a browser
        let windows = vec![NiriWindow {
            id: 99,
            title: Some("Browser".to_string()),
            app_id: Some("firefox".to_string()),
            workspace_id: Some(1),
            is_focused: true,
        }];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty.clone());

        let target = disambiguator.resolve_target(None).await.unwrap();
        assert_eq!(target, 100); // MockKittyClient first spawn ID
        assert_eq!(kitty.spawned_count(), 1);
    }

    #[tokio::test]
    async fn test_disambiguate_execute_command() {
        let windows = vec![NiriWindow {
            id: 42,
            title: Some("Terminal".to_string()),
            app_id: Some("kitty".to_string()),
            workspace_id: Some(1),
            is_focused: true,
        }];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty.clone());

        let res = disambiguator
            .execute_command("git status", None)
            .await
            .unwrap();
        assert!(res.contains("git status"));
        assert!(res.contains("42"));

        let sent = kitty.sent_commands();
        assert_eq!(sent, vec![(42, "git status\n".to_string())]);
    }
}
