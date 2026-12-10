# Architecture & System Specification: Navi Voice Companion Daemon (v2)

## 1. Overview & Objectives

**Navi** is an always-on, low-overhead desktop voice companion written in **Rust** for **Nobara Linux 44** running the **Niri 26.04** Wayland compositor and **DankMaterialShell (DMS)**.

Unlike a static voice macro runner or fixed character bot, Navi is designed around four core principles:
- **Zero Idle VRAM:** `0 MB` GPU VRAM in `Idle`. Only a lightweight CPU-only ONNX wake word detector (`"Oye Navi"`) stays active 24/7 (~15–25 MB RAM, ~1–3% of one CPU core).
- **Predictive Pre-Warming:** Transitioning `Idle -> Listening` immediately warms the local Ollama model (`qwen3:4b`) in the background while the user is speaking, eliminating cold-start latency while keeping strict VRAM budgets on a **4 GB VRAM** GPU (RTX 3050 Mobile).
- **Safe Desktop Agency:** Real Niri 26.04 IPC, Kitty remote inspection/execution (`ls`, `get-text`, `send-text`), Neovim RPC, and a fail-closed 3-tier `PolicyEngine` with interactive DMS confirmation popovers and voice approval.
- **Persistent Companion Memory & Emergent Personality:** A dedicated human-readable **Obsidian vault** (`~/NaviVault`) indexed by **SQLite FTS5**, enabling long-term memory and an evolving personality shaped by the user's real workflow instead of a hardcoded character script.

---

## 2. Target Hardware & OS Constraints

- **OS / Desktop:** Nobara Linux 44 (Fedora 44 base), PipeWire (`libpipewire-module-echo-cancel`), Niri 26.04, Kitty, DankMaterialShell.
- **CPU / RAM:** Intel Core i7-12650H (16 threads), 16 GB RAM.
- **GPU:** NVIDIA RTX 3050 Mobile (**4 GB VRAM hard ceiling**).
- **Configuration & Data Paths:**
  - Config: `~/.config/navi/config.toml`
  - State & Models: `~/.local/share/navi/memory.db`, `~/.local/share/navi/models/`
  - IPC Socket: `$XDG_RUNTIME_DIR/navi.sock`
  - Obsidian Vault: `~/NaviVault`

---

## 3. System Architecture

```mermaid
flowchart TD
    subgraph Audio_IO ["Audio I/O (PipeWire + cpal)"]
        Mic["Microphone (PipeWire + echo-cancel)"] --> Ring["Lock-Free SPSC Ring Buffer"]
        Ring --> Resample["Dedicated Worker: rubato -> 16 kHz mono"]
        Speaker["Audio Output (cpal + rubato)"]
    end

    subgraph Always_On ["Always-On CPU Layer (0 MB VRAM)"]
        OWW["openWakeWord ONNX ('Oye Navi')"]
        VAD["Silero VAD ONNX"]
    end

    subgraph Core ["Orchestrator & FSM (Tokio)"]
        FSM["DaemonFsm (Idle | Listening | Thinking | Confirming | Speaking) + Live Mode"]
        Policy["3-Tier PolicyEngine + PendingConfirmation"]
        Cancel["Per-Turn CancellationToken"]
    end

    subgraph On_Demand ["On-Demand Inference Layer"]
        STT["whisper.cpp CPU (16 threads)"]
        LLM["LlmClient: Ollama /api/chat (qwen3:4b, qwen3-vl:2b) + Future Cloud Fallback"]
        TTS["Piper CPU TTS (Sentence Streaming)"]
        Conv["VoiceConverter Hook (Noop default, future RVC)"]
    end

    subgraph Memory ["Companion Memory & Personality"]
        Vault["Obsidian Vault (~/NaviVault: Identity, Memory, Daily, Notes)"]
        SQLite["SQLite (Turns, Audit Log, FTS5 Index)"]
        Prompt["Dynamic PromptProvider"]
    end

    subgraph Desktop ["Desktop & UI Integration"]
        Niri["Niri 26.04 IPC ($NIRI_SOCKET + event-stream)"]
        Kitty["Kitty Remote (ls, get-text, send-text)"]
        Nvim["Neovim RPC (--listen)"]
        SysTools["Zero-VRAM Tools (wpctl, playerctl, metrics, songrec)"]
        DMS["Unix Socket (navi.sock) <-> DMS Widget & Confirm Popover"]
    end

    Resample --> OWW
    Resample --> VAD
    OWW --> FSM
    VAD --> FSM
    FSM -- "Idle->Listening preload" --> LLM
    FSM --> STT --> LLM
    Prompt --> LLM
    Vault <--> SQLite --> Prompt
    LLM --> Policy
    Policy --> Niri
    Policy --> Kitty
    Policy --> Nvim
    Policy --> SysTools
    Policy -- "Level 2 Confirm" --> DMS
    LLM -- "Sentence Stream" --> TTS --> Conv --> Speaker
    FSM <--> DMS
```

---

## 4. Subsystem Design

### 4.1. Audio Capture, Wake Word & VAD
- **Real-time safety:** The CPAL audio callback performs zero heap allocations and only pushes raw frames into the SPSC ring buffer. Resampling (`rubato`) and ONNX inference run in a dedicated consumer worker (event-driven, no 10 ms idle spin loop).
- **Wake word:** `openWakeWord` ONNX running on CPU in `Idle`, listening for the two-word phrase `"Oye Navi"`.
- **VAD:** `Silero VAD` ONNX running in `Listening` (and `Live` mode) for accurate speech end detection and natural barge-in.
- **Echo cancellation:** Uses PipeWire's native `libpipewire-module-echo-cancel.so` so barge-in works cleanly even over speakers.

### 4.2. Cognitive Engine, Predictive Pre-Warming & Live Mode
- **Predictive Pre-Warming:** On `Idle -> Listening`, the daemon fires an asynchronous `POST /api/chat` (`messages: []`, `keep_alive: "45s"`) to Ollama so `qwen3:4b` (~2.5 GB Q4) loads into VRAM while the user is still speaking.
- **Model Routing (Option B -> Option C):**
  - Default daily turns: local `qwen3:4b` (fast, fits comfortably in 4 GB VRAM with bounded `num_ctx`).
  - On-demand visual turns: local `qwen3-vl:2b` (~1.9 GB) using `niri msg action screenshot-window --id <ID> --path <tmp>`.
  - Extensible `LlmClient` supporting future Option C cloud multimodal endpoints via `config.toml` without architectural changes.
- **Live Conversation Mode (`single_turn` vs `live`):**
  - Entered/exited naturally via tool call `set_conversation_mode("live" | "standby")`, DMS button, or Niri keybind.
  - Loops `Speaking -> Listening` without repeating the wake word, keeps `keep_alive: "2m"` while active, streams LLM output sentence-by-sentence into Piper TTS, supports instant barge-in cancellation, and auto-exits after configurable silence (e.g. 30–45 s), sending `keep_alive: 0` to release VRAM and triggering session summary consolidation.
- **Protocol correctness:** Proper `tool_call_id` propagation, support for both string and JSON-object tool arguments, no duplicate user-turn insertion, and per-turn `CancellationToken` across STT/LLM/TTS/playback.

### 4.3. 3-Tier Policy Engine & Interactive Confirmations
Every registered tool declares an explicit security tier instead of relying on fragile substring matching:
- **Level 0 (Read-Only):** Immediate execution (window/workspace queries, Kitty `get-text`, system metrics, git status, vault reads).
- **Level 1 (Reversible Desktop State):** Immediate execution + subtle DMS status update (focus/move window, switch/rename workspace, toggle overview, volume/media controls, allowlisted app launch).
- **Level 2 (Destructive / Privileged / Arbitrary Shell):** Transitions FSM to `State::Confirming` with a `PendingConfirmation` (20 s TTL). Displays command, target, and risk in an interactive DMS popover (`[Approve]` / `[Reject]` / optional safe-pattern allowlist, never for `sudo`/`rm`/`ssh`/`shutdown`) while also accepting clear voice confirmation (`sí`/`dale` vs `no`/`cancelá`). Strictly fail-closed on ambiguity or timeout; every decision is audited in SQLite `tool_executions`.

### 4.4. Niri 26.04, Kitty & Neovim Integration
- **Niri IPC (`$NIRI_SOCKET`):** Resolves workspaces across 3 tiers: (1) explicit workspace `name` (`set-workspace-name` / `focus-workspace`), (2) monitor index `idx`, and (3) semantic window content (`app_id` + `title`). Maintains an optional event-stream mirror for instant resolution.
- **Kitty Remote Control:** Uses `allow_remote_control yes` + `listen_on unix:...`, resolving Kitty's internal window ID via `kitty @ --to ... ls` matched by PID/title before calling `send-text` or `get-text` (eliminating the v1 Niri-ID mismatch).
- **Neovim RPC:** Connects to `--listen` sockets to read the active buffer/cursor and perform targeted edits backed by Neovim's native undo tree.

### 4.5. Persistent Companion Memory & Obsidian Vault (`~/NaviVault`)
- **Vault Layout:**
  - `00_Identity/Personality.md` — compact living personality profile (~150–300 tokens), user-inspectable and editable.
  - `01_Memory/` — durable facts, preferences, projects, and recurring context.
  - `02_Daily/` — concise daily/session summaries written automatically after Live sessions.
  - `03_Notes/` — voice-dictated notes and reminders.
- **SQLite FTS5 Index:** Automatically indexes vault Markdown files for sub-millisecond full-text recall (`0 MB` VRAM, ~2 MB RAM), feeding a dynamic `PromptProvider` that composes `[base instructions + living personality + retrieved context]`.

---

## 5. Phased Implementation Roadmap

- **Phase 0 — Repo Migration & Nobara 44 Environment Setup**
  - Preserve Arch-era work on `legacy-arch-wip`, branch clean `v2`, rename codebase/assets to `navi`, and update architecture specification.
  - Install Nobara 44 dependencies (`alsa-lib-devel`, `cmake`, `playerctl`), Rust toolchain (`rustup`), `ollama` + `qwen3:4b`, `whisper.cpp`, `piper` + Spanish voice, and ONNX models (`openWakeWord`, `Silero VAD`).
  - Configure Kitty remote control socket and PipeWire `echo-cancel`; verify `cargo test` green.
- **Phase 1 — Real Voice Core, Predictive Pre-Warming & Live Mode**
  - Add `config.toml` loader; replace mock wake word and VAD with real ONNX inference outside the CPAL RT callback; make STT async; build native Ollama `/api/chat` client with pre-warming, `keep_alive` control, proper `tool_call_id`, sentence-streaming Piper TTS (`NoopVoiceConverter` default), per-turn cancellation, and Live mode with barge-in.
- **Phase 2 — Niri 26.04, Kitty/Neovim, PolicyEngine & DMS Popover**
  - Replace `MockToolRegistry` with `LiveToolRegistry`; connect real Niri IPC (3-tier workspace resolution), Kitty (`ls`/`get-text`/`send-text`), Neovim RPC, Nobara/media tools (`wpctl`, `playerctl`, system metrics); wire 3-tier `PolicyEngine` + `State::Confirming` + SQLite audit + interactive DMS confirmation popover.
- **Phase 3 — Obsidian `NaviVault`, SQLite FTS5 & Evolving Personality**
  - Initialize `~/NaviVault`, implement FTS5 Markdown indexer, dynamic `PromptProvider`, voice note tools, and end-of-session reflection/consolidation loop.
- **Phase 4 — Pluggable Extensions**
  - On-demand window vision (`screenshot-window` -> `qwen3-vl:2b`), `AT-SPI2` accessibility inspection for GTK/Dolphin, audio fingerprinting (`songrec`), Option C hybrid cloud escalation, and optional RVC voice conversion.
