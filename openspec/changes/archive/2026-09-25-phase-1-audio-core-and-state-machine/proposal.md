# Proposal: Phase 1 Audio Core and State Machine

## Intent
Establish the core audio ingestion pipeline and daemon finite state machine (FSM) in Rust to provide reliable, low-latency audio capture and lifecycle orchestration.

## Scope
### In Scope
- Audio capture abstraction with `cpal` targeting PipeWire input.
- Real-time streaming resampling via `rubato` converting arbitrary sample rates (e.g. 44.1k/48kHz) to 16,000 Hz mono f32.
- Thread-safe bounded/lock-free ring buffer transferring audio frames between audio callback and async tasks.
- Core Daemon Finite State Machine (`Idle`, `Listening`, `Thinking`, `Speaking`, `Confirming`).
- Mock audio stream provider enabling strict TDD testing without audio hardware.

### Out of Scope
- ONNX wake word detection and Silero VAD (Phase 2).
- Whisper STT and Qwen LLM integration (Phase 3).
- Niri IPC, Kitty remote control, and execution security gate (Phase 4).
- Piper TTS and RVC synthesis (Phase 5).
- DankMaterialShell widget and systemd packaging (Phase 6).

## Capabilities
### New Capabilities
- `audio-capture`: Low-latency audio input capture and 16kHz resampling.
- `daemon-fsm`: Finite state machine coordinating daemon lifecycle and transitions.

### Modified Capabilities
- None.

## Approach
Implement modular Rust components for audio streaming and state orchestration. Audio capture uses `cpal` to acquire input streams, feeding frames to `rubato` for 16kHz mono f32 conversion. Resampled frames pass to async processing tasks via a lock-free ring buffer (`ringbuf`). A Tokio-based state machine manages lifecycle transitions triggered by events. Trait-based mock sources satisfy strict TDD without real audio hardware.

## Affected Areas
- `Cargo.toml`: Add dependencies (`cpal`, `rubato`, `tokio`, `thiserror`, `tracing`, `ringbuf`).
- `src/`: Audio capture module, resampler, ring buffer abstractions, and FSM engine.
- `tests/`: Unit and integration test suites using mock streams.

## Risks
- Audio driver variability: PipeWire/ALSA configurations vary in channel counts or buffer sizes. *Mitigation:* Resampler handles channel downmixing and dynamic buffering.
- Audio callback underrun/overrun: Blocking in the audio callback causes glitches. *Mitigation:* Lock-free ring buffer decouples real-time callback from async runtime.

## Rollback Plan
Revert Phase 1 git commits to restore the initial empty workspace. No persistent data or databases are affected.

## Dependencies
- Crates: `cpal`, `rubato`, `tokio`, `ringbuf`, `thiserror`, `tracing`.
- System: PipeWire/ALSA development libraries (`alsa-lib` / `libasound2-dev`).

## Success Criteria
- Automated test suite passes under strict TDD (`cargo test`).
- Resampler reliably converts 44.1kHz and 48kHz audio to 16,000 Hz mono f32.
- FSM deterministically executes state transitions (`Idle` -> `Listening` -> `Thinking` -> `Speaking`/`Confirming` -> `Idle`).
- Non-blocking audio streaming with zero thread contention or memory leaks.
