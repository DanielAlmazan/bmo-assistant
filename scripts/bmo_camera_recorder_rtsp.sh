#!/usr/bin/env bash
# RTSP camera recorder for BMO (e.g. a YI Home 1080p flashed with yi-hack).
#
# Drop-in alternative to bmo_camera_recorder.sh: instead of owning the CSI
# camera through rpicam-vid, a single ffmpeg process pulls an RTSP stream and
# fans the same outputs out — the rolling HLS archive (live view, rewind and
# review) and the video-only MPEG-TS relay on 127.0.0.1:5600 that the vision runtime
# reads. Nothing in the Rust binary changes: keep BMO_CAMERA_SOURCE=udp.
#
# As a second camera next to the CSI (bmo-camera-yi.service, the usual
# setup) it writes its own dirs and its own UDP port (BMO_LIVE_DIR,
# BMO_RECORDINGS_DIR, BMO_VISION_UDP_PORT); bmo-ai reads them through the
# BMO_CAMERA2_* variables (src/cameras.rs). With the defaults below it
# replaces the CSI recorder instead, so never run both with the defaults.

set -euo pipefail

# Default to the repo root derived from this script's location, so a rename of
# the project directory (e.g. bmo-ai -> bmo-assistant) does not break it.
# systemd should still pass BMO_PROJECT_DIR explicitly (see CLAUDE.md).
project_dir="${BMO_PROJECT_DIR:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
recordings_dir="${BMO_RECORDINGS_DIR:-${project_dir}/data/recordings}"
live_dir="${BMO_LIVE_DIR:-${project_dir}/data/live}"
retention_hours="${BMO_RECORDING_RETENTION_HOURS:-72}"

# --- RTSP source -----------------------------------------------------------
# Either set BMO_RTSP_URL directly, or let it be built from the parts below.
# yi-hack high-res stream is ch0_0.h264; low-res is ch0_1.h264.
# The real camera address/credentials live in .env (gitignored), never here.
# A yi-hack YI Home exposes ch0_0.h264 (high, H.264 1080p + AAC) and
# ch0_1.h264 (low). Example host below is RFC 5737 documentation space.
rtsp_host="${BMO_RTSP_HOST:-192.0.2.50}"
rtsp_port="${BMO_RTSP_PORT:-554}"
rtsp_path="${BMO_RTSP_PATH:-ch0_0.h264}"
rtsp_user="${BMO_RTSP_USER:-}"
rtsp_pass="${BMO_RTSP_PASS:-}"
rtsp_transport="${BMO_RTSP_TRANSPORT:-tcp}"   # tcp is far more reliable over Wi-Fi
# Seconds without data from the camera before ffmpeg gives up and the loop
# reconnects. Without it a camera that stops sending (but keeps the TCP
# connection open) was only noticed by the playlist watchdog, 30-40 s later.
rtsp_timeout_seconds="${BMO_RTSP_TIMEOUT_SECONDS:-10}"
if [[ -n "${BMO_RTSP_URL:-}" ]]; then
    rtsp_url="${BMO_RTSP_URL}"
elif [[ -n "${rtsp_user}" ]]; then
    rtsp_url="rtsp://${rtsp_user}:${rtsp_pass}@${rtsp_host}:${rtsp_port}/${rtsp_path}"
else
    rtsp_url="rtsp://${rtsp_host}:${rtsp_port}/${rtsp_path}"
fi

# --- Audio -----------------------------------------------------------------
# "none"     -> no audio track (default; simplest and most robust).
# "rtsp"     -> take the audio that comes inside the RTSP stream (if any).
# "respeaker"-> mux the local ReSpeaker (same as the CSI recorder). Only makes
#               sense if BMO and the camera share a room.
audio_mode="${BMO_CAMERA_AUDIO_MODE:-none}"
audio_format="${BMO_CAMERA_AUDIO_FORMAT:-pulse}"
audio_device="${BMO_CAMERA_AUDIO_DEVICE:-default}"
audio_rate="${BMO_CAMERA_AUDIO_RATE:-48000}"
audio_bitrate="${BMO_CAMERA_AUDIO_BITRATE:-128k}"

vision_udp_port="${BMO_VISION_UDP_PORT:-5600}"
segment_seconds="${BMO_ARCHIVE_SEGMENT_SECONDS:-2}"

if [[ ! "${segment_seconds}" =~ ^[0-9]+$ ]] || ((segment_seconds <= 0 || segment_seconds > 30)); then
    echo "BMO_ARCHIVE_SEGMENT_SECONDS must be an integer from 1 to 30" >&2
    exit 64
fi

if [[ ! "${vision_udp_port}" =~ ^[0-9]+$ ]] || ((vision_udp_port <= 0 || vision_udp_port > 65535)); then
    echo "BMO_VISION_UDP_PORT must be a UDP port number" >&2
    exit 64
fi

if [[ ! "${rtsp_timeout_seconds}" =~ ^[0-9]+$ ]] || ((rtsp_timeout_seconds <= 0)); then
    echo "BMO_RTSP_TIMEOUT_SECONDS must be a positive integer" >&2
    exit 64
fi

if [[ ! "${audio_rate}" =~ ^[0-9]+$ ]] || ((audio_rate <= 0)); then
    echo "BMO_CAMERA_AUDIO_RATE must be a positive integer" >&2
    exit 64
fi

mkdir -p "${recordings_dir}" "${live_dir}"

ensure_date_directories() {
    mkdir -p \
        "${recordings_dir}/$(date +%F)" \
        "${recordings_dir}/$(date -d '+1 day' +%F)"
}

remove_expired_recordings() {
    # Archive segments (and MP4 blocks left by the old hourly recorder).
    find "${recordings_dir}" -mindepth 2 -type f \( -name '*.ts' -o -name '*.mp4' \) \
        -mmin "+$((retention_hours * 60))" -delete
    # Hour folders once empty; date folders only once past retention, so
    # tomorrow's (made in advance) survives.
    find "${recordings_dir}" -mindepth 2 -maxdepth 2 -type d -empty -mmin +120 -delete
    find "${recordings_dir}" -mindepth 1 -maxdepth 1 -type d -empty \
        -mmin "+$((retention_hours * 60))" -delete
    # Segments of the old short live playlist, gone since the archive
    # serves the live view.
    find "${live_dir}" -maxdepth 1 -type f -name 'segment-*.ts*' -mmin +10 -delete
}

# "<next seq> <next run>" for the archive segment names (src/archive.rs):
# the sequence continues across restarts so live playlists keep stable
# numbers; the run grows by one per ffmpeg start (an HLS discontinuity).
next_archive_numbers() {
    find "${recordings_dir}" -mindepth 3 -maxdepth 3 -type f -name '*-*-*-*.ts' \
        -printf '%f\n' 2>/dev/null |
        awk -F'[-.]' -v now="$(date +%s)" '
            NF == 5 && $2 ~ /^[0-9]+$/ && $3 ~ /^[0-9]+$/ {
                if ($2 + 0 > seq) seq = $2 + 0
                if ($3 + 0 > run) run = $3 + 0
            }
            END { printf "%.0f %.0f\n", (seq > 0 ? seq + 1 : now), run + 1 }'
}

maintenance_loop() {
    while true; do
        ensure_date_directories
        remove_expired_recordings
        sleep 300
    done
}

maintenance_loop &
maintenance_pid=$!
ffmpeg_pid=""
cleanup() {
    kill "${maintenance_pid}" 2>/dev/null || true
    [[ -n "${ffmpeg_pid}" ]] && kill -INT "${ffmpeg_pid}" 2>/dev/null || true
}

# tee + fifo drops a failed output and keeps running with the others, so the
# relay can go on while the archive (and so the live view) froze. Restart
# ffmpeg when the HLS muxer's playlist stops changing. The playlist changes
# every segment (2 s), so 12 s without a change is a dead stream; ffmpeg's
# own -timeout never fires when the camera keeps sending broken RTP packets.
# The first check waits for the startup grace (RTSP connect + first segment).
live_stall_seconds="${BMO_LIVE_STALL_SECONDS:-12}"
live_startup_grace_seconds="${BMO_LIVE_STARTUP_GRACE_SECONDS:-30}"
# A stalled ffmpeg (tee + fifo blocked on a dead RTSP read) can ignore SIGINT
# for good, which once froze the camera for hours. Escalate INT -> TERM -> KILL.
stop_ffmpeg() {  # ffmpeg pid
    local sig i
    for sig in INT TERM KILL; do
        kill "-${sig}" "$1" 2>/dev/null || return 0
        for ((i = 0; i < 10; i++)); do
            kill -0 "$1" 2>/dev/null || return 0
            sleep 1
        done
        echo "$(date -Is) ffmpeg ignored SIG${sig}" >&2
    done
}
watch_live_output() {  # ffmpeg pid
    local started now age
    started="$(date +%s)"
    while kill -0 "$1" 2>/dev/null; do
        sleep 2
        now="$(date +%s)"
        ((now - started < live_startup_grace_seconds)) && continue
        age="$((now - $(stat -c %Y "${live_dir}/index.m3u8" 2>/dev/null || echo "${started}")))"
        if ((age > live_stall_seconds)); then
            echo "$(date -Is) live playlist stale for ${age}s; restarting ffmpeg" >&2
            stop_ffmpeg "$1"
            return
        fi
    done
}
trap cleanup EXIT
trap 'exit 0' INT TERM

while true; do
    ensure_date_directories
    read -r next_seq next_run < <(next_archive_numbers)
    # One HLS recording is the live view, its rewind window and the archive:
    # <date>/<hour>/<epoch>-<seq>-<run>-<duration_us>.ts, listed by bmo-ai
    # (src/archive.rs). The muxer's own short playlist in the live dir is
    # only a heartbeat.
    archive_output="[f=hls:hls_time=${segment_seconds}:hls_list_size=6:start_number=${next_seq}:strftime=1:strftime_mkdir=1:hls_flags=independent_segments+temp_file+program_date_time+second_level_segment_index+second_level_segment_duration:hls_segment_filename=${recordings_dir}/%Y-%m-%d/%H/%s-%%d-${next_run}-%%t.ts]${live_dir}/index.m3u8"
    vision_output="[f=mpegts:select=v:onfail=ignore]udp://127.0.0.1:${vision_udp_port}?pkt_size=1316"

    # Audio inputs/maps assembled per mode. The camera video is already H.264,
    # so it is always stream-copied (-c:v copy) — no re-encode on the Pi.
    audio_input=()
    audio_map=()
    audio_codec=(-an)
    case "${audio_mode}" in
        rtsp)
            # The camera sends AAC (yi-hack: mono 16 kHz), but now and then a
            # malformed packet that the MPEG-TS muxer rejects ("AAC packet too
            # short"), which silently killed the HLS output. Re-encoding it
            # (a few % of one core) lets the decoder drop the bad packets.
            audio_map=(-map "0:a:0?")
            audio_codec=(-c:a aac -b:a "${BMO_CAMERA_RTSP_AUDIO_BITRATE:-48k}" -af aresample=async=1000)
            ;;
        respeaker)
            audio_input=(-thread_queue_size 512 -f "${audio_format}" -i "${audio_device}")
            audio_map=(-map "1:a:0")
            audio_codec=(-c:a aac -b:a "${audio_bitrate}" -ac 1 -ar "${audio_rate}" -af aresample=async=1000)
            ;;
        none|*)
            audio_map=()
            audio_codec=(-an)
            ;;
    esac

    # -rtsp_transport tcp: survive Wi-Fi packet loss.
    # -timeout: socket I/O timeout in microseconds (rtsp_timeout_seconds).
    # -use_wallclock_as_timestamps: RTSP timestamps from the camera are
    #   unreliable; stamp on arrival so the HLS/MP4 segmenters stay happy.
    ffmpeg -nostdin -hide_banner -loglevel error -nostats \
        -rtsp_transport "${rtsp_transport}" \
        -timeout "$((rtsp_timeout_seconds * 1000000))" \
        -fflags +nobuffer -probesize 2M -analyzeduration 1000000 \
        -use_wallclock_as_timestamps 1 \
        -i "${rtsp_url}" \
        "${audio_input[@]}" \
        -map 0:v:0 "${audio_map[@]}" \
        -c:v copy "${audio_codec[@]}" \
        -use_fifo 1 -f tee "${archive_output}|${vision_output}" &
    ffmpeg_pid=$!
    watch_live_output "${ffmpeg_pid}" &
    watchdog_pid=$!
    wait "${ffmpeg_pid}" || true
    ffmpeg_pid=""
    kill "${watchdog_pid}" 2>/dev/null || true
    wait "${watchdog_pid}" 2>/dev/null || true
    # ffmpeg exits if the camera drops; wait and reconnect.
    sleep 3
done
