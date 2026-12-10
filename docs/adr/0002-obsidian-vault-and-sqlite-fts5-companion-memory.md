# ADR-0002: Dedicated Obsidian Vault and SQLite FTS5 for Companion Memory

## Status
Accepted

## Context
Navi is evolving from a stateless command launcher into a persistent desktop companion capable of remembering user projects, preferences, dictated notes, and gradually developing an emergent personality shaped by daily work rather than a hardcoded persona script.

Embedding-based vector databases and local neural embedding models (e.g., `fastembed-rs` + HNSW indexes) add substantial binary size, resident RAM overhead, and opaque storage that users cannot easily inspect, edit, or version-control.

## Decision
We adopt a **dual-layer Markdown + SQLite FTS5** memory architecture:

1. **Dedicated Obsidian Vault (`~/NaviVault`) as human-readable source of truth:**
   - `00_Identity/Personality.md` — concise living personality profile (~150–300 tokens) synthesized over time and directly editable by the user.
   - `01_Memory/` — durable user facts, preferences, and active project context.
   - `02_Daily/` — concise daily and Live-session summaries written automatically after conversation sessions close.
   - `03_Notes/` — voice-dictated notes and reminders.
2. **SQLite (`~/.local/share/navi/memory.db`) with FTS5 as fast operational index:**
   - Stores recent conversation turns, `tool_executions` audit records, and an automatically synchronized FTS5 full-text search index over vault Markdown files.
3. **Dynamic `PromptProvider`:** Composes each LLM system prompt from minimal base instructions, the compact `Personality.md` profile, and top-K FTS5 context snippets.

## Consequences

### Positive
- `0 MB` VRAM and ~2 MB RAM overhead for persistent recall across months of usage.
- 100% transparent, inspectable, editable, and Git-versionable companion memory and personality in Obsidian.
- Zero external database services or neural embedding dependencies required in the Rust binary.

### Negative / Trade-offs
- Lexical FTS5 search has weaker semantic recall than dense vector embeddings when user queries use completely different synonyms than stored notes.
- Requires file-sync/re-indexing logic whenever the user manually edits files in Obsidian outside the daemon.
- Automated personality consolidation requires careful prompt design and token-budget limits so `Personality.md` does not drift or bloat over time.

## Alternatives Considered
- **Local vector store with `fastembed-rs`:** Rejected for v2 due to higher RAM footprint, model download weight, and opaque embeddings that hinder user inspection.
- **SQLite-only storage without Markdown files:** Rejected because it prevents browsing, editing, and organizing companion memory inside Obsidian alongside existing workflows.
- **Fine-tuning / LoRA for personality:** Rejected as impractical for continuous evolution on 4 GB VRAM hardware and unnecessary when compact prompt injection achieves editable, reversible behavior.
