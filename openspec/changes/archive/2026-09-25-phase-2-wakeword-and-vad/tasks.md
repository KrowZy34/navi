# Tasks: Phase 2 Wake Word and VAD Integration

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
- [x] 1.1 Add dependencies `ort` and `ndarray` (with optional `cuda` feature) to `Cargo.toml`, and declare `detector` module in `src/lib.rs`.
- [x] 1.2 Define error types `WakeWordError` and `VadError` in `src/detector/error.rs`, and re-export them in `src/detector/mod.rs`.
- [x] 1.3 Define trait interfaces `WakeWordDetector` and `VadDetector` along with status enums `WakeWordStatus` and `VadStatus` in `src/detector/traits.rs`.

## Phase 2: Core Components with Strict TDD
- [x] 2.1 [RED] Write failing unit tests for `MockWakeWordDetector` and sliding window thresholding in `src/detector/wakeword.rs` covering threshold scoring, rejection, and state reset.
- [x] 2.2 [GREEN] Implement `MockWakeWordDetector` and `OpenWakeWordDetector` with `ort::Session` in `src/detector/wakeword.rs` until unit tests pass.
- [x] 2.3 [RED] Write failing unit tests for `MockVadDetector`, `SileroVadDetector` stateful tensors, and `SpeechAccumulator` (silence cutoff at 700ms and 30s max buffer cap) in `src/detector/vad.rs` and `src/detector/accumulator.rs`.
- [x] 2.4 [GREEN] Implement `SpeechAccumulator` in `src/detector/accumulator.rs`, and `MockVadDetector` and `SileroVadDetector` in `src/detector/vad.rs` until unit tests pass.

## Phase 3: Runtime Ingestion Loop & Dispatch
- [x] 3.1 Wire audio ingestion dispatch loop in `src/main.rs`: during `Idle` and `Speaking` states, route 16kHz frames through `WakeWordDetector`; during `Listening` state, route 512-sample chunks through `VadDetector` and `SpeechAccumulator`.
- [x] 3.2 Dispatch `Event::WakeWordDetected` on wake word trigger (handling barge-in from `Speaking`) and `Event::SpeechEnd` on silence cutoff to `DaemonFsm`.

## Phase 4: Verification & Quality
- [x] 4.1 Implement integration tests in `tests/detector_pipeline_test.rs` validating end-to-end synthetic audio triggering wake word, voice accumulation, silence cutoff, and FSM transitions.
- [x] 4.2 Verify project builds and quality gates pass: run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check`.
