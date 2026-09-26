# Proposal: Phase 2 Wake Word and VAD Integration

## Intent
Integrate local ONNX Runtime inference for wake word detection ("Oye Teto" via openWakeWord) and speech boundary detection via Silero VAD, routing audio triggers into `DaemonFsm`.

## Scope
### In Scope
- Add ONNX Runtime crate (`ort`) with CPU execution provider and optional CUDA feature flags.
- Implement `WakeWordDetector` trait and openWakeWord ONNX wrapper scoring against configurable thresholds.
- Implement `VadDetector` trait and Silero VAD ONNX wrapper (speech probability scoring, 600–800ms silence cutoff).
- Integrate detectors with `DaemonFsm`:
  - `Idle` state: scan chunks with `WakeWordDetector`, emit `Event::WakeWordDetected`.
  - `Listening` state: accumulate 16kHz speech frames, trigger `Event::SpeechEnd` upon VAD silence boundary.
- Mock detector implementations and synthetic test fixtures for Strict TDD.

### Out of Scope
- Whisper STT transcription (Phase 3).
- LLM tool calling (Phase 3).
- TTS audio synthesis (Phase 5).

## Capabilities
### New Capabilities
- `wake-word`: Audio feature extraction and openWakeWord ONNX scoring for "Oye Teto".
- `voice-activity-detection`: Silero VAD speech probability scoring and silence window detection.

### Modified Capabilities
- None.

## Approach
Introduce trait abstractions (`WakeWordDetector`, `VadDetector`) in a detector module. Concrete ONNX implementations leverage `ort` to run models on 16kHz mono audio streams. The daemon audio loop routes captured frames through the active detector based on current `DaemonFsm` state: `WakeWordDetector` during `Idle` (and `Speaking` for barge-in), and `VadDetector` during `Listening` accumulating speech samples into an audio buffer. Trait mocks and synthetic audio feeds enable strict TDD testing without requiring live microphone inputs or binary ONNX assets during unit tests.

## Affected Areas
- `Cargo.toml`: Add `ort` and `ndarray`.
- `src/detector/`: Traits, ONNX wrappers, and mock implementations.
- `src/audio/`: Chunking helpers for detector inputs.
- `src/main.rs`: Audio loop and FSM engine integration.
- `tests/`: Integration tests covering wake trigger and VAD silence transitions.

## Risks
- ONNX Runtime native linking. *Mitigation:* Use prebuilt dynamic library features with CPU fallback.
- Inference latency starving audio ring buffers. *Mitigation:* Offload inference from the real-time audio thread to dedicated tasks.

## Rollback Plan
Revert commits introducing `phase-2-wakeword-and-vad`. Phase 1 audio and FSM modules remain functional.

## Dependencies
- Crates: `ort`, `ndarray`.
- Runtime: openWakeWord and Silero VAD ONNX model files.

## Success Criteria
- Automated test suite passes under strict TDD (`cargo test`).
- Wake word triggers `Event::WakeWordDetected`, transitioning FSM from `Idle` to `Listening`.
- Speech followed by 600–800ms silence triggers `Event::SpeechEnd`, transitioning FSM to `Thinking`.
- Mock detectors provide 100% deterministic test coverage without ONNX binaries.
