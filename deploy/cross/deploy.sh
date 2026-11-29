#!/usr/bin/env bash
# Build BMO on the x86_64 build machine and install it here, in one command.
# Run it on the Pi, from the project folder (or anywhere: it finds it).
#
# Usage:
#   deploy/cross/deploy.sh                 # bmo-ai: build, install, restart, check
#   deploy/cross/deploy.sh face            # bmo-face-display and bmo-face.service
#   deploy/cross/deploy.sh wasm            # web/bmo-face.wasm (nothing to restart)
#   deploy/cross/deploy.sh --no-restart    # install without restarting
#
# Environment (put it in .env, never in the repo):
#   BMO_BUILD_HOST   ssh host of the build machine (required), e.g. an alias
#                    from ~/.ssh/config
#   BMO_BUILD_DIR    source folder there (default: bmo-ai-cross)
#   BMO_DEPLOY_WAIT  seconds the service must stay up after a restart (default 20)
#
# Steps: rsync the source (root-anchored excludes: no target/, data/,
# models/, .env, .git…), run deploy/cross/build.sh there, copy the binary
# back as <name>.new, keep the running one as <name>.prev-<date-time>, swap
# with `mv` (atomic), restart the unit and check it stays active. If it
# doesn't, the previous binary is put back and the unit restarted again.

set -euo pipefail

project="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${project}"
if [[ -z "${BMO_BUILD_HOST:-}" && -f .env ]]; then
    BMO_BUILD_HOST="$(sed -n 's/^BMO_BUILD_HOST=//p' .env | tail -n1 | tr -d '"'"'")"
    BMO_BUILD_DIR="${BMO_BUILD_DIR:-$(sed -n 's/^BMO_BUILD_DIR=//p' .env | tail -n1 | tr -d '"'"'")}"
fi
host="${BMO_BUILD_HOST:-}"
remote_dir="${BMO_BUILD_DIR:-bmo-ai-cross}"
wait_seconds="${BMO_DEPLOY_WAIT:-20}"
[[ -n "${host}" ]] || { echo "set BMO_BUILD_HOST (ssh host of the build machine) in .env" >&2; exit 64; }

what="bmo-ai"
restart=1
while (($#)); do
    case "$1" in
        bmo-ai|face|wasm) what="$1"; shift ;;
        --no-restart) restart=0; shift ;;
        -h|--help) sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1 (see --help)" >&2; exit 64 ;;
    esac
done
case "${what}" in
    bmo-ai) binary=bmo-ai; unit=bmo-ai.service ;;
    face) binary=bmo-face-display; unit=bmo-face.service ;;
    wasm) binary=""; unit="" ;;
esac

step() { printf '\n== %s\n' "$*"; }

step "sync source to ${host}:${remote_dir}"
ssh -o ConnectTimeout=10 "${host}" true || { echo "build machine ${host} unreachable (is it on?)" >&2; exit 1; }
rsync -az --delete \
    --exclude=/target --exclude=/data --exclude=/models --exclude='/tools/*/build' \
    --exclude=/tools/llama-cli --exclude=/tools/piper --exclude='/scripts/venv*' \
    --exclude=/.git --exclude=/.env --exclude=/secrets.env --exclude=/firmware \
    --exclude=/node_modules --exclude=/web-app/node_modules \
    ./ "${host}:${remote_dir}/"

step "build ${what}"
built="$(ssh "${host}" "cd ${remote_dir} && deploy/cross/build.sh ${what} 2>&1" | tee /dev/stderr | tail -n1)"

if [[ "${what}" == wasm ]]; then
    step "fetch web/bmo-face.wasm"
    scp -q "${host}:${remote_dir}/web/bmo-face.wasm" web/bmo-face.wasm
    echo "web/bmo-face.wasm updated (served as is, no restart needed)"
    exit 0
fi

remote_binary="${built#built }"
[[ "${remote_binary}" == /* ]] || { echo "build did not report a binary: ${built}" >&2; exit 1; }

step "install target/release/${binary}"
rel="target/release/${binary}"
mkdir -p target/release
scp -q "${host}:${remote_binary}" "${rel}.new"
chmod +x "${rel}.new"
previous=""
if [[ -f "${rel}" ]]; then
    previous="${rel}.prev-$(date +%Y%m%d-%H%M%S)"
    cp -p "${rel}" "${previous}"
fi
mv "${rel}.new" "${rel}"
echo "installed (previous kept as ${previous:-nothing})"
# Keep the five newest backups made by this script; older ones go.
ls -1t "${rel}".prev-20[0-9][0-9][01][0-9][0-3][0-9]-[0-9]* 2>/dev/null | tail -n +6 | xargs -r rm -f --

((restart)) || { echo "not restarted: systemctl --user restart ${unit}"; exit 0; }

step "restart ${unit}"
systemctl --user restart "${unit}"
for ((i = 0; i < wait_seconds; i++)); do
    sleep 1
    systemctl --user is-active --quiet "${unit}" || break
done
if systemctl --user is-active --quiet "${unit}"; then
    echo "${unit} is up after ${wait_seconds} s"
    exit 0
fi

echo "${unit} did not stay up; last log lines:" >&2
journalctl --user -u "${unit}" -n 20 --no-pager >&2 || true
if [[ -n "${previous}" ]]; then
    cp -p "${previous}" "${rel}.new" && mv "${rel}.new" "${rel}"
    systemctl --user restart "${unit}"
    echo "rolled back to ${previous}" >&2
fi
exit 1
