# Architecture & System Specification: Kasane Teto Voice Assistant Daemon (KTV-Daemon)

## 1. Overview & Objectives

The goal of this project is to build an always-on, low-overhead system voice assistant daemon in **Rust** designed to run 24/7 on an Arch Linux system running the **Niri** Wayland compositor and the **DankMaterialShell (DMS)** desktop environment.

### Core Metrics & Requirements
* **Idle Resource Footprint:** < 30 MB Resident Memory (RSS), < 1% CPU utilization while idling.
* **Latency Profile:** End-to-end response time under 400 ms from end-of-speech to first audio output.
* **Zero Cloud Costs:** 100% local inference utilizing local SLMs (Qwen 2.5 3B), local ONNX models, and local TTS/RVC on an Nvidia GPU.
* **Security & Determinism:** Explicit confirmation barriers for destructive operations, sudo, and SSH; intelligent window disambiguation for Kitty terminals in Niri.

---

## 2. System Architecture

```mermaid
flowchart TD
    subgraph Hardware_IO ["Audio I/O (Rust / cpal / rodio)"]
        Mic["Microphone (PipeWire 48kHz)"] --> Resample["Resampler (rubato -> 16kHz mono f32)"]
        Resample --> AudioRing["Circular Audio Buffer"]
        Speaker["Audio Output (rodio)"]
    end

    subgraph State_Machine ["FSM & Daemon Orchestrator (Rust / Tokio)"]
        FSM{"Daemon State Machine\n(Idle | Listening | Thinking | Confirming | Speaking)"}
        AudioRing --> FSM
    end

    subgraph Audio_Intelligence ["Audio Ingestion (ONNX Runtime / ort)"]
        OWW["openWakeWord ('Oye Teto')"]
        VAD["Silero VAD (Speech Boundary Detection)"]
    end

    subgraph Cognitive_Layer ["Reasoning & Memory"]
        STT["Whisper.cpp / sherpa-onnx (Speech to Text)"]
        LLM["Qwen 2.5 3B-Instruct (Ollama / llama.cpp local HTTP API)"]
        MemDB[("SQLite Few-Shot Store + fastembed-rs")]
    end

    subgraph Synthesis_Pipeline ["Voice Synthesis (Middle-Ground Architecture)"]
        Piper["Piper TTS (Base Spanish Phonemes ~50ms)"]
        RVC["RVC Voice Conversion (Kasane Teto VCV ~100ms on CUDA)"]
        Piper --> RVC
        RVC --> Speaker
    end

    subgraph System_Integration ["Environment & Desktop (Niri & DMS)"]
        NiriIPC["Niri IPC (niri msg --json windows)"]
        KittyIPC["Kitty Remote Control (kitty @ send-text)"]
        Subprocess["Headless Subprocess Execution (tokio::process)"]
        DmsSocket["Unix Domain Socket (/run/user/1000/teto.sock)"]
        DmsWidget["DankMaterialShell QML Widget (DankBar)"]
    end

    FSM <--> OWW
    FSM <--> VAD
    FSM --> STT
    STT --> LLM
    LLM <--> MemDB
    LLM --> FSM
    FSM --> Piper
    FSM <--> NiriIPC
    FSM --> KittyIPC
    FSM --> Subprocess
    FSM <--> DmsSocket
    DmsSocket <--> DmsWidget
```

---

## 3. Subsystem Breakdown

### 3.1. Audio Ingestion & Activation
* **Audio Input:** Captured via `cpal` from the default PipeWire capture device.
* **Resampling:** Real-time conversion from native stream (typically 48kHz) to 16kHz mono float32 using `rubato`.
* **Wake Word Engine:** `openWakeWord` running on `ort` (ONNX Runtime). Scans sliding audio windows in `Idle` state. Trigger phrase: *"Oye Teto"*.
* **Voice Activity Detection:** `Silero VAD` activates immediately upon Wake Word trigger. Segments user audio buffer until 600–800 ms of continuous silence is detected.

### 3.2. Cognitive & Memory Layer
* **Transcription:** Audio buffer dispatched to local Whisper base/tiny via `whisper.cpp` server or local bindings.
* **LLM Engine:** `Qwen 2.5 3B-Instruct` served locally via Ollama (`http://127.0.0.1:11434`) or `llama.cpp`. Configured with standard Function Calling / Tool Use schema.
* **Dynamic Memory & Few-Shot Store:** 
  * Local SQLite database (`~/.local/share/teto-assistant/memory.db`).
  * Stores user interaction events, command successes, and corrections.
  * Local semantic retrieval using `fastembed-rs` (e.g. `bge-small-en/es`) to inject validated context into LLM system prompts without model fine-tuning.

### 3.3. Speech Synthesis (TTS + RVC)
* **Base Generation:** `Piper TTS` generates neutral Spanish speech audio from LLM response text in ~50 ms.
* **Timbre Conversion:** Audio is piped to an RVC (Retrieval-based Voice Conversion) model trained with the clean `重音テト連続音` (Kasane Teto VCV) dataset. Running on the Nvidia GPU via LibTorch / ONNX, converting pitch and formants to Kasane Teto's signature vocal color in ~100 ms.
* **Playback:** Handled smoothly by `rodio` with barge-in support (if user says *"Oye Teto"* while Teto is speaking, playback immediately pauses).

### 3.4. System Execution & Niri / Kitty Integration
* **Niri IPC Integration:**
  * Queries `niri msg --json windows` to inspect open windows, coordinates, workspace IDs, and focus state.
* **Terminal Disambiguation Hierarchy:**
  1. **Focused Window:** If an active Kitty window has focus (`is_focused: true`), default target candidate.
  2. **Window Title & Active Child Process:** Disambiguate by window title (e.g. current project path) and active foreground command via `/proc/<pid>/task/`.
  3. **Workspace ID:** Tie-breaker if multiple identical terminals exist (e.g. multiple `agy` sessions).
* **Execution Boundary:**
  * **Headless (Subprocess):** Read-only queries (system status, battery, weather) run silently; results summarized verbally.
  * **Interactive (Kitty Remote):** Commands targeting the terminal use `kitty @ send-text --match id:<window_id>`.
  * **Security Gate:** Actions involving `sudo`, destructive operations (`rm`, `kill`), `ssh`, or interactive user confirmation prompt the user for an explicit verbal *"Sí"* or *"No"* before dispatching.

### 3.5. Desktop Feedback (DankMaterialShell)
* **IPC Transport:** Unix Domain Socket located at `/run/user/<UID>/teto-assistant.sock`.
* **Protocol:** Lightweight JSON-RPC or newline-delimited JSON events:
  ```json
  {"state": "listening", "detail": "Waiting for speech..."}
  {"state": "thinking", "detail": "Querying Qwen 2.5..."}
  {"state": "confirming", "command": "sudo pacman -Syu", "target": "Kitty (WS 1)"}
  {"state": "speaking"}
  {"state": "idle"}
  ```
* **DMS Plugin:** Located at `~/.config/DankMaterialShell/plugins/tetoAssistant/`. Contains `plugin.json` and `TetoWidget.qml` displaying dynamic status icon and wave animation in DankBar.

---

## 4. Phased Implementation Roadmap

* [ ] **Phase 1: Audio Core & State Machine**
  * Initialize Cargo workspace with `cpal`, `rubato`, and `tokio`.
  * Implement streaming audio capture, 16kHz resampling, and lock-free ring buffer.
  * Implement FSM (`Idle`, `Listening`, `Thinking`, `Speaking`).
* [ ] **Phase 2: Wake Word & VAD Integration**
  * Integrate ONNX Runtime (`ort`) for `openWakeWord` ("Oye Teto") and `Silero VAD`.
  * Validate wake triggers and silence cutoff.
* [ ] **Phase 3: Cognitive & Tool Calling Layer**
  * Integrate local Whisper STT.
  * Build Ollama/Qwen 2.5 client with tool definitions.
  * Implement SQLite event sourcing and memory retrieval with `fastembed-rs`.
* [ ] **Phase 4: Niri IPC, Kitty Control & Security Gate**
  * Implement Niri window discovery and terminal disambiguation logic.
  * Implement security barrier for voice confirmation.
* [ ] **Phase 5: Voice Synthesis Pipeline (Piper + RVC)**
  * Set up Piper TTS Spanish generation.
  * Prepare RVC model from extracted Kasane Teto VCV samples.
  * Connect output stream to `rodio`.
* [ ] **Phase 6: DMS Widget & Systemd Service**
  * Implement Unix Domain Socket IPC server in Rust.
  * Build QML widget for DankMaterialShell.
  * Package as `systemd --user` unit.
