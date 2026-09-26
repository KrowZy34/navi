# Proposal: Phase 6 IPC Socket and DMS Widget

## Intent
Implement the Unix domain socket IPC server, DankMaterialShell (DMS) / DankBar custom QML status widget, and systemd user service unit to complete end-to-end desktop integration under Niri Wayland.

## Scope
### In Scope
- Unix domain socket IPC server in Rust (`src/ipc/`) binding to `$XDG_RUNTIME_DIR/teto.sock` with automatic stale socket cleanup.
- Tokio async `UnixListener` handling concurrent client connections.
- Framed newline-delimited JSON protocol:
  - Event broadcasts on `DaemonFsm` transitions (`state_changed`: `idle`, `listening`, `thinking`, `speaking`, `confirming`).
  - Inbound commands: `get_state`, `cancel`, `confirm`, `trigger_wake`.
- DankMaterialShell / DankBar QML status widget (`assets/dms/TetoWidget.qml`):
  - Visual states: subtle idle icon, glowing listening wave, pulsing thinking, dynamic speaking wave, confirmation warning banner.
  - Click interaction: toggle wake / cancel current action.
- Systemd user service unit (`assets/systemd/ktv-daemon.service`) targeting `graphical-session.target`.
- Strict TDD tests with mock IPC clients verifying broadcasts and command dispatch.

### Out of Scope
- Additional cloud LLM fallbacks (local stack is self-contained).

## Capabilities
### New Capabilities
- `ipc-socket`: Unix domain socket server with framed JSON state streaming and command dispatch.
- `desktop-widget`: DankMaterialShell / DankBar QML widget and systemd service unit.

### Modified Capabilities
- None.

## Approach
Implement an asynchronous IPC server module (`src/ipc/`) using Tokio's `UnixListener`. The server listens on `$XDG_RUNTIME_DIR/teto.sock` and subscribes to `DaemonFsm` state broadcasts, forwarding newline-delimited JSON events to connected clients. Inbound streams parse client commands (`trigger_wake`, `cancel`, `confirm`, `get_state`) and route them to the daemon event loop. The DMS QML widget connects via local socket to provide real-time UI state and click controls. A systemd user unit handles desktop session lifecycle. Tests use mock sockets for deterministic offline verification.

## Affected Areas
- `src/ipc/`: Unix socket listener, JSON protocol types, client session handler, and command router.
- `src/main.rs`: Spawn IPC server task alongside existing daemon loops.
- `assets/dms/`: QML widget file and plugin descriptor.
- `assets/systemd/`: `ktv-daemon.service` unit file.
- `tests/`: Integration tests for IPC client connections, event broadcasting, and command dispatch.

## Risks
- Socket collision after unclean shutdown. *Mitigation:* Unlink stale socket path before binding.
- Slow clients stalling broadcasts. *Mitigation:* Per-client bounded buffers with lag handling.

## Rollback Plan
Revert commits introducing `phase-6-ipc-socket-and-dms-widget`. Core daemon modules remain functional.

## Dependencies
- Crates: `tokio`, `serde`, `serde_json`, `tracing`.
- System: Niri Wayland session, DankMaterialShell runtime, systemd user instance.

## Success Criteria
- Automated test suite passes under strict TDD (`cargo test`).
- IPC server binds cleanly and removes stale sockets.
- FSM transitions broadcast JSON events to connected clients.
- Inbound commands trigger corresponding FSM transitions.
- QML widget assets and systemd service files validate cleanly.
