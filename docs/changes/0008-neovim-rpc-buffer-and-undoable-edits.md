# Change 0008: Native Neovim MsgPack-RPC Client, Buffer Inspection, and Undoable Scoped Edits

- **Date:** 2026-12-28
- **Issue:** Closes `#6` (Phase 2 — Niri 26.04, Kitty/Neovim & PolicyEngine)

## Summary
Implemented a zero-dependency async MessagePack-RPC Unix-socket client for Neovim (`0.9+` / `0.12+`) linked to Kitty terminal PIDs, exposing Level 0 active-buffer/diagnostics inspection (`read_neovim_buffer`) and Level 2 confirmation-gated, undo-preserving scoped edits (`edit_neovim_buffer`) in `LiveToolRegistry` and `PolicyEngine`.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/desktop/neovim.rs`, `src/desktop/error.rs`, `src/desktop/mod.rs` | Implemented pure-Rust MessagePack codec (`MsgPackValue`, `encode_msgpack`, `decode_msgpack`, `encode_rpc_request`), async `UnixNeovimClient` with 5 s timeout, socket discovery across `NVIM`/`NVIM_LISTEN_ADDRESS`/`$XDG_RUNTIME_DIR`/`/tmp/nvim*` prioritized by Kitty foreground PIDs, `read_active_buffer` (file, filetype with `vim.filetype.match` fallback, cursor, context lines, LSP diagnostics), undo-breakpoint `apply_scoped_edit` with `expected_file` guard, and `MockNeovimClient`. |
| `src/tools/neovim.rs`, `src/tools/mod.rs` | Added `NeovimToolHandler` and schemas for `read_neovim_buffer` and `edit_neovim_buffer` resolving active sockets via focused/context-matched Kitty instances. |
| `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Classified `read_neovim_buffer` as `Level0ReadOnly` and `edit_neovim_buffer` as `Level2ConfirmRequired` (`allowlist_eligible = false`, displaying exact file + line range in DMS confirmation popover), added `LiveToolRegistry::register_neovim_tools`, and wired into `src/main.rs` when `config.desktop.neovim_enabled` is true. |
| `tests/neovim_rpc_test.rs` | Added integration tests covering missing-socket errors, PolicyEngine tier gating, and a real headless Neovim 0.12 RPC roundtrip verifying buffer reads, `expected_file` rejection, scoped edits, and atomic `:u` undo restoration. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test neovim_rpc_test -- --nocapture` — 3/3 passed in `0.10 s` (including live headless `nvim 0.12.6` read, edit, and `:u` undo roundtrip)
- `cargo test --locked` — 176/176 passed (115 unit + 61 integration, 0 failed, 0 ignored)
