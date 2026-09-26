# Design: Phase 4 Desktop Automation and Terminal Disambiguation

## Technical Approach
Implements Wayland desktop automation and terminal command injection for KTV-Daemon on Arch Linux with Niri compositor and Kitty terminal. Integrates `NiriClient` for window/workspace querying and focus control via `niri msg --json`, alongside `KittyClient` injecting commands into target Kitty instances via `kitty @ send-text`. A deterministic three-tier disambiguation engine resolves the target terminal (Tier 1: focused Kitty; Tier 2: title context match; Tier 3: workspace index tie-breaker; Fallback: spawn new instance). Concrete desktop tools (`execute_terminal_command`, `get_focused_window`, `list_windows`, `switch_workspace`, `focus_window`) register into `ToolRegistry`. Destructive or elevated commands trigger `Event::ConfirmationRequired` gating execution behind verbal confirmation (`State::Confirming`). Mocks decouple tests from live display servers under Strict TDD.

## Architecture Decisions
- **Niri IPC Transport**:
  - *Choice*: Async subprocess execution via `tokio::process::Command` invoking `niri msg --json` and deserializing JSON into `NiriWindow` and `NiriWorkspace` structs.
  - *Alternatives*: Direct Unix domain socket JSON-RPC communication on `$NIRI_SOCKET`.
  - *Rationale*: CLI invocation handles socket discovery, protocol versioning, and environment authentication transparently while retaining async non-blocking execution in Tokio.
- **Kitty Remote Control Client**:
  - *Choice*: `kitty @ send-text --match id:<window_id> <command>\n` via `tokio::process::Command`.
  - *Alternatives*: Kitty Unix socket control directly, synthetic Wayland key events (`ydotool`).
  - *Rationale*: Native remote control guarantees deterministic command delivery directly to the shell without focus stealing or keyboard layout corruption.
- **Three-Tier Terminal Disambiguation**:
  - *Choice*: Hierarchical evaluation: (1) Focused Kitty window; (2) Title context match against active directory/task keyword; (3) Active or lowest workspace ID; (4) Fallback: auto-spawn a new Kitty instance (`kitty &`).
  - *Alternatives*: Verbal user prompt on every ambiguous terminal, broadcasting to all windows.
  - *Rationale*: Eliminates conversational friction; 90%+ of user commands target the active or project terminal naturally.
- **Desktop Tools in ToolRegistry**:
  - *Choice*: Concrete tool handlers for `execute_terminal_command`, `get_focused_window`, `list_windows`, `switch_workspace`, `focus_window` registered in `ToolRegistry`.
  - *Alternatives*: Separate execution path bypassing cognitive function calling.
  - *Rationale*: Unifies cognitive LLM tool calling with desktop action dispatch under a single schema.
- **Security Barrier for Terminal Commands**:
  - *Choice*: `ToolRegistry::classify()` inspects `execute_terminal_command` text; tokens like `sudo`, `rm`, `kill`, `pkill`, `reboot`, `shutdown`, `ssh` classify as `ToolSecurity::Privileged`, emitting `Event::ConfirmationRequired`.
  - *Alternatives*: Unconditional command execution, static command whitelist.
  - *Rationale*: Essential safety gate preventing destructive commands from running without explicit user verbal consent.
- **Trait Abstractions for Strict TDD**:
  - *Choice*: `NiriClient` and `KittyClient` traits with concrete `CliNiriClient`/`CliKittyClient` and synthetic `MockNiriClient`/`MockKittyClient`.
  - *Alternatives*: Testing against live Wayland/Kitty instances.
  - *Rationale*: Ensures fast, 100% deterministic test execution in headless CI without a graphical display server.

## Data Flow
```text
[LLM ToolCall: execute_terminal_command(cmd, ctx)]
                        │
                        ▼
                [ToolRegistry]
            ToolSecurity::Privileged?
           ┌────────────┴────────────┐
          Yes                        No
           │                         │
           ▼                         │
 [ConfirmationRequired]              │
   (State::Confirming)               │
   ├── Confirmed ────────────────────┤
   └── Rejected -> Abort             │
                                     ▼
                     [DisambiguationEngine]
                     (Queries NiriClient)
                   ┌─────────┼─────────┬─────────┐
                 Tier 1    Tier 2    Tier 3   Fallback
                Focused    Title    Workspace  Spawn
                   └─────────┼─────────┴─────────┘
                             ▼
                    Target Window ID
                             │
                             ▼
              [KittyClient (@ send-text)]
                             │
                             ▼
                     [Kitty Terminal]
```

## File Changes
| Path | Action | Description |
|---|---|---|
| `Cargo.toml` | Modify | Ensure `tokio` process features and `serde_json` |
| `src/lib.rs` | Modify | Export `desktop` module |
| `src/desktop/mod.rs` | Create | Re-export desktop traits, errors, clients, and disambiguator |
| `src/desktop/niri.rs` | Create | `NiriClient` trait, `CliNiriClient`, `MockNiriClient`, models |
| `src/desktop/kitty.rs` | Create | `KittyClient` trait, `CliKittyClient`, `MockKittyClient` |
| `src/desktop/disambiguate.rs` | Create | `TerminalDisambiguator` implementing three-tier logic and spawn |
| `src/tools/desktop.rs` | Create | Concrete desktop tools (`execute_terminal_command`, etc.) |
| `src/tools/mod.rs` | Modify | Re-export desktop tools |
| `src/main.rs` | Modify | Instantiate desktop clients and register tools in daemon startup |
| `tests/desktop_automation_test.rs` | Create | Strict TDD integration tests for disambiguation and execution |

## Interfaces / Contracts
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NiriWindow {
    pub id: u64,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub workspace_id: Option<u64>,
    pub is_focused: bool,
}

pub trait NiriClient: Send + Sync {
    async fn list_windows(&self) -> Result<Vec<NiriWindow>, DesktopError>;
    async fn focus_window(&self, id: u64) -> Result<(), DesktopError>;
    async fn switch_workspace(&self, workspace: u64) -> Result<(), DesktopError>;
}

pub trait KittyClient: Send + Sync {
    async fn send_text(&self, window_id: u64, text: &str) -> Result<(), DesktopError>;
    async fn spawn_kitty(&self) -> Result<u64, DesktopError>;
}

pub struct TerminalDisambiguator<N: NiriClient, K: KittyClient> {
    niri: Arc<N>,
    kitty: Arc<K>,
}

impl<N: NiriClient, K: KittyClient> TerminalDisambiguator<N, K> {
    pub async fn resolve_target(&self, context: Option<&str>) -> Result<u64, DesktopError>;
    pub async fn execute_command(&self, cmd: &str, context: Option<&str>) -> Result<String, DesktopError>;
}
```

## Testing Strategy
- **Unit Tests (Strict TDD)**:
  - `disambiguation`:
    - Tier 1: Selects focused Kitty window when available.
    - Tier 2: Selects unfocused Kitty whose title matches context string.
    - Tier 3: Selects Kitty on lowest-index workspace when titles are generic.
    - Fallback: Triggers `spawn_kitty()` when no Kitty windows exist.
  - `security`: Verify `execute_terminal_command` with `sudo`, `rm`, `kill`, `reboot` returns `ToolSecurity::Privileged`; safe commands return `Safe`.
  - `niri_mock`: Test `list_windows`, `focus_window`, `switch_workspace` with simulated outputs/errors.
  - `kitty_mock`: Test `send_text` command formatting (`\n` append) and simulated injection errors.
- **Integration Tests (`tests/desktop_automation_test.rs`)**:
  - `test_safe_terminal_command_execution`: Tool executes through disambiguation directly into mock Kitty.
  - `test_privileged_terminal_command_confirmation`: Tool triggers `Event::ConfirmationRequired` -> `Confirmed` -> executes command.
  - `test_privileged_terminal_command_rejection`: Tool triggers `ConfirmationRequired` -> `Rejected` -> aborts without executing.
  - `test_window_inspection_tools`: `get_focused_window`, `list_windows`, `switch_workspace` return formatted data.

## Threat Matrix
| Threat | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Shell injection / escaping | Critical (Arbitrary execution) | Medium | Input sanitization; commands sent via Kitty remote control as raw text input without local shell interpolation. |
| Runaway / destructive commands | Critical (Data loss / system crash) | Medium | Security barrier enforces `ToolSecurity::Privileged` for destructive tokens, requiring verbal confirmation. |
| Window ID race condition | Medium (Command sent to wrong window) | Low | Query fresh window state immediately before dispatch; return `TargetUnavailable` if target closes. |

## Migration / Rollout
- Builds additively on Phase 3 `ToolRegistry` and `CognitiveEngine`.
- Requires Niri compositor and Kitty with `allow_remote_control yes` in desktop environment.
- Rollback: Revert `phase-4-desktop-automation-and-terminal-disambiguation` commits.

## Open Questions
- Polling vs listening to Niri event stream for real-time window focus change detection.
- Handling shell prompts inside Kitty that are currently busy running another long foreground task.
