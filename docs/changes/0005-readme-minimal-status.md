# Change 0005: Replace Duplicated README Phase Checklist with Single-Line Status Pointer

- **Date:** 2026-12-10
- **Scope:** Documentation hygiene (`README.md`)

## Summary
Removed the duplicated multi-phase checklist (`Current Project Status`) from `README.md` to avoid documentation drift and preserve GitHub Milestones, `docs/architecture_spec.md`, and `docs/changes/README.md` as the single source of truth. Replaced it with a concise one-line status callout under the project introduction indicating Phase 1 completion.

## Key Changes
| File | Change |
| :--- | :--- |
| `README.md` | Replaced the `Current Project Status` section with a single status blockquote linking GitHub Milestones, the v2 architecture specification, and change records. |
| `docs/changes/0005-readme-minimal-status.md` | Recorded this documentation change. |
| `docs/changes/README.md` | Added row `0005`. |

## Verification
- Reviewed `git diff` on `README.md` and `docs/changes/` to confirm clean links and markdown formatting.
