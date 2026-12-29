# Change 0010: Dynamic PromptProvider, Token Budget Enforcement, and Session Consolidation

- **Date:** 2026-12-28
- **Issue:** Closes `#8` (Phase 3 — Obsidian NaviVault & Evolving Personality)

## Summary
Replaced `CognitiveEngine`'s fixed compile-time system prompt with a pluggable `PromptProvider` trait (`VaultPromptProvider` + `StaticPromptProvider`) that dynamically composes `[base rules + 00_Identity/Personality.md + top-K SQLite FTS5 snippets]` under strict token ceilings (`<= 900` tokens for `num_ctx = 4096`), and added `SessionConsolidator` to persist daily summaries, durable facts, and bounded learned personality traits when Live sessions close or when invoked on demand via `consolidate_session`.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/cognitive/prompt.rs`, `src/cognitive/engine.rs`, `src/cognitive/mod.rs` | Added `PromptProvider` trait, `PromptBudget` (`for_num_ctx`), zero-dependency `estimate_tokens` and UTF-8 safe `truncate_to_token_budget`, `StaticPromptProvider` default fallback, and `VaultPromptProvider` reading `00_Identity/Personality.md` (frontmatter stripped) and top-K FTS5 snippets (deduplicating `Personality.md`) strictly within budget; wired `CognitiveEngine::with_prompt_provider`. |
| `src/cognitive/consolidator.rs` | Implemented `SessionConsolidator<L>` with per-session turn watermarks, single-flight async lock, balanced JSON extraction (tolerating Markdown fences from 3B–4B local models), bounded writes to `02_Daily/YYYY-MM-DD.md`, `01_Memory/<category>.md` (up to 5 facts), and `00_Identity/Personality.md` (`## Learned Context`, capped at 8 concise traits), plus immediate FTS5 re-indexing. |
| `src/memory/vault.rs`, `src/memory/sqlite.rs`, `src/memory/mod.rs` | Added `NaviVault::append_daily_summary`, atomic `NaviVault::merge_learned_traits` (preserving all user frontmatter and sections before/after `## Learned Context`), `strip_yaml_frontmatter`, `now_utc_hm`, and `SqliteMemoryStore::get_turns_since`. |
| `src/tools/memory.rs`, `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Added on-demand `consolidate_session` tool (`PolicyLevel::Level1Reversible`), wired `VaultPromptProvider` into `CognitiveEngine`, and unified Live-session exit in `spawn_live_session_close` so consolidation executes while the LLM is still warm before unloading VRAM (`keep_alive: 0`). |
| `tests/prompt_consolidation_test.rs` | Added integration tests covering dynamic prompt assembly, immediate reflection of manual Obsidian edits, strict token ceiling enforcement against 25 KB vaults, empty/missing vault fallbacks, end-to-end `CognitiveEngine` prompt injection, bounded `SessionConsolidator` updates preserving custom sections, watermark idempotency, and malformed-LLM safety. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test prompt_consolidation_test -- --nocapture` — 6/6 passed in `0.01 s`
- `cargo test --locked` — 199/199 passed (125 unit + 74 integration, 0 failed, 0 ignored)
