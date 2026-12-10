# Change 0003: Async Whisper STT, Ollama Pre-Warming, Sentence-Streaming Piper, and Live Mode

- **Date:** 2026-12-09
- **Issue:** Closes `#3` (Phase 1 — Core Local Voice Pipeline & Live Mode)

## Summary
Completed Navi's end-to-end local voice pipeline with zero idle VRAM: replaced blocking STT with async `whisper-cli` and `whisper-server` HTTP backends, migrated the LLM client to native Ollama `/api/chat` with predictive pre-warming and instant VRAM eviction, wired sentence-by-sentence Piper TTS streaming with zero-VRAM `NoopVoiceConverter` and `rubato` playback resampling, fixed duplicate user-turn persistence, added per-turn `CancellationToken` propagation, and implemented continuous Live conversation mode.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/stt/traits.rs`, `src/stt/mod.rs`, `src/stt/whisper.rs` | Converted `SttEngine::transcribe` to `async`, added `WhisperCliSttEngine` (greedy `-bs 1 -bo 1 -nt --no-prints`, RAII temp WAV cleanup, `kill_on_drop(true)`, `is_blank_transcript`), and refactored `WhisperHttpSttEngine` to non-blocking async `reqwest` without `block_in_place`. |
| `src/synthesis/rvc.rs`, `src/synthesis/piper.rs`, `src/synthesis/mod.rs` | Added zero-VRAM pass-through `NoopVoiceConverter` (default when `tts.rvc_endpoint` is unset), and added configurable `--length-scale` and `kill_on_drop(true)` to `PiperTtsEngine`. |
| `src/playback/sink.rs` | Added `resample_audio` (`rubato::FftFixedInOut` with linear fallback) to match PipeWire/DAC output sample rates and a cancellable ~40 ms hardware buffer drain before dropping the stream so final syllables are not clipped. |
| `src/cognitive/traits.rs`, `src/cognitive/ollama.rs` | Added `tool_call_id` (`ChatMessage::tool_with_id`) and `LlmClient::chat_stream`. Migrated `OllamaLlmClient` to native Ollama `/api/chat` with `preload`, `unload` (`keep_alive: 0`), dynamic `set_keep_alive` shared across clones (`Standby` vs `Live`), structured object/string tool call parsing, and NDJSON token streaming. |
| `src/cognitive/engine.rs`, `src/cognitive/mod.rs` | Added `SentenceChunker` (preserving decimals like `3.14` and Spanish punctuation), `CognitiveEngine::process_streaming`, `tool_call_id` propagation, and `MockLlmClient::recorded_requests` + `CognitiveEngine::llm()`. |
| `src/fsm/state.rs`, `src/ipc/protocol.rs` | Added `Event::ContinueListening` (`State::Speaking -> State::Listening`) for continuous Live mode and `IpcCommand::SetLiveMode { enabled: bool }` to the Unix socket IPC protocol. |
| `src/main.rs` | Wired `ActiveStt` (`WhisperCli`/`WhisperHttp`), `ActiveVoiceConverter` (`Noop`/`Rvc`), predictive `spawn_prewarm` on `Idle -> Listening`, `spawn_unload` on Live exit/timeout/cancel, per-turn `CancellationToken` across STT/LLM/Piper/playback, the `set_conversation_mode` tool (`live`/`standby`), Live mode silence auto-exit, and loaded `prior_history` before saving the current user turn to eliminate duplicate prompts. |
| `tests/cognitive_test.rs`, `tests/voice_pipeline_test.rs` | Updated async STT calls and added 6 integration tests covering `NoopVoiceConverter`, `resample_audio` (22.05 kHz -> 48 kHz), duplicate-turn prevention, Live mode FSM cycle, Spanish `SentenceChunker`, and a real Piper -> `WhisperCliSttEngine` async CPU roundtrip. |

## Architectural Highlights
- **0 MB Idle VRAM Lifecycle:** Wake word and Silero VAD run exclusively on CPU. On `Idle -> Listening`, `spawn_prewarm` warms Ollama (`messages: []`, `keep_alive = 45s` in Standby or `2m` in Live) while the user speaks. Exiting Live mode (via tool, IPC, cancel, or `live_mode.idle_timeout_secs`) immediately sends `keep_alive: 0` to evict VRAM back to baseline.
- **Low-Latency Sentence Streaming:** Streamed NDJSON tokens feed `SentenceChunker` so Piper synthesizes and plays the first completed sentence while Ollama continues generating the remainder of the response.
- **State Invariant:** Transitioning back to `State::Idle` (including STT `NoSpeech`/error fallback or cancel) always resets `live_mode` to `false`, restores Standby `keep_alive`, and unloads VRAM if Live mode was active.

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test voice_pipeline_test -- --nocapture` — 6/6 passed in `4.25 s` (including real Piper `es_MX-claude-high` -> `whisper-cli` `ggml-small-q5_1` async CPU roundtrip)
- `cargo test --locked` — 149/149 passed (99 unit + 50 integration, 0 failed, 0 ignored)
