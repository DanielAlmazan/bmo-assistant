#!/usr/bin/env bash
# Install BMO's systemd user units from the templates in deploy/systemd/.
#
# The templates carry @BMO_DIR@ (this project folder), for Zigbee2MQTT
# @Z2M_DIR@ / @PNPM@ / @TOOL_PATH@, and for Matter @CONTAINER@. They are rendered into
# ~/.config/systemd/user/; an existing unit that would change is kept as
# <unit>.bak-<date>. Nothing is enabled or restarted unless --enable is given.
#
# Usage:
#   scripts/install-units.sh                         # bmo-ai + bmo-tts
#   scripts/install-units.sh --with camera,camera-yi,face,hdmi-sink,https,matter,zigbee
#   scripts/install-units.sh --dry-run               # only report what would change
#   scripts/install-units.sh --dest DIR              # render into another folder
#   scripts/install-units.sh --with face --enable    # also daemon-reload + enable --now
#
# Optional parts:
#   camera     bmo-camera.service + the bmo-ai drop-in that reads its UDP relay
#   camera-yi  bmo-camera-yi.service, a second RTSP camera (set BMO_RTSP_* and
#              BMO_CAMERA2_ENABLED=1 in .env)
#   face       bmo-face.service (full-screen face on a Wayland display) + desktop launcher
#   hdmi-sink  hdmi-audio-sink.service (Raspberry Pi HDMI as PipeWire sink `hdmi_stereo`)
#   https      bmo-https.service, Caddy serving the home network over HTTPS with a
#              login (prefer scripts/setup-https.sh, which also fetches Caddy)
#   matter     bmo-matter.service, the Matter controller (python-matter-server) in
#              a podman or docker container
#   zigbee     bmo-zigbee2mqtt.service (needs Zigbee2MQTT installed, see Z2M_DIR)
#
# Environment: Z2M_DIR (default ~/zigbee2mqtt).

set -euo pipefail

bmo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
src="${bmo_dir}/deploy/systemd"
dest="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
apps_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
with=""
dry_run=0
enable=0

while (($#)); do
    case "$1" in
        --with) with="${2:?--with needs a list}"; shift 2 ;;
        --with=*) with="${1#--with=}"; shift ;;
        --dest) dest="${2:?--dest needs a folder}"; apps_dir="${dest}/applications"; shift 2 ;;
        --dry-run) dry_run=1; shift ;;
        --enable) enable=1; shift ;;
        -h|--help) sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1 (see --help)" >&2; exit 64 ;;
    esac
done

has() { [[ ",${with}," == *",$1,"* ]]; }
for part in ${with//,/ }; do
    case "${part}" in camera|camera-yi|face|hdmi-sink|https|matter|zigbee) ;; *) echo "unknown part: ${part}" >&2; exit 64 ;; esac
done

units=(bmo-ai.service bmo-tts.service)
has camera && units+=(bmo-camera.service bmo-ai.service.d/camera-source.conf)
has camera-yi && units+=(bmo-camera-yi.service)
has face && units+=(bmo-face.service)
has hdmi-sink && units+=(hdmi-audio-sink.service)
has https && units+=(bmo-https.service)
has matter && units+=(bmo-matter.service)
has zigbee && units+=(bmo-zigbee2mqtt.service)

z2m_dir="${Z2M_DIR:-$HOME/zigbee2mqtt}"
pnpm_bin=""
tool_path=""
if has zigbee; then
    pnpm_bin="$(command -v pnpm || true)"
    node_bin="$(command -v node || true)"
    if [[ -z "${pnpm_bin}" || -z "${node_bin}" ]]; then
        echo "zigbee: pnpm and node must be on PATH (found pnpm='${pnpm_bin}', node='${node_bin}')" >&2
        exit 1
    fi
    [[ -d "${z2m_dir}" ]] || echo "warning: ${z2m_dir} does not exist yet (set Z2M_DIR)" >&2
    tool_path="$(dirname "${pnpm_bin}"):$(dirname "${node_bin}")"
fi

container_bin=""
if has matter; then
    container_bin="$(command -v podman || command -v docker || true)"
    if [[ -z "${container_bin}" ]]; then
        echo "matter: podman or docker must be installed" >&2
        exit 1
    fi
fi

render() {
    sed -e "s#@BMO_DIR@#${bmo_dir}#g" \
        -e "s#@Z2M_DIR@#${z2m_dir}#g" \
        -e "s#@PNPM@#${pnpm_bin}#g" \
        -e "s#@TOOL_PATH@#${tool_path}#g" \
        -e "s#@CONTAINER@#${container_bin}#g" "$1"
}

stamp="$(date +%F-%H%M%S)"
install_one() {  # template, target
    local tmp
    tmp="$(mktemp)"
    render "$1" > "${tmp}"
    if grep -q '@[A-Z_]*@' "${tmp}"; then
        echo "unfilled placeholder in $1" >&2; rm -f "${tmp}"; exit 1
    fi
    if [[ -f "$2" ]] && cmp -s "${tmp}" "$2"; then
        echo "  = $2"
    elif ((dry_run)); then
        if [[ -f "$2" ]]; then echo "  ~ $2 (would change)"; else echo "  + $2 (would be created)"; fi
    else
        mkdir -p "$(dirname "$2")"
        if [[ -f "$2" ]]; then
            cp -p "$2" "$2.bak-${stamp}"
            echo "  ~ $2 (previous kept as $(basename "$2").bak-${stamp})"
        else
            echo "  + $2"
        fi
        cp "${tmp}" "$2"
    fi
    rm -f "${tmp}"
}

echo "Project: ${bmo_dir}"
echo "Units:   ${dest}"
for unit in "${units[@]}"; do
    install_one "${src}/${unit}" "${dest}/${unit}"
done
if has face; then
    install_one "${bmo_dir}/deploy/desktop/bmo-face.desktop" "${apps_dir}/bmo-face.desktop"
fi
((dry_run)) || mkdir -p "${bmo_dir}/data/logs"

[[ -f "${bmo_dir}/.env" ]] || echo "warning: ${bmo_dir}/.env is missing; copy .env.example and fill it in" >&2

top_units=()
for unit in "${units[@]}"; do [[ "${unit}" == */* ]] || top_units+=("${unit}"); done
if ((dry_run)); then
    echo "Dry run: nothing reloaded or enabled."
elif ((enable)); then
    systemctl --user daemon-reload
    systemctl --user enable --now "${top_units[@]}"
else
    echo
    echo "Next:"
    echo "  systemctl --user daemon-reload"
    echo "  systemctl --user enable --now ${top_units[*]}"
    echo "  loginctl enable-linger \"\$USER\"   # start them at boot without logging in"
fi
