# Capability Specification: tool-registry

## 1. Overview
The `tool-registry` capability manages registration, JSON schema generation, security classification, and execution dispatch for daemon tools. Tools are partitioned into `Safe` and `Privileged` tiers. Destructive, elevated, or system-impacting actions (`sudo`, `rm`, `kill`, `reboot`, `shutdown`) are gated behind an explicit verbal confirmation barrier (`State::Confirming`), preventing unauthorized execution. A mock tool registry enables deterministic unit testing under Strict TDD.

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

## 3. Scenarios

### Scenario: Immediate Execution of Safe Tool (Happy Path)
- **Given** a safe tool `get_system_stats` registered in `ToolRegistry`
- **When** the cognitive engine dispatches a call to `get_system_stats`
- **Then** the tool MUST execute immediately without entering `Confirming` state
- **And** the execution output MUST be returned to the cognitive engine

### Scenario: Privileged Tool Requires Confirmation (Happy Path)
- **Given** a registered tool requesting command `sudo pacman -Syu`
- **When** the cognitive engine attempts execution
- **Then** the registry MUST classify the action as `ToolSecurity::Privileged`
- **And** the registry MUST NOT execute the command immediately
- **And** `Event::ConfirmationRequired` MUST be emitted with command and target details
- **And** `DaemonFsm` MUST transition to `Confirming`

### Scenario: Privileged Tool Executed on User Confirmation (Happy Path)
- **Given** a pending privileged command in `Confirming` state
- **When** `Event::Confirmed` is received
- **Then** the tool MUST execute
- **And** the command output MUST be returned to the cognitive loop

### Scenario: Privileged Tool Aborted on User Rejection (Happy Path)
- **Given** a pending privileged command in `Confirming` state
- **When** `Event::Rejected` is received
- **Then** the command MUST NOT execute
- **And** an execution cancellation message MUST be returned to the cognitive loop
- **And** `DaemonFsm` MUST transition to `Idle`

### Scenario: Unregistered Tool Rejection (Error Path)
- **Given** a tool call requesting an unregistered tool `non_existent_tool`
- **When** execution is requested
- **Then** the registry MUST return `ToolError::ToolNotFound`
- **And** no system command SHALL be executed
