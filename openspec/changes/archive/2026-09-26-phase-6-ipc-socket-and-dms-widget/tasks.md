# Tasks: Phase 6 IPC Socket and DMS Widget

<!-- Review Workload Forecast
Decision needed before apply: No
Chained PRs recommended: No
Chain strategy: size-exception
400-line budget risk: Medium
-->

## Review Workload Forecast
Decision needed before apply: No
Chained PRs recommended: No
Chain strategy: size-exception
400-line budget risk: Medium

## Phase 1: Foundation
- [x] 1.1 Declare module `ipc` in `src/lib.rs` and define error enum `IpcError` in `src/ipc/error.rs`.
- [x] 1.2 Define JSON protocol types `IpcEvent`, `IpcCommand`, and `IpcResponse` in `src/ipc/protocol.rs`.
- [x] 1.3 Define trait interface `IpcServer` in `src/ipc/mod.rs` and re-export protocol, error, and server types.

## Phase 2: Core Components with Strict TDD
- [x] 2.1 [RED] Write failing unit tests in `src/ipc/protocol.rs` and `src/ipc/server.rs` validating newline-delimited JSON serialization/deserialization, stale socket unlinking before bind, client lag isolation with bounded broadcast channels (cap 32), and mock server operations.
- [x] 2.2 [GREEN] Implement `UnixIpcServer` (handling `$XDG_RUNTIME_DIR/teto.sock` lifecycle, client connection tasks, and framed JSON I/O) and `MockIpcServer` in `src/ipc/server.rs` until unit tests pass.
- [x] 2.3 [RED] Write failing unit tests in `tests/assets_test.rs` validating existence, JSON syntax, and content schemas of the DMS widget plugin manifest and systemd user service unit.
- [x] 2.4 [GREEN] Author DankBar status widget `assets/dms/TetoWidget.qml`, plugin descriptor `assets/dms/plugin.json`, and systemd service unit `assets/systemd/ktv-daemon.service` until unit tests pass.

## Phase 3: Runtime Integration
- [x] 3.1 Wire `UnixIpcServer` into `src/main.rs`, spawning the server background task alongside core daemon loops.
- [x] 3.2 Subscribe `UnixIpcServer` to `DaemonFsm` state broadcast channel to push `IpcEvent::StateChanged` on transitions, and route inbound socket commands (`trigger_wake`, `cancel`, `confirm`, `get_state`) into FSM event dispatches.

## Phase 4: Verification & Quality
- [x] 4.1 Implement integration tests in `tests/ipc_widget_test.rs` validating end-to-end Unix socket connections, transition event streaming, inbound command dispatch, and error handling.
- [x] 4.2 Verify project builds and quality gates pass: run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check`.
