# Design: Phase 6 IPC Socket and DMS Widget

## Technical Approach
Implements the desktop integration layer for KTV-Daemon on Arch Linux with Niri Wayland and DankMaterialShell (DMS). An asynchronous Unix domain socket IPC server (`src/ipc/`) powered by Tokio's `UnixListener` binds to `$XDG_RUNTIME_DIR/teto.sock`, automatically clearing stale socket files on startup. The server subscribes to `DaemonFsm` state broadcasts and pushes newline-delimited JSON events to connected clients while processing inbound control commands (`get_state`, `trigger_wake`, `cancel`, `confirm`). A custom DankBar QML widget (`assets/dms/TetoWidget.qml`) visualizes daemon states with animated waves, spinners, and badges, and dispatches click actions. A systemd user unit (`assets/systemd/ktv-daemon.service`) coordinates autostart within the graphical user session. Strict TDD trait abstractions ensure 100% offline testability.

## Architecture Decisions
- **Socket Path Resolution & Cleanup**:
  - *Choice*: Resolve `$XDG_RUNTIME_DIR/teto.sock`, falling back to `/run/user/<uid>/teto.sock` or `/tmp/teto.sock`. Before binding, unlink any existing socket with `std::fs::remove_file`.
  - *Alternatives*: Fixed `/tmp` socket, abstract namespace sockets.
  - *Rationale*: `$XDG_RUNTIME_DIR` enforces per-user access control and in-memory tmpfs speed; pre-bind unlinking prevents crashes following unclean daemon restarts.
- **Framed JSON Protocol**:
  - *Choice*: Newline-delimited JSON streaming. Outbound events: `{"event": "state_changed", "state": "<state>", "detail": "<detail>"}`. Inbound commands: `{"command": "<action>"}` (`get_state`, `trigger_wake`, `cancel`, `confirm`).
  - *Alternatives*: Binary protobuf, JSON-RPC 2.0.
  - *Rationale*: Simple to parse natively in Qt/QML JavaScript without extra dependencies, human-readable for CLI inspection via `socat` or `nc -U`.
- **Concurrency & Slow Client Isolation**:
  - *Choice*: Spawn an independent async task per connected client holding a dedicated `tokio::sync::broadcast::Receiver` (bounded capacity 32). Lagged clients log a warning and drop unread events without blocking the daemon FSM or other clients.
  - *Alternatives*: Shared synchronous writer, unbounded mpsc channel.
  - *Rationale*: Guarantees zero backpressure on the core audio and state engine from slow GUI consumers.
- **Trait Abstraction for Strict TDD**:
  - *Choice*: Define `IpcServer` trait with `UnixIpcServer` and `MockIpcServer`.
  - *Alternatives*: Live socket binding during CI test runs.
  - *Rationale*: Allows deterministic integration tests of connection lifecycles, event dispatch, and error handling without filesystem side effects.
- **DMS / DankBar QML Integration**:
  - *Choice*: Custom `TetoWidget.qml` using a local socket connection with automatic 2-second reconnect backoff. States map to visual animations: soft idle wave, glowing listening aura, cognitive pulse, speaking soundwave, and amber confirmation badge with click actions.
  - *Alternatives*: Generic text system tray icon.
  - *Rationale*: Provides a rich visual mascot persona embedded directly in the DankBar panel.
- **Systemd User Unit**:
  - *Choice*: `ktv-daemon.service` bound to `graphical-session.target` with `Restart=on-failure` passing PipeWire and Wayland environment variables.
  - *Alternatives*: XDG autostart desktop entry.
  - *Rationale*: Enables proper supervision, log management through `journalctl --user`, and clean lifecycle management alongside Niri.

## Data Flow
```text
[DaemonFsm State Broadcast]
              │
              ▼
    [Tokio Broadcast (cap: 32)]
              │
              ▼
       [UnixIpcServer]
              │
   (Unix Domain Socket: teto.sock)
              │
              ▼
   [DMS / DankBar QML Widget]
     ├── Idle: Soft mascot wave
     ├── Listening: Glowing wave
     ├── Thinking: Cognitive spinner
     ├── Speaking: Soundwave animation
     └── Confirming: Warning banner
              │
      (User Click Action)
              │
              ▼ (Inbound JSON Command: trigger_wake / cancel / confirm)
       [UnixIpcServer]
              │
              ▼
      [DaemonFsm Dispatch] -> [Event Transition]
```

## File Changes
| Path | Action | Description |
|---|---|---|
| `Cargo.toml` | Modify | Ensure `tokio` (net, io-util), `serde`, `serde_json` |
| `src/lib.rs` | Modify | Export `ipc` module |
| `src/ipc/mod.rs` | Create | Re-export server, protocol, traits, and errors |
| `src/ipc/error.rs` | Create | `IpcError` definitions |
| `src/ipc/protocol.rs` | Create | `IpcEvent` and `IpcCommand` JSON serde types |
| `src/ipc/server.rs` | Create | `IpcServer` trait, `UnixIpcServer`, and `MockIpcServer` |
| `src/main.rs` | Modify | Spawn IPC server task with FSM broadcast subscriber |
| `assets/dms/TetoWidget.qml` | Create | DankBar status widget with animated states & click handlers |
| `assets/dms/plugin.json` | Create | DMS plugin manifest |
| `assets/systemd/ktv-daemon.service` | Create | Systemd user service unit definition |
| `tests/ipc_widget_test.rs` | Create | Strict TDD integration tests for socket IPC and commands |

## Interfaces / Contracts
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum IpcEvent {
    StateChanged { state: String, detail: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum IpcCommand {
    GetState,
    TriggerWake,
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IpcResponse {
    Ok { status: String, state: Option<String> },
    Err { error: String },
}

pub trait IpcServer: Send + Sync {
    async fn start(&self, fsm_tx: tokio::sync::broadcast::Sender<crate::fsm::state::State>, fsm_rx: tokio::sync::broadcast::Receiver<crate::fsm::state::State>) -> Result<(), IpcError>;
    async fn stop(&self) -> Result<(), IpcError>;
}
```

## Testing Strategy
- **Unit Tests (Strict TDD)**:
  - `protocol`: Validate JSON serialization and deserialization of all `IpcEvent`, `IpcCommand`, and `IpcResponse` variants.
  - `socket_cleanup`: Verify stale socket removal before binding and clean unlinking on shutdown.
  - `slow_client_isolation`: Simulate stalled client; verify daemon broadcast continues unimpeded and lagging events drop gracefully.
- **Integration Tests (`tests/ipc_widget_test.rs`)**:
  - `test_broadcast_on_fsm_transition`: Verify connected client receives `state_changed` JSON on FSM event.
  - `test_inbound_trigger_wake`: Client sends `{"command":"trigger_wake"}` -> FSM transitions `Idle` to `Listening`.
  - `test_inbound_confirmation_and_cancel`: Test `confirm` and `cancel` commands routing into FSM.
  - `test_malformed_command_handling`: Send invalid JSON; verify `{"error":"invalid_json"}` returned without server disconnect.

## Threat Matrix
| Threat | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Stale socket prevents startup | High (Daemon startup failure) | High | Unlink pre-existing socket path before binding. |
| Slow / unresponsive client | High (Daemon event loop block) | Medium | Per-client task with bounded broadcast queue (32); drops laggy client events. |
| Malformed client payload | Medium (Parser panic / crash) | Medium | Robust `serde_json` error handling returning JSON error response without dropping socket. |
| Socket file permission escalation | Critical (Unauthorized local access) | Low | Bound in `$XDG_RUNTIME_DIR` (mode 0700 per user); socket file created with user-only permissions. |

## Migration / Rollout
- Non-breaking additive layer over existing FSM and daemon modules.
- Daemon runs headless if socket binding fails or if no GUI client connects.
- Rollback: Revert `phase-6-ipc-socket-and-dms-widget` commits.

## Open Questions
- Providing a Unix domain socket CLI helper tool (e.g. `teto-cli wake|status`) in future iterations.
- Configurable reconnect intervals and animation framerates in `TetoWidget.qml` to minimize CPU when idling.
