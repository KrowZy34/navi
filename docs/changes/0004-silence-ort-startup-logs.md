# Change 0004: Silence Verbose ONNX Runtime Startup Logs by Default

- **Date:** 2026-12-09
- **Scope:** Runtime polish discovered during Phase 1 live smoke test on Nobara 44

## Summary
Configured Navi's default `tracing_subscriber::EnvFilter` to apply `ort=warn` alongside `daemon.log_level` (still overridable via `RUST_LOG`). During the first live PipeWire + ONNX smoke test, `ort::logging` emitted >65 KB of `INFO`-level ONNX graph-optimizer messages during `SileroVadDetector::new()`, cluttering terminal logs and stalling piped daemon consumers.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/main.rs` | Updated default `EnvFilter` from `config.daemon.log_level` to `format!("{},ort=warn", config.daemon.log_level)`. |
| `docs/changes/0003-voice-pipeline-and-live-mode.md` | Recorded merged PR `#14` (`f1b89b7`). |
| `docs/changes/README.md` | Updated `0003` status to `Merged` and indexed `0004`. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo build --release --locked` — passed (`4.88 s` incremental)
- Live smoke test on Nobara 44 (RTX 3050 Mobile 4 GB, PipeWire 44.1 kHz stereo, `qwen2.5:3b`):
  - Daemon cold startup (`config.toml` + PipeWire + `openWakeWord` + `Silero VAD v5` + `/run/user/1000/navi.sock`): `0.15 s`, `10 MiB` VRAM (`0 MB` Navi idle footprint)
  - IPC `get_state`: `{"status":"ok","state":"idle"}`
  - `qwen2.5:3b` (37/37 GPU layers): warm preload `2.72 s` (`2170 MiB` VRAM), Spanish reply `0.72 s` (`46.9 tok/s`), Live tool call `0.55 s`, instant `keep_alive: 0` unload back to `10 MiB` VRAM
