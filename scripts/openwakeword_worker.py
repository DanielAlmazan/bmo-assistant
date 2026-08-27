#!/usr/bin/env python3
"""Local OpenWakeWord worker for BMO.

Protocol: stdin receives fixed 80 ms frames as little-endian i16 mono PCM at
16 kHz. stdout writes exactly `0` or `1` plus a newline for every input frame.
Logs deliberately go to stderr so Rust can use stdout as a strict protocol.
"""

from __future__ import annotations

import argparse
import logging
import sys
from pathlib import Path

import numpy as np
from openwakeword.model import Model


SAMPLE_RATE = 16_000
FRAME_SAMPLES = int(SAMPLE_RATE * 0.08)
FRAME_BYTES = FRAME_SAMPLES * 2


def parse_args() -> argparse.Namespace:
    """Parse and validate worker configuration."""
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--threshold", type=float, required=True)
    args = parser.parse_args()
    if not args.model.is_file():
        parser.error(f"model does not exist: {args.model}")
    if not 0.0 <= args.threshold <= 1.0:
        parser.error("threshold must be in [0, 1]")
    return args


def main() -> int:
    """Run inference until Rust closes stdin."""
    args = parse_args()
    logging.basicConfig(
        level=logging.INFO,
        stream=sys.stderr,
        format="%(asctime)s [OpenWakeWord] %(message)s",
    )
    model = Model(wakeword_models=[str(args.model)])
    logging.info("ready; model=%s threshold=%.2f", args.model, args.threshold)
    sys.stdout.write("READY\n")
    sys.stdout.flush()

    while frame := sys.stdin.buffer.read(FRAME_BYTES):
        if len(frame) != FRAME_BYTES:
            logging.warning("discarding incomplete PCM frame (%d bytes)", len(frame))
            break
        pcm = np.frombuffer(frame, dtype="<i2")
        scores = model.predict(pcm)
        detected = any(float(score) >= args.threshold for score in scores.values())
        sys.stdout.write("1\n" if detected else "0\n")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
