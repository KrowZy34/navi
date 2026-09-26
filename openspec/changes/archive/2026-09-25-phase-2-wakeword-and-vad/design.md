# Design: Phase 2 Wake Word and VAD Integration

## Technical Approach
Integrates local ONNX Runtime (`ort`) inference into KTV-Daemon for wake phrase ("Oye Teto" via openWakeWord) and speech boundary detection (via Silero VAD). An ingestion dispatch loop consumes 16 kHz mono `f32` samples from `AudioRingBuffer`. In `Idle` (and `Speaking` for barge-in), frames feed `WakeWordDetector` to emit `Event::WakeWordDetected`. In `Listening`, 512-sample frames feed `VadDetector` while appending to a speech buffer until 600–800 ms continuous silence emits `Event::SpeechEnd`. Traits with deterministic mocks decouple tests from ONNX binary dependencies.

## Architecture Decisions
- **ort Version & Execution Provider**:
  - *Choice*: `ort = "2.0.0-rc.13"` with default CPU execution provider and optional `cuda = ["ort/cuda"]` feature flag.
  - *Alternatives considered*: `tract` (lacks recurrent LSTM ops), direct C++ FFI.
  - *Rationale*: Prebuilt runtimes support CPU for CI portability and CUDA for low-latency GPU execution.
- **Silero VAD Recurrent State Management**:
  - *Choice*: Preserve hidden state tensors `h` and `c` (`Array3<f32>`, shape `[2, 1, 64]`) in `OnnxVadDetector` across 512-sample chunks.
  - *Alternatives considered*: Stateless VAD (poor accuracy), per-chunk session creation.
  - *Rationale*: Silero VAD requires recurrent state continuity; persistent tensors achieve ~1–2 ms inference.
- **Audio Ingestion Dispatch Loop**:
  - *Choice*: State-driven conditional dispatch via `DaemonFsm::state()`. Frames route to `WakeWordDetector` in `Idle`/`Speaking`, and `VadDetector` + speech buffer in `Listening`.
  - *Alternatives considered*: Running both models continuously.
  - *Rationale*: Maintains < 1% idle CPU and prevents false wake triggers during user speech.
- **Trait Abstractions for Strict TDD**:
  - *Choice*: Define `WakeWordDetector` and `VadDetector` traits with mock implementations.
  - *Alternatives considered*: Requiring ONNX model binaries in tests.
  - *Rationale*: Guarantees fast, deterministic unit/integration tests without external binary downloads.

## Data Flow
```text
 [AudioRingBuffer (16kHz mono f32)]
                 │
                 ▼
 ┌───────────────────────────────┐
 │ Audio Ingestion Dispatch Loop │
 └───────────────┬───────────────┘
                 │
       ┌─────────┴─────────┐
[Idle | Speaking]      [Listening]
       │                   │
       ▼                   ▼
[WakeWordDetector]   [VadDetector] ──> [Speech Buffer]
       │                   │
WakeWordDetected       SpeechEnd (Flushes buffer)
       │                   │
       └─────────┬─────────┘
                 ▼
            [DaemonFsm]
```

## File Changes
| Path | Action | Description |
|---|---|---|
| `Cargo.toml` | Modify | Add `ort`, `ndarray`, optional `cuda` feature |
| `src/lib.rs` | Modify | Export `detector` module |
| `src/detector/mod.rs` | Create | Re-export traits, errors, and implementations |
| `src/detector/error.rs` | Create | `WakeWordError` and `VadError` enums |
| `src/detector/traits.rs` | Create | `WakeWordDetector` and `VadDetector` interfaces |
| `src/detector/wakeword.rs` | Create | `OnnxWakeWordDetector` and `MockWakeWordDetector` |
| `src/detector/vad.rs` | Create | `OnnxVadDetector` (with `h`/`c` state) and `MockVadDetector` |
| `src/detector/accumulator.rs` | Create | `SpeechAccumulator` buffer with size ceiling |
| `src/main.rs` | Modify | Ingestion dispatch worker integration |
| `tests/detector_test.rs` | Create | Integration tests for wake word, VAD, and FSM |

## Interfaces / Contracts
```rust
#[derive(Debug, Clone, PartialEq)]
pub enum WakeWordStatus { Detected { confidence: f32 }, NotDetected }

#[derive(Debug, thiserror::Error)]
pub enum WakeWordError {
    #[error("Model load failed: {0}")] ModelLoadFailed(String),
    #[error("Inference error: {0}")] InferenceError(String),
}

pub trait WakeWordDetector: Send {
    fn process_frame(&mut self, samples: &[f32]) -> Result<WakeWordStatus, WakeWordError>;
    fn reset(&mut self);
}

#[derive(Debug, Clone, PartialEq)]
pub enum VadStatus {
    Speech { probability: f32 },
    Silence { duration_ms: u32, speech_ended: bool },
}

#[derive(Debug, thiserror::Error)]
pub enum VadError {
    #[error("Model load failed: {0}")] ModelLoadFailed(String),
    #[error("Inference error: {0}")] InferenceError(String),
}

pub trait VadDetector: Send {
    fn process_chunk(&mut self, chunk: &[f32; 512]) -> Result<VadStatus, VadError>;
    fn reset(&mut self);
}

pub struct SpeechAccumulator { samples: Vec<f32>, max_samples: usize }
```

## Testing Strategy
- **Unit Tests (Strict TDD)**:
  - `MockWakeWordDetector`: Test threshold scoring, rejection, and `reset()`.
  - `MockVadDetector`: Test speech detection, pause tolerance (< 700 ms), timeout trigger (>= 700 ms), and tensor reset.
  - `SpeechAccumulator`: Verify appending, buffer flush, and cap enforcement.
- **Integration Tests (`tests/detector_test.rs`)**:
  - `test_wake_word_triggers_listening`: Synthetic frames trigger `WakeWordDetected` -> `State::Listening`.
  - `test_vad_silence_triggers_thinking`: Speech + 700 ms silence triggers `SpeechEnd` -> `State::Thinking`.
  - `test_barge_in_speaking_to_listening`: Wake word during `State::Speaking` switches FSM to `State::Listening`.

## Threat Matrix
| Threat | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Unbounded Audio Buffer | High (OOM) | Medium | `SpeechAccumulator` enforces 30 s cap (480,000 samples); forces `SpeechEnd`. |
| Missing/Corrupted Model | High (Panic) | Medium | Return `ModelLoadFailed` at startup before starting capture loop. |
| Inference Latency Spike | Medium (Audio Overrun) | Low | Offload inference to worker task; ring buffer drops overflow wait-free. |

## Migration / Rollout
- Non-breaking extension building on Phase 1 audio buffer and FSM.
- Default CPU execution provider requires no external GPU drivers.
- Rollback: Revert `phase-2-wakeword-and-vad` commits to restore Phase 1 baseline.

## Open Questions
- Optimal sliding window stride (80 ms vs 160 ms) for openWakeWord.
- Dynamic VAD silence cutoff adaptation for noisy environments.
