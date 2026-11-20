#!/usr/bin/env python3
"""Local Vosk wake-word worker for BMO ("Bimo" [ˈbi.mo], Spanish phonetics).

No trained wake-word model is needed: a stock Spanish Vosk model decodes the
audio against a closed grammar. "bimo" is not in the small model's lexicon,
so it is spelled as two words that are, "bi mo" / "vi mo" (in Spanish b and v
are the same sound). Decoy words that sound close ("primo", "vimos",
"mismo"...) give the decoder somewhere else to put look-alike speech, and
everything else falls into "[unk]".

Protocol (Rust owns the microphone):
- `A` + 80 ms of little-endian i16 mono PCM at 16 kHz (1280 samples). The
  reply is one line: `0`, or `1 bmo|hey|oye` when the wake word was heard.
- `F`: speech ended; decide on what was heard so far and forget it. The
  reply is like the one for audio.
- `R`: forget the current utterance. The reply is `OK`.
Logs go to stderr so stdout stays a strict protocol; `BMO_WAKEWORD_DEBUG=1`
logs every hypothesis, which helps tuning decoys in a real room.
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import sys
from pathlib import Path

SAMPLE_RATE = 16_000
FRAME_SAMPLES = int(SAMPLE_RATE * 0.08)
FRAME_BYTES = FRAME_SAMPLES * 2

#: Spellings of "Bimo" the small Spanish model can decode. "vimos" is how
#: it hears a real voice saying «Bimo, ¿qué hora es?» on the ReSpeaker
#: (measured 2026-11-15), so a sentence that starts with "Vimos…" after a
#: pause also wakes BMO; that is the price.
WAKE_SPELLINGS = ("bi mo", "vi mo", "vimos")
#: Words that may precede the name, and the variant they select.
PREFIXES = {"oye": "oye", "hey": "hey", "ey": "hey", "ei": "hey"}
#: Real words that sound like "bimo", so look-alike speech is not forced
#: into the wake word. All of them are in the small model's lexicon.
#: "bimbo" is deliberately absent: it swallows a real "Bimo" after a pause.
DECOYS = (
    "primo", "mismo", "vino", "mimo", "timo", "limo", "limpio",
    "pino", "fino", "vine", "bien", "bueno", "vamos", "como", "mira",
    "dime", "mucho", "mucha", "primero",
)


def grammar() -> list[str]:
    """Phrases the recognizer may output, in any sequence."""
    phrases = list(WAKE_SPELLINGS)
    for prefix in PREFIXES:
        phrases.extend(f"{prefix} {spelling}" for spelling in WAKE_SPELLINGS)
    phrases.extend(DECOYS)
    phrases.append("[unk]")
    return phrases


def detect(text: str) -> str | None:
    """Return the wake-word variant found in a decoded text, if any.

    Only the start of the utterance counts: the window Rust sends begins
    when speech starts, and "Bimo" has to be the first thing said (after an
    optional "oye" / "hey"). An "[unk]" before it is tolerated because the
    VAD may cut the first syllable of a breath or a click into the window.
    """
    words = [word for word in text.split() if word != "[unk]"][:3]
    joined = " ".join(words)
    for spelling in WAKE_SPELLINGS:
        if joined.startswith(spelling):
            return "bmo"
        for prefix, variant in PREFIXES.items():
            if joined.startswith(f"{prefix} {spelling}"):
                return variant
    return None


class Detector:
    """Streaming detector: feed 80 ms frames, get a variant when heard.

    Vosk's partial hypotheses are eager: "vimos" or "vino" read as "bi mo"
    for a frame or two before the decoder settles. A partial match therefore
    has to stay put for `stable_frames` frames; a final result (the decoder
    found a pause) counts at once.
    """

    def __init__(self, model, stable_frames: int) -> None:
        import vosk

        self._recognizer = vosk.KaldiRecognizer(model, SAMPLE_RATE, json.dumps(grammar()))
        self._stable_frames = stable_frames
        self._streak = 0
        self.last_text = ""
        #: The text that confirmed the last detection, for logs.
        self.heard = ""
        #: With `BMO_WAKEWORD_DEBUG`, each window's audio is saved here.
        self._dump_dir = Path("debug") if os.environ.get("BMO_WAKEWORD_DEBUG") else None
        self._audio = bytearray()

    def _dump(self) -> None:
        """Save the current window's audio (debug only), named after the verdict."""
        if self._dump_dir is None or not self._audio:
            return
        import time
        import wave

        self._dump_dir.mkdir(exist_ok=True)
        label = (self.heard or self.last_text or "nada").replace(" ", "_")[:40]
        path = self._dump_dir / f"{time.strftime('%H%M%S')}-{label}.wav"
        with wave.open(str(path), "wb") as out:
            out.setnchannels(1)
            out.setsampwidth(2)
            out.setframerate(SAMPLE_RATE)
            out.writeframes(bytes(self._audio))
        logging.debug("saved %s", path)

    def reset(self) -> None:
        """Forget the current utterance."""
        self._dump()
        self._audio.clear()
        self._recognizer.Reset()
        self._streak = 0
        self.last_text = ""

    def finish(self) -> str | None:
        """Speech ended: decide on the whole utterance, then forget it."""
        text = json.loads(self._recognizer.FinalResult()).get("text", "")
        logging.debug("end %r", text)
        variant = detect(text)
        self.heard = text
        self.reset()
        return variant

    def feed(self, frame: bytes) -> str | None:
        """Decode one frame; return the wake-word variant once confirmed."""
        if not self._audio:
            self.heard = ""  # a new window
        self._audio.extend(frame)
        if self._recognizer.AcceptWaveform(frame):
            final = True
            text = json.loads(self._recognizer.Result()).get("text", "")
            variant = detect(text)
            self._streak = 0
        else:
            final = False
            text = json.loads(self._recognizer.PartialResult()).get("partial", "")
            variant = detect(text)
            self._streak = self._streak + 1 if variant else 0
            if self._streak < self._stable_frames:
                variant = None
        if text != self.last_text:
            logging.debug("%s %r", "final" if final else "partial", text)
        self.last_text = text
        if variant:
            self.heard = text
            self.reset()
        return variant


def parse_args() -> argparse.Namespace:
    """Parse and validate worker configuration."""
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--stable-frames", type=int, default=4)
    args = parser.parse_args()
    if not (args.model / "am").is_dir():
        parser.error(f"not a Vosk model directory: {args.model}")
    if not 1 <= args.stable_frames <= 25:
        parser.error("stable-frames must be in [1, 25]")
    return args


def main() -> int:
    """Run recognition until Rust closes stdin."""
    args = parse_args()
    logging.basicConfig(
        level=logging.DEBUG if os.environ.get("BMO_WAKEWORD_DEBUG") else logging.INFO,
        stream=sys.stderr,
        format="%(asctime)s [VoskWakeWord] %(message)s",
    )
    import vosk

    vosk.SetLogLevel(-1)
    model = vosk.Model(str(args.model))
    detector = Detector(model, args.stable_frames)
    logging.info("ready; model=%s stable_frames=%d", args.model, args.stable_frames)
    out = sys.stdout
    out.write("READY\n")
    out.flush()

    stdin = sys.stdin.buffer
    while kind := stdin.read(1):
        if kind == b"R":
            detector.reset()
            out.write("OK\n")
            out.flush()
            continue
        if kind == b"F":
            variant = detector.finish()
            if variant:
                logging.info("heard %r at the end of speech", detector.heard)
            out.write(f"1 {variant}\n" if variant else "0\n")
            out.flush()
            continue
        if kind != b"A":
            logging.error("unknown message type %r", kind)
            return 1
        frame = stdin.read(FRAME_BYTES)
        if len(frame) != FRAME_BYTES:
            logging.warning("discarding incomplete PCM frame (%d bytes)", len(frame))
            break
        variant = detector.feed(frame)
        if variant:
            logging.info("heard %r", detector.heard)
            out.write(f"1 {variant}\n")
        else:
            out.write("0\n")
        out.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
