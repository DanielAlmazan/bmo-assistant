#!/usr/bin/env bash
# Continuous CSI camera recorder for BMO.
#
# One rpicam-vid process owns the camera. A single ffmpeg process captures the
# ReSpeaker through ALSA, muxes its audio with the camera video, and fans the
# result out to the rolling HLS archive (live view, rewind and review all
# read it) and the UDP relay for vision.

set -euo pipefail

project_dir="${BMO_PROJECT_DIR:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
recordings_dir="${BMO_RECORDINGS_DIR:-${project_dir}/data/recordings}"
live_dir="${BMO_LIVE_DIR:-${project_dir}/data/live}"
retention_hours="${BMO_RECORDING_RETENTION_HOURS:-72}"
width="${BMO_RECORDING_WIDTH:-1920}"
height="${BMO_RECORDING_HEIGHT:-1440}"
framerate="${BMO_RECORDING_FRAMERATE:-25}"
intra_period="${BMO_RECORDING_INTRA_PERIOD:-${framerate}}"
bitrate="${BMO_RECORDING_BITRATE:-5000000}"
audio_format="${BMO_CAMERA_AUDIO_FORMAT:-pulse}"
audio_device="${BMO_CAMERA_AUDIO_DEVICE:-default}"
audio_rate="${BMO_CAMERA_AUDIO_RATE:-48000}"
audio_bitrate="${BMO_CAMERA_AUDIO_BITRATE:-128k}"
rotation="${BMO_CAMERA_ROTATION:-0}"
segment_seconds="${BMO_ARCHIVE_SEGMENT_SECONDS:-2}"

if [[ ! "${segment_seconds}" =~ ^[0-9]+$ ]] || ((segment_seconds <= 0 || segment_seconds > 30)); then
    echo "BMO_ARCHIVE_SEGMENT_SECONDS must be an integer from 1 to 30" >&2
    exit 64
fi

if [[ ! "${audio_rate}" =~ ^[0-9]+$ ]] || ((audio_rate <= 0)); then
    echo "BMO_CAMERA_AUDIO_RATE must be a positive integer" >&2
    exit 64
fi

if [[ ! "${intra_period}" =~ ^[0-9]+$ ]] || ((intra_period <= 0)); then
    echo "BMO_RECORDING_INTRA_PERIOD must be a positive integer" >&2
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
cleanup() {
    kill "${maintenance_pid}" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

while true; do
    ensure_date_directories
    read -r next_seq next_run < <(next_archive_numbers)
    # One HLS recording is the live view, its rewind window and the archive:
    # <date>/<hour>/<epoch>-<seq>-<run>-<duration_us>.ts, listed by bmo-ai
    # (src/archive.rs). The muxer's own short playlist in the live dir is
    # only a heartbeat.
    archive_output="[f=hls:hls_time=${segment_seconds}:hls_list_size=6:start_number=${next_seq}:strftime=1:strftime_mkdir=1:hls_flags=independent_segments+temp_file+program_date_time+second_level_segment_index+second_level_segment_duration:hls_segment_filename=${recordings_dir}/%Y-%m-%d/%H/%s-%%d-${next_run}-%%t.ts]${live_dir}/index.m3u8"
    # Video-only MPEG-TS relay for the vision runtime, fed straight from the
    # encoder instead of re-reading the HLS playlist (which added segment lag).
    vision_output="[f=mpegts:select=v:onfail=ignore]udp://127.0.0.1:5600?pkt_size=1316"

    # rpicam-vid's libav MPEG-TS output carries repeated/backwards DTS values,
    # which made ffmpeg patch every frame and hold video back while
    # interleaving with audio. Re-stamp video with the wall clock on arrival;
    # the PulseAudio input is wall-clock based too, so A/V stay aligned
    # without the drift of frame-counted timestamps.
    rpicam-vid \
        --timeout 0 \
        --nopreview \
        --width "${width}" \
        --height "${height}" \
        --framerate "${framerate}" \
        --intra "${intra_period}" \
        --bitrate "${bitrate}" \
        --rotation "${rotation}" \
        --codec h264 \
        --libav-format mpegts \
        --libav-video-codec h264_v4l2m2m \
        --low-latency \
        --inline \
        --flush \
        --output - | ffmpeg -hide_banner -loglevel error -nostats \
            -fflags +nobuffer -probesize 2M -analyzeduration 1000000 \
            -thread_queue_size 128 -use_wallclock_as_timestamps 1 \
            -f mpegts -i pipe:0 \
            -thread_queue_size 512 -f "${audio_format}" -i "${audio_device}" \
            -map 0:v:0 -map 1:a:0 \
            -c:v copy -c:a aac -b:a "${audio_bitrate}" -ac 1 -ar "${audio_rate}" \
            -af aresample=async=1000 \
            -use_fifo 1 -f tee "${archive_output}|${vision_output}"
    sleep 3
done
