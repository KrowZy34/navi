# Design: Phase 3 Cognitive and Tool Calling

## Technical Approach
Implements KTV-Daemon's cognitive subsystem for STT, reasoning, tools, safety, and memory. Flushed 16kHz audio passes to `SttEngine` for Spanish transcription. The text is stored in `MemoryStore` (`rusqlite`) and routed to `CognitiveEngine`. `CognitiveEngine` queries local Qwen 2.5 3B-Instruct via `LlmClient` with Kasane Teto's persona and tool schemas. `ToolRegistry` runs `Safe` tools immediately; `Privileged` operations (`sudo`, `rm`, `kill`) emit `Event::ConfirmationRequired` entering `State::Confirming`. On `Confirmed`, execution proceeds; on `Rejected`/`Timeout`, it aborts. Final text emits `Event::ResponseReady`.

## Architecture Decisions
- **Local STT Engine**:
  - *Choice*: `SttEngine` trait with `WhisperHttpSttEngine` and `MockSttEngine`.
  - *Alternatives*: In-process `whisper-rs`.
  - *Rationale*: HTTP isolates process and VRAM; mock enables fast CI testing.
- **Local LLM Client**:
  - *Choice*: `LlmClient` querying OpenAI-compatible `/v1/chat/completions` (Ollama/llama.cpp).
  - *Alternatives*: Native Ollama API, in-process bindings.
  - *Rationale*: Standard schema enables backend swapping and reliable tool call parsing.
- **Kasane Teto Persona Prompt**:
  - *Choice*: Energetic, Spanish chimera vocaloid assistant for Arch Linux/Niri/Kitty (max 2 sentences).
  - *Alternatives*: Generic assistant prompt.
  - *Rationale*: Distinct persona with low voice latency.
- **Tool Security Barrier**:
  - *Choice*: Two-tier security (`Safe` vs `Privileged`). Gating destructive commands (`sudo`, `rm`, `kill`) behind verbal confirmation (`State::Confirming`).
  - *Alternatives*: Unrestricted execution, sandbox without confirmation.
  - *Rationale*: Blocks prompt injection and hallucinations from damaging system state.
- **Persistent Memory with SQLite**:
  - *Choice*: Embedded `rusqlite` (`memory.db`) storing `conversation_turns` and `tool_executions`; `:memory:` in tests.
  - *Alternatives*: Flat JSON files, vector DB.
  - *Rationale*: ACID safety, zero daemon overhead, instant test isolation.
- **Trait Abstractions for Strict TDD**:
  - *Choice*: Traits (`SttEngine`, `LlmClient`, `ToolRegistry`, `MemoryStore`) with deterministic mocks.
  - *Alternatives*: Live local models in tests.
  - *Rationale*: Guarantees 100% offline, deterministic CI test runs.

## Data Flow
```text
[SpeechEnd] -> [SttEngine] -> [MemoryStore]
                   │
                   ▼
[Teto Prompt] -> [CognitiveEngine] <-> [LlmClient]
                        │
                Safe ───┴─── Privileged
                 │                 │
           [ToolRegistry]   [Confirming State]
                 │            ├── Confirmed -> execute
             Reinject         └── Rejected -> Idle
```

## File Changes
| Path | Action | Description |
|---|---|---|
| `Cargo.toml` | Modify | Add `reqwest`, `serde`, `serde_json`, `rusqlite` |
| `src/lib.rs` | Modify | Export `stt`, `cognitive`, `tools`, `memory` |
| `src/stt/` | Create | `SttEngine` trait, Whisper HTTP, mock |
| `src/cognitive/` | Create | `CognitiveEngine`, `LlmClient`, persona prompt, mocks |
| `src/tools/` | Create | `ToolRegistry`, `ToolSecurity`, mock, tools |
| `src/memory/` | Create | `MemoryStore`, `SqliteMemoryStore`, schema & queries |
| `src/main.rs` | Modify | Wire STT, CognitiveEngine, and confirmation loop |
| `tests/cognitive_test.rs` | Create | Integration tests for cognitive pipeline |

## Interfaces / Contracts
```rust
pub enum SttResult { Text(String), NoSpeech }
pub trait SttEngine: Send + Sync { fn transcribe(&self, audio: &[f32]) -> Result<SttResult, SttError>; }

pub struct ToolCall { pub id: String, pub name: String, pub arguments: String }
pub struct ToolDefinition { pub name: String, pub description: String, pub parameters: serde_json::Value }
pub struct ChatMessage { pub role: String, pub content: Option<String>, pub tool_calls: Option<Vec<ToolCall>> }
pub trait LlmClient: Send + Sync {
    async fn chat_complete(&self, msgs: &[ChatMessage], tools: &[ToolDefinition]) -> Result<ChatMessage, CognitiveError>;
}

pub enum ToolSecurity { Safe, Privileged }
pub trait ToolRegistry: Send + Sync {
    fn schemas(&self) -> Vec<ToolDefinition>;
    fn classify(&self, name: &str, args: &str) -> ToolSecurity;
    async fn execute(&self, name: &str, args: &str) -> Result<String, String>;
}

pub trait MemoryStore: Send + Sync {
    fn add_turn(&self, session: &str, role: &str, text: &str) -> Result<i64, MemoryError>;
    fn log_tool(&self, id: Option<i64>, tool: &str, args: &str, out: &str, sec: ToolSecurity, ok: bool) -> Result<(), MemoryError>;
    fn get_turns(&self, session: &str, limit: usize) -> Result<Vec<ChatMessage>, MemoryError>;
}
```

## Testing Strategy
- **Unit Tests (Strict TDD)**:
  - `stt`: Verify `MockSttEngine` transcription, silence/empty rejection, errors.
  - `cognitive`: Verify persona injection, tool parsing, 5-iteration cap.
  - `tools`: Verify `ToolSecurity` classification for safe vs privileged commands.
  - `memory`: Verify `:memory:` schema creation, turn storage, tool logging, query.
- **Integration Tests (`tests/cognitive_test.rs`)**:
  - `test_e2e_reply`: STT -> LLM reply -> `Event::ResponseReady`.
  - `test_safe_tool`: Query -> tool execution -> reinjection -> final reply.
  - `test_privileged_confirm`: Tool -> `ConfirmationRequired` -> `Confirmed` -> execute.
  - `test_privileged_reject`: Tool -> `ConfirmationRequired` -> `Rejected` -> `State::Idle`.

## Threat Matrix
| Threat | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Prompt Injection | Critical | Medium | Destructive commands require verbal confirmation. |
| Runaway Recursion | High | Medium | Hard cap of 5 iterations; emit fallback reply. |
| SQLite Failure | Medium | Low | Non-fatal logging; fallback prevents daemon panic. |
| Offline LLM | High | Medium | 10s timeout; transition FSM to `Idle` on failure. |

## Migration / Rollout
- Non-breaking extension over Phase 1 audio/FSM and Phase 2 detectors.
- Auto-initializes SQLite `memory.db` schema at runtime.
- Rollback: Revert `phase-3-cognitive-and-tool-calling` commits.

## Open Questions
- Streaming response chunking for low-latency TTS synthesis in Phase 5.
- Context window pruning strategy for long multi-turn sessions.
