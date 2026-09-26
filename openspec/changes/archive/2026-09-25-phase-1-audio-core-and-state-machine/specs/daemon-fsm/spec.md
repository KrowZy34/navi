# Capability Specification: daemon-fsm

## 1. Overview
The `daemon-fsm` capability implements the core finite state machine (FSM) managing daemon lifecycle states and transitions. The FSM deterministically coordinates states (`Idle`, `Listening`, `Thinking`, `Speaking`, `Confirming`) driven by audio and cognitive events. It enforces security boundaries for privileged actions, supports immediate speech barge-in, and broadcasts state updates to decoupled observers.

## 2. Requirements

### REQ-FSM-001: Core State Machine Definition
The daemon FSM MUST implement the following mutually exclusive states:
- `Idle`: Dormant state waiting for wake word activation.
- `Listening`: Active audio ingestion following wake trigger.
- `Thinking`: Processing speech transcript or querying LLM.
- `Speaking`: Playing synthesized voice output.
- `Confirming`: Awaiting explicit user confirmation for privileged commands.

### REQ-FSM-002: Deterministic State Transitions
The FSM MUST transition deterministically in response to valid events:
- From `Idle` on `WakeWordDetected` -> `Listening`
- From `Listening` on `SpeechEnd` -> `Thinking`
- From `Thinking` on `ResponseReady` -> `Speaking`
- From `Thinking` on `ConfirmationRequired` -> `Confirming`
- From `Confirming` on `Confirmed` -> `Thinking`
- From `Speaking` on `PlaybackComplete` -> `Idle`

### REQ-FSM-003: Invalid Transition Rejection
When an unexpected or invalid event is dispatched for the current state (e.g., `SpeechEnd` while in `Idle`, or `PlaybackComplete` while in `Listening`), the FSM MUST reject the event, retain its current state, and return `FsmError::InvalidTransition`.

### REQ-FSM-004: Speaking Barge-In Interruption
While in the `Speaking` state, receipt of a `WakeWordDetected` event MUST immediately transition the FSM to `Listening` and issue a cancellation signal to the audio playback subsystem.

### REQ-FSM-005: Privileged Confirmation Barrier
When a privileged or destructive action is required, the FSM MUST transition to `Confirming`. In `Confirming`, the FSM SHALL only accept `Confirmed`, `Rejected`, or `Timeout` events. On `Rejected` or `Timeout`, the FSM MUST abort execution and transition to `Idle` or emit a cancellation notification.

### REQ-FSM-006: Asynchronous State Broadcast
The FSM SHALL notify decoupled observers of all state changes using an asynchronous Tokio broadcast or watch channel without blocking state transitions.

## 3. Scenarios

### Scenario: Standard Voice Query Cycle (Happy Path)
- **Given** the daemon FSM is initialized in `Idle` state
- **When** event `WakeWordDetected` is dispatched, the state transitions to `Listening`
- **When** event `SpeechEnd` is dispatched, the state transitions to `Thinking`
- **When** event `ResponseReady` is dispatched, the state transitions to `Speaking`
- **When** event `PlaybackComplete` is dispatched, the state transitions to `Idle`
- **Then** all state changes are sequentially emitted to the state broadcast channel

### Scenario: Privileged Command Confirmation (Happy Path)
- **Given** the daemon FSM is in `Thinking` state
- **When** event `ConfirmationRequired` is dispatched with target command details
- **Then** the FSM transitions to `Confirming` state
- **When** event `Confirmed` is dispatched
- **Then** the FSM transitions to `Thinking` to execute the approved action

### Scenario: Voice Interruption / Barge-In (Happy Path)
- **Given** the daemon FSM is in `Speaking` state
- **When** event `WakeWordDetected` is dispatched
- **Then** the FSM MUST transition immediately to `Listening`
- **And** a playback abort signal MUST be emitted to interrupt audio output

### Scenario: Disallowed Transition in Idle State (Error Path)
- **Given** the daemon FSM is in `Idle` state
- **When** event `SpeechEnd` is dispatched
- **Then** the FSM MUST reject the transition with `FsmError::InvalidTransition`
- **And** the state MUST remain `Idle`

### Scenario: Disallowed Event in Confirming State (Error Path)
- **Given** the daemon FSM is in `Confirming` state awaiting user voice confirmation
- **When** event `ResponseReady` is dispatched
- **Then** the FSM MUST reject the transition with `FsmError::InvalidTransition`
- **And** the state MUST remain `Confirming`

### Scenario: Confirmation Timeout (Edge Case)
- **Given** the daemon FSM is in `Confirming` state
- **When** the confirmation timer expires and event `Timeout` is dispatched
- **Then** the FSM transitions to `Idle`
- **And** the pending privileged action is discarded
