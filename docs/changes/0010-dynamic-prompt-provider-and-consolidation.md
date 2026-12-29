# Change 0010: Dynamic PromptProvider, Token Budget Enforcement, and Session Consolidation

- **Date:** 2026-12-28
- **Issue:** Closes `#8` (Phase 3 — Obsidian NaviVault & Evolving Personality)

## Summary
Replaced `CognitiveEngine`'s fixed compile-time system prompt with a pluggable `PromptProvider` trait (`VaultPromptProvider` + `StaticPromptProvider`) that dynamically composes `[base rules + 00_Identity/Personality.md + top-K SQLite FTS5 snippets]` under strict token ceilings (`<= 900` tokens for `num_ctx = 4096`), and added `SessionConsolidator` to persist daily summaries, durable facts, and bounded learned personality traits when Live sessions close or when invoked on demand via `consolidate_session`.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/cognitive/prompt.rs`, `src/cognitive/engine.rs`, `src/cognitive/mod.rs` | Added `PromptProvider` trait, `PromptBudget` (`for_num_ctx`), multilingual upper-bound `estimate_tokens` (weighting Latin, CJK/BMP, and astral emoji safely) and unit-accurate UTF-8 `truncate_to_token_budget`, `StaticPromptProvider` fallback, and `VaultPromptProvider` reading `00_Identity/Personality.md` (frontmatter stripped) and top-K FTS5 snippets (deduplicating `Personality.md`) strictly within budget; wired `CognitiveEngine::with_prompt_provider`. |
| `src/cognitive/consolidator.rs` | Implemented `SessionConsolidator<L>` backed by persistent SQLite `consolidation_checkpoints`, single-flight async lock, chronological forward batch draining (`build_bounded_transcript` advancing checkpoints strictly through turns included in each LLM payload), fail-closed write error propagation, idempotent batch-tagged daily appends, and immediate FTS5 re-indexing. |
| `src/memory/vault.rs`, `src/memory/sqlite.rs`, `src/memory/mod.rs` | Added process-wide per-vault write locking (`vault_write_lock`) and atomic temp-file writes across `append_daily_summary_with_marker`, `remember_fact`, and `merge_learned_traits`; preserved raw YAML frontmatter separately from body section parsing, ended `## Learned Context` at any H1/H2 heading outside code fences, rejected `---`/`...` trait prefixes before stripping list bullets, and added `consolidation_checkpoints` + `ORDER BY id ASC` paging in `get_turns_since`. |
| `src/tools/memory.rs`, `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Added on-demand `consolidate_session` tool (`PolicyLevel::Level1Reversible`), wired `VaultPromptProvider` into `CognitiveEngine`, and unified Live-session exit in `spawn_live_session_close` with an epoch/state guard (`should_unload_after_close`) so delayed VRAM eviction never unloads a newly warmed session. |
| `tests/prompt_consolidation_test.rs` | Added 9 integration tests covering dynamic prompt assembly, manual Obsidian edits, strict budget enforcement (including 25 KB Latin and 3,000-char CJK/emoji vaults), restart-persistent SQLite checkpoints, 26-turn chronological batch draining, truncation-safe batch watermarks, idempotent failure retries, YAML frontmatter + H1 boundary + `---` trait rejection, and concurrent cross-instance vault writes. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test prompt_consolidation_test -- --nocapture` — 9/9 passed in `0.02 s`
- `cargo test --locked` — 203/203 passed (126 unit + 77 integration, 0 failed, 0 ignored)
