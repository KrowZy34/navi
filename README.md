# Navi

**Navi** is an always-on, low-overhead desktop voice companion written in **Rust** for **Nobara Linux (Wayland / Niri 26.04)** and **DankMaterialShell (DMS)**.

It is designed to stay at **0 MB GPU VRAM while idle**, warm a local LLM predictively the moment you start speaking, safely control your desktop (Niri, Kitty, Neovim) behind fail-closed interactive confirmations, and grow a persistent memory and evolving personality inside its own **Obsidian vault** (`~/NaviVault`).

> **Status:** v2 architecture Phases 0–4 complete (voice core & Live mode, Niri/Kitty/Neovim + PolicyEngine, Obsidian `NaviVault` FTS5 + evolving personality, on-demand vision, AT-SPI2 inspection, `songrec` music recognition, hybrid cloud fallback, and optional RVC). Track details in [GitHub Milestones](https://github.com/KrowZy34/navi/milestones), [Architecture Specification](docs/architecture_spec.md), and [Change Records](docs/changes/README.md).

## Key Capabilities & Design Goals

| Area | Design |
| :--- | :--- |
| **Idle footprint** | `0 MB` GPU VRAM, ~15–25 MB RAM, ~1–3% of 1 CPU thread (`openWakeWord` ONNX listening for `"Oye Navi"`). |
| **Predictive pre-warming** | `Idle -> Listening` triggers Ollama model preload while you speak; `keep_alive` auto-evicts VRAM back to `0 MB` when idle. |
| **Live conversation mode** | Continuous multi-turn dialogue without repeating the wake word, sentence-by-sentence Piper TTS streaming, and PipeWire `echo-cancel` barge-in. |
| **Desktop control** | Niri 26.04 IPC (workspaces by name, index, or window content), Kitty remote (`ls`, `get-text`, `send-text` matched by PID), and Neovim RPC. |
| **Fail-closed security** | 3-tier `PolicyEngine` with `State::Confirming`, voice + interactive DMS confirmation popover, safe TTL timeouts, and SQLite audit logging. |
| **Companion memory** | Dedicated human-readable Obsidian vault (`~/NaviVault`) indexed locally with SQLite FTS5 for zero-VRAM recall and an evolving personality profile. |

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
