# Change 0012: Zero-VRAM AT-SPI2 UI Tree Inspection for GTK and Qt/Dolphin Apps

- **Date:** 2026-12-28
- **Issue:** Closes `#10` (Phase 4 — Pluggable Multimodal & Extensions)

## Summary
Implemented zero-VRAM, zero-new-dependency structured accessibility tree inspection (`inspect_ui_accessibility`) over Linux's AT-SPI2 D-Bus (`org.a11y.Bus` / `org.a11y.atspi`) matched to Niri window PIDs, extracting bounded active paths, tabs, selected items, focused elements, and visible labels from GTK3/4 and Qt/Dolphin apps while redacting password fields and guiding graceful fallback to `inspect_window_visual` for non-accessible windows such as Vulkan/OpenGL games.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/desktop/atspi.rs`, `src/desktop/error.rs`, `src/desktop/mod.rs` | Added `AtspiClient` trait, zero-dependency `BusctlAtspiClient` (querying `org.a11y.Bus.GetAddress`, `org.a11y.atspi.Registry`, exact/ancestor PID resolution via `GetConnectionUnixProcessID` + `/proc/<pid>/stat`, `Cache.GetItems` fast-path, and bounded BFS fallback with depth/node/time caps), verified `AtspiStateType` bitmask and `AtspiRole` decoders, unconditional `password-text` redaction (`[REDACTED]` without invoking `Text.GetText`), `summarize_atspi_nodes` (depth/node/char bounded, skipping hidden-tab paths and container noise), and `MockAtspiClient`. |
| `src/tools/atspi.rs`, `src/tools/mod.rs` | Implemented `AtspiToolHandler` and `inspect_ui_accessibility_schema()` with strict non-negative parameter validation, Niri window resolution (`window_id` / `window_query` / focused), and graceful `{ available: false, fallback_tool: "inspect_window_visual" }` response when an application does not expose AT-SPI2. |
| `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Classified `inspect_ui_accessibility` as `PolicyLevel::Level0ReadOnly`, added `LiveToolRegistry::register_atspi_tools`, and wired `BusctlAtspiClient` + `AtspiToolHandler` into `src/main.rs` when `config.desktop.niri_enabled` is true. |
| `tests/atspi_inspection_test.rs` | Added integration tests covering PolicyEngine Level 0 gating, Dolphin Qt active path/tab/selection extraction (ignoring hidden tabs), Vulkan/OpenGL game graceful fallback to `inspect_window_visual`, invalid `window_id` rejection, `password-text` redaction, and depth/node/summary truncation bounds. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test atspi_inspection_test -- --nocapture` — 2/2 passed in `0.00 s`
- `cargo test --locked` — 217/217 passed (134 unit + 83 integration, 0 failed, 0 ignored)
