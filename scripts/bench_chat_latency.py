#!/usr/bin/env python3
"""Measure BMO web-chat latency end to end through the `/ws` WebSocket.

For each message it records:
  * reply_s: time from sending the chat message to receiving the
    `{"type": "chat"}` reply (router + LLM + tools);
  * tts_s:   time from the reply until the TTS sidecar logs the finished
    `POST /tts` (or the first streamed chunk, see `--tts-log`);
  * total_s: reply_s + tts_s, i.e. when BMO can start speaking.

After each reply it waits for the `Idle` state broadcast, because the
server only reads the next message once playback has finished.

Stdlib only (minimal RFC 6455 client), so it runs on the Pi without a
venv. Usage:

    python3 scripts/bench_chat_latency.py "Hola BMO, ¿qué tal?" "¿Qué hora es?"
"""

import argparse
import base64
import json
import os
import socket
import struct
import time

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


def wait_tts(path: str, offset: int, timeout: float) -> float | None:
    """Wait until the TTS log shows a finished request after `offset`."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with open(path, "rb") as f:
                f.seek(offset)
                new = f.read().decode(errors="replace")
        except OSError:
            new = ""
        if "POST /tts" in new or "first audio chunk" in new:
            return time.monotonic()
        time.sleep(0.05)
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
    ap.add_argument("--tts-log", default="/home/bmo/bmo-ai/data/logs/tts_server.log")
    ap.add_argument("--repeat", type=int, default=1)
    ap.add_argument("--pause", type=float, default=0.5)
    args = ap.parse_args()

    ws = WsClient(args.host, args.port, "/ws")
    rows = []
    for _ in range(args.repeat):
        for msg in args.messages:
            offset = tts_log_size(args.tts_log)
            t0 = time.monotonic()
            ws.send_text(json.dumps({"action": "chat", "message": msg}))
            while True:
                data = json.loads(ws.recv_text())
                if data.get("type") == "chat":
                    break
            t_reply = time.monotonic()
            t_tts = wait_tts(args.tts_log, offset, 60)
            reply_s = t_reply - t0
            tts_s = (t_tts - t_reply) if t_tts else float("nan")
            rows.append((msg, reply_s, tts_s, data.get("message", "")))
            print(
                f"{reply_s:6.2f}s reply  {tts_s:6.2f}s tts  {reply_s + tts_s:6.2f}s total"
                f"  | {msg!r} -> {data.get('message', '')[:70]!r}",
                flush=True,
            )
            # The server speaks one reply at a time and only reads the next
            # message after playback, so wait until the face is Idle again;
            # otherwise the next reply time includes this one's audio.
            wait_idle(ws, 60)
            time.sleep(args.pause)
    ws.sock.close()


if __name__ == "__main__":
    main()
