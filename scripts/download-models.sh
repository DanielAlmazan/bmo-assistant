#!/usr/bin/env bash
# Download the models and external binaries BMO uses into models/ and tools/.
# Files already present are skipped; interrupted downloads resume.
#
# Usage:
#   scripts/download-models.sh                  # essentials: whisper piper
#   scripts/download-models.sh all              # everything below
#   scripts/download-models.sh llm vosk         # only some
#
# Items:
#   whisper        Whisper small (multilingual), models/ggml-small.bin          ~465 MB
#   piper          Piper TTS binary (tools/piper/) + Spanish voice es_MX-ald     ~85 MB
#   llm            Qwen2.5 3B Instruct Q4_K_M for the CPU engine                 ~2.1 GB
#   functiongemma  FunctionGemma 270M Q8_0 (optional tool router)                ~290 MB
#   vosk           Vosk small Spanish model (wake word)                          ~40 MB
#   catid          DINOv2-small (int8 ONNX) for telling the cats apart, plus its
#                  Python venv (scripts/venv_catid: onnxruntime, numpy, pillow) ~25 MB
#
# Not downloadable here (see README.md):
#   - Hailo HEF models (Hailo Developer Zone / Model Zoo, need an account).
#   - llama.cpp's llama-cli (build it into tools/llama-cli).

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root}"

HF=https://huggingface.co
PIPER_RELEASE=https://github.com/rhasspy/piper/releases/download/2023.11.14-2

fetch() {  # url, destination
    local url="$1" out="$2"
    if [[ -s "${out}" ]]; then
        echo "  = ${out}"
        return
    fi
    mkdir -p "$(dirname "${out}")"
    echo "  ↓ ${out}"
    curl -fL --retry 3 -C - -o "${out}.part" "${url}"
    mv "${out}.part" "${out}"
}

get_whisper() {
    fetch "${HF}/ggerganov/whisper.cpp/resolve/main/ggml-small.bin" models/ggml-small.bin
}

get_piper() {
    if [[ -x tools/piper/piper/piper ]]; then
        echo "  = tools/piper/piper/piper"
    else
        local arch
        case "$(uname -m)" in
            aarch64|arm64) arch=aarch64 ;;
            x86_64) arch=x86_64 ;;
            *) echo "no Piper build for $(uname -m)" >&2; return 1 ;;
        esac
        fetch "${PIPER_RELEASE}/piper_linux_${arch}.tar.gz" tools/piper/piper.tar.gz
        tar -xzf tools/piper/piper.tar.gz -C tools/piper
        rm tools/piper/piper.tar.gz
        echo "  ✓ tools/piper/piper/piper"
    fi
    # Pinned to v1.0.0: newer revisions of the voices need Piper >= 1.3
    # (multi-codepoint phonemes) and fail on the 1.2.0 binary above.
    local voice="${HF}/rhasspy/piper-voices/resolve/v1.0.0/es/es_MX/ald/medium/es_MX-ald-medium.onnx"
    fetch "${voice}" models/piper/es_MX-ald-medium.onnx
    fetch "${voice}.json" models/piper/es_MX-ald-medium.onnx.json
}

get_llm() {
    fetch "${HF}/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf" \
        models/qwen2.5-3b-q4km.gguf
}

get_functiongemma() {
    fetch "${HF}/unsloth/functiongemma-270m-it-GGUF/resolve/main/functiongemma-270m-it-Q8_0.gguf" \
        models/functiongemma/functiongemma-270m-it-q8_0.gguf
}

get_vosk() {
    local name=vosk-model-small-es-0.42
    if [[ -d "models/vosk/${name}" ]]; then
        echo "  = models/vosk/${name}"
        return
    fi
    command -v unzip >/dev/null || { echo "vosk: unzip is required" >&2; return 1; }
    fetch "https://alphacephei.com/vosk/models/${name}.zip" "models/vosk/${name}.zip"
    unzip -q "models/vosk/${name}.zip" -d models/vosk
    rm "models/vosk/${name}.zip"
    echo "  ✓ models/vosk/${name}"
}

get_catid() {
    fetch "${HF}/onnx-community/dinov2-small/resolve/main/onnx/model_quantized.onnx" \
        models/cat-id/dinov2-small-int8.onnx
    if [[ -x scripts/venv_catid/bin/python ]]; then
        echo "  = scripts/venv_catid"
    else
        python3 -m venv scripts/venv_catid
        scripts/venv_catid/bin/pip install -q --upgrade pip
        scripts/venv_catid/bin/pip install -q onnxruntime numpy pillow
        echo "  ✓ scripts/venv_catid"
    fi
}

items=("$@")
((${#items[@]})) || items=(whisper piper)
[[ "${items[*]}" == all ]] && items=(whisper piper llm functiongemma vosk catid)

for item in "${items[@]}"; do
    case "${item}" in
        whisper|piper|llm|functiongemma|vosk|catid) echo "${item}:"; "get_${item}" ;;
        -h|--help) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown item: ${item} (see --help)" >&2; exit 64 ;;
    esac
done
