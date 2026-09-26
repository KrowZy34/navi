# Tasks: Phase 5 Voice Synthesis and Persona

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
- [x] 1.1 Add dependency `tokio-util = "0.7"` to `Cargo.toml` and declare modules `synthesis` and `playback` in `src/lib.rs`.
- [x] 1.2 Define error types `SynthesisError` in `src/synthesis/error.rs` and `PlaybackError` in `src/playback/mod.rs`.
- [x] 1.3 Define `AudioBuffer` struct, `PlaybackStatus` enum, and trait definitions `TtsEngine`, `VoiceConverter`, and `AudioSink` in `src/synthesis/traits.rs` and `src/playback/mod.rs`.

## Phase 2: Core Components with Strict TDD
- [x] 2.1 [RED] Write failing unit tests for `MockTtsEngine`, `PiperTtsEngine`, `MockVoiceConverter`, `RvcConverter`, and `VoiceSynthesisEngine` in `src/synthesis/piper.rs`, `src/synthesis/rvc.rs`, and `src/synthesis/mod.rs` verifying synthesis, timbre transformation, empty text rejection, and graceful fallback to base audio upon RVC error/timeout.
- [x] 2.2 [GREEN] Implement `PiperTtsEngine` in `src/synthesis/piper.rs`, `RvcConverter` in `src/synthesis/rvc.rs`, and `VoiceSynthesisEngine` in `src/synthesis/mod.rs` until unit tests pass.
- [x] 2.3 [RED] Write failing unit tests for `MockAudioSink`, `CpalAudioSink`, and barge-in interruption in `src/playback/sink.rs` verifying asynchronous playback completion and `<20ms` stream cancellation via `CancellationToken`.
- [x] 2.4 [GREEN] Implement `CpalAudioSink` in `src/playback/sink.rs` and `MockAudioSink` in `src/playback/mod.rs` until unit tests pass.

## Phase 3: Runtime Integration
- [x] 3.1 Wire `VoiceSynthesisEngine` and `CpalAudioSink` into the daemon runtime loop in `src/main.rs`: on cognitive response in `State::Thinking`, synthesize vocal audio and transition to `State::Speaking`.
- [x] 3.2 Wire playback execution and barge-in in `src/main.rs`: stream audio through `AudioSink`, emit `Event::PlaybackComplete` to return to `State::Idle`, and ensure `Event::WakeWordDetected` during `Speaking` aborts playback within 20ms and transitions to `State::Listening`.

## Phase 4: Verification & Quality
- [x] 4.1 Implement integration tests in `tests/voice_synthesis_test.rs` validating end-to-end text synthesis, RVC fallback, playback completion, and wake word barge-in interruption.
- [x] 4.2 Verify project builds and quality gates pass: run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check`.
