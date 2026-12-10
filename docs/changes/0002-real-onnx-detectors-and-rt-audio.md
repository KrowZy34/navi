# Change 0002: Allocation-Free CPAL Capture and Real ONNX Silero VAD v5 / openWakeWord

- **Date:** 2026-12-09
- **Issue / PR:** Closes `#2` · PR `#13` (`ce4ec80`)

## Summary
Removed heap allocations from the real-time CPAL audio callback, eliminated the 10 ms idle polling spin loop, replaced `MockWakeWordDetector` in production, and implemented real CPU-only ONNX inference for Silero VAD v5 and the 3-stage `openWakeWord` pipeline.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/audio/source.rs` | Added `AudioStreamInfo`, lock-free/allocation-free `CpalAudioSource::start_raw` pushing raw PCM frames into the SPSC ring buffer and waking consumers via `tokio::sync::Notify`, plus `recommended_chunk_size`. |
| `src/detector/vad.rs` | Implemented real **Silero VAD v5** ONNX inference (`input: [1, 576]` = 64-sample rolling context + 512-sample chunk, single recurrent `state: [2, 1, 128]`, 0-D scalar `sr = 16000`, `with_intra_threads(1)`), added `max_listening_ms` safety cutoff, and surfaced explicit errors on uninitialized sessions. |
| `src/detector/wakeword.rs` | Implemented real 3-stage **openWakeWord** ONNX pipeline (`melspectrogram.onnx` on int16-scaled audio + 480-sample lookback with `x/10+2` normalization -> `embedding_model.onnx` `[1, 76, 32, 1]` every 8 frames -> classifier `[1, 16, 96]` bound dynamically by positional input, `with_intra_threads(1)`). |
| `src/main.rs` | Replaced `MockWakeWordDetector` and 10 ms `tokio::time::sleep` loop with real ONNX detectors from `NaviConfig` and event-driven off-thread resampling. |
| `tests/onnx_detector_test.rs` | Added real ONNX integration tests verifying Silero VAD v5 (silence rejection + real Piper Spanish speech detection & trailing silence cutoff) and the 3-stage openWakeWord pipeline (`0 MB` VRAM). |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test onnx_detector_test` — 4/4 passed in `0.94 s` against real ONNX models
- `cargo test --locked` — 136/136 passed (92 unit + 44 integration)
- GitHub Actions CI on PR `#13` — Format, Clippy, and Test all passed
