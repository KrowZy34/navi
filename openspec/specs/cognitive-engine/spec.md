# Capability Specification: cognitive-engine

## 1. Overview
The `cognitive-engine` capability coordinates multi-turn conversational dialogue and function calling using local Qwen 2.5 3B-Instruct via an OpenAI-compatible HTTP API. It infuses responses with the Kasane Teto persona, manages conversation history, parses structured tool call requests from the model, and executes an iterative tool result injection loop until a final natural language response is generated and emitted as `Event::ResponseReady`. A mock LLM client enables deterministic unit and integration tests under Strict TDD.

## 2. Requirements

### REQ-COG-001: Persona Prompt Injection
The cognitive engine MUST prepend a system prompt defining the Kasane Teto persona (energetic, playful chimera vocaloid, Spanish-speaking, concise desktop assistant for Arch Linux, Niri, and Kitty) to all LLM requests.

### REQ-COG-002: Multi-Turn Context Management
The engine MUST maintain dialogue context across conversational turns. It SHALL format messages following the OpenAI chat schema (`system`, `user`, `assistant`, `tool`).

### REQ-COG-003: OpenAI-Compatible Tool Invocation
The engine MUST supply available tool JSON schemas in API requests to the local Qwen 2.5 endpoint (`/v1/chat/completions`). When the model returns `tool_calls`, the engine MUST parse tool names and JSON argument payloads.

### REQ-COG-004: Tool Result Injection Loop
When tool calls are received, the engine MUST dispatch them to the tool registry, append the tool output as a `role: tool` message, and query the LLM again. The engine MUST repeat this loop until the model generates a final text message or reaches a maximum loop iteration limit (default: 5).

### REQ-COG-005: Final Response Text Emission
When the model produces a final assistant text response without pending tool calls, the engine MUST emit the response text and trigger `Event::ResponseReady` in `DaemonFsm`.

### REQ-COG-006: Mock LLM Client for Strict TDD
The module SHALL define an `LlmClient` trait and implement `MockLlmClient`. `MockLlmClient` MUST support pre-programmed sequences of tool calls and text responses to enable deterministic testing without external LLM processes.

## 3. Scenarios

### Scenario: Single-Turn Conversational Reply (Happy Path)
- **Given** a `CognitiveEngine` with `MockLlmClient` configured to return "¡Hola! ¿En qué puedo ayudarte hoy?"
- **When** the user query "Hola Teto" is processed in `Thinking` state
- **Then** the engine MUST query the LLM with Kasane Teto system prompt and user text
- **And** the engine MUST emit `Event::ResponseReady` with the persona response text

### Scenario: Safe Tool Execution Loop (Happy Path)
- **Given** a user query "Dime la hora actual"
- **And** `MockLlmClient` first returns a tool call for `get_current_time`
- **And** `MockLlmClient` subsequently returns "Son las 3 de la tarde" after receiving tool output
- **When** the cognitive loop executes
- **Then** the engine MUST dispatch `get_current_time` to the tool registry
- **And** inject the tool result back into conversation history
- **And** emit `Event::ResponseReady` with "Son las 3 de la tarde"

### Scenario: Maximum Tool Call Recursion Exceeded (Edge Case)
- **Given** an LLM generating indefinite repeated tool calls
- **When** the tool call loop reaches 5 iterations
- **Then** the engine MUST terminate the loop
- **And** emit `Event::ResponseReady` with a graceful fallback error message in persona voice

### Scenario: LLM Connection Failure (Error Path)
- **Given** the local LLM endpoint is unreachable
- **When** `CognitiveEngine::process()` is invoked
- **Then** the engine MUST return `CognitiveError::ServiceUnavailable`
- **And** the FSM MUST transition to `Idle` with an appropriate error event
