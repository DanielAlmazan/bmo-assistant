#!/usr/bin/env python3
"""Measure BMO web-chat latency end to end through the `/ws` WebSocket.

For each message it records:
  * first audio: time from sending the chat message until the TTS sidecar
    logs its first finished `POST /tts`, i.e. when BMO can start speaking
    (the first sentence when replies are streamed);
  * full reply: time until the `{"type": "chat"}` text reply arrives.

After each reply it waits for the `Idle` state broadcast, because the
server only reads the next message once playback has finished.

Stdlib only (minimal RFC 6455 client), so it runs on the Pi without a
venv. Usage:

    python3 scripts/bench_chat_latency.py "Hola BMO, ¿qué tal?" "¿Qué hora es?"
"""

import argparse
import base64
import datetime
import json
import os
import socket
import struct
import time
from pathlib import Path

DEFAULT_MESSAGES = [
    "Hola BMO, ¿qué tal?",
    "¿Qué hora es?",
    "Cuéntame un chiste corto",
]


class WsClient:
    """Tiny text-only WebSocket client (no extensions, no fragmentation)."""

    def __init__(self, host: str, port: int, path: str):
        self.sock = socket.create_connection((host, port), timeout=120)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (
            f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\n"
            "Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(req.encode())
        resp = b""
        while b"\r\n\r\n" not in resp:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError("handshake closed")
            resp += chunk
        if b" 101 " not in resp.split(b"\r\n", 1)[0]:
            raise ConnectionError(resp.decode(errors="replace"))
        self.buf = resp.split(b"\r\n\r\n", 1)[1]

    def send_text(self, text: str) -> None:
        payload = text.encode()
        header = bytearray([0x81])
        n = len(payload)
        if n < 126:
            header.append(0x80 | n)
        elif n < 65536:
            header.append(0x80 | 126)
            header += struct.pack(">H", n)
        else:
            header.append(0x80 | 127)
            header += struct.pack(">Q", n)
        mask = os.urandom(4)
        header += mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def _read(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("socket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def recv_text(self) -> str:
        while True:
            b0, b1 = self._read(2)
            opcode = b0 & 0x0F
            n = b1 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._read(8))[0]
            data = self._read(n)
            if opcode == 0x1:
                return data.decode()
            if opcode == 0x8:
                raise ConnectionError("server closed")


def tts_log_size(path: str) -> int:
    try:
        return os.path.getsize(path)
    except OSError:
        return 0


def first_tts_done(path: str, offset: int) -> float | None:
    """Wall-clock time of the first finished `POST /tts` logged after `offset`.

    Uses the sidecar's own log timestamp (millisecond precision), so it
    is correct even when the first sentence finishes before the reply.
    """
    try:
        with open(path, "rb") as f:
            f.seek(offset)
            new = f.read().decode(errors="replace")
    except OSError:
        return None
    for line in new.splitlines():
        if "POST /tts" in line:
            try:
                stamp = datetime.datetime.strptime(line[:23], "%Y-%m-%d %H:%M:%S,%f")
            except ValueError:
                continue
            return stamp.timestamp()
    return None


def wait_idle(ws: "WsClient", timeout: float) -> None:
    """Consume state messages until BMO reports Idle (or `timeout` passes)."""
    ws.sock.settimeout(timeout)
    try:
        while True:
            data = json.loads(ws.recv_text())
            if data.get("type") == "state" and data.get("state") == "Idle":
                return
    except (socket.timeout, TimeoutError):
        print("  (warning: BMO did not return to Idle)", flush=True)
    finally:
        ws.sock.settimeout(120)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("messages", nargs="*", default=DEFAULT_MESSAGES)
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8080)
    ap.add_argument("--tts-log", default=str(Path(__file__).resolve().parent.parent / "data/logs/tts_server.log"))
    ap.add_argument("--repeat", type=int, default=1)
    ap.add_argument("--pause", type=float, default=0.5)
    args = ap.parse_args()

    ws = WsClient(args.host, args.port, "/ws")
    for _ in range(args.repeat):
        for msg in args.messages:
            offset = tts_log_size(args.tts_log)
            t0_wall = time.time()
            t0 = time.monotonic()
            ws.send_text(json.dumps({"action": "chat", "message": msg}))
            while True:
                data = json.loads(ws.recv_text())
                if data.get("type") == "chat":
                    break
            reply_s = time.monotonic() - t0
            # The server speaks one reply at a time and only reads the next
            # message after playback, so wait until the face is Idle again;
            # otherwise the next reply time includes this one's audio.
            wait_idle(ws, 60)
            t_audio = first_tts_done(args.tts_log, offset)
            audio_s = (t_audio - t0_wall) if t_audio else float("nan")
            print(
                f"{audio_s:6.2f}s first audio  {reply_s:6.2f}s full reply"
                f"  | {msg!r} -> {data.get('message', '')[:70]!r}",
                flush=True,
            )
            time.sleep(args.pause)
    ws.sock.close()


if __name__ == "__main__":
    main()
