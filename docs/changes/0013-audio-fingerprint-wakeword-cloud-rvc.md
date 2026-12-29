# Change 0013: Audio Fingerprinting, Custom `"Oye Navi"` Wake Word Training, Hybrid Cloud Escalation, and Hardened RVC

- **Date:** 2026-12-29
- **Issue:** Closes `#11` (Phase 4 — Pluggable Multimodal & Extensions)

## Summary
Completed the final Phase 4 pluggable extensions while keeping zero idle GPU VRAM and zero new Cargo dependencies: added zero-VRAM music recognition (`identify_music` via `playerctl` MPRIS fast path + PipeWire monitor `pw-record` and `songrec` fallback), reproducible `"Oye Navi"` openWakeWord training config/script/docs wired as default in `config.example.toml`, local-first OpenAI-compatible multimodal cloud fallback (`[llm.cloud_fallback]` reading Bearer keys strictly from env vars), and hardened opt-in `[tts].rvc_endpoint` HTTP conversion with automatic fallback to Piper CPU TTS.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/tools/audio.rs`, `src/tools/mod.rs`, `src/tools/policy.rs`, `src/tools/registry.rs` | Added `MusicRecognizer` trait, zero-VRAM `CliMusicRecognizer` (`playerctl -a metadata` fast path preferring `Playing` tracks, fail-fast missing-binary checks, private mode-`0700` RAII `TempWorkDir` portable PipeWire monitor raw capture via `pw-record -P '{ stream.capture.sink=true }' --rate 16000 --channels 1 --format s16 -a -` with bounded child termination/reaping and pure-Rust RIFF/WAVE framing compatible with PipeWire 1.4/1.6+, and `songrec audio-file-to-recognized-song` JSON parser), strict object-JSON `MusicToolHandler`, `identify_music_schema()` classified as `PolicyLevel::Level0ReadOnly`, and `LiveToolRegistry::register_audio_tools`. |
| `src/cognitive/cloud.rs`, `src/cognitive/mod.rs` | Implemented `OpenAiCompatLlmClient` (chat completion, SSE streaming propagating `{"error": ...}` payloads and requiring terminal `finish_reason` + valid tool-call JSON, multimodal `image_url` `VisionClient`, strict HTTPS or loopback-only HTTP URL validation blocking userinfo spoofing, redirect-disabled `reqwest::Client` in both `new()` and `with_timeout()`, env-only API key loading redacted from `Debug` and errors), local-first `HybridLlmClient` (preventing cloud splicing after partial streamed tokens), `HybridVisionClient`, and `ActiveLlmClient`. |
| `src/synthesis/rvc.rs` | Hardened `RvcConverter` with `validate_rvc_endpoint`, redirect-disabled `reqwest::Client`, configurable `with_timeout` (`1500 ms` default), `X-Audio-Sample-Rate`/`X-Audio-Channels` headers, `32 MiB` response cap, and explicit rejection of empty, odd-byte, or channel-misaligned PCM16 responses so `VoiceSynthesisEngine` always falls back cleanly to Piper CPU TTS. |
| `src/config/mod.rs`, `src/main.rs`, `config.example.toml` | Wired `oye_navi.onnx` as default `wakeword.classifier_model`, validated cloud fallback and RVC URLs in `NaviConfig::validate()`, and wired `ActiveLlmClient`, `HybridVisionClient`, and `CliMusicRecognizer` in `src/main.rs`. |
| `scripts/train_oye_navi_wakeword.sh`, `scripts/oye_navi_training.yaml`, `docs/wakeword_training.md`, `tests/onnx_detector_test.rs` | Added reproducible local and Colab openWakeWord `"Oye Navi"` training pipeline (pinned `rhasspy/piper-sample-generator@213d4d5`, atomic `en_US-libritts_r-medium.pt` download, `augmentation_batch_size: 16`, natural two-word Spanish phrasing, full training dependencies including `scikit-learn` and `webrtcvad`, feature-extractor provisioning, absolute `WORKDIR` resolution, and fail-closed `[1, 16, 96]` float32 ONNX inference validation) and updated `onnx_detector_test` to prefer `oye_navi.onnx` with pretrained fallback. |
| `tests/phase4_extensions_test.rs`, `docs/changes/README.md`, `README.md` | Added 4 end-to-end integration tests covering `playerctl`/`pw-record -a -`/`songrec`, non-object JSON rejection, non-vacuous Bearer auth assertions, HTTP 307 redirect refusal, SSE error and interrupted-stream handling, multimodal vision escalation, RVC HTTP conversion/fallback, and `config.example.toml` validation; marked `0012` merged and updated `README.md` status. |

## Verification
- `bash -n scripts/train_oye_navi_wakeword.sh && ./scripts/train_oye_navi_wakeword.sh --dry-run` — passed
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test phase4_extensions_test -- --nocapture` — 4/4 passed in `0.22 s`
- `cargo test --locked` — 230/230 passed (138 unit + 92 integration, 0 failed, 0 ignored)
