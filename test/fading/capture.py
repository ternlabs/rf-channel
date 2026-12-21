#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""Capture the fading of a running broker. A fake gNB and two fake UEs, no radio.

The gNB sends 1, so a UE receives its own factor (times its gain). UE 1 sends
1 on even samples and UE 2 sends 2 on odd ones, zeros between, so the uplink
sum carries both factors apart. The commands of schedule.json are sent: the
first half before the stream starts, the rest 50 virtual ms ahead.

    capture.py OUT CHUNK    the first M samples of each stream: the SHA-256 of
                            all of them, and every STEPth one (as cf32)
"""
import hashlib
import json
import os
import struct
import sys
import threading
import time

import numpy as np
import zmq

OUT, CHUNK = sys.argv[1], int(sys.argv[2])
plan = json.load(open(os.path.join(os.path.dirname(__file__), "schedule.json")))
M, STEP, LEAD = plan["samples"], plan["step"], 576000
ctx = zmq.Context()
head = [0]
streams = {}


def count(req):
    n = struct.unpack("<i", req[:4])[0] if len(req) >= 4 else 0
    return n if n > 0 else CHUNK


def gnb_tx():
    s = ctx.socket(zmq.REP)
    s.bind("tcp://127.0.0.1:2000")
    ones = np.ones(1 << 20, "<c8").tobytes()
    while True:
        n = min(1 << 20, count(s.recv()))
        s.send(ones[: 8 * n])
        head[0] += n


def ue_tx(i):
    s = ctx.socket(zmq.REP)
    s.bind(f"tcp://127.0.0.1:{2201 + i}")
    full = np.zeros(65538, "<c8")
    full[i::2] = 1 + i
    full, pos = full.tobytes(), 0
    while True:
        n = min(65536, count(s.recv()))
        s.send(full[8 * (pos % 2): 8 * (pos % 2 + n)])
        pos += n


def capture(name, port):
    s = ctx.socket(zmq.REQ)
    s.connect(f"tcp://127.0.0.1:{port}")
    pos, sha, kept = 0, hashlib.sha256(), []
    while pos < M:
        ask = CHUNK
        if name == "ul":   # a gNB receives no faster than it sends
            while head[0] <= pos:
                time.sleep(0.0002)
            ask = min(CHUNK, head[0] - pos)
        s.send(struct.pack("<i", ask))
        raw = s.recv()[: 8 * (M - pos)]
        sha.update(raw)
        kept.append(np.frombuffer(raw, "<c8")[-pos % STEP:: STEP])
        pos += len(raw) // 8
    streams[name] = (sha.hexdigest(), np.concatenate(kept))
    while True:   # keep the other streams moving
        s.send(struct.pack("<i", CHUNK))
        s.recv()


ctl = ctx.socket(zmq.REQ)
ctl.setsockopt(zmq.RCVTIMEO, 5000)
ctl.connect("tcp://127.0.0.1:2300")


def ask(cmd):
    ctl.send_json({"cmd": "set_fading", **cmd})
    r = ctl.recv_json()
    if not r["ok"] or r["at"] != -(-cmd["at"] // 256) * 256:
        raise SystemExit(f"capture: {cmd} -> {r}")


cmds = plan["commands"]
half = len(cmds) // 2
for c in cmds[:half]:
    ask(c)
for f, a in [(ue_tx, (0,)), (ue_tx, (1,)), (capture, ("dl1", 2101)), (capture, ("dl2", 2102)), (capture, ("ul", 2001))]:
    threading.Thread(target=f, args=a, daemon=True).start()
time.sleep(0.5)
threading.Thread(target=gnb_tx, daemon=True).start()
for c in cmds[half:]:
    while head[0] < c["at"] - LEAD:
        time.sleep(0.002)
    ask(c)
end = time.time() + 120
while len(streams) < 3 and time.time() < end:
    time.sleep(0.05)
if len(streams) < 3:
    raise SystemExit(f"capture: only {sorted(streams)} finished")
np.savez(OUT, **{k: v[1] for k, v in streams.items()}, **{f"sha_{k}": v[0] for k, v in streams.items()})
