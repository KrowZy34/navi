use navi::desktop::disambiguate::TerminalDisambiguator;
use navi::desktop::kitty::MockKittyClient;
use navi::desktop::neovim::{
    MockNeovimClient, MsgPackValue, NeovimBufferSnapshot, NeovimClient, NeovimScopedEdit,
    UnixNeovimClient,
};
use navi::desktop::niri::MockNiriClient;
use navi::tools::neovim::NeovimToolHandler;
use navi::tools::policy::{PolicyEngine, PolicyLevel};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn test_neovim_handler_reports_clean_error_when_no_socket_active() {
    let niri = Arc::new(MockNiriClient::new());
    let kitty = Arc::new(MockKittyClient::new());
    let disambiguator = Arc::new(TerminalDisambiguator::new(niri, kitty));
    let nvim = Arc::new(MockNeovimClient::new());
    let handler = NeovimToolHandler::new(nvim, disambiguator);

    let err = handler.read_neovim_buffer("{}").await.unwrap_err();
    assert!(err.contains("No active Neovim RPC socket found"));
}

#[tokio::test]
async fn test_neovim_tools_policy_tiers_and_registry_wiring() {
    let niri = Arc::new(MockNiriClient::new());
    let kitty = Arc::new(MockKittyClient::new());
    let disambiguator = Arc::new(TerminalDisambiguator::new(niri, kitty));
    let nvim = Arc::new(MockNeovimClient::with_socket_and_snapshot(
        PathBuf::from("/run/user/1000/nvim.4242.0"),
        NeovimBufferSnapshot {
            socket_path: "/run/user/1000/nvim.4242.0".to_string(),
            file_path: "/home/user/Proyectos/navi/src/main.rs".to_string(),
            filetype: "rust".to_string(),
            modified: false,
            cursor_line: 12,
            cursor_col: 4,
            total_lines: 50,
            start_line: 1,
            end_line: 42,
            lines: vec!["fn main() {".to_string()],
            diagnostics: vec![],
        },
    ));
    let handler = Arc::new(NeovimToolHandler::new(Arc::clone(&nvim), disambiguator));

    let policy = PolicyEngine::default();
    let mut reg = LiveToolRegistry::new().with_policy(policy.clone());
    reg.register_neovim_tools(handler);

    // Level 0: read_neovim_buffer is immediately safe
    assert_eq!(
        policy.evaluate("read_neovim_buffer", "{}").level,
        PolicyLevel::Level0ReadOnly
    );
    assert_eq!(reg.classify("read_neovim_buffer", "{}"), ToolSecurity::Safe);
    let snap = reg.execute("read_neovim_buffer", "{}").await.unwrap();
    assert!(snap.contains("src/main.rs"));
    assert!(snap.contains("\"filetype\":\"rust\""));

    // Level 2: edit_neovim_buffer requires explicit confirmation and cannot be auto-allowlisted
    let edit_args = serde_json::json!({
        "start_line": 2,
        "end_line": 2,
        "replacement_lines": ["    println!(\"hola\");"],
        "expected_file": "src/main.rs"
    })
    .to_string();
    let edit_decision = policy.evaluate("edit_neovim_buffer", &edit_args);
    assert_eq!(edit_decision.level, PolicyLevel::Level2ConfirmRequired);
    assert!(!edit_decision.allowlist_eligible);
    assert!(edit_decision.command_preview.contains("src/main.rs"));
    assert_eq!(
        reg.classify("edit_neovim_buffer", &edit_args),
        ToolSecurity::Privileged
    );

    // Direct execution records scoped edit cleanly
    let res = reg.execute("edit_neovim_buffer", &edit_args).await.unwrap();
    assert!(res.contains("reversible con :u"));
    assert_eq!(nvim.applied_edits().len(), 1);
}

#[tokio::test]
async fn test_real_headless_neovim_rpc_read_edit_and_undo_if_installed() {
    let nvim_check = std::process::Command::new("nvim").arg("--version").output();
    if nvim_check.map(|o| !o.status.success()).unwrap_or(true) {
        return; // Neovim not installed in CI runner
    }

    let pid = std::process::id();
    let tmp_dir = std::env::temp_dir().join(format!("navi_nvim_rpc_test_{pid}"));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let sock_path = tmp_dir.join(format!("nvim.{pid}.0"));
    let file_path = tmp_dir.join("sample.rs");
    std::fs::write(&file_path, "fn greet() {\n    println!(\"old\");\n}\n").unwrap();

    let mut child = tokio::process::Command::new("nvim")
        .args([
            "--headless",
            "--clean",
            "--listen",
            &sock_path.to_string_lossy(),
            &file_path.to_string_lossy(),
        ])
        .kill_on_drop(true)
        .spawn()
        .expect("Failed to spawn headless nvim");

    // Wait for Neovim to bind its RPC socket
    let mut ready = false;
    for _ in 0..50 {
        if sock_path.exists() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(ready, "Headless Neovim did not create RPC socket");

    let client = UnixNeovimClient::with_search_dirs(vec![tmp_dir.clone()]);
    let discovered = client.discover_sockets(&[pid as i32]);
    assert!(discovered.contains(&sock_path));

    // 1. Level 0 read_active_buffer over real MsgPack-RPC
    let snap = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert!(snap.file_path.ends_with("sample.rs"));
    assert_eq!(snap.filetype, "rust");
    assert_eq!(snap.total_lines, 3);
    assert_eq!(snap.lines[1], "    println!(\"old\");");

    // 2. Wrong expected_file guard must reject cleanly without modifying buffer
    let wrong_edit = NeovimScopedEdit {
        start_line: 2,
        end_line: 2,
        replacement_lines: vec!["    println!(\"wrong\");".to_string()],
        expected_file: Some("other.rs".to_string()),
    };
    assert!(
        client
            .apply_scoped_edit(&sock_path, &wrong_edit)
            .await
            .is_err()
    );

    // 3. Apply valid scoped edit on line 2
    let edit = NeovimScopedEdit {
        start_line: 2,
        end_line: 2,
        replacement_lines: vec!["    println!(\"updated by navi\");".to_string()],
        expected_file: Some("sample.rs".to_string()),
    };
    let edit_res = client.apply_scoped_edit(&sock_path, &edit).await.unwrap();
    assert!(edit_res.modified);
    assert_eq!(edit_res.inserted_lines, 1);

    let after_edit = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert_eq!(after_edit.lines[1], "    println!(\"updated by navi\");");

    // 4. Native Neovim undo (`:u`) must atomically restore original line 2
    client
        .call(
            &sock_path,
            "nvim_command",
            vec![MsgPackValue::Str("undo".to_string())],
        )
        .await
        .unwrap();
    let after_undo = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert_eq!(after_undo.lines[1], "    println!(\"old\");");

    let _ = child.kill().await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
