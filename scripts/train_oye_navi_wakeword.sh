#!/usr/bin/env bash
# Reproducible trainer and installer for Navi's custom "Oye Navi" openWakeWord ONNX classifier.
# Produces ~/.local/share/navi/models/wakeword/oye_navi.onnx matching Navi's [1, 16, 96] CPU pipeline.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TEMPLATE_YAML="${SCRIPT_DIR}/oye_navi_training.yaml"
WORKDIR="${NAVI_WAKEWORD_WORKDIR:-${XDG_CACHE_HOME:-${HOME}/.cache}/navi-wakeword-train}"
MODEL_DIR="${NAVI_MODEL_DIR:-${HOME}/.local/share/navi/models/wakeword}"
TARGET_ONNX="${MODEL_DIR}/oye_navi.onnx"

MODE="train"
INSTALL_SRC=""
STEPS_OVERRIDE=""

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
      INSTALL_SRC="$2"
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

validate_onnx_model() {
  local onnx_path="$1"
  if [[ ! -f "${onnx_path}" || ! -s "${onnx_path}" ]]; then
    echo "Error: ONNX model file is missing or empty: ${onnx_path}" >&2
    return 1
  fi
  if command -v python3 >/dev/null 2>&1; then
    python3 - "${onnx_path}" <<'PY'
import sys
path = sys.argv[1]
try:
    import onnxruntime as ort
except ImportError:
    print(f"Note: onnxruntime not installed in python3; skipped tensor shape inspection for {path}")
    sys.exit(0)

sess = ort.InferenceSession(path, providers=["CPUExecutionProvider"])
inp = sess.get_inputs()[0]
out = sess.get_outputs()[0]
print(f"Verified ONNX classifier: input={inp.name}{inp.shape} -> output={out.name}{out.shape}")
if len(inp.shape) != 3 or (inp.shape[1] not in (16, None)) or (inp.shape[2] not in (96, None)):
    print(
        f"Error: expected openWakeWord classifier input shape [batch, 16, 96], got {inp.shape}",
        file=sys.stderr,
    )
    sys.exit(1)
PY
  fi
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
    echo "Target ONNX:   ${TARGET_ONNX}"
    if [[ -n "${STEPS_OVERRIDE}" ]]; then
      echo "Steps:         ${STEPS_OVERRIDE}"
    fi
    echo "Pipeline stages:"
    echo "  1. Prepare Python venv + openWakeWord + piper-sample-generator in ${WORKDIR}"
    echo "  2. python openwakeword/train.py --training_config oye_navi_training.yaml --generate_clips"
    echo "  3. python openwakeword/train.py --training_config oye_navi_training.yaml --augment_clips"
    echo "  4. python openwakeword/train.py --training_config oye_navi_training.yaml --train_model"
    echo "  5. Validate [1, 16, 96] ONNX signature and install to ${TARGET_ONNX}"
    exit 0
    ;;
esac

mkdir -p "${WORKDIR}"
cd "${WORKDIR}"

if [[ ! -d "openWakeWord" ]]; then
  git clone --depth 1 https://github.com/dscripka/openWakeWord.git
fi
if [[ ! -d "piper-sample-generator" ]]; then
  git clone --depth 1 https://github.com/rhasspy/piper-sample-generator.git
fi

if [[ ! -d ".venv" ]]; then
  python3 -m venv .venv
fi
# shellcheck source=/dev/null
source .venv/bin/activate

pip install --upgrade pip
pip install -e ./openWakeWord onnx onnxruntime torch torchaudio pyyaml tqdm scipy mutagen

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
