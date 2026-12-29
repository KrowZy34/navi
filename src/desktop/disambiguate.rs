use crate::desktop::error::DesktopError;
use crate::desktop::kitty::select_kitty_window;
use crate::desktop::models::{KittyTerminalSummary, NiriWindow, ResolvedKittyTarget};
use crate::desktop::traits::{KittyClient, NiriClient};
use std::sync::Arc;

/// Truncates text to the trailing `max_chars` characters while preserving UTF-8 boundaries.
pub fn truncate_tail(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    let skip = char_count - max_chars;
    let byte_idx = text.char_indices().nth(skip).map(|(i, _)| i).unwrap_or(0);
    format!("...[truncated]\n{}", &text[byte_idx..])
}

/// Three-tier terminal disambiguation engine matching Niri Kitty windows 1-to-1
/// to `/tmp/kitty-<pid>` sockets and Kitty's internal window IDs via `kitty @ ls`.
pub struct TerminalDisambiguator<N: NiriClient, K: KittyClient> {
    niri: Arc<N>,
    kitty: Arc<K>,
}

impl<N: NiriClient, K: KittyClient> TerminalDisambiguator<N, K> {
    pub fn new(niri: Arc<N>, kitty: Arc<K>) -> Self {
        Self { niri, kitty }
    }

    fn select_niri_kitty<'a>(
        kitty_windows: &'a [NiriWindow],
        context: Option<&str>,
    ) -> Option<&'a NiriWindow> {
        if kitty_windows.is_empty() {
            return None;
        }

        // Tier 1: Compositor-focused Kitty window (unless context explicitly names another window)
        if let Some(ctx) = context {
            let query = ctx.trim().to_lowercase();
            if !query.is_empty()
                && let Some(matched) = kitty_windows.iter().find(|w| {
                    w.title
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&query)
                })
            {
                return Some(matched);
            }
        }

        if let Some(focused) = kitty_windows.iter().find(|w| w.is_focused) {
            return Some(focused);
        }

        // Tier 3: Lowest workspace ID tie-breaker
        kitty_windows
            .iter()
            .min_by_key(|w| (w.workspace_id.unwrap_or(u64::MAX), w.id))
    }

    /// Resolves the target Niri Kitty window ID (spawning Kitty if none exist).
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
            return self.kitty.spawn_kitty().await;
        }

        Ok(Self::select_niri_kitty(&kitty_windows, context)
            .map(|w| w.id)
            .unwrap_or(kitty_windows[0].id))
    }

    /// Resolves both the Niri window/PID and Kitty's internal window ID behind `/tmp/kitty-<pid>`.
    pub async fn resolve_kitty_target(
        &self,
        context: Option<&str>,
    ) -> Result<ResolvedKittyTarget, DesktopError> {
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
            let spawned_pid = self.kitty.spawn_kitty().await?;
            let socket_path = self.kitty.resolve_socket_for_pid(spawned_pid as i32);
            let kitty_window_id = if let Some(ref sock) = socket_path {
                self.kitty
                    .list_windows(sock)
                    .await
                    .ok()
                    .and_then(|os_wins| select_kitty_window(&os_wins, context).map(|w| w.id))
                    .unwrap_or(1)
            } else {
                spawned_pid
            };
            return Ok(ResolvedKittyTarget {
                niri_window_id: spawned_pid,
                niri_pid: Some(spawned_pid as i32),
                socket_path,
                kitty_window_id,
            });
        }

        let selected = Self::select_niri_kitty(&kitty_windows, context).unwrap();
        let socket_path = selected
            .pid
            .and_then(|pid| self.kitty.resolve_socket_for_pid(pid));

        let kitty_window_id = if let Some(ref sock) = socket_path {
            let os_wins = self.kitty.list_windows(sock).await?;
            select_kitty_window(&os_wins, context)
                .map(|w| w.id)
                .ok_or_else(|| {
                    DesktopError::TargetUnavailable(format!(
                        "No Kitty sub-window found on socket '{}'",
                        sock
                    ))
                })?
        } else {
            selected.id
        };

        Ok(ResolvedKittyTarget {
            niri_window_id: selected.id,
            niri_pid: selected.pid,
            socket_path,
            kitty_window_id,
        })
    }

    /// Lists all active Kitty instances matched by Niri PID to live Kitty socket metadata.
    pub async fn list_terminals(&self) -> Result<Vec<KittyTerminalSummary>, DesktopError> {
        let windows = self.niri.list_windows().await?;
        let mut summaries = Vec::new();

        for win in windows.into_iter().filter(|w| {
            w.app_id
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains("kitty")
        }) {
            let socket_path = win
                .pid
                .and_then(|pid| self.kitty.resolve_socket_for_pid(pid));

            if let Some(ref sock) = socket_path
                && let Ok(os_wins) = self.kitty.list_windows(sock).await
            {
                for os_win in os_wins {
                    for tab in os_win.tabs {
                        for kw in tab.windows {
                            let fg_cmd = kw
                                .foreground_processes
                                .first()
                                .map(|p| p.cmdline.join(" "))
                                .unwrap_or_default();
                            let fg_pids: Vec<i32> =
                                kw.foreground_processes.iter().map(|p| p.pid).collect();
                            summaries.push(KittyTerminalSummary {
                                niri_window_id: win.id,
                                niri_pid: win.pid,
                                workspace_id: win.workspace_id,
                                socket_path: Some(sock.clone()),
                                kitty_window_id: Some(kw.id),
                                title: kw.title,
                                cwd: kw.cwd,
                                foreground_cmd: fg_cmd,
                                foreground_pids: fg_pids,
                                is_focused: win.is_focused && kw.is_focused,
                            });
                        }
                    }
                }
            } else {
                summaries.push(KittyTerminalSummary {
                    niri_window_id: win.id,
                    niri_pid: win.pid,
                    workspace_id: win.workspace_id,
                    socket_path,
                    kitty_window_id: None,
                    title: win.title.unwrap_or_default(),
                    cwd: String::new(),
                    foreground_cmd: String::new(),
                    foreground_pids: Vec::new(),
                    is_focused: win.is_focused,
                });
            }
        }

        Ok(summaries)
    }

    /// Reads visible or scrollback text from a PID-matched Kitty terminal via `kitty @ get-text`.
    pub async fn read_screen(
        &self,
        context: Option<&str>,
        extent: &str,
        max_chars: usize,
    ) -> Result<String, DesktopError> {
        let target = self.resolve_kitty_target(context).await?;
        let sock = target.socket_path.ok_or_else(|| {
            DesktopError::TargetUnavailable(format!(
                "No Kitty remote control socket found for Niri window {} (PID {:?})",
                target.niri_window_id, target.niri_pid
            ))
        })?;

        let raw = self
            .kitty
            .get_text(&sock, target.kitty_window_id, extent)
            .await?;
        Ok(truncate_tail(&raw, max_chars))
    }

    /// Injects a terminal command string into the resolved target Kitty window,
    /// preferring `--to unix:/tmp/kitty-<pid>` + Kitty internal window ID when available.
    pub async fn execute_command(
        &self,
        cmd: &str,
        context: Option<&str>,
    ) -> Result<String, DesktopError> {
        let target = self.resolve_kitty_target(context).await?;
        if let Some(ref sock) = target.socket_path {
            self.kitty
                .send_text_to_socket(sock, target.kitty_window_id, cmd)
                .await?;
            Ok(format!(
                "Comando '{}' enviado a Kitty (Niri ID {}, Kitty ID {}, socket {})",
                cmd, target.niri_window_id, target.kitty_window_id, sock
            ))
        } else {
            self.kitty.send_text(target.niri_window_id, cmd).await?;
            Ok(format!(
                "Comando '{}' enviado a Kitty (ID {})",
                cmd, target.niri_window_id
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::kitty::MockKittyClient;
    use crate::desktop::models::{KittyOsWindow, KittyTab, KittyWindow, NiriWindow};
    use crate::desktop::niri::MockNiriClient;

    #[tokio::test]
    async fn test_disambiguate_tier1_focused_kitty() {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("Kitty WS1".to_string()),
                app_id: Some("kitty".to_string()),
                pid: None,
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 20,
                title: Some("Kitty WS2".to_string()),
                app_id: Some("kitty".to_string()),
                pid: None,
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty);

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
                pid: None,
                workspace_id: Some(1),
                is_focused: false,
            },
            NiriWindow {
                id: 20,
                title: Some("navi — nvim".to_string()),
                app_id: Some("kitty".to_string()),
                pid: None,
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty);

        let target = disambiguator.resolve_target(Some("navi")).await.unwrap();
        assert_eq!(target, 20);
    }

    #[tokio::test]
    async fn test_disambiguate_tier3_lowest_workspace_tie_breaker() {
        let windows = vec![
            NiriWindow {
                id: 30,
                title: Some("Terminal".to_string()),
                app_id: Some("kitty".to_string()),
                pid: None,
                workspace_id: Some(3),
                is_focused: false,
            },
            NiriWindow {
                id: 20,
                title: Some("Terminal".to_string()),
                app_id: Some("kitty".to_string()),
                pid: None,
                workspace_id: Some(1),
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, kitty);

        let target = disambiguator.resolve_target(None).await.unwrap();
        assert_eq!(target, 20);
    }

    #[tokio::test]
    async fn test_disambiguate_fallback_spawns_when_no_kitty() {
        let windows = vec![NiriWindow {
            id: 99,
            title: Some("Browser".to_string()),
            app_id: Some("firefox".to_string()),
            pid: Some(999),
            workspace_id: Some(1),
            is_focused: true,
        }];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, Arc::clone(&kitty));

        let target = disambiguator.resolve_target(None).await.unwrap();
        assert_eq!(target, 100);
        assert_eq!(kitty.spawned_count(), 1);
    }

    #[tokio::test]
    async fn test_disambiguate_execute_command() {
        let windows = vec![NiriWindow {
            id: 42,
            title: Some("Terminal".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(1),
            is_focused: true,
        }];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = TerminalDisambiguator::new(niri, Arc::clone(&kitty));

        let res = disambiguator
            .execute_command("git status", None)
            .await
            .unwrap();
        assert!(res.contains("git status"));
        assert!(res.contains("42"));

        let sent = kitty.sent_commands();
        assert_eq!(sent, vec![(42, "git status\n".to_string())]);
    }

    #[tokio::test]
    async fn test_disambiguate_pid_matched_socket_and_read_screen() {
        let windows = vec![NiriWindow {
            id: 42,
            title: Some("navi — zsh".to_string()),
            app_id: Some("kitty".to_string()),
            pid: Some(7777),
            workspace_id: Some(1),
            is_focused: true,
        }];
        let niri = Arc::new(MockNiriClient::with_windows(windows));
        let kitty = Arc::new(MockKittyClient::new());
        kitty.register_pid_socket(
            7777,
            "/tmp/kitty-7777",
            vec![KittyOsWindow {
                id: 1,
                is_active: true,
                is_focused: true,
                tabs: vec![KittyTab {
                    id: 1,
                    title: "navi".to_string(),
                    is_active: true,
                    is_focused: true,
                    windows: vec![KittyWindow {
                        id: 3, // Internal Kitty window ID differs from Niri ID 42!
                        title: "navi — zsh".to_string(),
                        pid: 7780,
                        cwd: "/home/user/Proyectos/navi".to_string(),
                        is_active: true,
                        is_focused: true,
                        in_alternate_screen: false,
                        foreground_processes: vec![],
                    }],
                }],
            }],
        );
        kitty.set_screen_text("/tmp/kitty-7777", 3, "test result: ok. 149 passed");

        let dis = TerminalDisambiguator::new(niri, Arc::clone(&kitty));
        let screen = dis.read_screen(None, "screen", 2000).await.unwrap();
        assert_eq!(screen, "test result: ok. 149 passed");

        let out = dis.execute_command("cargo check", None).await.unwrap();
        assert!(out.contains("/tmp/kitty-7777"));
        assert!(out.contains("Kitty ID 3"));
        assert_eq!(
            kitty.sent_socket_commands(),
            vec![(
                "/tmp/kitty-7777".to_string(),
                3,
                "cargo check\n".to_string()
            )]
        );
    }

    #[test]
    fn test_truncate_tail_preserves_utf8() {
        let s = "línea 1\nlínea 2\n¡ñandú!";
        let t = truncate_tail(s, 7);
        assert!(t.ends_with("¡ñandú!"));
    }
}
