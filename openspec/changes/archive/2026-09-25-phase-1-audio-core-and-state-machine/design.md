# Design: Phase 1 Audio Core and State Machine

## Technical Approach
Provides real-time audio acquisition and daemon lifecycle orchestration. An `AudioSource` trait abstracts capture devices. Audio streams are captured via `cpal`, resampled to 16,000 Hz mono `f32` with `rubato::FftFixedInOut`, and pushed lock-free to downstream tasks using `ringbuf`. A deterministic `DaemonFsm` engine manages states (`Idle`, `Listening`, `Thinking`, `Speaking`, `Confirming`), handles barge-in interruptions, and broadcasts state updates through Tokio channels.

## Architecture Decisions
- **cpal vs pipewire-rs**: Selected `cpal` over `pipewire-rs` and `alsa-rs` for mature cross-platform support and seamless PipeWire integration without brittle native C bindings.
- **rubato for Resampling**: Selected `rubato::FftFixedInOut<f32>` over `libsamplerate-sys` for pure Rust, SIMD FFT acceleration, zero C dependencies, and deterministic chunk sizes matching 16 kHz models.
- **Lock-Free ringbuf vs Channels**: Selected `ringbuf` over `crossbeam` or Tokio channels because real-time audio callbacks forbid locks and allocations; SPSC ring buffer guarantees wait-free writes and drops on overrun.
- **DaemonFsm with Tokio Broadcast**: Selected Tokio broadcast/watch channels over actor frameworks to decouple observers (UI socket, logging, cancellation) without runtime overhead.

## Data Flow
```text
[Audio Input] -> [AudioSource Callback] -> [Resampler (rubato)]
                                                   │
                                                   ▼
[tokio::broadcast] <- [DaemonFsm] <-> [Daemon] <- [ringbuf SPSC Buffer]
```

## File Changes
| Path | Action | Description |
|---|---|---|
| `Cargo.toml` | Modify | Add `cpal`, `rubato`, `tokio`, `ringbuf`, `thiserror`, `tracing` |
| `src/lib.rs` | Create | Export `audio` and `fsm` modules |
| `src/audio/mod.rs` | Create | Re-export capture, resampler, buffer |
| `src/audio/source.rs` | Create | `AudioSource`, `CpalAudioSource`, `MockAudioSource` |
| `src/audio/resampler.rs` | Create | `Resampler` wrapping `rubato::FftFixedInOut` |
| `src/audio/buffer.rs` | Create | Circular lock-free buffer with `ringbuf` |
| `src/audio/error.rs` | Create | `AudioCaptureError` definitions |
| `src/fsm/mod.rs` | Create | Re-export FSM engine and types |
| `src/fsm/state.rs` | Create | `State`, `Event`, and transition logic |
| `src/fsm/engine.rs` | Create | `DaemonFsm` engine with broadcast |
| `src/fsm/error.rs` | Create | `FsmError` definitions |
| `src/main.rs` | Modify | Daemon entry point wiring pipeline |
| `tests/audio_capture_test.rs` | Create | Tests for capture, downmixing, resampling |
| `tests/fsm_test.rs` | Create | Tests for transitions, barge-in, timeouts |

## Interfaces / Contracts
```rust
pub struct AudioFrame { pub samples: Vec<f32>, pub rate: u32, pub channels: u16 }

#[derive(Debug, thiserror::Error)]
pub enum AudioCaptureError {
    #[error("Device unavailable: {0}")] DeviceUnavailable(String),
    #[error("Unsupported format: {0}")] UnsupportedFormat(String),
    #[error("Buffer overrun: {0} frames dropped")] BufferOverrun(usize),
    #[error("Resampling error: {0}")] ResampleError(String),
}

pub trait AudioSource: Send + 'static {
    fn start(&mut self, tx: ringbuf::HeapProd<f32>) -> Result<(), AudioCaptureError>;
    fn stop(&mut self) -> Result<(), AudioCaptureError>;
}

pub struct CpalAudioSource { pub device: Option<String> }
pub struct MockAudioSource { pub rate: u32, pub channels: u16, pub chunks: Vec<Vec<f32>> }
pub struct Resampler { pub inner: rubato::FftFixedInOut<f32>, pub rate: u32, pub channels: u16 }
pub struct AudioRingBuffer { pub tx: ringbuf::HeapProd<f32>, pub rx: ringbuf::HeapCons<f32> }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State { Idle, Listening, Thinking, Speaking, Confirming }

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    WakeWordDetected, SpeechEnd, ResponseReady,
    ConfirmationRequired { command: String, target: String },
    Confirmed, Rejected, Timeout, PlaybackComplete,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FsmError {
    #[error("Invalid transition: {0:?} on {1:?}")] InvalidTransition(State, Event),
}

pub struct DaemonFsm {
    pub state: State,
    pub tx: tokio::sync::broadcast::Sender<State>,
}

impl DaemonFsm {
    pub fn new(cap: usize) -> (Self, tokio::sync::broadcast::Receiver<State>);
    pub fn dispatch(&mut self, ev: Event) -> Result<State, FsmError>;
}
```

## Testing Strategy
Strict TDD cycle (Red-Green-Refactor) without audio hardware dependencies:
- **Unit Tests**:
  - `resampler`: Verify 48kHz and 44.1kHz downsampling to 16kHz mono `f32` within frequency tolerance.
  - `fsm`: Exhaustive transition validation asserting `FsmError::InvalidTransition` on illegal transitions.
  - `ringbuf`: Verify non-blocking drops on capacity overrun.
- **Integration Tests**:
  - `audio_capture_test`: Feed `MockAudioSource` synthetic buffers and verify consumer receives exact 16kHz frames.
  - `fsm_test`: Test concurrent event dispatching, `Speaking` barge-in abort, and `Confirming` timeout.

## Threat Matrix
| Threat | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Audio Buffer Overrun | Audio drop / lag | Medium | Lock-free ring buffer drops newest frames wait-free; real-time thread never blocks. |
| Callback Thread Hang | Audio system stall | Low | Zero allocations, syscalls, or locks in `cpal` callback. |
| Invalid Event Spam | Inconsistent state | Low | Synchronous transitions in `DaemonFsm`; invalid events rejected via `FsmError`. |

## Migration / Rollout
- Phase 1 initializes foundational library modules (`audio`, `fsm`).
- No database migrations, daemon restart dependencies, or external configurations required.
- Rollback: Revert Phase 1 commits to restore clean skeleton.

## Open Questions
- Optimal default ring buffer capacity (defaulting to 16,000 samples / 1 sec) under downstream STT burst load.
- Automatic stream recovery upon PipeWire daemon disconnect.
