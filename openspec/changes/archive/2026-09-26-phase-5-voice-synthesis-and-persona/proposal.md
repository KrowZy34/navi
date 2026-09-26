# Proposal: Phase 5 Voice Synthesis and Persona

## Intent
Implement the hybrid voice synthesis engine ("Punto Medio" latency target ~250ms) and real-time audio playback pipeline for Kasane Teto, integrating Spanish TTS, RVC timbre conversion, and instant barge-in cancellation.

## Scope
### In Scope
- Spanish Text-to-Speech synthesis trait and implementation leveraging Piper TTS.
- Voice conversion trait and client running Kasane Teto RVC (Retrieval-based Voice Conversion) to transform vocal timbre.
- Low-latency audio playback sink using `cpal` (PipeWire output), asynchronously streaming samples and emitting `Event::PlaybackComplete`.
- Instant barge-in cancellation: wake word detection during `State::Speaking` aborts playback immediately, transitioning `DaemonFsm` to `State::Listening`.
- End-to-end integration: LLM text in `Thinking` drives synthesis, triggers `Event::ResponseReady` to enter `Speaking`, streams audio, and returns to `Idle` upon completion.
- Strict TDD mock implementations (`MockTtsEngine`, `MockVoiceConverter`, `MockAudioSink`) for deterministic testing without physical audio devices or GPU models.

### Out of Scope
- DankMaterialShell socket server and QML widget (Phase 6).
- Systemd user service packaging (Phase 6).

## Capabilities
### New Capabilities
- `voice-synthesis`: Text-to-speech generation and RVC timbre conversion.
- `audio-playback`: Low-latency audio output sink with barge-in interruption.

### Modified Capabilities
- None.

## Approach
Introduce trait abstractions (`TtsEngine`, `VoiceConverter`, `AudioSink`) decoupling synthesis and playback from hardware dependencies. `VoiceSynthesisEngine` orchestrates the pipeline: Piper synthesizes Spanish speech frames, followed by RVC timbre conversion matching Kasane Teto's vocal profile. Synthesized PCM audio streams to an asynchronous `AudioSink` backed by `cpal`. A cancellation token allows immediate playback termination when the wake word triggers during `Speaking`. Trait mocks enable comprehensive test coverage without GPU inference or audio hardware.

## Affected Areas
- `Cargo.toml`: Add audio output dependencies.
- `src/synthesis/`: TTS engine, RVC converter, and synthesis orchestrator.
- `src/playback/`: `cpal` audio output sink, stream buffer, and cancellation handle.
- `src/main.rs`: Connect cognitive responses, synthesis, playback, and FSM transitions.
- `tests/`: Integration tests for synthesis, playback completion, and barge-in.

## Risks
- Latency exceeding ~250ms target. *Mitigation:* Fallback to direct TTS playback if RVC times out.
- Buffer underrun during playback. *Mitigation:* Pre-buffer audio chunks before playback.

## Rollback Plan
Revert commits introducing `phase-5-voice-synthesis-and-persona`. Phases 1–4 modules remain operational.

## Dependencies
- Crates: `cpal`, `tokio`, `tracing`, `thiserror`.
- Runtime: Piper TTS binary/model, local RVC server/model.

## Success Criteria
- Automated test suite passes under strict TDD (`cargo test`).
- Text prompt synthesizes vocal audio through the TTS + RVC pipeline.
- Playback stream terminates cleanly and emits `Event::PlaybackComplete`.
- Wake word event during playback halts output immediately and transitions FSM to `Listening`.
- 100% deterministic test coverage with mock components.
