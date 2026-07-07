#!/bin/bash
# BMO stack - manual fallback launcher.
# Use when user-systemd is not available (recovery, debugging) or you
# just want all three services spinning without enabling them.
#
# After a reboot, the systemd-managed units re-start automatically (see
# ~/.config/systemd/user/bmo-{ai,tts,zigbee2mqtt}.service and the
# `lingered` user `bmo`). This script is the backstop.
#
# Usage:
#   ./scripts/start-services.sh          # start everything (idempotent)
#   ./scripts/start-services.sh stop     # stop everything
#   ./scripts/start-services.sh restart  # restart everything
#   ./scripts/start-services.sh status   # report state

set -e

CMD="${1:-start}"

ensure_log_dir() {
    mkdir -p /home/bmo/bmo-ai/data/logs
}

stop_pidfile() {
    local pidfile="$1"
    if [[ -f "$pidfile" ]]; then
        local pid
        pid=$(cat "$pidfile" 2>/dev/null || true)
        if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
            echo "stopping $(basename "$(dirname "$pidfile")") pid=$pid"
            kill "$pid" 2>/dev/null || true
            sleep 1
            kill -9 "$pid" 2>/dev/null || true
        fi
        rm -f "$pidfile"
    fi
}

start_bmo_ai() {
    cd /home/bmo/bmo-ai
    pkill -9 -f '/home/bmo/bmo-ai/target/release/bmo-ai' 2>/dev/null || true
    sleep 1
    setsid nohup ./target/release/bmo-ai \
        >> data/logs/bmo-ai.log 2>&1 < /dev/null &
    echo $! > data/run/bmo-ai.pid
    echo "bmo-ai pid=$!"
}

start_bmo_tts() {
    cd /home/bmo/bmo-ai/scripts
    pkill -9 -f 'venv_tts/bin/python tts_server.py' 2>/dev/null || true
    sleep 1
    setsid nohup ./venv_tts/bin/python tts_server.py \
        >> /home/bmo/bmo-ai/data/logs/tts_server.log 2>&1 < /dev/null &
    echo $! > /home/bmo/bmo-ai/data/run/tts.pid
    echo "bmo-tts pid=$!"
}

start_zigbee2mqtt() {
    cd /home/bmo/zigbee2mqtt
    pkill -9 -f 'tsx.*index.js' 2>/dev/null || true
    pkill -9 -f 'zigbee2mqtt.*index.js' 2>/dev/null || true
    sleep 1
    env PATH=/home/bmo/.local/share/pnpm:/home/bmo/.nvm/versions/node/v22.23.1/bin:/usr/local/bin:/usr/bin:/bin \
        setsid nohup /home/bmo/.local/share/pnpm/pnpm start \
        >> /home/bmo/zigbee2mqtt/z2m.log 2>&1 < /dev/null &
    echo $! > /home/bmo/zigbee2mqtt/run/z2m.pid
    echo "bmo-zigbee2mqtt pid=$!"
}

stop_all() {
    stop_pidfile /home/bmo/bmo-ai/data/run/bmo-ai.pid
    stop_pidfile /home/bmo/bmo-ai/data/run/tts.pid
    stop_pidfile /home/bmo/zigbee2mqtt/run/z2m.pid
    # Belt-and-suspenders: nuke any zombie matches too.
    pkill -9 -f '/home/bmo/bmo-ai/target/release/bmo-ai' 2>/dev/null || true
    pkill -9 -f 'venv_tts/bin/python tts_server.py' 2>/dev/null || true
    pkill -9 -f 'tsx.*index.js' 2>/dev/null || true
}

report_status() {
    echo "== running processes =="
    pgrep -af 'target/release/bmo-ai|venv_tts/bin/python|tsx.*index.js' | grep -v grep || echo "(none)"
    echo "== ports =="
    ss -ltnp 2>/dev/null | grep -E ':(1883|5005|8080|8082) ' || echo "(no relevant ports listening)"
}

ensure_log_dir

case "$CMD" in
    start)
        mkdir -p /home/bmo/bmo-ai/data/run /home/bmo/zigbee2mqtt/run
        start_zigbee2mqtt
        start_bmo_tts
        start_bmo_ai
        sleep 2
        report_status
        ;;
    stop)
        stop_all
        sleep 1
        report_status
        ;;
    restart)
        stop_all
        sleep 1
        ensure_log_dir
        mkdir -p /home/bmo/bmo-ai/data/run /home/bmo/zigbee2mqtt/run
        start_zigbee2mqtt
        start_bmo_tts
        start_bmo_ai
        sleep 2
        report_status
        ;;
    status)
        report_status
        ;;
    *)
        echo "unknown command: $CMD" >&2
        echo "usage: $0 {start|stop|restart|status}" >&2
        exit 1
        ;;
esac
