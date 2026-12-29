# Training Navi's Custom `"Oye Navi"` Wake Word (`oye_navi.onnx`)

Navi's always-on `Idle` detector runs a CPU-only 3-stage **openWakeWord** ONNX pipeline (`0 MB` GPU VRAM, ~1–3% of one CPU core):

1. `melspectrogram.onnx` — computes 32-bin mel spectrograms from 16 kHz PCM frames.
2. `embedding_model.onnx` — produces 96-dim speech embeddings every 80 ms (`[1, 76, 32, 1] -> [1, 1, 1, 96]`).
3. `oye_navi.onnx` — lightweight classifier consuming 16 embeddings (`[1, 16, 96] -> [1, 1]` probability).

## Quick Option A — Train on Google Colab (Recommended on 4 GB VRAM Laptops)

Local training requires ~10 GB of negative background datasets (`ACAV100M`, `AudioSet`, `FMA`, `MIT RIRs`). Running the official openWakeWord Colab notebook on a hosted T4 GPU avoids downloading those datasets to your laptop:

1. Open the official `dscripka/openWakeWord` automatic training notebook in Google Colab.
2. Copy the target/negative phrase settings from [`scripts/oye_navi_training.yaml`](../scripts/oye_navi_training.yaml):
   - `model_name`: `oye_navi`
   - `target_phrase`: `["oye navi", "oye nabi"]` (natural two-word phrasing keeps generated clips under 2 s so openWakeWord exports `[1, 16, 96]`)
   - `custom_negative_phrases`: `["oye davi", "oye mami", "oye papi", "oye nene", "oye javi", "navi", "nave", "nadie", "hola navi", "oiga"]`
   - `augmentation_batch_size`: `16`, `model_type`: `dnn`, `layer_size`: `32`, `target_false_positives_per_hour`: `0.2`
3. Download the exported `oye_navi.onnx` file and install + validate it (requires `python3` with `onnxruntime` and `numpy` to verify `[1, 16, 96]` float32 inference before overwriting):
   ```bash
   ./scripts/train_oye_navi_wakeword.sh --install-only ~/Downloads/oye_navi.onnx
   ```

## Option B — Reproducible Local Training

1. Check local prerequisites and base openWakeWord feature extractors:
   ```bash
   ./scripts/train_oye_navi_wakeword.sh --check
   ```
2. Preview the resolved workspace and pipeline commands:
   ```bash
   ./scripts/train_oye_navi_wakeword.sh --dry-run
   ```
3. Place the openWakeWord pre-computed feature files and augmentation directories inside `${NAVI_WAKEWORD_WORKDIR:-~/.cache/navi-wakeword-train}`:
   - `openwakeword_features_ACAV100M_2000_hrs_16bit.npy`
   - `openwakeword_features_validation.npy`
   - `mit_rirs/`, `audioset_16k/`, `fma_small/`
4. Execute synthetic clip generation, augmentation, training, shape validation, and installation:
   ```bash
   ./scripts/train_oye_navi_wakeword.sh --steps 30000
   ```

## Wiring and Verification

`config.example.toml` defaults to `~/.local/share/navi/models/wakeword/oye_navi.onnx`:

```toml
[wakeword]
enabled = true
phrase = "Oye Navi"
threshold = 0.60
melspectrogram_model = "~/.local/share/navi/models/wakeword/melspectrogram.onnx"
embedding_model = "~/.local/share/navi/models/wakeword/embedding_model.onnx"
classifier_model = "~/.local/share/navi/models/wakeword/oye_navi.onnx"
```

After installing `oye_navi.onnx`, validate it directly through Navi's Rust ONNX detector:

```bash
cargo test --locked --test onnx_detector_test -- --nocapture
```

> **Note:** Until you train `oye_navi.onnx`, you can temporarily point `wakeword.classifier_model` in `~/.config/navi/config.toml` to a pretrained openWakeWord classifier such as `hey_mycroft_v0.1.onnx` or wake Navi via IPC (`trigger_wake`).
