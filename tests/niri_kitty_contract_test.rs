use navi::desktop::disambiguate::TerminalDisambiguator;
use navi::desktop::kitty::{CliKittyClient, MockKittyClient, select_kitty_window};
use navi::desktop::models::{KittyOsWindow, NiriWindow, NiriWorkspace};
use navi::desktop::niri::{MockNiriClient, resolve_workspace};
use navi::desktop::traits::KittyClient;
use navi::tools::desktop::DesktopToolHandler;
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::collections::HashSet;
use std::sync::Arc;

/// Exact structural payload matching `niri msg --json workspaces` on Niri 26.04.
const NIRI_26_WORKSPACES_JSON: &str = r#"[
  {
    "id": 1,
    "idx": 1,
    "name": "dev",
    "output": "eDP-1",
    "is_urgent": false,
    "is_active": true,
    "is_focused": true,
    "active_window_id": 14
  },
  {
    "id": 2,
    "idx": 2,
    "name": null,
    "output": "eDP-1",
    "is_urgent": false,
    "is_active": false,
    "is_focused": false,
    "active_window_id": 22
  }
]"#;

/// Exact structural payload matching `niri msg --json windows` on Niri 26.04.
const NIRI_26_WINDOWS_JSON: &str = r#"[
  {
    "id": 14,
    "title": "navi — cargo test",
    "app_id": "kitty",
    "pid": 18240,
    "workspace_id": 1,
    "is_focused": true,
    "is_floating": false,
    "is_urgent": false,
    "layout": { "pos_in_scrolling_layout": [1, 1] },
    "focus_timestamp": { "secs": 1000, "nanos": 0 }
  },
  {
    "id": 22,
    "title": "GitHub — Zen Browser",
    "app_id": "zen",
    "pid": 19002,
    "workspace_id": 2,
    "is_focused": false,
    "is_floating": false,
    "is_urgent": false,
    "layout": { "pos_in_scrolling_layout": [1, 1] },
    "focus_timestamp": { "secs": 900, "nanos": 0 }
  }
]"#;

/// Exact structural payload matching `kitty @ --to unix:/tmp/kitty-<pid> ls`.
const KITTY_LS_JSON: &str = r#"[
  {
    "id": 1,
    "is_active": true,
    "is_focused": true,
    "wm_class": "kitty",
    "wm_name": "kitty",
    "tabs": [
      {
        "id": 1,
        "title": "navi",
        "is_active": true,
        "is_focused": true,
        "windows": [
          {
            "id": 5,
            "title": "navi — zsh",
            "pid": 18255,
            "cwd": "/home/user/Proyectos/navi",
            "is_active": true,
            "is_focused": true,
            "is_self": false,
            "in_alternate_screen": false,
            "foreground_processes": [
              {
                "pid": 18400,
                "cwd": "/home/user/Proyectos/navi",
                "cmdline": ["cargo", "test"]
              }
            ]
          },
          {
            "id": 6,
            "title": "nvim src/main.rs",
            "pid": 18299,
            "cwd": "/home/user/Proyectos/navi",
            "is_active": false,
            "is_focused": false,
            "is_self": false,
            "in_alternate_screen": true,
            "foreground_processes": [
              {
                "pid": 18450,
                "cwd": "/home/user/Proyectos/navi",
                "cmdline": ["nvim", "src/main.rs"]
              }
            ]
          }
        ]
      }
    ]
  }
]"#;

#[test]
fn test_niri_26_04_json_contract_and_three_tier_workspace_resolution() {
    let workspaces: Vec<NiriWorkspace> =
        serde_json::from_str(NIRI_26_WORKSPACES_JSON).expect("Niri 26.04 workspaces must parse");
    let windows: Vec<NiriWindow> =
        serde_json::from_str(NIRI_26_WINDOWS_JSON).expect("Niri 26.04 windows must parse");

    assert_eq!(workspaces.len(), 2);
    assert_eq!(workspaces[0].output.as_deref(), Some("eDP-1"));
    assert_eq!(windows[0].pid, Some(18240));

    // Tier 1: Name
    let m1 = resolve_workspace(&workspaces, &windows, "dev").unwrap();
    assert_eq!(m1.workspace.idx, 1);
    assert_eq!(m1.matched_by, "name");

    // Tier 2: Index
    let m2 = resolve_workspace(&workspaces, &windows, "2").unwrap();
    assert_eq!(m2.workspace.id, 2);
    assert_eq!(m2.matched_by, "index");

    // Tier 3: Semantic window content (`app_id` or `title`)
    let m3 = resolve_workspace(&workspaces, &windows, "github").unwrap();
    assert_eq!(m3.workspace.idx, 2);
    assert_eq!(m3.matched_by, "window_content");
}

#[tokio::test]
async fn test_kitty_ls_contract_and_live_tool_registry_end_to_end() {
    let workspaces: Vec<NiriWorkspace> = serde_json::from_str(NIRI_26_WORKSPACES_JSON).unwrap();
    let windows: Vec<NiriWindow> = serde_json::from_str(NIRI_26_WINDOWS_JSON).unwrap();
    let kitty_os_wins: Vec<KittyOsWindow> =
        serde_json::from_str(KITTY_LS_JSON).expect("Kitty ls JSON must parse");

    assert_eq!(select_kitty_window(&kitty_os_wins, None).unwrap().id, 5);
    assert_eq!(
        select_kitty_window(&kitty_os_wins, Some("nvim"))
            .unwrap()
            .id,
        6
    );

    let niri = Arc::new(MockNiriClient::with_state(windows, workspaces));
    let kitty = Arc::new(MockKittyClient::new());
    kitty.register_pid_socket(18240, "/tmp/kitty-18240", kitty_os_wins);
    kitty.set_screen_text(
        "/tmp/kitty-18240",
        5,
        "Finished dev profile\ntest result: ok. 155 passed",
    );

    let disambiguator = Arc::new(TerminalDisambiguator::new(
        Arc::clone(&niri),
        Arc::clone(&kitty),
    ));
    let desktop_handler = Arc::new(DesktopToolHandler::new(
        Arc::clone(&disambiguator),
        Arc::clone(&niri),
    ));

    let mut registry = LiveToolRegistry::new();
    registry.register_system_tools();
    registry.register_desktop_tools(desktop_handler);

    // Every registered schema name must be strictly unique
    let schemas = registry.schemas();
    let unique_names: HashSet<&str> = schemas.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(schemas.len(), unique_names.len());
    assert!(unique_names.contains("list_workspaces"));
    assert!(unique_names.contains("read_terminal_screen"));
    assert!(unique_names.contains("list_kitty_terminals"));
    assert!(unique_names.contains("control_volume"));
    assert!(unique_names.contains("control_media"));

    // Read screen resolves Niri PID 18240 -> /tmp/kitty-18240 -> Kitty internal ID 5 (NOT Niri ID 14!)
    let screen = registry
        .execute("read_terminal_screen", r#"{"extent":"screen"}"#)
        .await
        .unwrap();
    assert!(screen.contains("155 passed"));

    // Terminal command injection routes to /tmp/kitty-18240 + Kitty internal ID 5
    assert_eq!(
        registry.classify("execute_terminal_command", r#"{"command":"git status"}"#),
        ToolSecurity::Safe
    );
    assert_eq!(
        registry.classify(
            "execute_terminal_command",
            r#"{"command":"git status; rm -rf /"}"#
        ),
        ToolSecurity::Privileged
    );
    let exec_out = registry
        .execute("execute_terminal_command", r#"{"command":"git status"}"#)
        .await
        .unwrap();
    assert!(exec_out.contains("/tmp/kitty-18240"));
    assert!(exec_out.contains("Kitty ID 5"));
    assert_eq!(
        kitty.sent_socket_commands(),
        vec![(
            "/tmp/kitty-18240".to_string(),
            5,
            "git status\n".to_string()
        )]
    );

    // Semantic workspace switch resolves "zen" -> workspace index 2
    let ws_out = registry
        .execute("switch_workspace", r#"{"query":"zen"}"#)
        .await
        .unwrap();
    assert!(ws_out.contains("window_content"));
    assert_eq!(niri.switched_workspaces(), vec![2]);

    // List terminals returns enriched PID + cwd + foreground_cmd metadata
    let terms_json = registry
        .execute("list_kitty_terminals", "{}")
        .await
        .unwrap();
    assert!(terms_json.contains("/tmp/kitty-18240"));
    assert!(terms_json.contains("cargo test"));
}

#[tokio::test]
async fn test_live_local_kitty_socket_ls_if_present() {
    let Ok(entries) = std::fs::read_dir("/tmp") else {
        return;
    };
    let sock = entries.flatten().map(|e| e.path()).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("kitty-"))
    });

    let Some(sock_path) = sock else {
        return; // No live Kitty sockets in CI runner
    };

    let client = CliKittyClient::new();
    let sock_str = sock_path.to_string_lossy();
    let os_wins = client
        .list_windows(&sock_str)
        .await
        .expect("Live Kitty socket ls must parse cleanly");
    assert!(
        !os_wins.is_empty(),
        "Expected at least one Kitty OS window on live socket {sock_str}"
    );
}
