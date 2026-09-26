# Capability Specification: tool-registry

## 1. Overview
The `tool-registry` capability manages registration, JSON schema generation, security classification, and execution dispatch for daemon tools. Tools are partitioned into `Safe` and `Privileged` tiers. It integrates concrete desktop automation tools for Niri Wayland window management and Kitty terminal command execution. Destructive, elevated, or system-impacting terminal actions (`sudo`, `rm`, `kill`, `reboot`, `shutdown`) are gated behind an explicit verbal confirmation barrier (`State::Confirming`), preventing unauthorized execution. A mock tool registry enables deterministic unit testing under Strict TDD.

## 2. Requirements

### REQ-TOOL-001: Tool Registration and Schema Export
The tool registry MUST maintain a registry of executable tools. It SHALL generate OpenAI-compatible JSON function definitions (specifying tool name, description, and parameter JSON schemas) for all registered tools.

### REQ-TOOL-002: Security Classification
Each tool and requested command execution MUST be evaluated and assigned one of two security levels:
- `ToolSecurity::Safe`: Read-only queries, non-destructive status checks, or standard application controls.
- `ToolSecurity::Privileged`: Elevated commands (`sudo`), destructive file operations (`rm`), process termination (`kill`), or system state alterations (`reboot`, `shutdown`).

### REQ-TOOL-003: Privileged Confirmation Barrier
When a tool invocation is classified as `Privileged`, the registry MUST NOT execute the tool immediately. It MUST emit `Event::ConfirmationRequired { command, target }` to transition `DaemonFsm` into `State::Confirming`.

### REQ-TOOL-004: Execution Dispatch on Confirmation
Upon receipt of `Event::Confirmed`, the registry MUST execute the pending privileged tool and return the output to the cognitive loop. Upon receipt of `Event::Rejected` or `Event::Timeout`, the registry MUST abort execution and return a cancellation result without modifying system state.

### REQ-TOOL-005: Safe Tool Immediate Dispatch
When a tool invocation is classified as `Safe`, the registry MUST execute the tool immediately without prompting for confirmation.

### REQ-TOOL-006: Mock Tool Registry for Strict TDD
The module SHALL define a `ToolRegistry` trait and implement `MockToolRegistry` allowing simulated tool execution, schema inspection, and security barrier verification without running real operating system processes.

### REQ-TOOL-007: Concrete Desktop Automation Tools
The tool registry MUST register the following concrete desktop automation tools:
- `execute_terminal_command`: Injects a command string into a disambiguated Kitty terminal.
- `get_focused_window`: Queries Niri for current active window details.
- `list_windows`: Queries Niri for all open windows across workspaces.
- `switch_workspace`: Shifts active desktop workspace to a specified workspace ID.
- `focus_window`: Shifts compositor focus to a specified window by ID.

### REQ-TOOL-008: Terminal Command Security Gate
When `execute_terminal_command` is called, the registry MUST analyze the command text:
- Commands containing privileged operations (`sudo`, `rm`, `kill`, `pkill`, `reboot`, `shutdown`, `ssh`) MUST be classified as `ToolSecurity::Privileged` and gated via `Event::ConfirmationRequired`.
- Non-privileged commands (e.g., `git status`, `cargo test`, `ls`) MUST be classified as `ToolSecurity::Safe` and executed immediately.

## 3. Scenarios

### Scenario: Immediate Execution of Safe Terminal Command (Happy Path)
- **Given** `execute_terminal_command` is registered in `ToolRegistry`
- **When** the cognitive engine invokes `execute_terminal_command` with `git status`
- **Then** the command MUST be classified as `ToolSecurity::Safe`
- **And** the command MUST be injected immediately into the target terminal without entering `Confirming`

### Scenario: Privileged Terminal Command Requires Confirmation (Happy Path)
- **Given** `execute_terminal_command` is registered in `ToolRegistry`
- **When** the cognitive engine invokes `execute_terminal_command` with `sudo pacman -Syu`
- **Then** the command MUST be classified as `ToolSecurity::Privileged`
- **And** the registry MUST NOT inject the command immediately
- **And** `Event::ConfirmationRequired` MUST be emitted specifying command and target
- **And** `DaemonFsm` MUST transition to `Confirming`

### Scenario: Privileged Command Injected on User Confirmation (Happy Path)
- **Given** a pending privileged command `sudo reboot` in `Confirming` state
- **When** `Event::Confirmed` is received
- **Then** the command MUST be injected into the target terminal
- **And** the execution result MUST be returned to the cognitive loop

### Scenario: Privileged Command Aborted on User Rejection (Happy Path)
- **Given** a pending privileged command `rm -rf /tmp/build` in `Confirming` state
- **When** `Event::Rejected` is received
- **Then** the command MUST NOT be injected into the terminal
- **And** `DaemonFsm` MUST transition to `Idle`

### Scenario: Desktop Window Query Tool Execution (Happy Path)
- **Given** `list_windows` is registered in `ToolRegistry`
- **When** `list_windows` is invoked
- **Then** the tool MUST return a JSON list of open windows from Niri IPC
