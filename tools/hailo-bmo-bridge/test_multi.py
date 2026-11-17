#!/usr/bin/env python3
"""Multi-round test for hailo_bmo_bridge with proper bidirectional pipe.

Uses subprocess.Popen so we control both stdin (write) and stdout
(read) — the shell pipeline `python | shim` only wires one of the
two.
"""
import os
import struct
import subprocess
import sys
import time

def send(pipe, text: str) -> None:
    data = text.encode("utf-8")
    pipe.write(struct.pack(">I", len(data)))
    pipe.write(data)
    pipe.flush()

def recv(pipe) -> str:
    raw_len = pipe.read(4)
    if len(raw_len) < 4:
        return ""
    (n,) = struct.unpack(">I", raw_len)
    return pipe.read(n).decode("utf-8", errors="replace")

PROJECT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HEF = os.environ.get("HAILO_LLM_HEF", os.path.join(PROJECT, "models/hailo/Qwen2-1.5B-Instruct-Function-Calling-v1.hef"))
BRIDGE = os.environ.get("HAILO_BMO_BRIDGE", os.path.join(PROJECT, "tools/hailo-bmo-bridge/build/hailo_bmo_bridge"))

CHATML_SYSTEM = "<|im_start|>system\nEres BMO. Hablas español con tono cálido.<|im_end|>\n"

prompts = [
    CHATML_SYSTEM + "<|im_start|>user\nHola, ¿cómo estás?<|im_end|>\n<|im_start|>assistant\n",
    CHATML_SYSTEM + "<|im_start|>user\nY la hora, ¿me la dices?<|im_end|>\n<|im_start|>assistant\n",
]

proc = subprocess.Popen(
    [BRIDGE, HEF],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=sys.stderr,  # surface shim logs to terminal
)

for i, p in enumerate(prompts, 1):
    t0 = time.monotonic()
    send(proc.stdin, p)
    r = recv(proc.stdout)
    dt = time.monotonic() - t0
    sys.stderr.write(f"\n--- ROUND {i} ({dt:.2f}s) ---\n")
    sys.stdout.write(f"[ROUND {i}]\n{r}\n")
    sys.stdout.flush()

proc.stdin.close()
proc.wait(timeout=10)
sys.stderr.write(f"\n[shim exit code: {proc.returncode}]\n")