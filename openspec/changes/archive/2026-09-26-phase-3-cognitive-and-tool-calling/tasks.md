# Tasks: Phase 3 Cognitive and Tool Calling

<!-- Review Workload Forecast
Decision needed before apply: No
Chained PRs recommended: No
Chain strategy: size-exception
400-line budget risk: Medium
-->

## Review Workload Forecast
Decision needed before apply: No
Chained PRs recommended: No
Chain strategy: size-exception
400-line budget risk: Medium

## Phase 1: Foundation
- [x] 1.1 Add dependencies `reqwest`, `serde`, `serde_json`, and `rusqlite` to `Cargo.toml`, and declare modules `stt`, `cognitive`, `tools`, and `memory` in `src/lib.rs`.
- [x] 1.2 Define error types `SttError`, `CognitiveError`, `ToolError`, and `MemoryError` in their respective module files (`src/stt/error.rs`, `src/cognitive/error.rs`, `src/tools/error.rs`, `src/memory/error.rs`).
- [x] 1.3 Define core types and trait interfaces (`SttEngine`, `LlmClient`, `ToolRegistry`, `MemoryStore`) across `src/stt/traits.rs`, `src/cognitive/traits.rs`, `src/tools/traits.rs`, and `src/memory/traits.rs`.

## Phase 2: Core Components with Strict TDD
- [x] 2.1 [RED] Write failing unit tests for `MockSttEngine` in `src/stt/whisper.rs` verifying Spanish transcription, empty audio buffer rejection, and non-speech silence handling.
- [x] 2.2 [GREEN] Implement `SttEngine` trait, `MockSttEngine`, and `WhisperHttpSttEngine` in `src/stt/whisper.rs` and `src/stt/mod.rs` until unit tests pass.
- [x] 2.3 [RED] Write failing unit tests for `SqliteMemoryStore` using in-memory databases (`:memory:`) in `src/memory/sqlite.rs` verifying table migrations, conversation turn persistence, and tool execution audit logging.
- [x] 2.4 [GREEN] Implement `MemoryStore` trait and `SqliteMemoryStore` in `src/memory/sqlite.rs` and `src/memory/mod.rs` until unit tests pass.
- [x] 2.5 [RED] Write failing unit tests for `ToolRegistry` and `ToolSecurity` in `src/tools/registry.rs` validating schema generation and `Safe` vs `Privileged` command classification.
- [x] 2.6 [GREEN] Implement `ToolRegistry` trait, `ToolSecurity` enum, and `MockToolRegistry` in `src/tools/registry.rs` and `src/tools/mod.rs` until unit tests pass.
- [x] 2.7 [RED] Write failing unit tests for `CognitiveEngine` in `src/cognitive/engine.rs` verifying Kasane Teto persona prompt injection, multi-turn tool calling loops, and 5-iteration recursion limits.
- [x] 2.8 [GREEN] Implement `CognitiveEngine`, `LlmClient` trait, and `MockLlmClient` in `src/cognitive/engine.rs` and `src/cognitive/mod.rs` until unit tests pass.

## Phase 3: Runtime Wiring & State Machine Integration
- [x] 3.1 Wire audio ingestion dispatch in `src/main.rs`: route `Event::SpeechEnd` audio buffers to `SttEngine` and forward recognized transcripts to `CognitiveEngine` during `State::Thinking`.
- [x] 3.2 Wire privileged confirmation barrier in `src/main.rs`: intercept `ToolSecurity::Privileged` invocations to emit `Event::ConfirmationRequired`, execute on `Event::Confirmed`, abort on `Event::Rejected`/`Timeout`, and emit `Event::ResponseReady` upon completion.

## Phase 4: Verification & Quality
- [x] 4.1 Implement integration tests in `tests/cognitive_test.rs` validating end-to-end voice query transcription, safe tool execution loops, and verbal confirmation safety barriers.
- [x] 4.2 Verify project builds and quality gates pass: run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check`.
