# Change 0006: LiveToolRegistry, Niri 26.04 IPC Workspaces, PID-Matched Kitty Remote, and Phase 1 Streaming Fixes

- **Date:** 2026-12-22
- **Issue:** Closes `#4` (Phase 2 — Niri 26.04, Kitty/Neovim & PolicyEngine)

## Summary
Replaced `MockToolRegistry` in production with a deduplicated, fail-closed `LiveToolRegistry` wired to real Niri 26.04 IPC (3-tier workspace resolution + renaming), PID-matched Kitty remote control (`ls`, `get-text`, `send-text` via `--to unix:/tmp/kitty-<pid>`), and zero-VRAM Linux system/PipeWire/media tools. Also fixed three Phase 1 edge cases discovered during live testing (generic Whisper parenthesized/bracketed non-speech markers, raw byte buffering for multi-byte UTF-8 NDJSON chunks, and logging LLM errors in `src/main.rs`).

## Key Changes
| File | Change |
| :--- | :--- |
| `src/stt/whisper.rs` | Generalized `is_blank_transcript` to filter any pure parenthesized/bracketed Whisper non-speech markers (`(...)`, `[...]`, `*...*`, `♪...♪`) such as `(Portuguesa)` or `[Risas]` while preserving real speech containing parentheticals. |
| `src/cognitive/ollama.rs` | Switched `chat_stream` to buffer raw `Vec<u8>` bytes until `\n` before UTF-8 decoding (preventing split multi-byte Spanish characters across TCP chunks) and flushed any residual trailing line at EOF. |
| `src/desktop/{models.rs,traits.rs,niri.rs,kitty.rs,disambiguate.rs,mod.rs}` | Added `NiriWindow::pid`, Niri 26.04 `workspaces` / `focus-workspace` / `set-workspace-name`, 3-tier `resolve_workspace` (`name` -> `idx` -> `window_content`), Kitty `ls` structs (`KittyOsWindow`/`KittyTab`/`KittyWindow`/`KittyForegroundProcess`), `select_kitty_window`, PID-to-socket `/tmp/kitty-<pid>` matching, `get-text` screen reading with UTF-8 tail truncation, and `--to unix:<socket> send-text -- <cmd>`. |
| `src/tools/system.rs` | Added zero-VRAM real Linux tools: `get_current_time`, `get_system_stats` (`/proc/loadavg`, `/proc/meminfo`, `/sys/class/power_supply/BAT*`, optional `nvidia-smi`), `control_volume` (PipeWire `wpctl`), and `control_media` (`playerctl`). |
| `src/tools/{desktop.rs,registry.rs,mod.rs}` | Implemented deduplicated `LiveToolRegistry` with fail-closed terminal classification (prefix allowlist + shell metacharacter & privileged-token rejection), deduplicated `MockToolRegistry` schema registration, and added `list_workspaces`, 3-tier `switch_workspace`, `rename_workspace`, `read_terminal_screen`, and `list_kitty_terminals`. |
| `src/main.rs` | Removed `MockToolRegistry` from production, wired `LiveToolRegistry` with `CliNiriClient` and `CliKittyClient::with_socket_prefix`, and logged `llm_handle` errors cleanly instead of silently discarding them. |
| `tests/{desktop_automation_test.rs,niri_kitty_contract_test.rs}` | Updated `NiriWindow` fixtures and added real Niri 26.04 JSON, Kitty `ls` JSON, PID-matched socket routing, `LiveToolRegistry` deduplication/fail-closed classification, and live `/tmp/kitty-*` contract tests. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test niri_kitty_contract_test -- --nocapture` — 3/3 passed in `0.08 s` (including live local `/tmp/kitty-*` socket `ls` verification)
- `cargo test --locked` — 162/162 passed (109 unit + 53 integration, 0 failed, 0 ignored)
