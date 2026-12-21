#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""Capture for the noise test: a fake gNB and N fake UEs around one broker,
all sending zeros, so what comes back is the broker's noise alone. Prints
one JSON line: for each stream (ue1 .. ueN downlink, ul), the sha256 of its
first M samples and their mean complex power.

    capture.py N M"""
import hashlib
import json
import struct
import sys
import threading

import zmq

N, M = int(sys.argv[1]), int(sys.argv[2])
CHUNK = 4096
ctx = zmq.Context()
out = {}


def serve_zeros(bind):
    s = ctx.socket(zmq.REP)
    s.bind(bind)
    while True:
        req = s.recv()
        n = struct.unpack("<i", req[:4])[0] if len(req) >= 4 else CHUNK
        s.send(bytes(8 * max(1, n)))


def pull(name, addr):
    s = ctx.socket(zmq.REQ)
    s.connect(addr)
    buf = bytearray()
    while len(buf) < 8 * M:
        s.send(struct.pack("<i", CHUNK))
        buf += s.recv()
    data = bytes(buf[: 8 * M])
    iq = struct.unpack(f"<{2 * M}f", data)
    power = sum(x * x for x in iq) / M
    out[name] = {"sha": hashlib.sha256(data).hexdigest()[:16], "power": round(power, 6)}


for i in range(N):
    threading.Thread(target=serve_zeros, args=(f"tcp://127.0.0.1:{2201 + i}",), daemon=True).start()
threading.Thread(target=serve_zeros, args=("tcp://127.0.0.1:2000",), daemon=True).start()
pulls = [threading.Thread(target=pull, args=(f"ue{i + 1}", f"tcp://127.0.0.1:{2101 + i}")) for i in range(N)]
pulls.append(threading.Thread(target=pull, args=("ul", "tcp://127.0.0.1:2001")))
for t in pulls:
    t.start()
for t in pulls:
    t.join(timeout=60)
print(json.dumps(out, sort_keys=True), flush=True)
