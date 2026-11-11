#!/usr/bin/env python3
"""Tiny test driver for hailo_bmo_bridge.

Sends one prompt via stdin (length-prefixed), reads the response,
exits. Used in Fase 2 to smoke-test the production shim before we
hand it to the Rust side.
"""
import struct
import sys
import os

def send(stream, text: str) -> None:
    data = text.encode("utf-8")
    stream.buffer.write(struct.pack(">I", len(data)))
    stream.buffer.write(data)
    stream.buffer.flush()

def recv(stream) -> str:
    raw_len = stream.buffer.read(4)
    if len(raw_len) < 4:
        return ""
    (n,) = struct.unpack(">I", raw_len)
    data = stream.buffer.read(n)
    if len(data) < n:
        sys.stderr.write(f"short read: expected {n}, got {len(data)}\n")
    return data.decode("utf-8", errors="replace")

PROMPT = os.environ["PROMPT"]
send(sys.stdout, PROMPT)
sys.stderr.write("---RECV---\n")
sys.stderr.flush()
resp = recv(sys.stdin)
sys.stdout.write(resp)
sys.stdout.flush()
sys.stderr.write("\n---END---\n")