use crate::fsm::state::State;
use crate::ipc::error::IpcError;
use crate::ipc::protocol::{IpcCommand, IpcEvent, IpcResponse};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, broadcast, mpsc};
use tracing::{debug, error, info, warn};

pub const IPC_BROADCAST_CAPACITY: usize = 32;

unsafe extern "C" {
    fn getuid() -> u32;
}

pub fn resolve_default_socket_path() -> PathBuf {
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(runtime_dir).join("navi.sock")
    } else {
        let uid = unsafe { getuid() };
        let run_user = PathBuf::from(format!("/run/user/{}/navi.sock", uid));
        if run_user.parent().map(|p| p.exists()).unwrap_or(false) {
            run_user
        } else {
            PathBuf::from("/tmp/navi.sock")
        }
    }
}

pub trait IpcServer: Send + Sync {
    fn is_running(&self) -> bool;
    fn client_count(&self) -> usize;
}

pub struct UnixIpcServer {
    socket_path: PathBuf,
    is_running: Arc<AtomicBool>,
    client_count: Arc<AtomicUsize>,
    event_tx: broadcast::Sender<IpcEvent>,
    pending_confirmation: Arc<std::sync::Mutex<Option<IpcEvent>>>,
    shutdown_tx: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
}

impl UnixIpcServer {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        let (event_tx, _) = broadcast::channel(IPC_BROADCAST_CAPACITY);
        Self {
            socket_path: socket_path.into(),
            is_running: Arc::new(AtomicBool::new(false)),
            client_count: Arc::new(AtomicUsize::new(0)),
            event_tx,
            pending_confirmation: Arc::new(std::sync::Mutex::new(None)),
            shutdown_tx: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_default_path() -> Self {
        Self::new(resolve_default_socket_path())
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn event_sender(&self) -> broadcast::Sender<IpcEvent> {
        self.event_tx.clone()
    }

    /// Broadcasts an IPC event to all connected clients and caches active confirmation payloads
    /// so newly connected widgets immediately receive pending approval prompts.
    pub fn broadcast(&self, event: IpcEvent) {
        if let Ok(mut pending) = self.pending_confirmation.lock() {
            match &event {
                IpcEvent::ConfirmationRequested { .. } => *pending = Some(event.clone()),
                IpcEvent::ConfirmationResolved { .. } => *pending = None,
                IpcEvent::StateChanged { state, .. } if state != "confirming" => *pending = None,
                _ => {}
            }
        }
        let _ = self.event_tx.send(event);
    }

    /// Starts the Unix socket listener and serves inbound clients.
    pub async fn start(
        &self,
        command_tx: mpsc::Sender<IpcCommand>,
        current_state_fn: Arc<dyn Fn() -> State + Send + Sync>,
        mut fsm_state_rx: broadcast::Receiver<State>,
    ) -> Result<(), IpcError> {
        // 1. Stale socket cleanup before bind (REQ-IPC-001)
        if self.socket_path.exists() {
            info!(
                "Removing stale socket file at '{}' before bind",
                self.socket_path.display()
            );
            let _ = std::fs::remove_file(&self.socket_path);
        }

        // Ensure parent directory exists
        if let Some(parent) = self.socket_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let listener = UnixListener::bind(&self.socket_path).map_err(|e| IpcError::BindError {
            path: self.socket_path.display().to_string(),
            reason: e.to_string(),
        })?;

        self.is_running.store(true, Ordering::SeqCst);
        info!("IPC server listening on '{}'", self.socket_path.display());

        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self.shutdown_tx.lock().await;
            *guard = Some(shutdown_tx);
        }

        let event_tx_clone = self.event_tx.clone();
        let running_clone = Arc::clone(&self.is_running);

        // Task to bridge FSM state transitions to IPC broadcast events
        tokio::spawn(async move {
            while running_clone.load(Ordering::SeqCst) {
                match fsm_state_rx.recv().await {
                    Ok(state) => {
                        let state_str = format!("{:?}", state).to_lowercase();
                        let event = IpcEvent::StateChanged {
                            state: state_str,
                            detail: None,
                        };
                        let _ = event_tx_clone.send(event);
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        warn!("FSM state broadcast lagged by {} transitions", n);
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }
        });

        let client_count = Arc::clone(&self.client_count);
        let event_tx = self.event_tx.clone();
        let pending_confirmation = Arc::clone(&self.pending_confirmation);
        let is_running = Arc::clone(&self.is_running);
        let socket_path = self.socket_path.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        info!("IPC server received shutdown signal");
                        break;
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, _)) => {
                                client_count.fetch_add(1, Ordering::SeqCst);
                                let count_clone = Arc::clone(&client_count);
                                let cmd_tx = command_tx.clone();
                                let state_fn = Arc::clone(&current_state_fn);
                                let event_rx = event_tx.subscribe();
                                let initial_pending = pending_confirmation
                                    .lock()
                                    .ok()
                                    .and_then(|g| g.clone());

                                tokio::spawn(async move {
                                    handle_client(stream, cmd_tx, state_fn, event_rx, initial_pending).await;
                                    count_clone.fetch_sub(1, Ordering::SeqCst);
                                });
                            }
                            Err(e) => {
                                if is_running.load(Ordering::SeqCst) {
                                    error!("IPC accept error: {}", e);
                                }
                                break;
                            }
                        }
                    }
                }
            }

            // Cleanup socket file on shutdown
            let _ = std::fs::remove_file(&socket_path);
            is_running.store(false, Ordering::SeqCst);
            info!("IPC server stopped and socket unlinked");
        });

        Ok(())
    }

    /// Stops the IPC server and unlinks the socket file.
    pub async fn stop(&self) -> Result<(), IpcError> {
        let mut guard = self.shutdown_tx.lock().await;
        if let Some(tx) = guard.take() {
            let _ = tx.send(());
        }
        self.is_running.store(false, Ordering::SeqCst);
        if self.socket_path.exists() {
            let _ = std::fs::remove_file(&self.socket_path);
        }
        Ok(())
    }
}

impl IpcServer for UnixIpcServer {
    fn is_running(&self) -> bool {
        self.is_running.load(Ordering::SeqCst)
    }

    fn client_count(&self) -> usize {
        self.client_count.load(Ordering::SeqCst)
    }
}

async fn handle_client(
    stream: UnixStream,
    command_tx: mpsc::Sender<IpcCommand>,
    current_state_fn: Arc<dyn Fn() -> State + Send + Sync>,
    mut event_rx: broadcast::Receiver<IpcEvent>,
    initial_pending: Option<IpcEvent>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();

    // Push current daemon state immediately on connect so newly attached widgets synchronize.
    let initial_state = IpcEvent::StateChanged {
        state: format!("{:?}", current_state_fn()).to_lowercase(),
        detail: None,
    };
    if let Ok(mut json) = serde_json::to_string(&initial_state) {
        json.push('\n');
        if writer.write_all(json.as_bytes()).await.is_err() {
            return;
        }
    }
    if let Some(pending_ev) = initial_pending
        && let Ok(mut json) = serde_json::to_string(&pending_ev)
    {
        json.push('\n');
        if writer.write_all(json.as_bytes()).await.is_err() {
            return;
        }
    }

    loop {
        line.clear();
        tokio::select! {
            // Outbound event streaming
            event_res = event_rx.recv() => {
                match event_res {
                    Ok(event) => {
                        if let Ok(mut json) = serde_json::to_string(&event) {
                            json.push('\n');
                            if writer.write_all(json.as_bytes()).await.is_err() {
                                break; // Client disconnected
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(dropped)) => {
                        warn!("Client lagged, dropped {} IPC events", dropped);
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }
            // Inbound command reading
            read_res = buf_reader.read_line(&mut line) => {
                match read_res {
                    Ok(0) => break, // EOF / Client disconnect
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }

                        let response = match serde_json::from_str::<IpcCommand>(trimmed) {
                            Ok(cmd) => {
                                match cmd {
                                    IpcCommand::GetState => {
                                        let current = current_state_fn();
                                        IpcResponse::ok_state(format!("{:?}", current).to_lowercase())
                                    }
                                    other => {
                                        let _ = command_tx.send(other).await;
                                        IpcResponse::ok()
                                    }
                                }
                            }
                            Err(_) => IpcResponse::err("invalid_json"),
                        };

                        if let Ok(mut resp_json) = serde_json::to_string(&response) {
                            resp_json.push('\n');
                            if writer.write_all(resp_json.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        debug!("Error reading client socket line: {}", e);
                        break;
                    }
                }
            }
        }
    }
}

pub struct MockIpcServer {
    is_running: AtomicBool,
    client_count: AtomicUsize,
    broadcasted_events: Arc<Mutex<Vec<IpcEvent>>>,
    received_commands: Arc<Mutex<Vec<IpcCommand>>>,
    event_tx: broadcast::Sender<IpcEvent>,
}

impl Default for MockIpcServer {
    fn default() -> Self {
        Self::new()
    }
}

impl MockIpcServer {
    pub fn new() -> Self {
        let (event_tx, _) = broadcast::channel(IPC_BROADCAST_CAPACITY);
        Self {
            is_running: AtomicBool::new(false),
            client_count: AtomicUsize::new(0),
            broadcasted_events: Arc::new(Mutex::new(Vec::new())),
            received_commands: Arc::new(Mutex::new(Vec::new())),
            event_tx,
        }
    }

    pub fn start(&self) {
        self.is_running.store(true, Ordering::SeqCst);
    }

    pub fn stop(&self) {
        self.is_running.store(false, Ordering::SeqCst);
    }

    pub fn simulate_client_connect(&self) {
        self.client_count.fetch_add(1, Ordering::SeqCst);
    }

    pub fn simulate_client_disconnect(&self) {
        self.client_count.fetch_sub(1, Ordering::SeqCst);
    }

    pub async fn broadcast_event(&self, event: IpcEvent) {
        self.broadcasted_events.lock().await.push(event.clone());
        let _ = self.event_tx.send(event);
    }

    pub async fn simulate_inbound_command(
        &self,
        command: IpcCommand,
        current_state: State,
    ) -> IpcResponse {
        self.received_commands.lock().await.push(command.clone());
        match command {
            IpcCommand::GetState => {
                IpcResponse::ok_state(format!("{:?}", current_state).to_lowercase())
            }
            _ => IpcResponse::ok(),
        }
    }

    pub async fn broadcasted_events(&self) -> Vec<IpcEvent> {
        self.broadcasted_events.lock().await.clone()
    }

    pub async fn received_commands(&self) -> Vec<IpcCommand> {
        self.received_commands.lock().await.clone()
    }
}

impl IpcServer for MockIpcServer {
    fn is_running(&self) -> bool {
        self.is_running.load(Ordering::SeqCst)
    }

    fn client_count(&self) -> usize {
        self.client_count.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc;

    #[test]
    fn test_resolve_default_socket_path() {
        let path = resolve_default_socket_path();
        assert!(path.to_str().unwrap().contains("navi.sock"));
    }

    #[tokio::test]
    async fn test_mock_ipc_server_operations() {
        let server = MockIpcServer::new();
        assert!(!server.is_running());
        server.start();
        assert!(server.is_running());

        server.simulate_client_connect();
        assert_eq!(server.client_count(), 1);

        server
            .broadcast_event(IpcEvent::StateChanged {
                state: "listening".to_string(),
                detail: None,
            })
            .await;
        let events = server.broadcasted_events().await;
        assert_eq!(events.len(), 1);

        let resp = server
            .simulate_inbound_command(IpcCommand::GetState, State::Thinking)
            .await;
        assert_eq!(
            resp,
            IpcResponse::Ok {
                status: "ok".to_string(),
                state: Some("thinking".to_string())
            }
        );

        let resp_wake = server
            .simulate_inbound_command(IpcCommand::TriggerWake, State::Idle)
            .await;
        assert_eq!(
            resp_wake,
            IpcResponse::Ok {
                status: "ok".to_string(),
                state: None
            }
        );

        let cmds = server.received_commands().await;
        assert_eq!(cmds.len(), 2);

        server.simulate_client_disconnect();
        assert_eq!(server.client_count(), 0);
        server.stop();
        assert!(!server.is_running());
    }

    #[tokio::test]
    async fn test_unix_ipc_server_lifecycle_and_stale_cleanup() {
        let tmp_socket =
            std::env::temp_dir().join(format!("test_navi_{}.sock", std::process::id()));
        // Create dummy pre-existing file to test stale cleanup
        std::fs::write(&tmp_socket, b"stale").unwrap();
        assert!(tmp_socket.exists());

        let server = UnixIpcServer::new(tmp_socket.clone());
        let (state_tx, state_rx) = broadcast::channel(16);
        let (cmd_tx, mut cmd_rx) = mpsc::channel(16);

        server
            .start(cmd_tx, Arc::new(|| State::Idle), state_rx)
            .await
            .unwrap();

        assert!(server.is_running());
        assert!(tmp_socket.exists());

        // Connect client and consume pushed initial state event
        let stream = UnixStream::connect(&tmp_socket).await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut buf_reader = BufReader::new(reader);
        let mut line = String::new();
        buf_reader.read_line(&mut line).await.unwrap();
        let init_ev: IpcEvent = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(
            init_ev,
            IpcEvent::StateChanged {
                state: "idle".to_string(),
                detail: None
            }
        );

        // Test GetState command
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
                state: Some("idle".to_string())
            }
        );

        // Test TriggerWake command
        writer
            .write_all(b"{\"command\":\"trigger_wake\"}\n")
            .await
            .unwrap();
        line.clear();
        buf_reader.read_line(&mut line).await.unwrap();
        let resp2: IpcResponse = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(
            resp2,
            IpcResponse::Ok {
                status: "ok".to_string(),
                state: None
            }
        );

        let received_cmd = cmd_rx.recv().await.unwrap();
        assert_eq!(received_cmd, IpcCommand::TriggerWake);

        // Test FSM state broadcast received by client
        let _ = state_tx.send(State::Listening);
        line.clear();
        buf_reader.read_line(&mut line).await.unwrap();
        let event: IpcEvent = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(
            event,
            IpcEvent::StateChanged {
                state: "listening".to_string(),
                detail: None
            }
        );

        // Stop server and verify socket unlinked
        server.stop().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!server.is_running());
        assert!(!tmp_socket.exists());
    }

    #[tokio::test]
    async fn test_unix_ipc_server_malformed_json_handling() {
        let tmp_socket =
            std::env::temp_dir().join(format!("test_malformed_{}.sock", std::process::id()));
        let server = UnixIpcServer::new(tmp_socket.clone());
        let (_state_tx, state_rx) = broadcast::channel(16);
        let (cmd_tx, _cmd_rx) = mpsc::channel(16);

        server
            .start(cmd_tx, Arc::new(|| State::Idle), state_rx)
            .await
            .unwrap();

        let stream = UnixStream::connect(&tmp_socket).await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut buf_reader = BufReader::new(reader);
        let mut line = String::new();
        buf_reader.read_line(&mut line).await.unwrap(); // initial state_changed push

        // Send invalid JSON
        writer.write_all(b"{not_valid_json}\n").await.unwrap();
        line.clear();
        buf_reader.read_line(&mut line).await.unwrap();
        let resp: IpcResponse = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(
            resp,
            IpcResponse::Err {
                error: "invalid_json".to_string()
            }
        );

        // Connection should still be alive: follow up with valid command
        writer
            .write_all(b"{\"command\":\"get_state\"}\n")
            .await
            .unwrap();
        line.clear();
        buf_reader.read_line(&mut line).await.unwrap();
        let resp2: IpcResponse = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(
            resp2,
            IpcResponse::Ok {
                status: "ok".to_string(),
                state: Some("idle".to_string())
            }
        );

        server.stop().await.unwrap();
    }
}
