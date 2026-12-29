use navi::cognitive::engine::{CognitiveEngine, MockLlmClient};
use navi::cognitive::traits::{ChatMessage, ToolCall};
use navi::fsm::engine::DaemonFsm;
use navi::fsm::state::{Event, State};
use navi::ipc::{IpcEvent, UnixIpcServer};
use navi::memory::sqlite::SqliteMemoryStore;
use navi::memory::traits::MemoryStore;
use navi::tools::desktop::execute_terminal_command_schema;
use navi::tools::policy::{
    ConfirmationBroker, ConfirmationVerdict, FsmConfirmationGate, PolicyEngine, PolicyLevel,
};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::ToolSecurity;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc};

struct GatedTestStack {
    fsm: Arc<Mutex<DaemonFsm>>,
    broker: Arc<ConfirmationBroker>,
    executed: Arc<AtomicUsize>,
    memory: Arc<SqliteMemoryStore>,
    events: Arc<Mutex<Vec<IpcEvent>>>,
    engine: CognitiveEngine<MockLlmClient, LiveToolRegistry>,
}

fn build_gated_test_stack(
    ttl_secs: u64,
    canned_llm: Vec<Result<ChatMessage, navi::cognitive::CognitiveError>>,
) -> GatedTestStack {
    let (mut fsm, _rx) = DaemonFsm::new(32);
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);
    let fsm = Arc::new(Mutex::new(fsm));

    let broker = Arc::new(ConfirmationBroker::new());
    let events = Arc::new(Mutex::new(Vec::<IpcEvent>::new()));
    let events_cb = Arc::clone(&events);
    let gate = Arc::new(FsmConfirmationGate::new(
        Arc::clone(&fsm),
        Arc::clone(&broker),
        Some(Arc::new(move |ev| {
            if let Ok(mut guard) = events_cb.try_lock() {
                guard.push(ev);
            }
        })),
    ));

    let executed_count = Arc::new(AtomicUsize::new(0));
    let exec_clone = Arc::clone(&executed_count);
    let policy = PolicyEngine::new(vec!["git status".to_string()], ttl_secs);
    let mut registry = LiveToolRegistry::new().with_policy(policy.clone());
    registry.register_tool_sync(
        execute_terminal_command_schema(),
        ToolSecurity::Privileged,
        move |args| {
            exec_clone.fetch_add(1, Ordering::SeqCst);
            Ok(format!("executed: {args}"))
        },
    );

    let memory = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    let memory_audit: Arc<dyn MemoryStore> = Arc::clone(&memory) as Arc<dyn MemoryStore>;

    let llm = MockLlmClient::new(canned_llm);
    let engine = CognitiveEngine::new(llm, registry)
        .with_policy(policy)
        .with_confirmation_gate(gate)
        .with_memory_audit(memory_audit);

    GatedTestStack {
        fsm,
        broker,
        executed: executed_count,
        memory,
        events,
        engine,
    }
}

#[tokio::test]
async fn test_level2_confirmation_approved_via_ipc_executes_and_audits() {
    let tool_call = ChatMessage::assistant_tool_calls(vec![ToolCall {
        id: "call_rm".to_string(),
        name: "execute_terminal_command".to_string(),
        arguments: r#"{"command":"sudo systemctl restart pipewire","context":"navi"}"#.to_string(),
    }]);
    let final_reply = ChatMessage::assistant("PipeWire reiniciado correctamente.");

    let GatedTestStack {
        fsm,
        broker,
        executed,
        memory,
        events,
        engine,
    } = build_gated_test_stack(10, vec![Ok(tool_call), Ok(final_reply)]);

    let turn_id = memory.add_turn("s1", "user", "Reinicia PipeWire").unwrap();

    // Approve via IPC once the pending confirmation appears
    let broker_approve = Arc::clone(&broker);
    let fsm_check = Arc::clone(&fsm);
    tokio::spawn(async move {
        for _ in 0..40 {
            if let Some(pending) = broker_approve.active_pending() {
                assert_eq!(fsm_check.lock().await.state(), State::Confirming);
                assert!(!pending.allowlist_eligible);
                assert!(broker_approve.resolve_ipc(Some(&pending.action_id), true, "dms_popover"));
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    let reply = engine
        .process_with_turn_id(&[], "Reinicia PipeWire", Some(turn_id))
        .await
        .unwrap();

    assert_eq!(reply, "PipeWire reiniciado correctamente.");
    assert_eq!(executed.load(Ordering::SeqCst), 1);
    assert_eq!(fsm.lock().await.state(), State::Thinking);

    // Verify SQLite tool_executions recorded the approved privileged action
    let audits = memory.list_tool_executions().unwrap();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].0, "execute_terminal_command");
    assert_eq!(audits[0].2, "Privileged");
    assert!(audits[0].3);

    // Structured ConfirmationRequested + ConfirmationResolved events must both be emitted
    let emitted = events.lock().await.clone();
    assert!(
        emitted
            .iter()
            .any(|e| matches!(e, IpcEvent::ConfirmationRequested { .. }))
    );
    assert!(
        emitted
            .iter()
            .any(|e| matches!(e, IpcEvent::ConfirmationResolved { approved: true, .. }))
    );
}

#[tokio::test]
async fn test_level2_confirmation_rejected_via_ambiguous_voice_fails_closed() {
    let tool_call = ChatMessage::assistant_tool_calls(vec![ToolCall {
        id: "call_del".to_string(),
        name: "execute_terminal_command".to_string(),
        arguments: r#"{"command":"rm -rf /tmp/demo"}"#.to_string(),
    }]);

    let GatedTestStack {
        fsm,
        broker,
        executed,
        memory,
        events,
        engine,
    } = build_gated_test_stack(10, vec![Ok(tool_call)]);

    let broker_voice = Arc::clone(&broker);
    tokio::spawn(async move {
        for _ in 0..40 {
            if broker_voice.active_pending().is_some() {
                let verdict = broker_voice.resolve_voice("ehh tal vez sí o no");
                assert_eq!(verdict, ConfirmationVerdict::Ambiguous);
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    let reply = engine.process(&[], "Borra /tmp/demo").await.unwrap();
    assert!(reply.contains("cancelada"));
    assert_eq!(
        executed.load(Ordering::SeqCst),
        0,
        "Rejected/ambiguous action MUST NOT execute"
    );
    assert_eq!(fsm.lock().await.state(), State::Idle);

    let audits = memory.list_tool_executions().unwrap();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].2, "Privileged");
    assert!(!audits[0].3);

    let emitted = events.lock().await.clone();
    assert!(emitted.iter().any(|e| matches!(
        e,
        IpcEvent::ConfirmationResolved {
            approved: false,
            ..
        }
    )));
}

#[tokio::test]
async fn test_level2_confirmation_ttl_timeout_fails_closed() {
    let tool_call = ChatMessage::assistant_tool_calls(vec![ToolCall {
        id: "call_timeout".to_string(),
        name: "execute_terminal_command".to_string(),
        arguments: r#"{"command":"reboot"}"#.to_string(),
    }]);

    // 1-second TTL, nobody confirms -> must time out fail-closed
    let GatedTestStack {
        fsm,
        executed,
        memory,
        events,
        engine,
        ..
    } = build_gated_test_stack(1, vec![Ok(tool_call)]);

    let reply = engine.process(&[], "Reinicia la PC").await.unwrap();
    assert!(reply.contains("expirada"));
    assert_eq!(executed.load(Ordering::SeqCst), 0);
    assert_eq!(fsm.lock().await.state(), State::Idle);

    let audits = memory.list_tool_executions().unwrap();
    assert_eq!(audits.len(), 1);
    assert!(audits[0].1.contains("Timed out"));
    assert!(!audits[0].3);

    let emitted = events.lock().await.clone();
    assert!(emitted.iter().any(|e| matches!(
        e,
        IpcEvent::ConfirmationResolved {
            approved: false,
            reason,
            ..
        } if reason == "timeout"
    )));
}

#[tokio::test]
async fn test_ipc_server_pushes_initial_state_and_cached_confirmation_on_connect() {
    let tmp_socket = std::env::temp_dir().join(format!(
        "test_navi_confirm_push_{}.sock",
        std::process::id()
    ));
    let server = UnixIpcServer::new(tmp_socket.clone());
    let (cmd_tx, _cmd_rx) = mpsc::channel(16);
    let (_state_tx, state_rx) = broadcast::channel(16);

    server
        .start(cmd_tx, Arc::new(|| State::Confirming), state_rx)
        .await
        .unwrap();

    // Broadcast a confirmation BEFORE the DMS widget connects
    server.broadcast(IpcEvent::ConfirmationRequested {
        action_id: "act-42".to_string(),
        tool: "execute_terminal_command".to_string(),
        command: "sudo dnf install htop".to_string(),
        target: "Kitty (dev)".to_string(),
        risk: "critical".to_string(),
        reason: "Privileged binary 'sudo'".to_string(),
        ttl_secs: 20,
        allowlist_eligible: false,
    });

    // Newly connecting widget must immediately receive BOTH state_changed AND confirmation_requested
    let stream = UnixStream::connect(&tmp_socket).await.unwrap();
    let (reader, _writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);

    let mut line1 = String::new();
    buf_reader.read_line(&mut line1).await.unwrap();
    let ev1: IpcEvent = serde_json::from_str(line1.trim()).unwrap();
    assert_eq!(
        ev1,
        IpcEvent::StateChanged {
            state: "confirming".to_string(),
            detail: None,
        }
    );

    let mut line2 = String::new();
    buf_reader.read_line(&mut line2).await.unwrap();
    let ev2: IpcEvent = serde_json::from_str(line2.trim()).unwrap();
    assert!(matches!(
        ev2,
        IpcEvent::ConfirmationRequested { action_id, .. } if action_id == "act-42"
    ));

    server.stop().await.unwrap();
}

#[test]
fn test_policy_engine_level_classification_and_allowlist_rules() {
    let policy = PolicyEngine::default();
    assert_eq!(
        policy.evaluate("get_system_stats", "{}").level,
        PolicyLevel::Level0ReadOnly
    );
    assert_eq!(
        policy.evaluate("focus_window", r#"{"id":10}"#).level,
        PolicyLevel::Level1Reversible
    );
    let ssh = policy.evaluate("execute_terminal_command", r#"{"command":"ssh root@host"}"#);
    assert_eq!(ssh.level, PolicyLevel::Level2ConfirmRequired);
    assert!(!ssh.allowlist_eligible);
}
