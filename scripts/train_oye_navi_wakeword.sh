#!/usr/bin/env bash
# Reproducible trainer and installer for Navi's custom "Oye Navi" openWakeWord ONNX classifier.
# Produces ~/.local/share/navi/models/wakeword/oye_navi.onnx matching Navi's [1, 16, 96] CPU pipeline.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TEMPLATE_YAML="${SCRIPT_DIR}/oye_navi_training.yaml"
RAW_WORKDIR="${NAVI_WAKEWORD_WORKDIR:-${XDG_CACHE_HOME:-${HOME}/.cache}/navi-wakeword-train}"
MODEL_DIR="${NAVI_MODEL_DIR:-${HOME}/.local/share/navi/models/wakeword}"
TARGET_ONNX="${MODEL_DIR}/oye_navi.onnx"

# Pinned official openWakeWord generator revision exposing generate_samples.py and matching v2.0.0 checkpoint
PIPER_GEN_REPO="https://github.com/rhasspy/piper-sample-generator.git"
PIPER_GEN_COMMIT="213d4d5"
PIPER_GEN_CHECKPOINT_URL="https://github.com/rhasspy/piper-sample-generator/releases/download/v2.0.0/en_US-libritts_r-medium.pt"

MODE="train"
INSTALL_SRC=""
STEPS_OVERRIDE=""

resolve_abs_path() {
  local p="$1"
  if [[ "${p}" == /* ]]; then
    printf '%s\n' "${p}"
  else
    printf '%s/%s\n' "$(pwd)" "${p#./}"
  fi
}

WORKDIR="$(resolve_abs_path "${RAW_WORKDIR}")"
MODEL_DIR="$(resolve_abs_path "${MODEL_DIR}")"
TARGET_ONNX="${MODEL_DIR}/oye_navi.onnx"

usage() {
  cat <<'EOF'
Usage:
  train_oye_navi_wakeword.sh [OPTIONS]

Options:
  --check                  Verify local prerequisites and installed openWakeWord base models.
  --dry-run                Print the resolved training workspace, config, and commands without running.
  --steps <N>              Override training step count in oye_navi_training.yaml (default: 30000).
  --install-only <FILE>    Validate and install an existing oye_navi.onnx (e.g. trained on Colab).
  -h, --help               Show this help text.

Environment overrides:
  NAVI_WAKEWORD_WORKDIR    Training workspace directory (default: ~/.cache/navi-wakeword-train)
  NAVI_MODEL_DIR           Destination model directory (default: ~/.local/share/navi/models/wakeword)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check)
      MODE="check"
      shift
      ;;
    --dry-run)
      MODE="dry-run"
      shift
      ;;
    --steps)
      if [[ $# -lt 2 || ! "$2" =~ ^[0-9]+$ || "$2" -le 0 ]]; then
        echo "Error: --steps requires a positive integer" >&2
        exit 2
      fi
      STEPS_OVERRIDE="$2"
      shift 2
      ;;
    --install-only)
      if [[ $# -lt 2 ]]; then
        echo "Error: --install-only requires a path to an .onnx file" >&2
        exit 2
      fi
      MODE="install-only"
      INSTALL_SRC="$(resolve_abs_path "$2")"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown argument '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

pick_python() {
  if [[ -x "${WORKDIR}/.venv/bin/python" ]]; then
    printf '%s\n' "${WORKDIR}/.venv/bin/python"
  elif command -v python3 >/dev/null 2>&1; then
    command -v python3
  else
    return 1
  fi
}

# Fail closed: require real ONNX signature + float32 [1, 16, 96] inference validation before installing.
validate_onnx_model() {
  local onnx_path="$1"
  if [[ ! -f "${onnx_path}" || ! -s "${onnx_path}" ]]; then
    echo "Error: ONNX model file is missing or empty: ${onnx_path}" >&2
    return 1
  fi

  local py_bin
  if ! py_bin="$(pick_python)"; then
    echo "Error: python3 with onnxruntime and numpy is required to validate ${onnx_path} (fail-closed)" >&2
    return 1
  fi

  "${py_bin}" - "${onnx_path}" <<'PY'
import math
import sys

path = sys.argv[1]
try:
    import numpy as np
    import onnxruntime as ort
except ImportError as exc:
    print(
        f"Error: cannot validate {path} without onnxruntime and numpy ({exc}). Refusing to install unverified model.",
        file=sys.stderr,
    )
    sys.exit(1)

sess = ort.InferenceSession(path, providers=["CPUExecutionProvider"])
inp = sess.get_inputs()[0]
out = sess.get_outputs()[0]
print(f"Inspecting ONNX classifier: input={inp.name}{inp.shape} ({inp.type}) -> output={out.name}{out.shape}")

if inp.type != "tensor(float)":
    print(f"Error: expected float32 input tensor(float), got {inp.type}", file=sys.stderr)
    sys.exit(1)

def dim_ok(val, expected):
    return val == expected or val is None or isinstance(val, str)

if len(inp.shape) != 3 or not (
    dim_ok(inp.shape[0], 1) and dim_ok(inp.shape[1], 16) and dim_ok(inp.shape[2], 96)
):
    print(
        f"Error: expected openWakeWord classifier input shape [1|dynamic, 16, 96], got {inp.shape}",
        file=sys.stderr,
    )
    sys.exit(1)

dummy = np.zeros((1, 16, 96), dtype=np.float32)
outputs = sess.run(None, {inp.name: dummy})
if not outputs or outputs[0].size < 1:
    print("Error: ONNX classifier returned empty output for [1, 16, 96] float32 input", file=sys.stderr)
    sys.exit(1)

score = float(np.asarray(outputs[0]).reshape(-1)[0])
if not math.isfinite(score):
    print(f"Error: ONNX classifier returned non-finite score: {score}", file=sys.stderr)
    sys.exit(1)

print(f"Verified ONNX classifier [1, 16, 96] float32 inference (zero-input score={score:.6f})")
PY
}

install_model() {
  local src="$1"
  validate_onnx_model "${src}"
  mkdir -p "${MODEL_DIR}"
  cp -f "${src}" "${TARGET_ONNX}"
  echo "Installed custom wake word classifier to: ${TARGET_ONNX}"
  echo "Verify with: cargo test --locked --test onnx_detector_test -- --nocapture"
}

check_prereqs() {
  echo "Checking Navi wake word training prerequisites..."
  for cmd in python3 git curl; do
    if command -v "${cmd}" >/dev/null 2>&1; then
      echo "  [ok] ${cmd}: $(command -v "${cmd}")"
    else
      echo "  [missing] ${cmd}" >&2
    fi
  done
  for base in melspectrogram.onnx embedding_model.onnx; do
    if [[ -f "${MODEL_DIR}/${base}" ]]; then
      echo "  [ok] ${MODEL_DIR}/${base}"
    else
      echo "  [missing] ${MODEL_DIR}/${base}" >&2
    fi
  done
  if [[ -f "${TARGET_ONNX}" ]]; then
    echo "  [ok] custom classifier present: ${TARGET_ONNX}"
    validate_onnx_model "${TARGET_ONNX}"
  else
    echo "  [pending] custom classifier not installed yet: ${TARGET_ONNX}"
  fi
}

render_config() {
  local dest="$1"
  cp -f "${TEMPLATE_YAML}" "${dest}"
  if [[ -n "${STEPS_OVERRIDE}" ]]; then
    sed -i "s/^steps: .*/steps: ${STEPS_OVERRIDE}/" "${dest}"
  fi
}

if [[ ! -f "${TEMPLATE_YAML}" ]]; then
  echo "Error: missing training template ${TEMPLATE_YAML}" >&2
  exit 1
fi

case "${MODE}" in
  check)
    check_prereqs
    exit 0
    ;;
  install-only)
    install_model "${INSTALL_SRC}"
    exit 0
    ;;
  dry-run)
    echo "Workspace:     ${WORKDIR}"
    echo "Config:        ${TEMPLATE_YAML}"
    echo "Generator:     ${PIPER_GEN_REPO}@${PIPER_GEN_COMMIT}"
    echo "Target ONNX:   ${TARGET_ONNX}"
    if [[ -n "${STEPS_OVERRIDE}" ]]; then
      echo "Steps:         ${STEPS_OVERRIDE}"
    fi
    echo "Pipeline stages:"
    echo "  1. Prepare Python venv, dscripka/openWakeWord, rhasspy/piper-sample-generator@${PIPER_GEN_COMMIT}, and training deps"
    echo "  2. Provision piper-sample-generator checkpoint and openWakeWord feature extractor assets"
    echo "  3. python openWakeWord/openwakeword/train.py --training_config ${WORKDIR}/oye_navi_training.yaml --generate_clips"
    echo "  4. python openWakeWord/openwakeword/train.py --training_config ${WORKDIR}/oye_navi_training.yaml --augment_clips"
    echo "  5. python openWakeWord/openwakeword/train.py --training_config ${WORKDIR}/oye_navi_training.yaml --train_model"
    echo "  6. Fail-closed [1, 16, 96] float32 ONNX inference validation and install to ${TARGET_ONNX}"
    exit 0
    ;;
esac

mkdir -p "${WORKDIR}"
WORKDIR="$(cd "${WORKDIR}" && pwd)"
cd "${WORKDIR}"

if [[ ! -d "openWakeWord" ]]; then
  git clone --depth 1 https://github.com/dscripka/openWakeWord.git
fi
if [[ ! -d "piper-sample-generator" ]]; then
  git clone "${PIPER_GEN_REPO}" piper-sample-generator
fi
if ! git -C piper-sample-generator cat-file -e "${PIPER_GEN_COMMIT}^{commit}" 2>/dev/null; then
  git -C piper-sample-generator remote set-url origin "${PIPER_GEN_REPO}"
  git -C piper-sample-generator fetch --unshallow origin 2>/dev/null || git -C piper-sample-generator fetch origin
fi
git -C piper-sample-generator checkout -q "${PIPER_GEN_COMMIT}"
if [[ ! -f "piper-sample-generator/generate_samples.py" ]]; then
  echo "Error: piper-sample-generator/generate_samples.py missing at ${PIPER_GEN_COMMIT} (${PIPER_GEN_REPO})" >&2
  exit 1
fi

if [[ ! -d ".venv" ]]; then
  python3 -m venv .venv
fi
# shellcheck source=/dev/null
source .venv/bin/activate

pip install --upgrade pip
pip install \
  torch torchaudio torchinfo torchmetrics speechbrain scikit-learn \
  audiomentations torch-audiomentations acoustics pronouncing datasets \
  mutagen pyyaml tqdm scipy numpy onnx onnxruntime piper-phonemize webrtcvad
pip install --no-deps -e ./openWakeWord

# Provision piper-sample-generator TTS checkpoint atomically (matches 213d4d5 models/en_US-libritts_r-medium.pt)
mkdir -p "${WORKDIR}/piper-sample-generator/models"
PIPER_CKPT="${WORKDIR}/piper-sample-generator/models/en_US-libritts_r-medium.pt"
if [[ ! -s "${PIPER_CKPT}" ]]; then
  echo "Downloading piper-sample-generator checkpoint to ${PIPER_CKPT}..."
  PIPER_CKPT_TMP="${PIPER_CKPT}.part.$$"
  rm -f "${PIPER_CKPT_TMP}"
  if curl -fL "${PIPER_GEN_CHECKPOINT_URL}" -o "${PIPER_CKPT_TMP}" && [[ -s "${PIPER_CKPT_TMP}" ]]; then
    mv -f "${PIPER_CKPT_TMP}" "${PIPER_CKPT}"
  else
    rm -f "${PIPER_CKPT_TMP}"
    echo "Error: failed to download piper-sample-generator checkpoint from ${PIPER_GEN_CHECKPOINT_URL}" >&2
    exit 1
  fi
fi

# Provision openWakeWord feature extractors into the package resources/models directory
OWW_RESOURCES="${WORKDIR}/openWakeWord/openwakeword/resources/models"
mkdir -p "${OWW_RESOURCES}"
for base in melspectrogram.onnx embedding_model.onnx; do
  if [[ ! -s "${OWW_RESOURCES}/${base}" && -s "${MODEL_DIR}/${base}" ]]; then
    cp -f "${MODEL_DIR}/${base}" "${OWW_RESOURCES}/${base}"
  fi
done
if [[ ! -s "${OWW_RESOURCES}/melspectrogram.onnx" || ! -s "${OWW_RESOURCES}/embedding_model.onnx" ]]; then
  python -c "import openwakeword.utils; openwakeword.utils.download_models()"
fi

render_config "${WORKDIR}/oye_navi_training.yaml"

for required_data in \
  "${WORKDIR}/openwakeword_features_ACAV100M_2000_hrs_16bit.npy" \
  "${WORKDIR}/openwakeword_features_validation.npy" \
  "${WORKDIR}/mit_rirs" \
  "${WORKDIR}/audioset_16k" \
  "${WORKDIR}/fma_small"; do
  if [[ ! -e "${required_data}" ]]; then
    echo "Missing training dataset asset: ${required_data}" >&2
    echo "See docs/wakeword_training.md for dataset download links or use Google Colab + --install-only." >&2
    exit 1
  fi
done

python openWakeWord/openwakeword/train.py --training_config "${WORKDIR}/oye_navi_training.yaml" --generate_clips
python openWakeWord/openwakeword/train.py --training_config "${WORKDIR}/oye_navi_training.yaml" --augment_clips
python openWakeWord/openwakeword/train.py --training_config "${WORKDIR}/oye_navi_training.yaml" --train_model

PRODUCED_ONNX="${WORKDIR}/output/oye_navi.onnx"
install_model "${PRODUCED_ONNX}"
