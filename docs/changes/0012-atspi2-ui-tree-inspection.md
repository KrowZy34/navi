# Change 0012: Zero-VRAM AT-SPI2 UI Tree Inspection for GTK and Qt/Dolphin Apps

- **Date:** 2026-12-28
- **Issue:** Closes `#10` (Phase 4 — Pluggable Multimodal & Extensions)

## Summary
Implemented zero-VRAM, zero-new-dependency structured accessibility tree inspection (`inspect_ui_accessibility`) over Linux's AT-SPI2 D-Bus (`org.a11y.Bus` / `org.a11y.atspi`) matched to Niri window PIDs, extracting bounded active paths, tabs, selected items, focused elements, and visible labels from GTK3/4 and Qt/Dolphin apps while redacting password fields and guiding graceful fallback to `inspect_window_visual` for non-accessible windows such as Vulkan/OpenGL games.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/desktop/atspi.rs`, `src/desktop/error.rs`, `src/desktop/mod.rs` | Added `AtspiClient` trait, zero-dependency `BusctlAtspiClient` (querying `org.a11y.Bus.GetAddress`, `org.a11y.atspi.Registry`, exact/ancestor PID resolution via `GetConnectionUnixProcessID` + `/proc/<pid>/stat`, per-call remaining total-deadline enforcement, root read error propagation, per-application `target_bus` `Cache.GetItems` decoding both AT-SPI2 2.58 `a((so)(so)(so)iiassusau)` and legacy Qt `a((so)(so)(so)a(so)assusau)` signatures with bounded non-password `Text.GetText` hydration on scoped showing/focused controls, top-level window disambiguation failing closed on unreadable candidate names or `> 40` top-level windows for shared PIDs while recording truncation before capping unscoped traversals, and bounded BFS fallback failing closed whenever `GetRoleName` fails), strict `SHOWING`-only visibility decoding, unconditional `password-text` redaction (`[REDACTED]` without invoking `Text.GetText`), unified `max_summary_chars` budget across all snapshot fields, and `MockAtspiClient`. |
| `src/tools/atspi.rs`, `src/tools/mod.rs` | Implemented `AtspiToolHandler` and `inspect_ui_accessibility_schema()` with strict non-negative parameter validation, Niri window resolution (`window_id` / `window_query` / focused), shared-PID window-title disambiguation forwarding, and graceful `{ available: false, fallback_tool: "inspect_window_visual" }` response when an application does not expose AT-SPI2 or shares a PID ambiguously. |
| `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Classified `inspect_ui_accessibility` as `PolicyLevel::Level0ReadOnly`, added `LiveToolRegistry::register_atspi_tools`, and wired `BusctlAtspiClient` + `AtspiToolHandler` into `src/main.rs` when `config.desktop.niri_enabled` is true. |
| `tests/atspi_inspection_test.rs` | Added 7 integration tests covering PolicyEngine Level 0 gating, Dolphin Qt path/tab/selection extraction (ignoring hidden tabs), Vulkan/OpenGL game graceful fallback, shared-PID exact window selection and ambiguous fallback, unified summary character budgeting across all fields, invalid `window_id` rejection, `password-text` redaction, depth/node truncation, and end-to-end `BusctlAtspiClient` regression tests for cache `Text.GetText` hydration (excluding password/hidden nodes), failed window-name reads / duplicate titles under shared PIDs, and `> 40` top-level window completeness + truncation tracking. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test atspi_inspection_test -- --nocapture` — 7/7 passed
- `cargo test --locked` — 222/222 passed (134 unit + 88 integration, 0 failed, 0 ignored)
