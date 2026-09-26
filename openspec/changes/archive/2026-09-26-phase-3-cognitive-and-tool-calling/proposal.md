# Proposal: Phase 3 Cognitive and Tool Calling

## Intent
Implement KTV-Daemon's cognitive core: Whisper Speech-to-Text (STT), Qwen 2.5 (3B-Instruct) LLM conversation with OpenAI-compatible tool calling, privileged confirmation security barrier, and SQLite persistent memory.

## Scope
### In Scope
- Local Whisper STT transcribing 16kHz mono audio buffers to Spanish text.
- Cognitive engine querying local Qwen 2.5 (3B-Instruct) via OpenAI API, supporting Kasane Teto persona, dialogue history, and function calling.
- Tool registry for system queries, classifying privileged operations (`sudo`, `rm`, `kill`, `reboot`).
- Confirmation barrier routing privileged tools to `Confirming`, awaiting verbal `Confirmed`/`Rejected`.
- SQLite persistent storage (`rusqlite`) for conversation turns and executed actions.
- FSM integration: `SpeechEnd` triggers STT, text activates `CognitiveEngine` in `Thinking`, privileged tools trigger `ConfirmationRequired`, response triggers `ResponseReady`.
- Mock implementations (`MockSttEngine`, `MockLlmClient`, `MockToolRegistry`, in-memory SQLite) for strict TDD.

### Out of Scope
- Niri Wayland IPC and Kitty remote control protocol (Phase 4).
- Piper TTS and RVC voice synthesis audio output (Phase 5).
- DankMaterialShell socket server and widget (Phase 6).

## Capabilities
### New Capabilities
- `speech-to-text`: Local audio transcription capability.
- `cognitive-engine`: LLM conversation and tool-calling orchestration.
- `tool-registry`: Tool execution engine with safety barrier.
- `persistent-memory`: SQLite persistence capability.

### Modified Capabilities
- None.

## Approach
Define traits (`SttEngine`, `LlmClient`, `ToolRegistry`, `MemoryStore`) to decouple runtime inference. `SttEngine` transcribes audio on `SpeechEnd`. `CognitiveEngine` queries Qwen 2.5 with tool schemas. Privileged tools trigger `Event::ConfirmationRequired` into `State::Confirming`. Validated tool outputs return to the LLM until final text emits `Event::ResponseReady`. Dialogue turns persist to SQLite. Mocks and in-memory SQLite enable deterministic testing without external services.

## Affected Areas
- `Cargo.toml`: Add `reqwest`, `serde`, `serde_json`, `rusqlite`.
- `src/stt/`: STT traits, Whisper wrapper, and mocks.
- `src/cognitive/`: LLM client, tool schemas, and persona prompts.
- `src/tools/`: Tool registry and execution security barrier.
- `src/memory/`: SQLite schema and conversation persistence.
- `src/main.rs`: Audio loop and FSM engine integration.
- `tests/`: Integration tests for cognitive pipeline and confirmation.

## Risks
- Local LLM latency or downtime. *Mitigation:* Timeout handling and fallback responses.
- Malformed tool JSON. *Mitigation:* Serde validation with self-correcting error prompts.

## Rollback Plan
Revert commits introducing `phase-3-cognitive-and-tool-calling`. Phases 1 and 2 modules remain functional.

## Dependencies
- Crates: `reqwest`, `serde`, `serde_json`, `rusqlite`.
- External: Local Ollama/llama.cpp server, Whisper model/service.

## Success Criteria
- Automated test suite passes under strict TDD (`cargo test`).
- Transcribed speech drives LLM tool calling and text generation.
- Safe tools run automatically; privileged tools enforce verbal confirmation.
- Conversation turns persist correctly to SQLite.
- 100% deterministic test coverage using mocks and in-memory SQLite.
