# Change 0008: Native Neovim MsgPack-RPC Client, Buffer Inspection, and Undoable Scoped Edits

- **Date:** 2026-12-28
- **Issue:** Closes `#6` (Phase 2 — Niri 26.04, Kitty/Neovim & PolicyEngine)

## Summary
Implemented a zero-dependency async MessagePack-RPC Unix-socket client for Neovim (`0.9+` / `0.12+`) linked to Kitty terminal PIDs, exposing Level 0 active-buffer/diagnostics inspection (`read_neovim_buffer`) and Level 2 confirmation-gated, undo-preserving scoped edits (`edit_neovim_buffer`) in `LiveToolRegistry` and `PolicyEngine`.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/desktop/neovim.rs`, `src/desktop/error.rs`, `src/desktop/mod.rs` | Implemented pure-Rust MessagePack codec (`MsgPackValue`, `encode_msgpack`, `decode_msgpack`, `encode_rpc_request`), async `UnixNeovimClient` with 5 s timeout and explicit unknown-mutation-status warning, socket discovery across `NVIM`/`NVIM_LISTEN_ADDRESS`/`$XDG_RUNTIME_DIR`/`/tmp/nvim*` supporting custom `NVIM_APPNAME` prefixes (`<appname>.<pid>.<seq>`) ranked by foreground PIDs, `read_active_buffer` (file, filetype with `vim.filetype.match` fallback, cursor, context lines, LSP diagnostics), fixed-handle (`nvim_get_current_buf()`) `apply_scoped_edit` with `noautocmd let &g:undolevels = &g:undolevels` undo breakpoints (preserving both `&g:undolevels` and `&l:undolevels`), mandatory fail-closed `expected_file` path-boundary verification, and `MockNeovimClient`. |
| `src/desktop/models.rs`, `src/desktop/disambiguate.rs` | Exposed `foreground_pids` on `KittyTerminalSummary` from `kitty @ ls` foreground process groups so multiple Kitty tabs sharing one Niri OS-window PID resolve to their exact Neovim socket. |
| `src/tools/neovim.rs`, `src/tools/mod.rs` | Added `NeovimToolHandler` and schemas for `read_neovim_buffer` and `edit_neovim_buffer`, prioritizing foreground Neovim PIDs by context/focus and requiring non-empty `expected_file` before execution. |
| `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Classified `read_neovim_buffer` as `Level0ReadOnly` and `edit_neovim_buffer` as `Level2ConfirmRequired` (`allowlist_eligible = false`, displaying exact file + line range in DMS confirmation popover and elevating missing `expected_file` to `RiskLevel::High`), added `LiveToolRegistry::register_neovim_tools`, and wired into `src/main.rs` when `config.desktop.neovim_enabled` is true. |
| `tests/neovim_rpc_test.rs` | Added integration tests covering missing-socket errors, fail-closed missing `expected_file`, two Kitty tabs sharing one `niri_pid` with custom `NVIM_APPNAME` (`lazyvim.<pid>.0`), PolicyEngine tier gating, and a real headless Neovim 0.12 RPC roundtrip verifying buffer reads, `expected_file` path-boundary & TOCTOU rejection, `&g:undolevels`/`&l:undolevels` preservation, `OptionSet` immunity, and distinct multi-step `:u` undo restoration. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test neovim_rpc_test -- --nocapture` — 5/5 passed in `0.06 s` (including live headless `nvim 0.12.6` read, two-step edit/undo, `&g:undolevels` preservation, `OptionSet` guard, TOCTOU rejection, and multi-tab `lazyvim.<pid>.0` disambiguation)
- `cargo test --locked` — 178/178 passed (115 unit + 63 integration, 0 failed, 0 ignored)
