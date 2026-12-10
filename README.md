# Navi

**Navi** is an always-on, low-overhead desktop voice companion written in **Rust** for **Nobara Linux (Wayland / Niri 26.04)** and **DankMaterialShell (DMS)**.

It is designed to stay at **0 MB GPU VRAM while idle**, warm a local LLM predictively the moment you start speaking, safely control your desktop (Niri, Kitty, Neovim) behind fail-closed interactive confirmations, and grow a persistent memory and evolving personality inside its own **Obsidian vault** (`~/NaviVault`).

## Key Capabilities & Design Goals

| Area | Design |
| :--- | :--- |
| **Idle footprint** | `0 MB` GPU VRAM, ~15–25 MB RAM, ~1–3% of 1 CPU thread (`openWakeWord` ONNX listening for `"Oye Navi"`). |
| **Predictive pre-warming** | `Idle -> Listening` triggers Ollama model preload while you speak; `keep_alive` auto-evicts VRAM back to `0 MB` when idle. |
| **Live conversation mode** | Continuous multi-turn dialogue without repeating the wake word, sentence-by-sentence Piper TTS streaming, and PipeWire `echo-cancel` barge-in. |
| **Desktop control** | Niri 26.04 IPC (workspaces by name, index, or window content), Kitty remote (`ls`, `get-text`, `send-text` matched by PID), and Neovim RPC. |
| **Fail-closed security** | 3-tier `PolicyEngine` with `State::Confirming`, voice + interactive DMS confirmation popover, safe TTL timeouts, and SQLite audit logging. |
| **Companion memory** | Dedicated human-readable Obsidian vault (`~/NaviVault`) indexed locally with SQLite FTS5 for zero-VRAM recall and an evolving personality profile. |

## Current Project Status

Navi is actively transitioning from its v1 prototype to the v2 architecture:

- [x] **Phase 0 — Baseline & Nobara 44 Environment:** Clean `navi` crate/assets, v2 architecture specification, verified local runtimes (`whisper.cpp`, `piper`, `ollama`, ONNX models), and CI baseline.
- [ ] **Phase 1 — Real Voice Core & Live Mode:** External `config.toml`, real ONNX wake word & Silero VAD outside the CPAL RT callback, async STT, Ollama `/api/chat` pre-warming + sentence streaming, and Live mode.
- [ ] **Phase 2 — Niri 26.04, Kitty/Neovim & PolicyEngine:** Live tool registry, PID-matched Kitty `ls`/`get-text`/`send-text`, Neovim RPC, 3-tier confirmation gate, and interactive DMS confirmation popover.
- [ ] **Phase 3 — Obsidian `NaviVault` & Evolving Personality:** Vault bootstrap (`00_Identity/`, `01_Memory/`, `02_Daily/`, `03_Notes/`), SQLite FTS5 indexer, dynamic `PromptProvider`, and end-of-session consolidation.
- [ ] **Phase 4 — Pluggable Extensions:** On-demand window vision (`screenshot-window` -> `qwen3-vl:2b`), `AT-SPI2` inspection, audio fingerprinting (`songrec`), hybrid cloud LLM escalation, and optional RVC voice conversion.

## Target Environment

Built and benchmarked for constrained laptop GPUs (**4 GB VRAM ceiling**):
- **OS / Compositor:** Nobara Linux 44 (Fedora 44 base), Niri 26.04, DankMaterialShell v2.1, PipeWire (`libpipewire-module-echo-cancel`).
- **System build dependencies (Fedora / Nobara):** `gcc`, `gcc-c++`, `pkgconf-pkg-config`, `alsa-lib-devel`, `openssl-devel`, `cmake`, `playerctl`, `socat`, `ffmpeg`.
- **User-space runtimes:** Rust toolchain (`rustup`), `ollama`, `whisper.cpp`, `piper` + Spanish ONNX voice, `openWakeWord` + `Silero VAD` ONNX models.

## Quick Start

1. **Install system dependencies (Nobara / Fedora):**
   ```bash
   sudo dnf install alsa-lib-devel cmake openssl-devel pkgconf-pkg-config playerctl socat
   ```
2. **Copy the example configuration:**
   ```bash
   mkdir -p ~/.config/navi
   cp config.example.toml ~/.config/navi/config.toml
   ```
3. **Run quality checks and tests:**
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
4. **Build the daemon:**
   ```bash
   cargo build --release
   ```

## Documentation

- [Architecture Specification (v2)](docs/architecture_spec.md) — Full subsystem breakdown, Mermaid topology, and phased roadmap.
- [Architecture Decision Records (ADRs)](docs/adr/README.md) — Recorded rationale and trade-offs behind core technical choices.
- [Change Records](docs/changes/README.md) — Per-change Markdown logs detailing intent, diffs, and verification results.
- [Testing Capabilities](docs/testing_capabilities.md) — Test layers and verification commands.

## License

MIT — see [LICENSE](LICENSE).
