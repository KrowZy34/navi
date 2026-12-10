# Change 0000: Phase 0 — Navi v2 Baseline, ADRs, and CI

- **Date:** 2026-12-09
- **Commits:** `879c48e`, `ce9e58f`, `0c80240`, `fb87a6d`, `8364326`, `2b5f3be`, `c9cc950`
- **Branch:** `main` (legacy Arch-era work preserved locally on `legacy-arch-wip`)

## Summary
Transitioned the project from the v1 `teto-assistant` prototype to **Navi v2**, establishing a formal repository structure, v2 architecture specification, initial Architecture Decision Records, and deterministic GitHub Actions CI before building Phase 1.

## Key Changes
| Area | Files | Outcome |
| :--- | :--- | :--- |
| **Identity rename** | `Cargo.toml`, `src/`, `tests/`, `assets/dms/NaviWidget.qml`, `assets/dms/plugin.json`, `assets/systemd/navi-daemon.service` | Renamed crate/binary to `navi`, socket to `navi.sock`, DMS plugin ID to `naviAssistant`, and systemd unit to `navi-daemon.service`. |
| **Architecture & ADRs** | `docs/architecture_spec.md`, `docs/adr/{README.md,0001-*,0002-*,0003-*}` | Documented zero-idle-VRAM predictive pre-warming, dedicated Obsidian `NaviVault` + SQLite FTS5 memory, and fail-closed 3-tier `PolicyEngine`. |
| **Repo hygiene & CI** | `README.md`, `LICENSE`, `.gitignore`, `config.example.toml`, `.github/workflows/ci.yml` | Added MIT license, hardened `.gitignore`, complete config template, and SHA-pinned GitHub Actions CI (`Format`, `Clippy`, `Test`). |

## Nobara 44 Hardware Verification Findings
- **Piper (`es_MX-claude-high.onnx`):** 3.75 s Spanish audio synthesized in `145 ms` (`RTF = 0.039`, `0 MB` VRAM).
- **Ollama (`v0.40.21`) on RTX 3050 Mobile (4 GB VRAM):** warm reload in `2.42 s`, `~42 tokens/s`, instant `keep_alive: 0` unload back to `10 MiB` VRAM. Default `qwen3:4b` tag forces internal thinking tokens, confirming a non-thinking instruct model (e.g. `qwen2.5:3b`) is required for low-latency voice turns.
- **Desktop IPC:** Verified Niri 26.04 `pid` maps 1-to-1 to Kitty sockets `/tmp/kitty-<pid>` and `niri msg action screenshot-window --id <ID> --path <file>` works natively.

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked` — 122/122 passed
- GitHub Actions CI run `#48448353960` — passed
