# Design: Phase 5 Voice Synthesis and Persona

## Technical Approach
Implements KTV-Daemon's hybrid voice synthesis and playback pipeline with instant barge-in cancellation. Response text from `State::Thinking` passes to `VoiceSynthesisEngine`: `TtsEngine` (Piper) generates neutral Spanish PCM audio (~50ms), and `VoiceConverter` (Kasane Teto RVC model) transforms vocal timbre (~100ms on GPU), falling back to base TTS on timeout or error. The PCM audio streams to `AudioSink` (`CpalAudioSink`), switching `DaemonFsm` to `State::Speaking`. Wake word detection ("Oye Teto") during playback triggers `Event::WakeWordDetected`, immediately cancelling the stream via `CancellationToken` (<20ms) and transitioning `DaemonFsm` to `State::Listening`. Normal completion emits `Event::PlaybackComplete` returning to `State::Idle`.

## Architecture Decisions
- **Piper TTS Engine Integration**:
  - *Choice*: `TtsEngine` trait with `PiperTtsEngine` and `MockTtsEngine`.
  - *Alternatives*: In-process ONNX phonemizer, cloud TTS (ElevenLabs).
  - *Rationale*: Zero cloud costs, offline native speed (~50ms), Spanish phoneme support, and deterministic testing via mocks.
- **RVC Converter & Graceful Fallback**:
  - *Choice*: `VoiceConverter` trait with `RvcConverter` (HTTP/subprocess to local RVC server) and `MockVoiceConverter`. Timeout (>250ms) or errors fallback to base Piper audio.
  - *Alternatives*: Aborting on error, offline batch rendering.
  - *Rationale*: Preserves vocal fidelity on GPU while guaranteeing assistant responsiveness and availability on failure.
- **CPAL Audio Playback Sink**:
  - *Choice*: `AudioSink` trait with `CpalAudioSink` streaming PCM samples to PipeWire/ALSA, and `MockAudioSink`.
  - *Alternatives*: `rodio` high-level sink, external ALSA bindings.
  - *Rationale*: Reuses `cpal` from Phase 1, giving direct buffer control and non-blocking abort capability.
- **Instant Barge-In Interruption (<20ms)**:
  - *Choice*: `tokio_util::sync::CancellationToken` shared between playback worker and audio ingestion loop. `WakeWordDetected` during `Speaking` silences CPAL output immediately and aborts the task.
  - *Alternatives*: Thread kill, waiting for buffer drainage.
  - *Rationale*: Guarantees <20ms cancellation without audio stutter or resource leaks.

## Data Flow
```text
[Thinking: Response Text] -> [VoiceSynthesisEngine]
                                    │
                         [Piper TTS] (Spanish PCM)
                                    │
                         [RVC Teto] (Timbre Shift)
                          ├── Ok: Converted PCM
                          └── Err/Timeout: Base PCM
                                    │
                         [DaemonFsm: Speaking]
                                    │
                                    ▼
       [AudioSink: CPAL] ◄── [CancellationToken]
              │                         ▲
   Finished?  │             Barge-In?   │
   ├── Yes ───┴──> [PlaybackComplete] -> State::Idle
   └── Interrupted ────────────────────> State::Listening
```

## File Changes
| Path | Action | Description |
|---|---|---|
| `Cargo.toml` | Modify | Add `tokio-util = "0.7"` |
| `src/lib.rs` | Modify | Export `synthesis` and `playback` |
| `src/synthesis/mod.rs` | Create | Re-export traits, errors, Piper, and RVC |
| `src/synthesis/error.rs` | Create | `SynthesisError` definitions |
| `src/synthesis/traits.rs` | Create | `TtsEngine`, `VoiceConverter`, `VoiceSynthesisEngine` |
| `src/synthesis/piper.rs` | Create | `PiperTtsEngine` and `MockTtsEngine` |
| `src/synthesis/rvc.rs` | Create | `RvcConverter` and `MockVoiceConverter` |
| `src/playback/mod.rs` | Create | `AudioSink` trait, `CpalAudioSink`, `MockAudioSink`, errors |
| `src/playback/sink.rs` | Create | CPAL playback stream and cancellation controller |
| `src/main.rs` | Modify | Connect synthesis, playback sink, and barge-in |
| `tests/voice_synthesis_test.rs` | Create | Strict TDD tests for synthesis, playback, and barge-in |

## Interfaces / Contracts
```rust
#[derive(Debug, Clone, PartialEq)]
pub struct AudioBuffer { pub samples: Vec<f32>, pub sample_rate: u32, pub channels: u16 }

pub trait TtsEngine: Send + Sync {
    async fn synthesize(&self, text: &str) -> Result<AudioBuffer, SynthesisError>;
}

pub trait VoiceConverter: Send + Sync {
    async fn convert(&self, input: &AudioBuffer) -> Result<AudioBuffer, SynthesisError>;
}

pub struct VoiceSynthesisEngine<T: TtsEngine, V: VoiceConverter> {
    pub tts: Arc<T>,
    pub rvc: Arc<V>,
    pub fallback_on_error: bool,
}

pub enum PlaybackStatus { Completed, Cancelled }

pub trait AudioSink: Send + Sync {
    async fn play(&self, audio: AudioBuffer, cancel: tokio_util::sync::CancellationToken) -> Result<PlaybackStatus, PlaybackError>;
}
```

## Testing Strategy
- **Unit Tests (Strict TDD)**:
  - `synthesis`:
    - Full pipeline: `MockTtsEngine` -> `MockVoiceConverter` produces converted audio.
    - Graceful fallback: `MockVoiceConverter` failure returns base TTS audio with warning.
    - Input validation: Empty/whitespace text returns `Err(SynthesisError::EmptyText)`.
    - Base failure: `MockTtsEngine` error propagates as `Err(SynthesisError::GenerationFailed)`.
  - `playback`:
    - Successful playback: `MockAudioSink` consumes buffer and returns `PlaybackStatus::Completed`.
    - Instant cancellation: Triggering `CancellationToken` returns `PlaybackStatus::Cancelled` in <20ms.
    - Device error: Simulated hardware failure returns `Err(PlaybackError::DeviceUnavailable)`.
- **Integration Tests (`tests/voice_synthesis_test.rs`)**:
  - `test_e2e_speaking_to_idle`: Text synthesis -> playback -> `PlaybackComplete` -> `State::Idle`.
  - `test_barge_in_speaking_to_listening`: Wake word during playback cancels stream in <20ms -> `State::Listening`.
  - `test_rvc_failure_graceful_recovery`: RVC error falls back to base audio and finishes cleanly.

## Threat Matrix
| Threat | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Audio device unavailable | High | Medium | Return `PlaybackError::DeviceUnavailable`; transition to `Idle`. |
| RVC GPU timeout/crash | Medium | Medium | 250ms fallback timeout; returns base Piper TTS audio. |
| Playback buffer underrun | Medium | Low | Pre-buffer entire audio slice before playback; lock-free consumer. |

## Migration / Rollout
- Non-breaking extension building on Phase 1 audio/FSM and Phase 3 cognitive layer.
- Headless fallback mode when audio output devices or GPU models are absent.
- Rollback: Revert `phase-5-voice-synthesis-and-persona` commits.

## Open Questions
- Streaming chunked TTS generation for long responses to overlap synthesis and playback.
- Volume ducking vs instant hard-cut silencing during barge-in.
