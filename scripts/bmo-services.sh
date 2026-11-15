#!/usr/bin/env bash
# Control all user-level BMO services from a terminal or desktop launcher.

set -euo pipefail

action="${1:-start}"
services=(bmo-tts.service bmo-camera.service bmo-ai.service bmo-face.service)

case "${action}" in
    start|stop|restart)
        systemctl --user "${action}" "${services[@]}"
        ;;
    status)
        systemctl --user --no-pager --full status "${services[@]}"
        ;;
    *)
        echo "Usage: $0 {start|stop|restart|status}" >&2
        exit 64
        ;;
esac
