# Capability Specification: ipc-socket

## 1. Overview
The `ipc-socket` capability provides a local Unix domain socket IPC server that enables external desktop applications (such as the DankMaterialShell widget or CLI utilities) to interact with the KTV-Daemon. It binds to `$XDG_RUNTIME_DIR/teto.sock`, automatically removes stale socket files, broadcasts daemon FSM state transitions to all connected clients using framed newline-delimited JSON, and processes inbound control commands (`get_state`, `trigger_wake`, `cancel`, `confirm`). Trait abstractions and mock providers enable deterministic unit testing under Strict TDD.

## 2. Requirements

### REQ-IPC-001: Socket Path & Stale File Cleanup
The IPC server MUST bind to a Unix domain socket at `$XDG_RUNTIME_DIR/teto.sock`. If the file already exists on startup, the server MUST unlink the stale socket before binding. On graceful shutdown, the server SHALL unlink the socket file.

### REQ-IPC-002: Newline-Delimited JSON Event Broadcasting
The server MUST broadcast FSM state changes to all connected clients as newline-delimited JSON objects (`{"event": "state_changed", "state": "<state>", "detail": "<detail>"}`). State broadcasts SHALL occur asynchronously without blocking the daemon FSM.

### REQ-IPC-003: Inbound Command Processing
The server MUST accept and parse inbound client commands formatted as newline-delimited JSON. Supported commands SHALL include:
- `{"command": "get_state"}`: Returns the current FSM state immediately.
- `{"command": "trigger_wake"}`: Emits `Event::WakeWordDetected` to the daemon FSM.
- `{"command": "cancel"}`: Emits cancellation or `Event::Rejected` to the daemon FSM.
- `{"command": "confirm"}`: Emits `Event::Confirmed` to the daemon FSM.

### REQ-IPC-004: Concurrent Clients & Slow-Client Lag Isolation
The server MUST support multiple concurrent client connections. Each client connection SHALL use an isolated, bounded channel (capacity: 32 events). If a client fails to read events in time, slow-client drops MUST NOT block other clients or the FSM broadcast loop.

### REQ-IPC-005: Mock IPC Provider for Strict TDD
The module SHALL define an `IpcServer` trait and provide `MockIpcServer` and `MockIpcClient` abstractions to allow deterministic testing of connection handling, event emissions, and command dispatch without binding to physical filesystem paths.

## 3. Scenarios

### Scenario: Broadcast FSM State Transition to Connected Clients (Happy Path)
- **Given** an active IPC server and two connected clients
- **When** the daemon FSM transitions from `Idle` to `Listening`
- **Then** both clients MUST receive a JSON message `{"event":"state_changed","state":"listening"}` followed by a newline

### Scenario: Process Inbound Trigger Wake Command (Happy Path)
- **Given** a connected client
- **When** the client sends `{"command":"trigger_wake"}\n`
- **Then** the server MUST parse the command and dispatch `Event::WakeWordDetected` to `DaemonFsm`
- **And** the server MUST reply with `{"status":"ok"}\n`

### Scenario: Reject Malformed Inbound JSON (Error Path)
- **Given** a connected client
- **When** the client sends invalid JSON payload `{malformed_json}\n`
- **Then** the server MUST return an error response `{"error":"invalid_json"}\n`
- **And** the client connection SHALL remain open without crashing the server

### Scenario: Stale Socket Cleanup on Startup (Edge Case)
- **Given** a pre-existing orphaned socket file at `$XDG_RUNTIME_DIR/teto.sock` from an unclean shutdown
- **When** the IPC server initializes
- **Then** the server MUST unlink the stale file and successfully bind the new Unix listener

### Scenario: Client Disconnection Handling (Edge Case)
- **Given** a client connected to the IPC server
- **When** the client terminates the connection abruptly
- **Then** the server MUST reclaim connection resources without panicking or dropping other client sessions
