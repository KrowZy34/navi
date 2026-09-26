# Tasks: Phase 1 Audio Core and State Machine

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
- [x] 1.1 Add dependencies to `Cargo.toml` (`cpal`, `rubato`, `ringbuf`, `tokio`, `thiserror`, `tracing`) and declare `audio` and `fsm` modules in `src/lib.rs`.
- [x] 1.2 Define `AudioCaptureError` in `src/audio/error.rs` and the `AudioSource` trait in `src/audio/source.rs`; re-export them in `src/audio/mod.rs`.
- [x] 1.3 Define `FsmError`, `State`, and `Event` enums in `src/fsm/error.rs` and `src/fsm/state.rs`; re-export them in `src/fsm/mod.rs`.

## Phase 2: Core Components with Strict TDD
- [x] 2.1 [RED] Write failing unit tests for `MockAudioSource` and `Resampler` in `src/audio/resampler.rs` and `src/audio/buffer.rs` verifying 48kHz/44.1kHz downsampling to 16kHz mono `f32`, ring buffer SPSC transfer, and overrun drop handling.
- [x] 2.2 [GREEN] Implement `MockAudioSource` in `src/audio/source.rs`, `Resampler` wrapping `rubato::FftFixedInOut` in `src/audio/resampler.rs`, and lock-free SPSC buffer in `src/audio/buffer.rs` until unit tests pass.
- [x] 2.3 [RED] Write failing unit tests for `DaemonFsm` in `src/fsm/state.rs` and `src/fsm/engine.rs` validating states, valid transitions, invalid event rejection returning `FsmError::InvalidTransition`, and barge-in interruption during `Speaking`.
- [x] 2.4 [GREEN] Implement state transition logic in `src/fsm/state.rs` and `DaemonFsm` engine with `tokio::sync::broadcast` in `src/fsm/engine.rs` until unit tests pass.

## Phase 3: Hardware Integration & Runtime
- [x] 3.1 Implement `CpalAudioSource` in `src/audio/source.rs` to capture audio from the PipeWire/ALSA default input device, downmix channels, and push frames into the ring buffer.
- [x] 3.2 Wire `src/main.rs` with multi-threaded Tokio runtime, initializing the audio capture pipeline, `DaemonFsm`, and background audio ingestion worker.

## Phase 4: Verification & Quality
- [x] 4.1 Implement integration tests in `tests/audio_capture_test.rs` and `tests/fsm_test.rs` validating synthetic audio capture streaming, concurrent event dispatching, and confirmation timeouts.
- [x] 4.2 Verify project builds and quality gates pass: run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check`.
