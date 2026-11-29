#!/usr/bin/env python3
"""BMO TTS Sidecar Server — Piper TTS for low-latency Spanish voice.

Keeps one `piper` process alive (`--json-input`) so the voice model is
loaded once, not on every request. No heavy ML frameworks needed.
Supports switching between voices via env vars or config.
"""

import io
import json
import os
import select
import subprocess
import logging
import tempfile
import threading
import time
from pathlib import Path

from flask import Flask, request, jsonify, send_file

logging.basicConfig(level=logging.INFO, format="%(asctime)s [TTS] %(message)s")
log = logging.getLogger("tts_server")

app = Flask(__name__)

# ── Configuration (env vars with sensible defaults) ──────────────────────────
PORT = int(os.environ.get("TTS_PORT", "5005"))
# Address to listen on. Only this machine by default; a central server that
# other BMOs call sets it to its Tailscale IP (or 0.0.0.0 on a trusted LAN).
HOST = os.environ.get("TTS_HOST", "127.0.0.1")

# Persistent paths — these survive reboots. The unit file
# (bmo-tts.service) also exports these as env vars, so the
# process always sees the same paths even if the code defaults
# drift. Do NOT move these to /tmp again: the Pi wipes it on
# every reboot and the bot would go silent again. (bug 2026-07-07)
# Relative paths (defaults or env values) are relative to the project folder,
# the parent of scripts/, not to the working directory.
PROJECT_DIR = Path(__file__).resolve().parent.parent
PIPER_BIN = PROJECT_DIR / os.environ.get("PIPER_BIN", "tools/piper/piper/piper")
PIPER_MODEL = PROJECT_DIR / os.environ.get(
    "PIPER_MODEL", "models/piper/es_MX-ald-medium.onnx"
)
# es_MX-ald-medium runs ~6x faster than es_AR-daniela-high on the Pi 5
# (RTF 0.29 vs 1.6-1.8, 2026-11-12); daniela stays in models/piper/ as
# the rollback voice.
# Fallback for when the BMO fine-tuned voice is ready:
# PIPER_MODEL=<project>/models/piper/bmo_es-medium.onnx

# ── Persistent Piper worker ──────────────────────────────────────────────────
#
# Spawning `piper` per request reloaded the 114 MB voice model every time
# (~1.5 s on the Pi 5, measured 2026-11-12). Instead one process runs with
# `--json-input`: each stdin line is {"text": ..., "output_file": ...}, and
# piper prints the output path on stdout once that WAV is written. The model
# stays loaded between requests.

SYNTH_TIMEOUT_S = float(os.environ.get("TTS_TIMEOUT_S", "30"))


class PiperWorker:
    """One long-lived piper process, used by one request at a time."""

    def __init__(self, binary: Path, model: Path):
        self.binary = binary
        self.model = model
        self.proc: subprocess.Popen | None = None
        self.lock = threading.Lock()

    def _start(self) -> None:
        self.proc = subprocess.Popen(
            [str(self.binary), "-m", str(self.model), "--json-input"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            # piper's per-utterance "Real-time factor" lines go to the
            # sidecar log, which is useful for profiling.
            stderr=None,
            text=True,
            bufsize=1,
        )
        log.info("Piper worker started (pid %d)", self.proc.pid)

    def _stop(self) -> None:
        if self.proc is not None:
            self.proc.kill()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                log.warning("Piper worker did not exit after kill")
            self.proc = None

    def _read_line(self, timeout: float) -> str:
        assert self.proc is not None and self.proc.stdout is not None
        ready, _, _ = select.select([self.proc.stdout], [], [], timeout)
        if not ready:
            raise TimeoutError(f"piper did not answer within {timeout:.0f} s")
        line = self.proc.stdout.readline()
        if not line:
            raise RuntimeError("piper exited unexpectedly")
        return line.strip()

    def synthesize(self, text: str, output_file: str) -> None:
        """Write `text` as WAV to `output_file`, restarting piper on failure."""
        with self.lock:
            if self.proc is None or self.proc.poll() is not None:
                self._start()
            assert self.proc is not None and self.proc.stdin is not None
            # One utterance per line: newlines inside the text would split it.
            request = {"text": " ".join(text.split()), "output_file": output_file}
            try:
                self.proc.stdin.write(json.dumps(request, ensure_ascii=False) + "\n")
                self.proc.stdin.flush()
                deadline = time.monotonic() + SYNTH_TIMEOUT_S
                while True:
                    line = self._read_line(max(0.1, deadline - time.monotonic()))
                    if line == output_file:
                        return
                    log.warning("Unexpected piper output: %s", line[:200])
            except Exception:
                # A worker in an unknown state must not serve the next request.
                self._stop()
                raise


_piper_ready = False
_worker: PiperWorker | None = None


def _load_model():
    """Start the persistent worker and warm it up with a test utterance."""
    global _piper_ready, _worker
    if not PIPER_BIN.exists():
        log.error("Piper binary not found: %s", PIPER_BIN)
        return
    if not PIPER_MODEL.exists():
        log.error("Piper model not found: %s", PIPER_MODEL)
        return
    _worker = PiperWorker(PIPER_BIN, PIPER_MODEL)
    with tempfile.TemporaryDirectory() as tmp:
        try:
            _worker.synthesize("Hola.", os.path.join(tmp, "warmup.wav"))
            _piper_ready = True
            log.info(
                "Piper ready. model=%s  size=%.1f MB",
                PIPER_MODEL.name,
                PIPER_MODEL.stat().st_size / 1e6,
            )
        except Exception as exc:
            log.error("Piper validation error: %s", exc)


def synthesize(text: str) -> bytes:
    """Synthesize Spanish speech. Returns WAV audio bytes."""
    if not _piper_ready or _worker is None:
        raise RuntimeError("Piper model not loaded")

    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, "bmo_tts.wav")
        started = time.monotonic()
        _worker.synthesize(text.strip(), out)
        with open(out, "rb") as f:
            audio_bytes = f.read()
        log.info("Synthesized %d bytes in %.2f s", len(audio_bytes), time.monotonic() - started)
        return audio_bytes


# ── HTTP endpoints ───────────────────────────────────────────────────────────


def voice_id() -> str:
    """Identity of the loaded voice, for the Rust phrase cache.

    BMO keeps the WAV of repeated phrases per voice id
    (`data/cache/tts/phrases/<voice_id>/`). Including the model file's size
    and mtime means a retrained model saved under the same name still
    counts as a new voice, so stale audio is never served.
    """
    try:
        stat = PIPER_MODEL.stat()
        return f"piper-{PIPER_MODEL.stem}-{stat.st_size}-{int(stat.st_mtime)}"
    except OSError:
        return f"piper-{PIPER_MODEL.stem}"


@app.route("/health", methods=["GET"])
def health():
    return jsonify({
        "status": "ok",
        "model_loaded": _piper_ready,
        "model": str(PIPER_MODEL.name),
        "voice_id": voice_id(),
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
    app.run(host=HOST, port=PORT, debug=False)
