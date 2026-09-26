# Capability Specification: terminal-control

## 1. Overview
The `terminal-control` capability provides intelligent terminal command injection into Kitty terminal instances on the Niri Wayland desktop. It implements a deterministic three-tier disambiguation engine to select the appropriate target Kitty window among multiple concurrent instances, supports automatic fallback spawning when no terminal is available, and transmits commands via Kitty remote control (`kitty @ send-text`). Trait abstractions allow deterministic unit testing under Strict TDD.

## 2. Requirements

### REQ-TERM-001: Three-Tier Disambiguation Hierarchy
When determining the target Kitty window, the disambiguator MUST apply the following hierarchical resolution:
- **Tier 1 (Focused Window):** If a window with `app_id == "kitty"` currently has compositor focus (`is_focused == true`), it MUST be selected immediately.
- **Tier 2 (Title Context):** If no focused Kitty exists, candidates matching a requested context keyword (e.g. project path, command name) in `title` MUST be selected.
- **Tier 3 (Workspace Tie-Breaker):** If multiple unfocused Kitty windows match, the candidate on the current active workspace, or the lowest `workspace_id`, MUST be selected.

### REQ-TERM-002: Spawn Fallback
If no Kitty window exists across any workspace, the terminal controller MUST invoke a process spawner to launch a new Kitty instance, await its registration, and select the newly spawned window ID.

### REQ-TERM-003: Remote Control Command Injection
The controller MUST inject commands into the selected Kitty window using Kitty remote control (`kitty @ send-text --match id:<window_id>`). It SHALL append a newline character `\n` to trigger execution.

### REQ-TERM-004: Remote Control Error Handling
If Kitty remote control fails (e.g. remote control disabled in Kitty configuration, or target window closed during dispatch), the controller MUST return `Err(TerminalError::InjectionFailed)` or `Err(TerminalError::TargetUnavailable)`.

### REQ-TERM-005: Mock Kitty Client for Strict TDD
The module SHALL define a `KittyClient` trait and implement `MockKittyClient`. `MockKittyClient` MUST record injected commands, target window IDs, and allow simulating remote control failures and spawn triggers.

## 3. Scenarios

### Scenario: Target Currently Focused Kitty Window (Happy Path - Tier 1)
- **Given** two open Kitty windows, where Window A (ID 10) is focused and Window B (ID 20) is unfocused
- **When** a terminal command `git status` is dispatched without specific context
- **Then** the disambiguator MUST select Window A (ID 10)
- **And** the controller MUST inject `git status\n` targeting Window ID 10

### Scenario: Disambiguate by Title Context (Happy Path - Tier 2)
- **Given** no focused Kitty window
- **And** Window A (ID 10) has title "teto-assistant — nvim" on workspace 1
- **And** Window B (ID 20) has title "dotfiles — zsh" on workspace 2
- **When** a terminal command is dispatched with context "teto-assistant"
- **Then** the disambiguator MUST select Window A (ID 10)

### Scenario: Disambiguate by Workspace Tie-Breaker (Happy Path - Tier 3)
- **Given** no focused Kitty window and two identical generic Kitty windows (ID 10 on workspace 2, ID 20 on workspace 1)
- **And** no contextual title match is provided
- **When** terminal command resolution is invoked
- **Then** the disambiguator MUST select Window 20 on the lowest-indexed workspace (workspace 1)

### Scenario: Spawn Fallback when No Terminal Exists (Edge Case)
- **Given** zero open Kitty windows on the desktop
- **When** a terminal command `cargo check` is dispatched
- **Then** the controller MUST trigger a spawn action for a new Kitty instance
- **And** the command `cargo check\n` MUST be injected into the newly spawned window

### Scenario: Kitty Remote Control Disabled or Unreachable (Error Path)
- **Given** a target Kitty window whose remote control socket rejects connections
- **When** `send_text` is executed
- **Then** the controller MUST return `Err(TerminalError::InjectionFailed)`
- **And** no panic SHALL occur
