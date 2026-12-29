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
