#!/usr/bin/env python3
"""BMO TTS Sidecar Server — Piper TTS for low-latency Spanish voice.

Uses the `piper` binary via subprocess. No heavy ML frameworks needed.
Supports switching between voices via env vars or config.
"""

import io
import os
import subprocess
import logging
import tempfile
from pathlib import Path

from flask import Flask, request, jsonify, send_file

logging.basicConfig(level=logging.INFO, format="%(asctime)s [TTS] %(message)s")
log = logging.getLogger("tts_server")

app = Flask(__name__)

# ── Configuration (env vars with sensible defaults) ──────────────────────────
PORT = int(os.environ.get("TTS_PORT", "5005"))

# Persistent paths — these survive reboots. The unit file
# (bmo-tts.service) also exports these as env vars, so the
# process always sees the same paths even if the code defaults
# drift. Do NOT move these to /tmp again: the Pi wipes it on
# every reboot and the bot would go silent again. (bug 2026-07-07)
PIPER_BIN = Path(
    os.environ.get(
        "PIPER_BIN",
        "/home/bmo/bmo-ai/tools/piper/piper/piper",
    )
)
PIPER_MODEL = Path(
    os.environ.get(
        "PIPER_MODEL",
        "/home/bmo/bmo-ai/models/piper/es_AR-daniela-high.onnx",
    )
)
# Fallback for when the BMO fine-tuned voice is ready:
# PIPER_MODEL=/home/bmo/bmo-ai/models/piper/bmo_es-medium.onnx

# ── Warm-start: load piper once to validate model ────────────────────────────
_piper_ready = False


def _load_model():
    """Validate that piper binary and model are usable."""
    global _piper_ready
    if not PIPER_BIN.exists():
        log.error("Piper binary not found: %s", PIPER_BIN)
        return
    if not PIPER_MODEL.exists():
        log.error("Piper model not found: %s", PIPER_MODEL)
        return
    # Quick dry-run synthesis to validate
    try:
        result = subprocess.run(
            [str(PIPER_BIN), "-m", str(PIPER_MODEL), "--output-raw", "-"],
            input=b"test\n",
            capture_output=True,
            timeout=10,
        )
        if result.returncode == 0:
            _piper_ready = True
            log.info(
                "Piper ready. model=%s  size=%.1f MB",
                PIPER_MODEL.name,
                PIPER_MODEL.stat().st_size / 1e6,
            )
        else:
            err = result.stderr.decode("utf-8", errors="replace")[:300]
            log.error("Piper validation failed: %s", err)
    except Exception as exc:
        log.error("Piper validation error: %s", exc)


def synthesize(text: str) -> bytes:
    """Synthesize Spanish speech. Returns WAV audio bytes."""
    if not _piper_ready:
        raise RuntimeError("Piper model not loaded")

    with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
        tmp_path = tmp.name

    try:
        result = subprocess.run(
            [
                str(PIPER_BIN),
                "-m", str(PIPER_MODEL),
                "--output_file", tmp_path,
            ],
            input=text.strip() + "\n",
            capture_output=True,
            text=True,
            timeout=30,
        )
        if result.returncode != 0:
            raise RuntimeError(f"Piper error: {result.stderr[:300]}")

        with open(tmp_path, "rb") as f:
            audio_bytes = f.read()
        return audio_bytes
    finally:
        if os.path.exists(tmp_path):
            os.unlink(tmp_path)


# ── HTTP endpoints ───────────────────────────────────────────────────────────


@app.route("/health", methods=["GET"])
def health():
    return jsonify({
        "status": "ok",
        "model_loaded": _piper_ready,
        "model": str(PIPER_MODEL.name),
    })


@app.route("/tts", methods=["POST"])
def tts_endpoint():
    data = request.get_json(force=True)
    text = data.get("text", "").strip()
    if not text:
        return jsonify({"error": "Empty text"}), 400

    log.info("Synthesizing: %s...", text[:80])
    try:
        audio = synthesize(text)
        return send_file(
            io.BytesIO(audio),
            mimetype="audio/wav",
            as_attachment=True,
            download_name="bmo_tts.wav",
        )
    except Exception as exc:
        log.error("Synthesis failed: %s", exc)
        return jsonify({"error": str(exc)}), 500


# ── Entry point ──────────────────────────────────────────────────────────────

if __name__ == "__main__":
    _load_model()
    log.info("TTS server listening on port %d", PORT)
    app.run(host="0.0.0.0", port=PORT, debug=False)
