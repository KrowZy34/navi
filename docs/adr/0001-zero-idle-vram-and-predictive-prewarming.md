# ADR-0001: Zero Idle VRAM with Predictive LLM Pre-Warming

## Status
Accepted

## Context
Navi runs continuously as a desktop voice companion on a laptop equipped with an Intel Core i7-12650H (16 threads), 16 GB RAM, and an NVIDIA RTX 3050 Mobile strictly limited to **4 GB VRAM**.

Running wake word detection, Whisper STT, an LLM, and RVC voice conversion simultaneously on GPU exceeds the 4 GB VRAM ceiling, triggers CUDA OOM or slow CPU fallback, drains battery, and interferes with GPU-bound desktop workloads (games, shaders, builds). At the same time, the user requires hands-free 24/7 wake word activation (`"Oye Navi"`) and low-latency voice interaction, including a continuous Live conversation mode.

## Decision
We separate the inference stack into an **always-on CPU layer** and an **on-demand GPU/CPU layer**:

1. **Always-on CPU layer (`0 MB` VRAM):** Only `openWakeWord` ONNX runs 24/7 in `Idle` (~15–25 MB RAM, ~1–3% of one CPU core). `Silero VAD` ONNX runs on CPU while `Listening`.
2. **CPU-only STT and TTS:** `whisper.cpp` (quantized `small-q5_1` on CPU threads) and `Piper` (Spanish ONNX voice, ~145 ms for 3.75 s audio) execute on demand without consuming VRAM. RVC voice conversion is deferred behind a `NoopVoiceConverter` hook.
3. **Predictive LLM pre-warming:** On the `Idle -> Listening` transition, the daemon fires an asynchronous `POST /api/chat` (`messages: []`, `keep_alive: "45s"`) to Ollama so the 3B–4B quantized instruct model (~2.5–2.8 GB VRAM) loads from OS page cache (~2.4 s) *while the user is speaking*.
4. **Aggressive VRAM eviction:** In single-turn mode, `keep_alive` unloads the model after short inactivity; exiting Live mode immediately sends `keep_alive: 0` to return VRAM usage to ~0 MB.
5. **Non-thinking instruct default + future cloud escalation:** Default voice turns target a direct non-thinking 3B–4B instruct model (empirical benchmarks showed Ollama's default thinking `qwen3:4b` tag adds multi-second silent reasoning overhead on simple greetings). Heavy visual turns route on demand to `qwen3-vl:2b`, and the `LlmClient` contract remains open for future OpenAI-compatible cloud fallback.

## Consequences

### Positive
- GPU VRAM remains at `0 MB` during idle (~99% of uptime), preserving thermals, battery, and GPU headroom for other applications.
- Predictive pre-warming hides ~2.4 s model reload latency behind human speech duration.
- Piper CPU TTS + sentence-by-sentence streaming enables responsive Live conversation without a Python/PyTorch RVC stack.

### Negative / Trade-offs
- The first invocation after system reboot (cold OS page cache) still incurs a slower initial disk load (~15–30 s) before OS caching makes reloads ~2.4 s.
- Keeping 24/7 wake word active keeps a PipeWire audio capture stream open continuously (~1–3% CPU) instead of true 0% push-to-talk idle.
- Local 3B–4B models are less accurate at complex multi-step tool calling and large code refactors than large cloud models.
- Deferring RVC temporarily trades away custom cloned voice timbre for speed and VRAM stability.

## Alternatives Considered
- **Keep LLM + Whisper + RVC resident in VRAM 24/7:** Rejected because combined footprint exceeds 4 GB VRAM and degrades laptop battery/GPU availability.
- **Push-to-talk only (no wake word):** Rejected because hands-free voice activation (`"Oye Navi"`) is a core requirement.
- **Cloud-only LLM from day one:** Deferred to Phase 4 hybrid escalation; starting offline-first validates zero-cost local execution while keeping the same client interface.
