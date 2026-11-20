#!/usr/bin/env python3
"""Read or set the XVF3800 (ReSpeaker 4-mic array) gain parameters over USB.

Only the gain-related parameters BMO tunes are exposed. Writes change the
running configuration only; unplugging the array (or `reboot`) restores the
defaults unless `save` is used, which writes the current values to flash.

Usage:
  xvf3800_ctl.py show
  xvf3800_ctl.py set NAME VALUE
  xvf3800_ctl.py reboot | save
Protocol and ids from Seeed's reSpeaker_XVF3800_USB_4MIC_ARRAY host control.
"""

from __future__ import annotations

import struct
import sys
import time

import usb.core
import usb.util

VID, PID = 0x2886, 0x001A
STATUS_OK, STATUS_RETRY = 0, 64
# name: (resource id, command id, value count, struct format)
PARAMS = {
    "AUDIO_MGR_MIC_GAIN": (35, 0, 1, "f"),
    "AEC_ASROUTONOFF": (33, 35, 1, "i"),
    "AEC_ASROUTGAIN": (33, 36, 1, "f"),
    "PP_AGCONOFF": (17, 10, 1, "i"),
    "PP_AGCMAXGAIN": (17, 11, 1, "f"),
    "PP_AGCDESIREDLEVEL": (17, 12, 1, "f"),
    "PP_AGCGAIN": (17, 13, 1, "f"),
    "PP_MIN_NS": (17, 21, 1, "f"),
    "PP_MIN_NN": (17, 22, 1, "f"),
    "AEC_HPFONOFF": (33, 1, 1, "i"),
}
COMMANDS = {"reboot": (48, 7), "save": (48, 9)}
VENDOR_OUT = usb.util.CTRL_OUT | usb.util.CTRL_TYPE_VENDOR | usb.util.CTRL_RECIPIENT_DEVICE
VENDOR_IN = usb.util.CTRL_IN | usb.util.CTRL_TYPE_VENDOR | usb.util.CTRL_RECIPIENT_DEVICE


def read(dev, name: str) -> tuple:
    """Read one parameter, retrying while the device is busy."""
    resid, cmdid, count, fmt = PARAMS[name]
    for _ in range(100):
        reply = dev.ctrl_transfer(VENDOR_IN, 0, 0x80 | cmdid, resid, count * 4 + 1, 1000)
        if reply[0] == STATUS_OK:
            return struct.unpack("<" + fmt * count, bytes(reply[1:]))
        if reply[0] != STATUS_RETRY:
            raise RuntimeError(f"{name}: status {reply[0]}")
        time.sleep(0.01)
    raise RuntimeError(f"{name}: device kept asking to retry")


def write(dev, name: str, value: float) -> None:
    """Write one single-value parameter."""
    resid, cmdid, _count, fmt = PARAMS[name]
    payload = struct.pack("<" + fmt, int(value) if fmt == "i" else float(value))
    dev.ctrl_transfer(VENDOR_OUT, 0, cmdid, resid, payload, 1000)


def main() -> int:
    """Run one command from argv."""
    dev = usb.core.find(idVendor=VID, idProduct=PID)
    if dev is None:
        print("XVF3800 not found", file=sys.stderr)
        return 1
    args = sys.argv[1:]
    try:
        if args == ["show"]:
            for name in PARAMS:
                print(f"{name:<20} {', '.join(f'{v:g}' for v in read(dev, name))}")
        elif len(args) == 3 and args[0] == "set" and args[1] in PARAMS:
            write(dev, args[1], float(args[2]))
            print(f"{args[1]:<20} {', '.join(f'{v:g}' for v in read(dev, args[1]))}")
        elif len(args) == 1 and args[0] in COMMANDS:
            resid, cmdid = COMMANDS[args[0]]
            dev.ctrl_transfer(VENDOR_OUT, 0, cmdid, resid, b"\x01", 1000)
        else:
            print(__doc__, file=sys.stderr)
            return 2
    finally:
        usb.util.dispose_resources(dev)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
