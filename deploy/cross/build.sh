#!/usr/bin/env bash
# Cross-build BMO for the Raspberry Pi 5 (aarch64) on an x86_64 Linux machine
# with Podman (or Docker). Release builds on the Pi itself are too slow.
#
# Usage (from a checkout of the repo on the build machine):
#   deploy/cross/build.sh                # bmo-ai with llama,hailo-vision,hailo-llm
#   deploy/cross/build.sh face           # bmo-face-display
#   deploy/cross/build.sh wasm           # web/bmo-face.wasm (copied into web/)
#   deploy/cross/build.sh -- --example stt_bench --features whisper   # any cargo args
#   deploy/cross/build.sh --deploy pi@raspberrypi:~/bmo-assistant    # + install it on the Pi
#
# Environment:
#   BMO_FEATURES   features for the bmo-ai build (default: llama,hailo-vision,hailo-llm)
#   BMO_CROSS_CACHE  cargo target + registry cache (default: ~/.cache/bmo-cross)
#   BMO_RUST_IMAGE   container image (default: docker.io/library/rust:1.96-slim-bookworm)
#
# --deploy copies the binary next to the running one as <name>.new, keeps the
# old one as <name>.prev-<date> and swaps it in with `mv` (atomic). It does not
# restart anything: run `systemctl --user restart bmo-ai` (or bmo-face) there.

set -euo pipefail

src="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cache="${BMO_CROSS_CACHE:-$HOME/.cache/bmo-cross}"
image="${BMO_RUST_IMAGE:-docker.io/library/rust:1.96-slim-bookworm}"
features="${BMO_FEATURES:-llama,hailo-vision,hailo-llm}"
engine="$(command -v podman || command -v docker || true)"
[[ -n "${engine}" ]] || { echo "podman or docker is required" >&2; exit 1; }

what="bmo-ai"
deploy=""
cargo_args=()
while (($#)); do
    case "$1" in
        bmo-ai|face|wasm) what="$1"; shift ;;
        --deploy) deploy="${2:?--deploy needs user@host:dir}"; shift 2 ;;
        --) shift; what="custom"; cargo_args=("$@"); break ;;
        -h|--help) sed -n '2,21p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1 (see --help)" >&2; exit 64 ;;
    esac
done

target=aarch64-unknown-linux-gnu
case "${what}" in
    bmo-ai) cargo_args=(--features "${features}"); binary=bmo-ai ;;
    face) cargo_args=(-p bmo-face-display); binary=bmo-face-display ;;
    wasm) cargo_args=(-p bmo-face-wasm); target=wasm32-unknown-unknown; binary="" ;;
    custom) binary="" ;;
esac

mkdir -p "${cache}/target" "${cache}/registry"
"${engine}" run --rm \
    -e BMO_TARGET="${target}" \
    -v "${src}:/src:Z" \
    -v "${cache}/target:/src/target:Z" \
    -v "${cache}/registry:/usr/local/cargo/registry:Z" \
    "${image}" bash /src/deploy/cross/container-build.sh "${cargo_args[@]}"

out="${cache}/target/${target}/release"
if [[ "${what}" == wasm ]]; then
    cp "${out}/bmo_face_wasm.wasm" "${src}/web/bmo-face.wasm"
    echo "web/bmo-face.wasm updated"
    exit 0
fi
[[ -n "${binary}" ]] || { echo "built in ${out}"; exit 0; }
echo "built ${out}/${binary}"

if [[ -n "${deploy}" ]]; then
    host="${deploy%%:*}"
    dir="${deploy#*:}"
    [[ "${host}" != "${deploy}" && -n "${dir}" ]] || { echo "--deploy wants user@host:dir" >&2; exit 64; }
    rel="target/release/${binary}"
    scp "${out}/${binary}" "${host}:${dir}/${rel}.new"
    ssh "${host}" "cd ${dir} && { [ ! -f ${rel} ] || cp -p ${rel} ${rel}.prev-\$(date +%F); } && chmod +x ${rel}.new && mv ${rel}.new ${rel}"
    echo "installed on ${host}:${dir}/${rel} (restart the service to use it)"
fi
