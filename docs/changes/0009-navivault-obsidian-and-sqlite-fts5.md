# Change 0009: Obsidian NaviVault Bootstrap, Incremental SQLite FTS5 Indexer, and Memory Tools

- **Date:** 2026-12-28
- **Issue:** Closes `#7` (Phase 3 — Obsidian NaviVault & Evolving Personality)

## Summary
Implemented zero-VRAM, zero-new-dependency persistent companion memory backed by a human-readable Obsidian vault (`~/NaviVault`) and an incremental SQLite FTS5 Markdown search index inside `memory.db`, exposing `search_memory` (Level 0), `save_note` (Level 1), and `remember_fact` (Level 1) in `LiveToolRegistry` and `PolicyEngine`.

## Key Changes
| File | Change |
| :--- | :--- |
| `src/memory/vault.rs`, `src/memory/error.rs`, `src/memory/mod.rs` | Added `NaviVault` auto-bootstrap (`00_Identity/Personality.md`, `01_Memory/`, `02_Daily/`, `03_Notes/`) using `create_new(true)` so existing user edits are never overwritten; implemented YAML frontmatter + heading + inline `#tag` Markdown parsing, deterministic 128-bit FNV-1a content hashing, symlink-free vault scanning (skipping `.obsidian`/hidden dirs and escaping symlinks), non-overwriting `save_note`, deduplicated `remember_fact`, and zero-dependency UTC civil date formatting. |
| `src/memory/sqlite.rs` | Added `vault_documents` metadata table (`mtime_secs`, `mtime_nanos`, `file_size`, `content_hash`) and `vault_fts` FTS5 virtual table (`unicode61 remove_diacritics 2` for Spanish accent folding), transactional incremental `sync_vault`, immediate `upsert_vault_file`, injection-safe `sanitize_fts5_terms` / `build_fts5_match_expr` (`AND` with `OR` fallback), BM25 column weighting (`title` > `tags` > `content` > `path`), and exact prefix folder filtering immune to SQL `LIKE` `_` wildcards. |
| `src/tools/memory.rs`, `src/tools/mod.rs` | Implemented `MemoryToolHandler` and schemas for `search_memory` (auto-syncing manual Obsidian edits before querying), `save_note`, and `remember_fact` with strict folder/tag validation. |
| `src/tools/policy.rs`, `src/tools/registry.rs`, `src/main.rs` | Classified `search_memory` as `Level0ReadOnly` and `save_note`/`remember_fact` as `Level1Reversible`, added `LiveToolRegistry::register_memory_tools`, and wired vault bootstrap + initial FTS5 sync on daemon startup in `src/main.rs`. |
| `tests/navivault_fts5_test.rs` | Added integration tests verifying non-overwriting bootstrap, incremental sync (`add`/`skip`/`touch`/`update`/`remove`) + `.obsidian`/symlink isolation, Spanish diacritic folding, BM25 ranking, exact `01_Memory` folder filtering, adversarial FTS5 query sanitization, sub-10 ms FTS5 latency across 102 vault notes, and end-to-end tool recall. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked --test navivault_fts5_test -- --nocapture` — 5/5 passed in `0.02 s` (including sub-10 ms FTS5 query latency across 102 notes)
- `cargo test --locked` — 189/189 passed (121 unit + 68 integration, 0 failed, 0 ignored)
