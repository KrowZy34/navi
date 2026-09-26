# Tasks: Phase 4 Desktop Automation and Terminal Disambiguation

<!-- Review Workload Forecast
Decision needed before apply: No
Chained PRs recommended: No
Chain strategy: size-exception
400-line budget risk: Medium
-->

## Review Workload Forecast
Decision needed before apply: No
Chained PRs recommended: No
Chain strategy: size-exception
400-line budget risk: Medium

## Phase 1: Foundation
- [x] 1.1 Declare module `desktop` in `src/lib.rs` and configure `tokio` process features in `Cargo.toml`.
- [x] 1.2 Define error enum `DesktopError` in `src/desktop/error.rs` and data models (`NiriWindow`, `NiriWorkspace`) in `src/desktop/models.rs`.
- [x] 1.3 Define trait interfaces `NiriClient` and `KittyClient` in `src/desktop/traits.rs` and re-export foundation types in `src/desktop/mod.rs`.

## Phase 2: Core Components with Strict TDD
- [x] 2.1 [RED] Write failing unit tests for `MockNiriClient` in `src/desktop/niri.rs` validating window listing, window focus, workspace navigation, and error simulation.
- [x] 2.2 [GREEN] Implement `NiriClient` trait, `CliNiriClient` (executing `niri msg --json`), and `MockNiriClient` in `src/desktop/niri.rs` until unit tests pass.
- [x] 2.3 [RED] Write failing unit tests for `MockKittyClient` in `src/desktop/kitty.rs` validating command text transmission, newline termination, instance spawning, and injection failures.
- [x] 2.4 [GREEN] Implement `KittyClient` trait, `CliKittyClient` (executing `kitty @ send-text`), and `MockKittyClient` in `src/desktop/kitty.rs` until unit tests pass.
- [x] 2.5 [RED] Write failing unit tests for `TerminalDisambiguator` in `src/desktop/disambiguate.rs` covering Tier 1 (focused window), Tier 2 (title context match), Tier 3 (workspace tie-breaker), and fallback spawning when no terminals exist.
- [x] 2.6 [GREEN] Implement `TerminalDisambiguator` logic combining `NiriClient` and `KittyClient` in `src/desktop/disambiguate.rs` until unit tests pass.
- [x] 2.7 [RED] Write failing unit tests for concrete desktop tools (`execute_terminal_command`, `get_focused_window`, `list_windows`, `switch_workspace`, `focus_window`) in `src/tools/desktop.rs`.
- [x] 2.8 [GREEN] Implement concrete desktop tools in `src/tools/desktop.rs` and wire them into `ToolRegistry` in `src/tools/mod.rs` until unit tests pass.

## Phase 3: Runtime Wiring & Security Gate
- [x] 3.1 Wire `CliNiriClient`, `CliKittyClient`, `TerminalDisambiguator`, and desktop tools into daemon initialization in `src/main.rs`.
- [x] 3.2 Wire security barrier for `execute_terminal_command` in `src/tools/registry.rs`, ensuring privileged tokens (`sudo`, `rm`, `kill`, `pkill`, `reboot`, `shutdown`, `ssh`) trigger `Event::ConfirmationRequired`.

## Phase 4: Verification & Quality
- [x] 4.1 Implement integration tests in `tests/desktop_automation_test.rs` validating end-to-end desktop queries, three-tier terminal disambiguation, and privileged confirmation workflows.
- [x] 4.2 Verify project builds and quality gates pass: run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check`.
