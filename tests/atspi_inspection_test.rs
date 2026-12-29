use navi::desktop::atspi::{AtspiNode, MockAtspiClient};
use navi::desktop::models::NiriWindow;
use navi::desktop::niri::MockNiriClient;
use navi::tools::atspi::AtspiToolHandler;
use navi::tools::policy::{PolicyEngine, PolicyLevel};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::sync::Arc;

fn make_node(depth: usize, role: &str, name: &str) -> AtspiNode {
    AtspiNode {
        depth,
        role: role.to_string(),
        name: name.to_string(),
        description: String::new(),
        text: None,
        focused: false,
        selected: false,
        active: false,
        showing: true,
        checked: false,
    }
}

#[tokio::test]
async fn test_atspi_dolphin_qt_extracts_active_path_tabs_selected_items_and_policy_level0() {
    let niri = Arc::new(MockNiriClient::with_windows(vec![
        NiriWindow {
            id: 21,
            title: Some("navi — Dolphin".to_string()),
            app_id: Some("org.kde.dolphin".to_string()),
            pid: Some(4120),
            workspace_id: Some(1),
            is_focused: true,
        },
        NiriWindow {
            id: 22,
            title: Some("Hollow Knight".to_string()),
            app_id: Some("steam_app_367520".to_string()),
            pid: Some(9876),
            workspace_id: Some(2),
            is_focused: false,
        },
    ]));

    let atspi = Arc::new(MockAtspiClient::new());
    let mut tab_navi = make_node(2, "page tab", "navi");
    tab_navi.selected = true;
    tab_navi.active = true;

    let mut path_bar = make_node(2, "text", "Location");
    path_bar.text = Some("/home/edward/Proyectos/navi".to_string());

    let mut selected_file = make_node(3, "list item", "Cargo.toml");
    selected_file.selected = true;
    selected_file.focused = true;

    let other_file = make_node(3, "list item", "README.md");

    // Hidden background tab path MUST NOT leak into active_paths
    let mut hidden_path = make_node(2, "text", "Old Location");
    hidden_path.text = Some("/tmp/hidden_background_tab".to_string());
    hidden_path.showing = false;

    atspi.register_pid_tree(
        4120,
        "dolphin",
        vec![
            make_node(0, "application", "dolphin"),
            make_node(1, "frame", "navi — Dolphin"),
            tab_navi,
            path_bar,
            hidden_path,
            selected_file,
            other_file,
        ],
    );

    let handler = Arc::new(AtspiToolHandler::new(Arc::clone(&niri), Arc::clone(&atspi)));
    let policy = PolicyEngine::default();
    assert_eq!(
        policy.evaluate("inspect_ui_accessibility", "{}").level,
        PolicyLevel::Level0ReadOnly
    );

    let mut reg = LiveToolRegistry::new().with_policy(policy);
    reg.register_atspi_tools(handler);
    assert_eq!(
        reg.classify("inspect_ui_accessibility", "{}"),
        ToolSecurity::Safe
    );

    // 1. Focused Dolphin inspection returns structured path, tab, selected item & focus
    let out = reg.execute("inspect_ui_accessibility", "{}").await.unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(parsed["available"], true);
    assert_eq!(parsed["app_name"], "dolphin");
    assert_eq!(parsed["active_tabs"][0], "navi");
    assert_eq!(parsed["active_paths"][0], "/home/edward/Proyectos/navi");
    assert!(!out.contains("/tmp/hidden_background_tab"));
    assert_eq!(parsed["selected_items"][0], "Cargo.toml");
    assert!(
        parsed["focused_element"]
            .as_str()
            .unwrap()
            .contains("Cargo.toml")
    );

    // 2. Vulkan/OpenGL game without AT-SPI2 returns graceful fallback hint to inspect_window_visual
    let game_out = reg
        .execute(
            "inspect_ui_accessibility",
            r#"{"window_query":"Hollow Knight"}"#,
        )
        .await
        .unwrap();
    let game_json: serde_json::Value = serde_json::from_str(&game_out).unwrap();
    assert_eq!(game_json["available"], false);
    assert_eq!(game_json["fallback_tool"], "inspect_window_visual");
    assert_eq!(game_json["app_id"], "steam_app_367520");

    // 3. Invalid explicit window_id fails closed without querying AT-SPI2
    let before_calls = atspi.queried_pids().len();
    assert!(
        reg.execute("inspect_ui_accessibility", r#"{"window_id":-1}"#)
            .await
            .is_err()
    );
    assert!(
        reg.execute("inspect_ui_accessibility", r#"{"window_id":"abc"}"#)
            .await
            .is_err()
    );
    assert_eq!(atspi.queried_pids().len(), before_calls);
}

#[tokio::test]
async fn test_atspi_redacts_password_fields_and_bounds_deep_or_massive_trees() {
    let niri = Arc::new(MockNiriClient::with_windows(vec![NiriWindow {
        id: 30,
        title: Some("Unlock Vault — GTK".to_string()),
        app_id: Some("org.gnome.Prompt".to_string()),
        pid: Some(5555),
        workspace_id: Some(1),
        is_focused: true,
    }]));

    let atspi = Arc::new(MockAtspiClient::new());
    let mut pwd = make_node(2, "password text", "Master Password");
    pwd.text = Some("SuperSecretPassword123!".to_string());
    pwd.focused = true;

    let mut nodes = vec![
        make_node(0, "application", "gnome-prompt"),
        make_node(1, "dialog", "Unlock Vault"),
        pwd,
    ];

    // Add 140 extra nodes including deep nodes exceeding max_depth = 4
    for i in 0..140 {
        let depth = if i < 20 { 2 } else { 8 };
        nodes.push(make_node(
            depth,
            "label",
            &format!("Visible UI label number {i} with some descriptive text"),
        ));
    }

    atspi.register_pid_tree(5555, "gnome-prompt", nodes);

    let handler = AtspiToolHandler::new(niri, atspi);
    let out = handler
        .inspect_ui_accessibility(r#"{"max_depth":4,"max_nodes":30}"#)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();

    assert_eq!(parsed["available"], true);
    assert_eq!(parsed["truncated"], true);
    assert!(parsed["nodes_visited"].as_u64().unwrap() <= 30);
    // Raw password MUST NEVER appear anywhere in the serialized output!
    assert!(!out.contains("SuperSecretPassword123!"));
    assert!(out.contains("[REDACTED]"));
}

#[tokio::test]
async fn test_atspi_shared_pid_selects_exact_window_or_fails_gracefully_when_ambiguous() {
    // Two Dolphin windows sharing the EXACT SAME PID (4120)
    let niri = Arc::new(MockNiriClient::with_windows(vec![
        NiriWindow {
            id: 50,
            title: Some("Alpha — Dolphin".to_string()),
            app_id: Some("org.kde.dolphin".to_string()),
            pid: Some(4120),
            workspace_id: Some(1),
            is_focused: true,
        },
        NiriWindow {
            id: 51,
            title: Some("Beta — Dolphin".to_string()),
            app_id: Some("org.kde.dolphin".to_string()),
            pid: Some(4120),
            workspace_id: Some(2),
            is_focused: false,
        },
        NiriWindow {
            id: 52,
            title: Some("Unmatched Title — Dolphin".to_string()),
            app_id: Some("org.kde.dolphin".to_string()),
            pid: Some(4120),
            workspace_id: Some(3),
            is_focused: false,
        },
    ]));

    let atspi = Arc::new(MockAtspiClient::new());

    let mut path_alpha = make_node(2, "text", "Location");
    path_alpha.text = Some("/home/edward/alpha".to_string());
    let mut path_beta = make_node(2, "text", "Location");
    path_beta.text = Some("/home/edward/beta".to_string());

    atspi.register_pid_tree(
        4120,
        "dolphin",
        vec![
            make_node(0, "application", "dolphin"),
            make_node(1, "frame", "Alpha — Dolphin"),
            path_alpha,
            make_node(1, "frame", "Beta — Dolphin"),
            path_beta,
        ],
    );

    let handler = AtspiToolHandler::new(niri, atspi);

    // 1. Selecting window 50 returns ONLY Alpha's subtree (never Beta!)
    let alpha_out = handler
        .inspect_ui_accessibility(r#"{"window_id":50}"#)
        .await
        .unwrap();
    let alpha_json: serde_json::Value = serde_json::from_str(&alpha_out).unwrap();
    assert_eq!(alpha_json["available"], true);
    assert_eq!(alpha_json["active_paths"][0], "/home/edward/alpha");
    assert!(!alpha_out.contains("/home/edward/beta"));

    // 2. Selecting window 51 returns ONLY Beta's subtree (never Alpha!)
    let beta_out = handler
        .inspect_ui_accessibility(r#"{"window_id":51}"#)
        .await
        .unwrap();
    let beta_json: serde_json::Value = serde_json::from_str(&beta_out).unwrap();
    assert_eq!(beta_json["available"], true);
    assert_eq!(beta_json["active_paths"][0], "/home/edward/beta");
    assert!(!beta_out.contains("/home/edward/alpha"));

    // 3. Selecting window 52 (shared PID with no matching AT-SPI2 frame) returns graceful unavailable!
    let ambig_out = handler
        .inspect_ui_accessibility(r#"{"window_id":52}"#)
        .await
        .unwrap();
    let ambig_json: serde_json::Value = serde_json::from_str(&ambig_out).unwrap();
    assert_eq!(ambig_json["available"], false);
    assert_eq!(ambig_json["fallback_tool"], "inspect_window_visual");
}

#[test]
fn test_atspi_unified_summary_budget_bounds_all_fields_combined() {
    use navi::desktop::atspi::{AtspiInspectOptions, summarize_atspi_nodes};

    // 12 selected items each 220 chars long would exceed 2400 chars if selected_items weren't budgeted!
    let mut nodes = Vec::new();
    for i in 0..12 {
        let mut item = make_node(
            2,
            "list item",
            &format!("Selected item {i:02} {}", "x".repeat(200)),
        );
        item.selected = true;
        nodes.push(item);
    }

    let opts = AtspiInspectOptions {
        max_summary_chars: 1000,
        ..AtspiInspectOptions::default()
    };
    let snap = summarize_atspi_nodes("dolphin", 4120, &nodes, false, &opts);
    assert!(snap.truncated);
    assert!(
        snap.total_summary_chars() <= 1000,
        "Unified summary chars {} exceeded budget 1000",
        snap.total_summary_chars()
    );
}

fn write_fake_busctl_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct TempDirGuard(std::path::PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_temp_dir(prefix: &str) -> TempDirGuard {
    let uniq = format!(
        "navi_atspi_{prefix}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(uniq);
    std::fs::create_dir_all(&dir).unwrap();
    TempDirGuard(dir)
}

#[tokio::test]
async fn test_busctl_cache_fast_path_hydrates_text_and_skips_passwords_and_hidden_nodes() {
    use navi::desktop::atspi::{AtspiClient, AtspiInspectOptions, BusctlAtspiClient};

    let tmp = make_temp_dir("cache_hydrate");
    let violation_file = tmp.0.join("forbidden_gettext_called");

    // AT-SPI2 state bits: SHOWING = 25 (33554432), FOCUSED = 12 (4096), VISIBLE = 30 (1073741824)
    let showing = 1u32 << 25;
    let showing_focused = (1u32 << 25) | (1u32 << 12);
    let visible_only = 1u32 << 30;

    let script = format!(
        r#"#!/usr/bin/env sh
args="$*"
case "$args" in
  *"org.a11y.Bus GetAddress"*)
    printf '%s\n' '{{"type":"s","data":["unix:path=/tmp/fake-atspi"]}}'
    ;;
  *"org.a11y.atspi.Registry /org/a11y/atspi/accessible/root org.a11y.atspi.Accessible GetChildren"*)
    printf '%s\n' '{{"type":"a(so)","data":[[[":1.42","/org/a11y/atspi/accessible/root"]]]}}'
    ;;
  *"GetConnectionUnixProcessID s :1.42"*)
    printf '%s\n' '{{"type":"u","data":[4242]}}'
    ;;
  *":1.42 /org/a11y/atspi/accessible/root org.freedesktop.DBus.Properties GetAll s org.a11y.atspi.Accessible"*)
    printf '%s\n' '{{"type":"a{{sv}}","data":[{{"Name":{{"type":"s","data":"gtk-files"}},"Description":{{"type":"s","data":""}},"ChildCount":{{"type":"i","data":1}}}}]}}'
    ;;
  *":1.42 /org/a11y/atspi/cache org.a11y.atspi.Cache GetItems"*)
    printf '%s\n' '{{"type":"a((so)(so)(so)iiassusau)","data":[[
      [[":1.42","/org/a11y/atspi/accessible/root"],[":1.42","/org/a11y/atspi/accessible/root"],["",""],0,1,["org.a11y.atspi.Accessible"],"gtk-files",75,"",[0,0]],
      [[":1.42","/org/a11y/atspi/accessible/win1"],[":1.42","/org/a11y/atspi/accessible/root"],[":1.42","/org/a11y/atspi/accessible/root"],0,4,["org.a11y.atspi.Accessible"],"navi — Files",23,"",[{showing},0]],
      [[":1.42","/org/a11y/atspi/accessible/loc"],[":1.42","/org/a11y/atspi/accessible/root"],[":1.42","/org/a11y/atspi/accessible/win1"],0,0,["org.a11y.atspi.Accessible","org.a11y.atspi.Text"],"Location",79,"",[{showing},0]],
      [[":1.42","/org/a11y/atspi/accessible/search"],[":1.42","/org/a11y/atspi/accessible/root"],[":1.42","/org/a11y/atspi/accessible/win1"],1,0,["org.a11y.atspi.Accessible","org.a11y.atspi.Text"],"Search",61,"",[{showing_focused},0]],
      [[":1.42","/org/a11y/atspi/accessible/pwd"],[":1.42","/org/a11y/atspi/accessible/root"],[":1.42","/org/a11y/atspi/accessible/win1"],2,0,["org.a11y.atspi.Accessible","org.a11y.atspi.Text"],"Master Password",40,"",[{showing},0]],
      [[":1.42","/org/a11y/atspi/accessible/hidden"],[":1.42","/org/a11y/atspi/accessible/root"],[":1.42","/org/a11y/atspi/accessible/win1"],3,0,["org.a11y.atspi.Accessible","org.a11y.atspi.Text"],"Old Location",79,"",[{visible_only},0]]
    ]]}}'
    ;;
  *":1.42 /org/a11y/atspi/accessible/loc org.a11y.atspi.Text GetText"*)
    printf '%s\n' '{{"type":"s","data":["/home/edward/Proyectos/navi"]}}'
    ;;
  *":1.42 /org/a11y/atspi/accessible/search org.a11y.atspi.Text GetText"*)
    printf '%s\n' '{{"type":"s","data":["Cargo.toml"]}}'
    ;;
  *":1.42 /org/a11y/atspi/accessible/pwd org.a11y.atspi.Text GetText"*)
    echo "pwd" > "{violation}"
    exit 1
    ;;
  *":1.42 /org/a11y/atspi/accessible/hidden org.a11y.atspi.Text GetText"*)
    echo "hidden" > "{violation}"
    exit 1
    ;;
  *)
    exit 1
    ;;
esac
"#,
        violation = violation_file.display()
    );

    let bin = write_fake_busctl_script(&tmp.0, "fake_busctl_cache.sh", &script);
    let client = BusctlAtspiClient::new().with_busctl_bin(bin.to_string_lossy());

    let snap = client
        .inspect_pid(4242, Some("gtk-files"), AtspiInspectOptions::default())
        .await
        .expect("Cache fast path with Text.GetText hydration must succeed");

    assert_eq!(snap.active_paths, vec!["/home/edward/Proyectos/navi"]);
    assert_eq!(
        snap.focused_element.as_deref(),
        Some("[text] Search: Cargo.toml")
    );
    assert!(
        snap.visible_items
            .iter()
            .any(|v| v.contains("[password-text] [REDACTED]"))
    );
    assert!(
        !snap
            .visible_items
            .iter()
            .any(|v| v.contains("Old Location")),
        "Hidden VISIBLE-only entry must not appear in visible_items"
    );
    assert!(
        !violation_file.exists(),
        "Text.GetText must NEVER be invoked for password-text or hidden non-showing controls"
    );
}

#[tokio::test]
async fn test_busctl_shared_pid_fails_closed_on_failed_window_name_read_and_duplicate_titles() {
    use navi::desktop::atspi::{AtspiClient, AtspiInspectOptions, BusctlAtspiClient};
    use navi::desktop::error::DesktopError;

    let tmp = make_temp_dir("shared_pid_fail_closed");

    // Scenario A: w1 GetAll fails while w2 returns "Alpha — Dolphin". Must NOT treat w2 as unique!
    let script_failed_read = r#"#!/usr/bin/env sh
args="$*"
case "$args" in
  *"org.a11y.Bus GetAddress"*)
    printf '%s\n' '{"type":"s","data":["unix:path=/tmp/fake-atspi"]}'
    ;;
  *"org.a11y.atspi.Registry /org/a11y/atspi/accessible/root org.a11y.atspi.Accessible GetChildren"*)
    printf '%s\n' '{"type":"a(so)","data":[[[":1.50","/org/a11y/atspi/accessible/root"]]]}'
    ;;
  *"GetConnectionUnixProcessID s :1.50"*)
    printf '%s\n' '{"type":"u","data":[5050]}'
    ;;
  *":1.50 /org/a11y/atspi/accessible/root org.freedesktop.DBus.Properties GetAll s org.a11y.atspi.Accessible"*)
    printf '%s\n' '{"type":"a{sv}","data":[{"Name":{"type":"s","data":"dolphin"},"Description":{"type":"s","data":""},"ChildCount":{"type":"i","data":2}}]}'
    ;;
  *":1.50 /org/a11y/atspi/cache org.a11y.atspi.Cache GetItems"*)
    exit 1
    ;;
  *":1.50 /org/a11y/atspi/accessible/root org.a11y.atspi.Accessible GetChildren"*)
    printf '%s\n' '{"type":"a(so)","data":[[[":1.50","/org/a11y/atspi/accessible/w1"],[":1.50","/org/a11y/atspi/accessible/w2"]]]}'
    ;;
  *":1.50 /org/a11y/atspi/accessible/w1 org.freedesktop.DBus.Properties GetAll"*)
    exit 1
    ;;
  *":1.50 /org/a11y/atspi/accessible/w2 org.freedesktop.DBus.Properties GetAll"*)
    printf '%s\n' '{"type":"a{sv}","data":[{"Name":{"type":"s","data":"Alpha — Dolphin"},"Description":{"type":"s","data":""},"ChildCount":{"type":"i","data":0}}]}'
    ;;
  *"GetState"*)
    printf '%s\n' '{"type":"au","data":[[33554432,0]]}'
    ;;
  *)
    exit 1
    ;;
esac
"#;

    let bin_a = write_fake_busctl_script(&tmp.0, "fake_busctl_failed_name.sh", script_failed_read);
    let client_a = BusctlAtspiClient::new().with_busctl_bin(bin_a.to_string_lossy());
    let err_a = client_a
        .inspect_pid(
            5050,
            Some("dolphin"),
            AtspiInspectOptions {
                window_title: Some("Alpha — Dolphin".to_string()),
                shared_pid: true,
                ..AtspiInspectOptions::default()
            },
        )
        .await
        .expect_err("Shared-PID lookup MUST fail closed when any candidate window GetAll fails");
    assert!(matches!(err_a, DesktopError::AtspiUnavailable(_)));

    // Scenario B: both w1 and w2 succeed with duplicate title "Alpha — Dolphin". Must stay ambiguous!
    let script_dup_titles = script_failed_read.replace(
        "*\":1.50 /org/a11y/atspi/accessible/w1 org.freedesktop.DBus.Properties GetAll\"*)\n    exit 1",
        "*\":1.50 /org/a11y/atspi/accessible/w1 org.freedesktop.DBus.Properties GetAll\"*)\n    printf '%s\\n' '{\"type\":\"a{sv}\",\"data\":[{\"Name\":{\"type\":\"s\",\"data\":\"Alpha — Dolphin\"},\"Description\":{\"type\":\"s\",\"data\":\"\"},\"ChildCount\":{\"type\":\"i\",\"data\":0}}]}'",
    );
    let bin_b = write_fake_busctl_script(&tmp.0, "fake_busctl_dup_titles.sh", &script_dup_titles);
    let client_b = BusctlAtspiClient::new().with_busctl_bin(bin_b.to_string_lossy());
    let err_b = client_b
        .inspect_pid(
            5050,
            Some("dolphin"),
            AtspiInspectOptions {
                window_title: Some("Alpha — Dolphin".to_string()),
                shared_pid: true,
                ..AtspiInspectOptions::default()
            },
        )
        .await
        .expect_err("Duplicate titles under shared PID MUST remain ambiguous");
    assert!(matches!(err_b, DesktopError::AtspiUnavailable(_)));
}

#[tokio::test]
async fn test_busctl_top_level_exceeding_child_limit_fails_shared_pid_and_marks_unscoped_truncated()
{
    use navi::desktop::atspi::{AtspiClient, AtspiInspectOptions, BusctlAtspiClient};
    use navi::desktop::error::DesktopError;

    let tmp = make_temp_dir("top_level_over_limit");

    let children_json: String = (1..=41)
        .map(|i| format!(r#"[":1.60","/org/a11y/atspi/accessible/w{i}"]"#))
        .collect::<Vec<_>>()
        .join(",");

    let script = format!(
        r#"#!/usr/bin/env sh
args="$*"
case "$args" in
  *"org.a11y.Bus GetAddress"*)
    printf '%s\n' '{{"type":"s","data":["unix:path=/tmp/fake-atspi"]}}'
    ;;
  *"org.a11y.atspi.Registry /org/a11y/atspi/accessible/root org.a11y.atspi.Accessible GetChildren"*)
    printf '%s\n' '{{"type":"a(so)","data":[[[":1.60","/org/a11y/atspi/accessible/root"]]]}}'
    ;;
  *"GetConnectionUnixProcessID s :1.60"*)
    printf '%s\n' '{{"type":"u","data":[6060]}}'
    ;;
  *":1.60 /org/a11y/atspi/accessible/root org.freedesktop.DBus.Properties GetAll s org.a11y.atspi.Accessible"*)
    printf '%s\n' '{{"type":"a{{sv}}","data":[{{"Name":{{"type":"s","data":"dolphin"}},"Description":{{"type":"s","data":""}},"ChildCount":{{"type":"i","data":41}}}}]}}'
    ;;
  *":1.60 /org/a11y/atspi/cache org.a11y.atspi.Cache GetItems"*)
    exit 1
    ;;
  *":1.60 /org/a11y/atspi/accessible/root org.a11y.atspi.Accessible GetChildren"*)
    printf '%s\n' '{{"type":"a(so)","data":[[{children_json}]]}}'
    ;;
  *"GetRoleName"*)
    printf '%s\n' '{{"type":"s","data":["frame"]}}'
    ;;
  *":1.60 /org/a11y/atspi/accessible/w1 org.freedesktop.DBus.Properties GetAll"*|*":1.60 /org/a11y/atspi/accessible/w41 org.freedesktop.DBus.Properties GetAll"*)
    printf '%s\n' '{{"type":"a{{sv}}","data":[{{"Name":{{"type":"s","data":"Target — Dolphin"}},"Description":{{"type":"s","data":""}},"ChildCount":{{"type":"i","data":0}}}}]}}'
    ;;
  *"org.freedesktop.DBus.Properties GetAll"*)
    printf '%s\n' '{{"type":"a{{sv}}","data":[{{"Name":{{"type":"s","data":"Other — Dolphin"}},"Description":{{"type":"s","data":""}},"ChildCount":{{"type":"i","data":0}}}}]}}'
    ;;
  *"GetState"*)
    printf '%s\n' '{{"type":"au","data":[[33554432,0]]}}'
    ;;
  *"GetInterfaces"*)
    printf '%s\n' '{{"type":"as","data":[["org.a11y.atspi.Accessible"]]}}'
    ;;
  *)
    exit 1
    ;;
esac
"#
    );

    let bin = write_fake_busctl_script(&tmp.0, "fake_busctl_41_wins.sh", &script);
    let client = BusctlAtspiClient::new().with_busctl_bin(bin.to_string_lossy());

    // 1. Shared PID with 41 top-level windows (> 40 limit) MUST fail closed instead of dropping w41
    let err = client
        .inspect_pid(
            6060,
            Some("dolphin"),
            AtspiInspectOptions {
                window_title: Some("Target — Dolphin".to_string()),
                shared_pid: true,
                ..AtspiInspectOptions::default()
            },
        )
        .await
        .expect_err("Shared PID with >40 top-level windows MUST return AtspiUnavailable");
    assert!(matches!(err, DesktopError::AtspiUnavailable(_)));

    // 2. Unscoped (!shared_pid) traversal with 41 top-level windows MUST record truncated = true
    // even when max_nodes (80) and max_summary_chars (2400) are not exceeded!
    let snap = client
        .inspect_pid(
            6060,
            Some("dolphin"),
            AtspiInspectOptions {
                max_nodes: 80,
                shared_pid: false,
                ..AtspiInspectOptions::default()
            },
        )
        .await
        .expect("Unscoped traversal should succeed while recording truncation");
    assert_eq!(snap.nodes_visited, 41);
    assert!(
        snap.truncated,
        "Dropping top-level children past MAX_ATSPI_CHILDREN_PER_NODE must set truncated = true"
    );
}
