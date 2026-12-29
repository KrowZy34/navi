# Change Records

Every milestone and pull request in **Navi** is documented in its own Markdown record detailing intent, modified files, verification commands, and architectural trade-offs.

| ID | Change | Issue / PR | Status | Date |
| :--- | :--- | :--- | :--- | :--- |
| [0000](0000-phase-0-navi-v2-baseline.md) | Phase 0: Rename to Navi, v2 Architecture, ADRs, and CI Baseline | Phase 0 (`c9cc950`) | Merged | 2026-12-09 |
| [0001](0001-config-toml-loader.md) | Typed `config.toml` Loader and Runtime Wiring | `#1` / PR `#12` (`980e761`) | Merged | 2026-12-09 |
| [0002](0002-real-onnx-detectors-and-rt-audio.md) | Allocation-Free CPAL Capture and Real ONNX Silero VAD v5 / openWakeWord | `#2` / PR `#13` (`ce4ec80`) | Merged | 2026-12-09 |
| [0003](0003-voice-pipeline-and-live-mode.md) | Async Whisper STT, Ollama Pre-Warming, Sentence-Streaming Piper, and Live Mode | `#3` / PR `#14` (`f1b89b7`) | Merged | 2026-12-09 |
| [0004](0004-silence-ort-startup-logs.md) | Silence Verbose ONNX Runtime Startup Logs by Default | Live smoke test polish | Merged | 2026-12-09 |
| [0005](0005-readme-minimal-status.md) | Replace Duplicated README Phase Checklist with Single-Line Status Pointer | Docs hygiene | Merged | 2026-12-10 |
| [0006](0006-live-tool-registry-niri-kitty.md) | LiveToolRegistry, Niri 26.04 IPC Workspaces, PID-Matched Kitty Remote, and Phase 1 Fixes | `#4` / PR `#15` (`386c9c3`) | Merged | 2026-12-22 |
| [0007](0007-policy-engine-confirming-dms.md) | Fail-Closed 3-Tier PolicyEngine, State::Confirming Gate, SQLite Audit, and DMS Popover | `#5` / PR `#16` (`579f2ad`) | Merged | 2026-12-28 |
| [0008](0008-neovim-rpc-buffer-and-undoable-edits.md) | Native Neovim MsgPack-RPC Client, Buffer Inspection, and Undoable Scoped Edits | `#6` / PR `#17` (`a19c045`) | Merged | 2026-12-28 |
| [0009](0009-navivault-obsidian-and-sqlite-fts5.md) | Obsidian NaviVault Bootstrap, Incremental SQLite FTS5 Indexer, and Memory Tools | `#7` / PR `#18` (`7e8de2b`) | Merged | 2026-12-28 |
| [0010](0010-dynamic-prompt-provider-and-consolidation.md) | Dynamic PromptProvider, Token Budget Enforcement, and Session Consolidation | `#8` / PR `#19` (`b1bb1b3`) | Merged | 2026-12-28 |
| [0011](0011-on-demand-window-vision.md) | On-Demand Niri Window Vision (`qwen3-vl:2b`) and Local Video Keyframe Analysis | `#9` / PR `#20` (`963909c`) | Merged | 2026-12-28 |
| [0012](0012-atspi2-ui-tree-inspection.md) | Zero-VRAM AT-SPI2 UI Tree Inspection for GTK and Qt/Dolphin Apps | `#10` / PR `#21` (`dd65db0`) | Merged | 2026-12-28 |
| [0013](0013-audio-fingerprint-wakeword-cloud-rvc.md) | Audio Fingerprinting, Custom Oye Navi Training, Hybrid Cloud Escalation, and Hardened RVC | `#11` | In Review | 2026-12-29 |
