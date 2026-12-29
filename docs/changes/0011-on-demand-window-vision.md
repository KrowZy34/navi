# Change 0011: On-Demand Niri Window Vision (`qwen3-vl:2b`) and Local Video Keyframe Analysis

- **Date:** 2026-12-28
- **Issue:** Closes `#9` (Phase 4 — Pluggable Multimodal & Extensions)

## Summary
Added on-demand visual inspection of any Niri window (`inspect_window_visual`) and optional short local video keyframe analysis (`analyze_local_video`) routed to the configured Ollama vision model (`qwen3-vl:2b`) with zero idle VRAM, zero new Cargo dependencies, automatic `ffmpeg` downscaling for the 4 GB VRAM KV-cache budget, primary-LLM eviction before VLM load, immediate `keep_alive: 0` VRAM release, and `0700` RAII temporary-file deletion on every exit path.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/desktop/traits.rs`, `src/desktop/niri.rs` | Extended `NiriClient` with `screenshot_window(id, path)`; implemented `CliNiriClient::screenshot_window` invoking `niri msg action screenshot-window --write-to-disk true --path <abs_png> [--id <ID>]` with zero-allocation PNG signature + `IEND` trailer completion polling, plus `MockNiriClient` capture recording with valid 1x1 PNG bytes. Note: Niri 26.04's `screenshot-window` updates the Wayland clipboard in addition to writing to disk (no `--no-clipboard` CLI flag exists). |
| `src/cognitive/vision.rs`, `src/cognitive/mod.rs` | Implemented `VisionClient` trait, `OllamaVisionClient` (evicting `primary_llm` before loading `qwen3-vl:2b`, sending native `/api/chat` `images` with `num_ctx: 2048` and `keep_alive: 0`, plus explicit `unload()`), `MockVisionClient`, pure-Rust RFC 4648 `encode_base64`, PNG `IHDR` dimension parser, `0700` RAII `TempWorkDir`, fail-closed `ffmpeg -protocol_whitelist file` image downscaler (`<= 1024 px` + `format=yuvj420p`, refusing to bypass `max_dim` when resize fails), and bounded local video keyframe extractor (`1..=4` frames capped at `512 px` with `eof_action=pass` for sub-0.5 s clips, rejecting URLs/flags/virtual OS devices). |
| `src/tools/vision.rs`, `src/tools/mod.rs` | Implemented `VisionToolHandler` exposing `inspect_window_visual` (strictly validating non-negative `window_id` before falling back to focused window, resolving `window_query`) and `analyze_local_video`, with `VisionUnloadGuard` RAII guaranteeing `vision.unload()` even if a future is cancelled mid-flight (barge-in) alongside `TempWorkDir` cleanup. |
| `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Classified `inspect_window_visual` and `analyze_local_video` as `PolicyLevel::Level0ReadOnly`, added `LiveToolRegistry::register_vision_tools`, and wired `OllamaVisionClient` + `VisionToolHandler` into `src/main.rs` whenever `config.llm.vision_model` is configured. |
| `tests/vision_pipeline_test.rs` | Added 4 integration tests verifying window query capture, invalid `window_id` rejection, base64 encoding, VRAM unload and temp PNG deletion on success/error/cancellation paths, `ffmpeg` + `ffprobe` prerequisite gating, live downscaling (`2400x1350 -> 1024x576`) and fail-closed oversized resize failure, colon-safe and `0.3 s` short-clip keyframe extraction, and SSRF/device rejection. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test vision_pipeline_test -- --nocapture` — 4/4 passed in `1.42 s` (including live `ffmpeg 8.1.3` downscaling, `0.3 s` short clip, and mid-flight cancellation unload)
- `cargo test --locked` — 212/212 passed (131 unit + 81 integration, 0 failed, 0 ignored)
