#!/usr/bin/env bash
# Continuous CSI camera recorder for BMO.
#
# One rpicam-vid process owns the camera. A single ffmpeg process captures the
# ReSpeaker through ALSA, muxes its audio with the camera video, and fans the
# result out to the hourly MP4 archive and the short HLS playlist.

set -euo pipefail

project_dir="${BMO_PROJECT_DIR:-/home/bmo/bmo-ai}"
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
rotation="${BMO_CAMERA_ROTATION:-180}"
live_segment_seconds="${BMO_LIVE_SEGMENT_SECONDS:-2}"
live_dvr_seconds="${BMO_LIVE_DVR_SECONDS:-300}"

if [[ ! "${live_segment_seconds}" =~ ^[0-9]+$ ]] || ((live_segment_seconds <= 0)); then
    echo "BMO_LIVE_SEGMENT_SECONDS must be a positive integer" >&2
    exit 64
fi

if [[ ! "${live_dvr_seconds}" =~ ^[0-9]+$ ]] || ((live_dvr_seconds < live_segment_seconds)); then
    echo "BMO live DVR settings must produce at least one HLS segment" >&2
    exit 64
fi

live_playlist_size="$((live_dvr_seconds / live_segment_seconds))"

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
    find "${recordings_dir}" -type f -name '*.mp4' \
        -mmin "+$((retention_hours * 60))" -delete
    find "${live_dir}" -maxdepth 1 -type f -name 'segment-*.ts' \
        -mmin "+$(((live_dvr_seconds + 599) / 60))" -delete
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
vision_relay_loop() {
    while true; do
        # Relay the already-muxed HLS stream rather than adding a third consumer
        # to rpicam's stdout. This keeps the camera capture isolated from readers.
        ffmpeg -hide_banner -loglevel warning -re -i "${live_dir}/index.m3u8" \
            -map 0:v:0 -c:v copy -an -f mpegts \
            "udp://127.0.0.1:5600?pkt_size=1316" || true
        sleep 1
    done
}

vision_relay_loop &
vision_relay_pid=$!
cleanup() {
    kill "${maintenance_pid}" 2>/dev/null || true
    kill "${vision_relay_pid}" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

while true; do
    ensure_date_directories
    archive_output="[f=segment:segment_time=3600:reset_timestamps=1:segment_format=mp4:segment_format_options=movflags=+faststart:strftime=1]${recordings_dir}/%Y-%m-%d/%H-%M-%S.mp4"
    live_output="[f=hls:hls_time=${live_segment_seconds}:hls_list_size=${live_playlist_size}:hls_flags=delete_segments+independent_segments+temp_file:hls_start_number_source=epoch:hls_segment_filename=${live_dir}/segment-%05d.ts]${live_dir}/index.m3u8"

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
        --output - | ffmpeg -hide_banner -loglevel warning \
            -thread_queue_size 1024 -fflags +genpts -f mpegts -i pipe:0 \
            -thread_queue_size 1024 -f "${audio_format}" -i "${audio_device}" \
            -map 0:v:0 -map 1:a:0 \
            -c:v copy -c:a aac -b:a "${audio_bitrate}" -ac 1 -ar "${audio_rate}" \
            -af asetpts=N/SR/TB,aresample=async=1000:first_pts=0 \
            -use_fifo 1 -f tee "${archive_output}|${live_output}"
    sleep 3
done
