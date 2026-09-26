# Capability Specification: persistent-memory

## 1. Overview
The `persistent-memory` capability persists conversation dialogue turns and tool execution audit trails into an embedded SQLite database using `rusqlite`. It enables multi-turn conversational context recall across assistant interactions and logs privileged action decisions. It supports in-memory SQLite instances (`:memory:`) to provide isolated, fast, and deterministic test execution under Strict TDD.

## 2. Requirements

### REQ-MEM-001: Schema Initialization and Migrations
The memory subsystem MUST initialize SQLite database tables if they do not exist:
- `conversation_turns`: `id` (INTEGER PRIMARY KEY AUTOINCREMENT), `session_id` (TEXT NOT NULL), `role` (TEXT NOT NULL), `content` (TEXT NOT NULL), `created_at` (DATETIME DEFAULT CURRENT_TIMESTAMP).
- `tool_executions`: `id` (INTEGER PRIMARY KEY AUTOINCREMENT), `turn_id` (INTEGER REFERENCES conversation_turns(id)), `tool_name` (TEXT NOT NULL), `arguments` (TEXT NOT NULL), `result` (TEXT NOT NULL), `security_level` (TEXT NOT NULL), `confirmed` (BOOLEAN NOT NULL), `created_at` (DATETIME DEFAULT CURRENT_TIMESTAMP).

### REQ-MEM-002: Conversation Turn Persistence
The memory engine MUST persist each conversation message (`user`, `assistant`, `tool`) with its associated role, content, and session timestamp.

### REQ-MEM-003: Tool Action Audit Persistence
The memory engine MUST record each tool execution, storing tool name, arguments, security classification (`Safe` vs `Privileged`), confirmation status, and output.

### REQ-MEM-004: Context Querying
The memory engine MUST provide a method to retrieve the last `N` conversation turns for a given session, ordered chronologically, to prime LLM context windows.

### REQ-MEM-005: Memory Store Trait and In-Memory Testing
The module SHALL define a `MemoryStore` trait and support in-memory SQLite storage (`:memory:`). All schema operations and queries MUST execute identically in memory and on disk.

## 3. Scenarios

### Scenario: Persist and Retrieve Multi-Turn Dialogue (Happy Path)
- **Given** an initialized `MemoryStore`
- **When** a user turn "Hola Teto" and assistant turn "¡Hola!" are recorded
- **Then** querying the last 10 turns for the session MUST return both records in chronological order
- **And** the role and content MUST match the recorded inputs

### Scenario: Audit Log Privileged Tool Action (Happy Path)
- **Given** an approved privileged execution of `sudo systemctl restart pipewire`
- **When** the action is logged to `MemoryStore`
- **Then** a record in `tool_executions` MUST be created with `security_level = 'Privileged'` and `confirmed = 1`
- **And** querying tool history MUST return the execution record

### Scenario: Database Initialization Idempotence (Happy Path)
- **Given** an existing SQLite database with initialized tables
- **When** the initialization routine is executed again
- **Then** table creation statements MUST succeed without error or data loss

### Scenario: Database Constraint or Query Error Handling (Error Path)
- **Given** a database connection that encounters an execution error or constraint violation
- **When** a write operation is attempted
- **Then** the memory engine MUST return `Err(MemoryError::StorageError)` without panicking

### Scenario: Empty History Retrieval (Edge Case)
- **Given** a fresh session ID with no recorded turns
- **When** `get_recent_turns()` is invoked
- **Then** the engine MUST return an empty list without error
