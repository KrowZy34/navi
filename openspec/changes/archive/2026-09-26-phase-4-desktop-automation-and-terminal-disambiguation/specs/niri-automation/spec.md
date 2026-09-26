# Capability Specification: niri-automation

## 1. Overview
The `niri-automation` capability provides desktop state inspection and window management by communicating with the Niri Wayland compositor via its JSON IPC protocol (`niri msg --json`). It queries active windows, workspace layouts, and focused surfaces, and issues actions to focus windows or navigate workspaces. A trait-based mock client allows deterministic unit testing under Strict TDD without a running Wayland compositor.

## 2. Requirements

### REQ-NIRI-001: Window and Workspace Discovery
The Niri client MUST query running windows and workspaces via Niri IPC (`niri msg --json windows` or equivalent socket protocol). For each window, it SHALL extract:
- `id`: unique window identifier (`u64`).
- `app_id`: optional application identifier (`Option<String>`).
- `title`: optional window title (`Option<String>`).
- `workspace_id`: active workspace identifier (`Option<u64>`).
- `is_focused`: boolean flag indicating compositor focus.

### REQ-NIRI-002: Window Focus Dispatch
The client MUST support focusing a target window by its ID (`niri msg action focus-window --id <id>`). If the specified window ID does not exist, the client MUST return `Err(NiriError::WindowNotFound(id))`.

### REQ-NIRI-003: Workspace Navigation
The client MUST support switching the active workspace by index or name (`niri msg action focus-workspace <workspace>`). If the requested workspace is invalid, the client MUST return `Err(NiriError::InvalidWorkspace)`.

### REQ-NIRI-004: IPC Failure Handling
If the Niri socket (`NIRI_SOCKET`) is unavailable, connection fails, or JSON output is malformed, the client MUST return `Err(NiriError::IpcFailed)` without panicking.

### REQ-NIRI-005: Mock Niri Client for Strict TDD
The module SHALL define a `NiriClient` trait and implement `MockNiriClient`. `MockNiriClient` MUST allow configuring synthetic window lists and recording dispatched focus/workspace actions for deterministic testing.

## 3. Scenarios

### Scenario: Query Open Windows and Extract Attributes (Happy Path)
- **Given** a running Niri compositor with three open windows (one focused Kitty, one unfocused Firefox, one editor)
- **When** `list_windows()` is invoked
- **Then** the client MUST return a list containing all three windows
- **And** the Kitty window MUST have `app_id` set to "kitty" and `is_focused` set to true

### Scenario: Focus Window by Valid ID (Happy Path)
- **Given** an open window with ID 42
- **When** `focus_window(42)` is invoked
- **Then** the client MUST send the focus action for ID 42 to Niri
- **And** the operation MUST return `Ok(())`

### Scenario: Switch Workspace (Happy Path)
- **Given** the active workspace is index 1
- **When** `switch_workspace(2)` is invoked
- **Then** the client MUST send the workspace focus action to Niri
- **And** the operation MUST return `Ok(())`

### Scenario: Focus Non-Existent Window ID (Error Path)
- **Given** no window with ID 999 exists
- **When** `focus_window(999)` is invoked
- **Then** the client MUST return `Err(NiriError::WindowNotFound(999))`

### Scenario: Niri Socket Unavailable (Error Path)
- **Given** the `NIRI_SOCKET` is disconnected or unreadable
- **When** `list_windows()` is invoked
- **Then** the client MUST return `Err(NiriError::IpcFailed)`
- **And** the daemon SHALL NOT panic
