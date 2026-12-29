use navi::fsm::engine::DaemonFsm;
use navi::fsm::state::{Event, State};
use navi::ipc::{IpcCommand, IpcEvent, IpcResponse, IpcServer, UnixIpcServer};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc};

#[tokio::test]
async fn test_ipc_socket_bind_and_stale_cleanup() {
    let tmp_socket =
        std::env::temp_dir().join(format!("test_stale_ipc_{}.sock", std::process::id()));
    // Create stale socket file
    std::fs::write(&tmp_socket, b"stale data").unwrap();
    assert!(tmp_socket.exists());

    let server = UnixIpcServer::new(tmp_socket.clone());
    let (cmd_tx, _cmd_rx) = mpsc::channel(16);
    let (_state_tx, state_rx) = broadcast::channel(16);

    server
        .start(cmd_tx, Arc::new(|| State::Idle), state_rx)
        .await
        .unwrap();

    assert!(server.is_running());
    assert!(tmp_socket.exists());

    server.stop().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!server.is_running());
    assert!(!tmp_socket.exists());
}

#[tokio::test]
async fn test_ipc_broadcast_on_fsm_transition() {
    let tmp_socket =
        std::env::temp_dir().join(format!("test_broadcast_{}.sock", std::process::id()));
    let (fsm, state_rx) = DaemonFsm::new(32);
    let fsm_state = Arc::new(Mutex::new(fsm));

    let server = UnixIpcServer::new(tmp_socket.clone());
    let (cmd_tx, _cmd_rx) = mpsc::channel(16);

    let fsm_clone = Arc::clone(&fsm_state);
    server
        .start(
            cmd_tx,
            Arc::new(move || {
                // Return synchronous current state
                State::Idle
            }),
            state_rx,
        )
        .await
        .unwrap();

    let stream = UnixStream::connect(&tmp_socket).await.unwrap();
    let (reader, _writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();

    // 0. Initial state pushed immediately on connect
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let init_event: IpcEvent = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        init_event,
        IpcEvent::StateChanged {
            state: "idle".to_string(),
            detail: None,
        }
    );

    // 1. Transition: Idle -> Listening
    {
        let mut locked = fsm_clone.lock().await;
        locked.dispatch(Event::WakeWordDetected).unwrap();
    }

    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let event: IpcEvent = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        event,
        IpcEvent::StateChanged {
            state: "listening".to_string(),
            detail: None,
        }
    );

    // 2. Transition: Listening -> Thinking
    {
        let mut locked = fsm_clone.lock().await;
        locked.dispatch(Event::SpeechEnd).unwrap();
    }

    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let event2: IpcEvent = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        event2,
        IpcEvent::StateChanged {
            state: "thinking".to_string(),
            detail: None,
        }
    );

    server.stop().await.unwrap();
}

#[tokio::test]
async fn test_ipc_inbound_trigger_wake_and_get_state() {
    let tmp_socket = std::env::temp_dir().join(format!("test_inbound_{}.sock", std::process::id()));
    let (fsm, state_rx) = DaemonFsm::new(32);
    let _fsm_state = Arc::new(Mutex::new(fsm));

    let server = UnixIpcServer::new(tmp_socket.clone());
    let (cmd_tx, mut cmd_rx) = mpsc::channel(16);

    server
        .start(
            cmd_tx,
            Arc::new(move || {
                // Since this runs synchronously in client handler:
                // For test purposes, returns Idle
                State::Idle
            }),
            state_rx,
        )
        .await
        .unwrap();

    let stream = UnixStream::connect(&tmp_socket).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();

    // Consume pushed initial state
    buf_reader.read_line(&mut line).await.unwrap();

    // Test get_state
    writer
        .write_all(b"{\"command\":\"get_state\"}\n")
        .await
        .unwrap();
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let resp: IpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        resp,
        IpcResponse::Ok {
            status: "ok".to_string(),
            state: Some("idle".to_string()),
        }
    );

    // Test trigger_wake command
    writer
        .write_all(b"{\"command\":\"trigger_wake\"}\n")
        .await
        .unwrap();
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let resp_wake: IpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        resp_wake,
        IpcResponse::Ok {
            status: "ok".to_string(),
            state: None,
        }
    );

    let cmd = cmd_rx.recv().await.unwrap();
    assert_eq!(cmd, IpcCommand::TriggerWake);

    // Test cancel command
    writer
        .write_all(b"{\"command\":\"cancel\"}\n")
        .await
        .unwrap();
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let resp_cancel: IpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        resp_cancel,
        IpcResponse::Ok {
            status: "ok".to_string(),
            state: None
        }
    );

    let cmd_cancel = cmd_rx.recv().await.unwrap();
    assert_eq!(cmd_cancel, IpcCommand::Cancel);

    // Test confirm command
    writer
        .write_all(b"{\"command\":\"confirm\"}\n")
        .await
        .unwrap();
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let resp_confirm: IpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        resp_confirm,
        IpcResponse::Ok {
            status: "ok".to_string(),
            state: None
        }
    );

    let cmd_confirm = cmd_rx.recv().await.unwrap();
    assert_eq!(cmd_confirm, IpcCommand::Confirm);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn test_ipc_malformed_json_resilience() {
    let tmp_socket =
        std::env::temp_dir().join(format!("test_malformed_int_{}.sock", std::process::id()));
    let server = UnixIpcServer::new(tmp_socket.clone());
    let (cmd_tx, _cmd_rx) = mpsc::channel(16);
    let (_state_tx, state_rx) = broadcast::channel(16);

    server
        .start(cmd_tx, Arc::new(|| State::Idle), state_rx)
        .await
        .unwrap();

    let stream = UnixStream::connect(&tmp_socket).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();

    // Consume pushed initial state
    buf_reader.read_line(&mut line).await.unwrap();

    // Send malformed JSON string
    writer.write_all(b"{bad_json_string\n").await.unwrap();
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let resp: IpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        resp,
        IpcResponse::Err {
            error: "invalid_json".to_string()
        }
    );

    // Verify stream continues functioning
    writer
        .write_all(b"{\"command\":\"get_state\"}\n")
        .await
        .unwrap();
    line.clear();
    buf_reader.read_line(&mut line).await.unwrap();
    let resp_ok: IpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        resp_ok,
        IpcResponse::Ok {
            status: "ok".to_string(),
            state: Some("idle".to_string())
        }
    );

    server.stop().await.unwrap();
}

#[tokio::test]
async fn test_ipc_slow_client_lag_isolation() {
    let tmp_socket = std::env::temp_dir().join(format!("test_lag_{}.sock", std::process::id()));
    let server = UnixIpcServer::new(tmp_socket.clone());
    let (cmd_tx, _cmd_rx) = mpsc::channel(16);
    let (state_tx, state_rx) = broadcast::channel(16);

    server
        .start(cmd_tx, Arc::new(|| State::Idle), state_rx)
        .await
        .unwrap();

    // Client 1 (Active reader)
    let stream1 = UnixStream::connect(&tmp_socket).await.unwrap();
    let (reader1, _writer1) = stream1.into_split();
    let mut buf_reader1 = BufReader::new(reader1);

    // Client 2 (Stalled reader - does not read from socket)
    let _stream2 = UnixStream::connect(&tmp_socket).await.unwrap();

    // Broadcast more than 32 events to trigger channel lag
    for _ in 0..40 {
        let _ = state_tx.send(State::Listening);
    }

    // Client 1 should still read without server locking up
    let mut line = String::new();
    let mut count = 0;
    while count < 40 {
        line.clear();
        match tokio::time::timeout(Duration::from_millis(50), buf_reader1.read_line(&mut line))
            .await
        {
            Ok(Ok(n)) if n > 0 => count += 1,
            _ => break,
        }
    }

    assert!(
        count > 0,
        "Active client must receive broadcast events despite lagging peers"
    );
    server.stop().await.unwrap();
}
