# Proposal: Phase 4 Desktop Automation and Terminal Disambiguation

## Intent
Implement desktop automation, window inspection via Niri Wayland IPC, and command injection into Kitty terminal instances using a three-tier deterministic disambiguation tie-breaker and privileged command security gate.

## Scope
### In Scope
- Niri IPC client inspecting open windows, workspaces, and compositor focus (`niri msg --json windows`, focus switching).
- Kitty remote control client targeting specific window IDs for command injection (`kitty @ send-text`).
- Three-tier terminal disambiguation:
  - Level 1: Target focused Kitty window.
  - Level 2: Filter by foreground process or window title context.
  - Level 3: Target Kitty on active or lowest-index workspace.
  - Fallback: Spawn new Kitty instance if none exists.
- Concrete desktop tools registered into `ToolRegistry`: `execute_terminal_command`, `get_focused_window`, `list_windows`, `switch_workspace`, `focus_window`.
- Security gate enforcement: Privileged commands (`sudo`, `rm`, `kill`, `reboot`) trigger `Event::ConfirmationRequired` prior to injection.
- Strict TDD mocks (`MockNiriClient`, `MockKittyClient`) with synthetic fixtures.

### Out of Scope
- Voice synthesis and RVC audio output (Phase 5).
- DankMaterialShell socket server and QML widget (Phase 6).

## Capabilities
### New Capabilities
- `niri-automation`: Wayland compositor window and workspace inspection/control.
- `terminal-control`: Terminal command injection and disambiguation logic.

### Modified Capabilities
- `tool-registry`: Registers concrete desktop automation tools into the registry.

## Approach
Introduce trait abstractions (`NiriClient`, `KittyClient`) to isolate IPC transports. The disambiguation engine queries `NiriClient` to select the target Kitty window using focus, title/process matching, and workspace coordinates. The terminal executor invokes `KittyClient` to inject commands. Privileged commands trigger `Event::ConfirmationRequired` transitioning `DaemonFsm` to `State::Confirming` before execution. Concrete desktop tools wrap these clients and register into `ToolRegistry`. Tests validate resolution tiers and security barriers with deterministic mocks.

## Affected Areas
- `Cargo.toml`: Add necessary dependencies (`tokio` process features).
- `src/desktop/`: Niri IPC client, Kitty remote control client, and disambiguation engine.
- `src/tools/`: Register concrete desktop tools into `ToolRegistry`.
- `tests/`: Integration tests covering disambiguation tiers and security barriers.

## Risks
- Niri socket variations. *Mitigation:* Resolve `NIRI_SOCKET` with CLI fallback.
- Stale window state. *Mitigation:* Query fresh window lists atomically before dispatch.

## Rollback Plan
Revert commits introducing `phase-4-desktop-automation-and-terminal-disambiguation`. Phases 1–3 modules remain operational.

## Dependencies
- System: Niri Wayland compositor, Kitty terminal emulator with remote control enabled.
- Crates: `tokio`, `serde`, `serde_json`, `tracing`.

## Success Criteria
- Automated test suite passes under strict TDD (`cargo test`).
- Focused Kitty window receives commands directly.
- Unfocused terminals resolve deterministically via title, process, or workspace tie-breaker.
- Absent terminals trigger automatic spawn fallback.
- Privileged commands enforce verbal confirmation before injection.
- 100% deterministic test coverage with mocks.
