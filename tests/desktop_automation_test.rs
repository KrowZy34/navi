use navi::desktop::disambiguate::TerminalDisambiguator;
use navi::desktop::kitty::MockKittyClient;
use navi::desktop::models::NiriWindow;
use navi::desktop::niri::MockNiriClient;
use navi::fsm::engine::DaemonFsm;
use navi::fsm::state::{Event, State};
use navi::tools::desktop::DesktopToolHandler;
use navi::tools::registry::MockToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::sync::Arc;

#[allow(clippy::type_complexity)]
fn create_test_desktop() -> (
    Arc<MockNiriClient>,
    Arc<MockKittyClient>,
    Arc<TerminalDisambiguator<MockNiriClient, MockKittyClient>>,
    DesktopToolHandler<MockNiriClient, MockKittyClient>,
) {
    let windows = vec![
        NiriWindow {
            id: 10,
            title: Some("dotfiles — zsh".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(1),
            is_focused: true, // Focused Kitty on WS 1
        },
        NiriWindow {
            id: 20,
            title: Some("navi — nvim".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(2),
            is_focused: false,
        },
        NiriWindow {
            id: 30,
            title: Some("Web Browser".to_string()),
            app_id: Some("firefox".to_string()),
            pid: None,
            workspace_id: Some(1),
            is_focused: false,
        },
    ];

    let niri = Arc::new(MockNiriClient::with_windows(windows));
    let kitty = Arc::new(MockKittyClient::new());
    let disambiguator = Arc::new(TerminalDisambiguator::new(
        Arc::clone(&niri),
        Arc::clone(&kitty),
    ));
    let handler = DesktopToolHandler::new(Arc::clone(&disambiguator), Arc::clone(&niri));

    (niri, kitty, disambiguator, handler)
}

#[tokio::test]
async fn test_safe_terminal_command_execution() {
    let (_niri, kitty, _disambiguator, handler) = create_test_desktop();

    let args = serde_json::json!({
        "command": "cargo test"
    })
    .to_string();

    let res = handler.execute_terminal_command(&args).await.unwrap();
    assert!(res.contains("cargo test"));
    assert!(res.contains("10")); // Targeted focused window ID 10

    let sent = kitty.sent_commands();
    assert_eq!(sent, vec![(10, "cargo test\n".to_string())]);
}

#[tokio::test]
async fn test_privileged_terminal_command_confirmation() {
    let registry = MockToolRegistry::new();
    let (mut fsm, _rx) = DaemonFsm::new(16);

    // Initial state: Idle -> Listening -> Thinking
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    let cmd = "sudo systemctl restart pipewire";
    let args = serde_json::json!({ "command": cmd }).to_string();

    // Security barrier classification
    let sec = registry.classify("execute_terminal_command", &args);
    assert_eq!(sec, ToolSecurity::Privileged);

    // Gated by ConfirmationRequired
    fsm.dispatch(Event::ConfirmationRequired {
        command: cmd.to_string(),
        target: "Kitty (ID 10)".to_string(),
    })
    .unwrap();
    assert_eq!(fsm.state(), State::Confirming);

    // User verbal confirmation "Sí" -> Event::Confirmed -> State::Thinking
    fsm.dispatch(Event::Confirmed).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    // Execution allowed
    let out = registry
        .execute("execute_terminal_command", &args)
        .await
        .unwrap();
    assert!(out.contains(cmd));

    // Thinking finishes -> ResponseReady -> Speaking
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);
}

#[tokio::test]
async fn test_privileged_terminal_command_rejection() {
    let registry = MockToolRegistry::new();
    let (mut fsm, _rx) = DaemonFsm::new(16);

    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    let cmd = "rm -rf /home/user/navi";
    let args = serde_json::json!({ "command": cmd }).to_string();

    let sec = registry.classify("execute_terminal_command", &args);
    assert_eq!(sec, ToolSecurity::Privileged);

    fsm.dispatch(Event::ConfirmationRequired {
        command: cmd.to_string(),
        target: "Terminal".to_string(),
    })
    .unwrap();
    assert_eq!(fsm.state(), State::Confirming);

    // User rejects "No" -> Event::Rejected -> State::Idle
    fsm.dispatch(Event::Rejected).unwrap();
    assert_eq!(fsm.state(), State::Idle);
}

#[tokio::test]
async fn test_window_inspection_tools() {
    let (_niri, _kitty, _disambiguator, handler) = create_test_desktop();

    // Focused window
    let focused = handler.get_focused_window().await.unwrap();
    assert!(focused.contains("dotfiles — zsh"));
    assert!(focused.contains("\"is_focused\":true"));

    // List windows
    let list = handler.list_windows().await.unwrap();
    assert!(list.contains("dotfiles — zsh"));
    assert!(list.contains("navi — nvim"));
    assert!(list.contains("firefox"));

    // Switch workspace
    let ws_args = serde_json::json!({ "workspace": 3 }).to_string();
    let ws_res = handler.switch_workspace(&ws_args).await.unwrap();
    assert_eq!(ws_res, "Cambiado al espacio de trabajo 3");

    // Focus window
    let foc_args = serde_json::json!({ "id": 20 }).to_string();
    let foc_res = handler.focus_window(&foc_args).await.unwrap();
    assert_eq!(foc_res, "Ventana 20 enfocada con éxito");
}

#[tokio::test]
async fn test_three_tier_disambiguation_end_to_end() {
    // 1. Tier 1: Focused window
    let (_niri, kitty, disambiguator, _) = create_test_desktop();
    let id_focused = disambiguator.resolve_target(None).await.unwrap();
    assert_eq!(id_focused, 10);

    // 2. Tier 2: Title context match (unfocus all first)
    let windows_unfocused = vec![
        NiriWindow {
            id: 101,
            title: Some("dotfiles — zsh".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(1),
            is_focused: false,
        },
        NiriWindow {
            id: 202,
            title: Some("navi — nvim".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(2),
            is_focused: false,
        },
    ];
    let niri2 = Arc::new(MockNiriClient::with_windows(windows_unfocused));
    let dis2 = TerminalDisambiguator::new(niri2, Arc::clone(&kitty));

    let id_context = dis2.resolve_target(Some("navi")).await.unwrap();
    assert_eq!(id_context, 202);

    // 3. Tier 3: Lowest workspace tie-breaker
    let windows_tie = vec![
        NiriWindow {
            id: 303,
            title: Some("Terminal".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(3),
            is_focused: false,
        },
        NiriWindow {
            id: 404,
            title: Some("Terminal".to_string()),
            app_id: Some("kitty".to_string()),
            pid: None,
            workspace_id: Some(1), // Lowest workspace
            is_focused: false,
        },
    ];
    let niri3 = Arc::new(MockNiriClient::with_windows(windows_tie));
    let dis3 = TerminalDisambiguator::new(niri3, Arc::clone(&kitty));

    let id_tie = dis3.resolve_target(None).await.unwrap();
    assert_eq!(id_tie, 404);

    // 4. Fallback: Spawns new Kitty when none exist
    let niri4 = Arc::new(MockNiriClient::new()); // No windows
    let dis4 = TerminalDisambiguator::new(niri4, Arc::clone(&kitty));

    let id_spawned = dis4.resolve_target(None).await.unwrap();
    assert!(id_spawned >= 100);
}
