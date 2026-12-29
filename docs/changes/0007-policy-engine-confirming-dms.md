# Change 0007: Fail-Closed 3-Tier PolicyEngine, State::Confirming Gate, SQLite Audit, and Interactive DMS Popover

- **Date:** 2026-12-28
- **Issue:** Closes `#5` (Phase 2 — Niri 26.04, Kitty/Neovim & PolicyEngine)

## Summary
Implemented the fail-closed 3-tier `PolicyEngine` defined in `ADR-0003`, wired `CognitiveEngine` to pause on Level 2 actions behind `FsmConfirmationGate` (`State::Confirming` with 20 s TTL), persisted every executed and rejected tool call in SQLite `tool_executions`, added structured confirmation events and initial-state push on new `navi.sock` connections, enabled voice confirmation (`sí`/`dale` vs `no`/`cancelá`) while confirming, and upgraded `assets/dms/NaviWidget.qml` with an interactive confirmation popover.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/tools/policy.rs`, `src/tools/mod.rs`, `src/tools/registry.rs` | Implemented `PolicyEngine` (`Level0ReadOnly`, `Level1Reversible`, `Level2ConfirmRequired`), Unicode/zero-width/fullwidth/control-char normalization, shell metacharacter & privileged/wrapper binary guards, `PendingConfirmation`, `ConfirmationBroker`, `FsmConfirmationGate`, and fail-closed `classify_voice_confirmation`. Delegated `LiveToolRegistry::classify` to `PolicyEngine`. |
| `src/cognitive/engine.rs` | Wired `PolicyEngine`, optional `ConfirmationGate`, and `MemoryStore` tool auditing into `CognitiveEngine` (`process_with_turn_id` / `process_streaming_with_turn_id`), pausing Level 2 actions until approved, rejected, or timed out (fail-closed) and logging every verdict into `tool_executions`. |
| `src/memory/sqlite.rs` | Added `SqliteMemoryStore::list_tool_executions` helper for audit verification and inspection. |
| `src/ipc/protocol.rs`, `src/ipc/server.rs` | Added `IpcEvent::ConfirmationRequested`, `IpcEvent::ConfirmationResolved`, and `IpcCommand::ConfirmAction { action_id, approved }`. Updated `UnixIpcServer` to push initial `StateChanged` (plus any active pending confirmation payload) immediately on new client connections. |
| `src/main.rs` | Wired `PolicyEngine`, `ConfirmationBroker`, `FsmConfirmationGate`, `MemoryStore` audit, `ConfirmAction` IPC handling, and Silero VAD + STT voice confirmation handling during `State::Confirming`. |
| `assets/dms/NaviWidget.qml` | Added interactive DankMaterialShell `popoutContent` displaying exact command text, target window/subsystem, risk badge, live countdown timer, and `[Aprobar]` / `[Rechazar]` controls sending `confirm_action` scoped to `action_id` (plus safe right-click cancel). |
| `tests/ipc_widget_test.rs`, `tests/policy_confirmation_test.rs` | Updated IPC tests for initial state push and added 5 E2E tests verifying approved IPC execution + SQLite audit, ambiguous voice fail-closed rejection, TTL expiration fail-closed rejection, cached confirmation replay on widget connect, and 3-tier policy rules. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test policy_confirmation_test -- --nocapture` — 5/5 passed in `1.00 s`
- `cargo test --locked` — 171/171 passed (113 unit + 58 integration, 0 failed, 0 ignored)
