#!/usr/bin/env python3
"""Pair and list Matter devices on BMO's controller (python-matter-server).

Runs inside the controller's container, which already has aiohttp:

  docker exec -i bmo-matter python3 - nodes < scripts/matter_ctl.py
  docker exec -i bmo-matter python3 - commission <code> < scripts/matter_ctl.py

(`podman` instead of `docker` if that is what runs bmo-matter.service.)
`commission` pairs a device with the setup code its app shows when it opens
a Matter pairing window (e.g. the ZBBridge-U's «Matter» setting); `nodes`
lists every node and endpoint with its On/Off state. Nothing is switched.
"""


import asyncio
import json
import sys

import aiohttp

URL = "ws://127.0.0.1:5580/ws"

# Matter device type ids we care about (decimal).
DEVICE_TYPES = {
    14: "aggregator", 19: "bridged node", 22: "root node",
    256: "on/off light", 257: "dimmable light", 268: "color temp light",
    269: "extended color light", 266: "on/off plug", 267: "dimmable plug",
    259: "on/off switch", 15: "generic switch", 21: "contact sensor",
    263: "occupancy sensor", 770: "temperature sensor", 775: "humidity sensor",
}


async def call(ws, command, args=None, timeout=300):
    msg_id = command
    await ws.send_json({"message_id": msg_id, "command": command, "args": args or {}})
    while True:
        msg = await asyncio.wait_for(ws.receive(), timeout)
        data = json.loads(msg.data)
        if data.get("message_id") == msg_id:
            return data


def summarize(nodes):
    for node in nodes:
        attrs = node.get("attributes", {})
        print(f"\n== node {node['node_id']} available={node.get('available')}")
        endpoints = sorted({int(k.split('/')[0]) for k in attrs})
        for ep in endpoints:
            dt = attrs.get(f"{ep}/29/0") or []  # Descriptor.DeviceTypeList
            kinds = [DEVICE_TYPES.get(d.get("0"), str(d.get("0"))) for d in dt]
            name = (attrs.get(f"{ep}/57/5") or attrs.get(f"{ep}/57/3")  # Bridged node label / product
                    or attrs.get(f"{ep}/40/5") or attrs.get(f"{ep}/40/3") or "")
            onoff = attrs.get(f"{ep}/6/0")
            state = "" if onoff is None else ("ON" if onoff else "off")
            print(f"  ep{ep:<3} {', '.join(kinds):<30} {name!s:<30} {state}")


async def main():
    async with aiohttp.ClientSession() as session:
        async with session.ws_connect(URL) as ws:
            info = await ws.receive_json()
            print("server", info.get("sdk_version"), "fabric", info.get("fabric_id"))
            if sys.argv[1] == "commission":
                res = await call(ws, "commission_with_code",
                                 {"code": sys.argv[2], "network_only": True})
                if "error_code" in res:
                    print("ERROR", res.get("error_code"), res.get("details"))
                    return
                print("commissioned node", res["result"]["node_id"])
            res = await call(ws, "get_nodes")
            summarize(res["result"])


asyncio.run(main())
