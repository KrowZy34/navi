use navi::desktop::disambiguate::TerminalDisambiguator;
use navi::desktop::kitty::MockKittyClient;
use navi::desktop::models::{
    KittyForegroundProcess, KittyOsWindow, KittyTab, KittyWindow, NiriWindow,
};
use navi::desktop::neovim::{
    MockNeovimClient, MsgPackValue, NeovimBufferSnapshot, NeovimClient, NeovimScopedEdit,
    UnixNeovimClient,
};
use navi::desktop::niri::MockNiriClient;
use navi::tools::neovim::NeovimToolHandler;
use navi::tools::policy::{PolicyEngine, PolicyLevel, RiskLevel};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::os::unix::net::UnixListener;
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
async fn test_neovim_edit_rejects_missing_expected_file_fail_closed() {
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
            cursor_line: 1,
            cursor_col: 0,
            total_lines: 10,
            start_line: 1,
            end_line: 10,
            lines: vec!["fn main() {}".to_string()],
            diagnostics: vec![],
        },
    ));
    let handler = NeovimToolHandler::new(Arc::clone(&nvim), disambiguator);

    let missing_file_args = serde_json::json!({
        "start_line": 1,
        "end_line": 1,
        "replacement_lines": ["// changed"]
    })
    .to_string();
    let err = handler
        .edit_neovim_buffer(&missing_file_args)
        .await
        .unwrap_err();
    assert!(err.contains("expected_file"));
    assert!(nvim.applied_edits().is_empty());
}

#[tokio::test]
async fn test_two_kitty_tabs_sharing_niri_pid_and_custom_nvim_appname_disambiguation() {
    let pid_base = (std::process::id() as i32) + 50_000;
    let nvim_pid_a = pid_base + 1;
    let nvim_pid_b = pid_base + 2;

    let tmp_dir = std::env::temp_dir().join(format!("navi_nvim_tabs_test_{pid_base}"));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Tab A uses standard `nvim.<pid>.0`; Tab B uses custom NVIM_APPNAME `lazyvim.<pid>.0`
    let sock_a = tmp_dir.join(format!("nvim.{nvim_pid_a}.0"));
    let sock_b = tmp_dir.join(format!("lazyvim.{nvim_pid_b}.0"));
    let _listener_a = UnixListener::bind(&sock_a).unwrap();
    let _listener_b = UnixListener::bind(&sock_b).unwrap();

    // Single Niri Kitty OS window (shared niri_pid = 18240) with TWO tabs running distinct nvim PIDs
    let niri = Arc::new(MockNiriClient::with_windows(vec![NiriWindow {
        id: 14,
        title: Some("kitty".to_string()),
        app_id: Some("kitty".to_string()),
        pid: Some(18240),
        workspace_id: Some(1),
        is_focused: true,
    }]));
    let kitty = Arc::new(MockKittyClient::new());
    kitty.register_pid_socket(
        18240,
        "/tmp/kitty-18240",
        vec![KittyOsWindow {
            id: 1,
            is_active: true,
            is_focused: true,
            tabs: vec![
                KittyTab {
                    id: 1,
                    title: "alpha".to_string(),
                    is_active: true,
                    is_focused: true,
                    windows: vec![KittyWindow {
                        id: 10,
                        title: "nvim alpha.rs".to_string(),
                        pid: 18300,
                        cwd: "/home/user/projects/alpha".to_string(),
                        is_active: true,
                        is_focused: true,
                        in_alternate_screen: true,
                        foreground_processes: vec![KittyForegroundProcess {
                            pid: nvim_pid_a,
                            cwd: "/home/user/projects/alpha".to_string(),
                            cmdline: vec!["nvim".to_string(), "alpha.rs".to_string()],
                        }],
                    }],
                },
                KittyTab {
                    id: 2,
                    title: "beta".to_string(),
                    is_active: false,
                    is_focused: false,
                    windows: vec![KittyWindow {
                        id: 11,
                        title: "nvim beta.rs".to_string(),
                        pid: 18301,
                        cwd: "/home/user/projects/beta".to_string(),
                        is_active: false,
                        is_focused: false,
                        in_alternate_screen: true,
                        foreground_processes: vec![KittyForegroundProcess {
                            pid: nvim_pid_b,
                            cwd: "/home/user/projects/beta".to_string(),
                            cmdline: vec!["nvim".to_string(), "beta.rs".to_string()],
                        }],
                    }],
                },
            ],
        }],
    );

    let disambiguator = Arc::new(TerminalDisambiguator::new(niri, kitty));
    let nvim = Arc::new(UnixNeovimClient::with_search_dirs(vec![tmp_dir.clone()]));
    let handler = NeovimToolHandler::new(nvim, disambiguator);

    let resolved_a = handler.resolve_socket(None, Some("alpha")).await.unwrap();
    assert_eq!(resolved_a, sock_a);

    let resolved_b = handler.resolve_socket(None, Some("beta")).await.unwrap();
    assert_eq!(resolved_b, sock_b);

    let _ = std::fs::remove_dir_all(&tmp_dir);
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
    assert_eq!(edit_decision.risk, RiskLevel::Medium);
    assert!(!edit_decision.allowlist_eligible);
    assert!(edit_decision.command_preview.contains("src/main.rs"));
    assert_eq!(
        reg.classify("edit_neovim_buffer", &edit_args),
        ToolSecurity::Privileged
    );

    // Omitting expected_file must elevate risk to High in PolicyEngine
    let unguarded_args = serde_json::json!({
        "start_line": 2,
        "end_line": 2,
        "replacement_lines": ["    println!(\"hola\");"]
    })
    .to_string();
    let unguarded_decision = policy.evaluate("edit_neovim_buffer", &unguarded_args);
    assert_eq!(unguarded_decision.level, PolicyLevel::Level2ConfirmRequired);
    assert_eq!(unguarded_decision.risk, RiskLevel::High);
    assert!(!unguarded_decision.allowlist_eligible);

    // Direct execution records scoped edit cleanly
    let res = reg.execute("edit_neovim_buffer", &edit_args).await.unwrap();
    assert!(res.contains("reversible con :u"));
    assert_eq!(nvim.applied_edits().len(), 1);
}

#[tokio::test]
async fn test_real_headless_neovim_rpc_read_edit_undo_and_safety_guards_if_installed() {
    let nvim_check = std::process::Command::new("nvim").arg("--version").output();
    if nvim_check.map(|o| !o.status.success()).unwrap_or(true) {
        return; // Neovim not installed in CI runner
    }

    let pid = std::process::id();
    let tmp_dir = std::env::temp_dir().join(format!("navi_nvim_rpc_test_{pid}"));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let sock_path = tmp_dir.join(format!("nvim.{pid}.0"));
    let file_a = tmp_dir.join("sample.rs");
    let file_b = tmp_dir.join("other.rs");
    std::fs::write(&file_a, "fn greet() {\n    println!(\"old\");\n}\n").unwrap();
    std::fs::write(&file_b, "fn untouched() {\n    println!(\"safe\");\n}\n").unwrap();

    let mut child = tokio::process::Command::new("nvim")
        .args([
            "--headless",
            "--clean",
            "--listen",
            &sock_path.to_string_lossy(),
            &file_a.to_string_lossy(),
        ])
        .kill_on_drop(true)
        .spawn()
        .expect("Failed to spawn headless nvim");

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

    // 2. Empty expected_file and mismatched suffix guard must fail closed
    let empty_expected = NeovimScopedEdit {
        start_line: 2,
        end_line: 2,
        replacement_lines: vec!["// nope".to_string()],
        expected_file: None,
    };
    assert!(
        client
            .apply_scoped_edit(&sock_path, &empty_expected)
            .await
            .is_err()
    );

    let wrong_suffix = NeovimScopedEdit {
        start_line: 2,
        end_line: 2,
        replacement_lines: vec!["// nope".to_string()],
        expected_file: Some("mple.rs".to_string()), // partial filename without path boundary!
    };
    assert!(
        client
            .apply_scoped_edit(&sock_path, &wrong_suffix)
            .await
            .is_err()
    );

    // 3. Configure global undolevels=1000 and local undolevels=10, plus an armed OptionSet
    //    autocmd that would switch to other.rs if fired — verifying both option preservation
    //    and noautocmd/captured-handle protection.
    let setup_lua = format!(
        r#"
        vim.go.undolevels = 1000
        vim.bo.undolevels = 10
        vim.cmd("badd {b}")
        local b_handle = vim.fn.bufnr("{b}")
        vim.g.navi_optionset_fired = 0
        vim.api.nvim_create_autocmd("OptionSet", {{
          pattern = "undolevels",
          callback = function()
            vim.g.navi_optionset_fired = (vim.g.navi_optionset_fired or 0) + 1
            vim.api.nvim_set_current_buf(b_handle)
          end
        }})
        "#,
        b = file_b.to_string_lossy().replace('\\', "/")
    );
    client
        .call(
            &sock_path,
            "nvim_exec_lua",
            vec![MsgPackValue::Str(setup_lua), MsgPackValue::Array(vec![])],
        )
        .await
        .unwrap();

    // 4. Apply two consecutive scoped edits on line 2 of sample.rs
    let edit_1 = NeovimScopedEdit {
        start_line: 2,
        end_line: 2,
        replacement_lines: vec!["    println!(\"updated by navi 1\");".to_string()],
        expected_file: Some("sample.rs".to_string()),
    };
    let edit_res_1 = client.apply_scoped_edit(&sock_path, &edit_1).await.unwrap();
    assert!(edit_res_1.modified);
    assert_eq!(edit_res_1.inserted_lines, 1);

    let edit_2 = NeovimScopedEdit {
        start_line: 2,
        end_line: 2,
        replacement_lines: vec!["    println!(\"updated by navi 2\");".to_string()],
        expected_file: Some("sample.rs".to_string()),
    };
    let edit_res_2 = client.apply_scoped_edit(&sock_path, &edit_2).await.unwrap();
    assert!(edit_res_2.modified);

    // Verify global &g:undolevels is STILL 1000, local &l:undolevels is STILL 10,
    // and OptionSet was NOT fired!
    let checks = client
        .call(
            &sock_path,
            "nvim_exec_lua",
            vec![
                MsgPackValue::Str(
                    "return { vim.go.undolevels, vim.bo.undolevels, vim.g.navi_optionset_fired }"
                        .to_string(),
                ),
                MsgPackValue::Array(vec![]),
            ],
        )
        .await
        .unwrap();
    let MsgPackValue::Array(check_vals) = checks else {
        panic!("expected MsgPackValue::Array, got {checks:?}");
    };
    assert_eq!(check_vals[0].as_u64(), Some(1000));
    assert_eq!(check_vals[1].as_u64(), Some(10));
    assert_eq!(check_vals[2].as_u64(), Some(0));

    // Verify distinct undo blocks: 1st `:u` reverts edit_2 -> edit_1; 2nd `:u` reverts edit_1 -> old
    let after_edit_2 = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert!(after_edit_2.file_path.ends_with("sample.rs"));
    assert_eq!(
        after_edit_2.lines[1],
        "    println!(\"updated by navi 2\");"
    );

    client
        .call(
            &sock_path,
            "nvim_command",
            vec![MsgPackValue::Str("undo".to_string())],
        )
        .await
        .unwrap();
    let after_undo_1 = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert_eq!(
        after_undo_1.lines[1],
        "    println!(\"updated by navi 1\");"
    );

    client
        .call(
            &sock_path,
            "nvim_command",
            vec![MsgPackValue::Str("undo".to_string())],
        )
        .await
        .unwrap();
    let after_undo_2 = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert_eq!(after_undo_2.lines[1], "    println!(\"old\");");

    // 5. TOCTOU guard: user switches to other.rs while confirmation is pending;
    //    approving an edit pinned to sample.rs must FAIL CLOSED and leave other.rs untouched!
    client
        .call(
            &sock_path,
            "nvim_command",
            vec![MsgPackValue::Str(format!(
                "buffer {}",
                file_b.to_string_lossy()
            ))],
        )
        .await
        .unwrap();
    let snap_b = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert!(snap_b.file_path.ends_with("other.rs"));
    assert_eq!(snap_b.lines[1], "    println!(\"safe\");");

    assert!(client.apply_scoped_edit(&sock_path, &edit_1).await.is_err());
    let snap_b_after = client.read_active_buffer(&sock_path, 20).await.unwrap();
    assert_eq!(snap_b_after.lines[1], "    println!(\"safe\");");

    let _ = child.kill().await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
