# ADR-0003: Fail-Closed Three-Tier Policy Engine and Interactive Confirmations

## Status
Accepted

## Context
Navi integrates directly with Niri 26.04 IPC, Kitty remote control (`send-text` / `get-text`), Neovim RPC, and system utilities. The v1 prototype classified command safety by searching raw JSON argument strings for substrings such as `"rm "` or `"sudo"`, never transitioned the runtime FSM into `State::Confirming`, and never populated the SQLite `tool_executions` audit table.

Substring filtering is trivially bypassed (e.g., `/usr/bin/rm`, `sh -c`, shell pipelines, `mv`) and a small bar pill reading `"¿Confirmar?"` does not inform the user what exact command or target window is being authorized.

## Decision
We replace substring checks with a **fail-closed 3-tier `PolicyEngine`** wired directly into `DaemonFsm` and the DMS widget:

1. **Level 0 — Read-Only (Immediate):** Window/workspace inspection, Kitty `get-text`, system metrics, git status, and vault reads execute without interruption.
2. **Level 1 — Reversible Desktop State (Immediate + DMS Indicator):** Switching or renaming workspaces, focusing/moving windows, toggling overview, adjusting volume/media, and launching allowlisted applications execute directly while emitting status updates to DMS.
3. **Level 2 — Destructive / Privileged / Arbitrary Shell (Mandatory `Confirming` Gate):** Closing windows, arbitrary terminal commands outside an explicit safe-prefix allowlist, `sudo`/`pkexec`, `rm`, `kill`, `ssh`, `systemctl`, and power actions pause execution and create a `PendingConfirmation` with a 20-second TTL.
4. **Dual Confirmation UX:** Entering `State::Confirming` broadcasts the full action payload (`action_id`, exact command, target window/workspace, risk level) to DMS to display an interactive confirmation popover (`[Approve]`, `[Reject]`, and optional safe-pattern allowlist strictly forbidden for `sudo`/`rm`/`ssh`/`shutdown`), while also opening a short voice confirmation window accepting unambiguous affirmative/negative phrases.
5. **Fail-Closed & Audited:** Ambiguous speech, errors, or TTL expiration always resolve to rejection. Every execution and rejection is recorded in SQLite `tool_executions`.

## Consequences

### Positive
- Eliminates silent execution of unintended or LLM-hallucinated destructive commands.
- Gives the user full visibility into exact command text and target window before approval, matching familiar agent approval UX.
- Produces a durable audit trail in SQLite for debugging and accountability.

### Negative / Trade-offs
- Adds interaction friction (explicit click or verbal confirmation) for Level 2 actions.
- Maintaining typed tools and explicit policy classifications requires slightly more upfront code than exposing a single unrestricted bash tool.
- Safe-prefix allowlists must be carefully scoped so chained shell operators (`;`, `&&`, `|`, `$(...)`) cannot smuggle privileged commands behind an allowed prefix.

## Alternatives Considered
- **Expanded regex / denylist over arbitrary shell strings:** Rejected because denylists over full shell syntax are fundamentally bypassable.
- **Voice-only confirmation without UI payload:** Rejected because short spoken summaries can obscure flags, paths, or target terminal windows.
- **Unrestricted autonomous execution:** Rejected due to unacceptable risk of data loss or system disruption from local 3B–4B model hallucinations.
