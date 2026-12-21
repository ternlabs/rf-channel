#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""Replay a gain trace through a running broker, and find every change in
the samples that come out. A fake gNB and two fake UEs, no radio.

The gNB sends I = 1 and Q = the sample's stream position (mod 2^20, scaled),
so a UE reads its own gain from I and the true position from Q. UE 1 sends
(1, 0) and UE 2 (0, 1), so the uplink sum carries gain 1 on I and gain 2 on
Q. Each line of the trace is sent with set_gains when the downlink stream
reaches its t (virtual time is the stream position; counted here, so a
broker without get_clock can be tested too).

With LEAD_MS the changes are timed: each is sent that many virtual ms early,
with "at" set to its sample. The samples are moved off the 1 ms grid, so they
fall inside replies. At the end, a command for a sample long gone must be
refused and change nothing.

    replay.py TRACE OUT K [LEAD_MS]   TRACE: csv, t_s,ue1_db,ue2_db (<= 0 dB)
"""
import json
import queue
import struct
import sys
import threading
import time

import numpy as np
import zmq

TRACE, OUT, K, SRATE = sys.argv[1], sys.argv[2], float(sys.argv[3]), 11.52e6
LEAD_MS = float(sys.argv[4]) if len(sys.argv) > 4 else None
CHUNK, PERIOD = 11520, 1 << 20
ctx = zmq.Context()
stop = threading.Event()
head = [0]   # downlink samples sent so far
got = {}
ul_short = [0]   # most samples an uplink reply left out
paired = queue.Queue()   # one uplink request per downlink chunk sent


def count(req):
    n = struct.unpack("<i", req[:4])[0] if len(req) >= 4 else 0
    return n if n > 0 else CHUNK


def gnb_tx():
    s = ctx.socket(zmq.REP)
    s.bind("tcp://127.0.0.1:2000")
    pos = 0
    while True:
        n = count(s.recv())
        iq = np.ones(2 * n, "<f4")
        iq[1::2] = (np.arange(pos, pos + n) % PERIOD) / PERIOD
        s.send(iq.tobytes())
        pos += n
        head[0] = pos
        paired.put(n)


def ue_tx(i):
    s = ctx.socket(zmq.REP)
    s.bind(f"tcp://127.0.0.1:{2201 + i}")
    full = np.zeros(2 * 65536, "<f4")
    full[i::2] = 1
    full = full.tobytes()
    while True:
        s.send(full[: 8 * min(65536, count(s.recv()))])


def changes(rec, pos, col):
    """Append (position, value) wherever the column takes a new value."""
    at = np.flatnonzero(col[1:] != col[:-1]) + 1
    if not rec or rec[-1][1] != float(col[0]):
        rec.append((pos, float(col[0])))
    rec.extend((pos + int(k), float(col[k])) for k in at)
    return len(at)


def ue_rx(i):
    s = ctx.socket(zmq.REQ)
    s.connect(f"tcp://127.0.0.1:{2101 + i}")
    r = got[f"dl{i + 1}"] = {"changes": [], "misplaced": 0, "inside": 0, "samples": 0}
    pos = 0
    while not stop.is_set():
        s.send(struct.pack("<i", CHUNK))
        iq = np.frombuffer(s.recv(), "<f4")
        g, n = iq[0::2], len(iq) // 2
        r["inside"] += changes(r["changes"], pos, g)
        want = np.arange(pos, pos + n) % PERIOD
        r["misplaced"] += int(np.count_nonzero(np.rint(iq[1::2].astype("f8") / g * PERIOD) != want))
        pos += n
        r["samples"] = pos


def gnb_rx():
    s = ctx.socket(zmq.REQ)
    s.connect("tcp://127.0.0.1:2001")
    a, b = (got.setdefault(f"ul{i}", {"changes": []}) for i in (1, 2))
    pos = due = 0
    while not stop.is_set():
        if pos >= due:
            due += paired.get()
        s.send(struct.pack("<i", due - pos))   # a reply may hold less than asked
        iq = np.frombuffer(s.recv(), "<f4")
        changes(a["changes"], pos, iq[0::2])
        changes(b["changes"], pos, iq[1::2])
        pos += len(iq) // 2
        ul_short[0] = max(ul_short[0], due - pos)


trace = []
for line in open(TRACE):
    if line[:1].isdigit():
        t, *db = (float(x) for x in line.split(","))
        trace.append((t, [10 ** (d / 20) for d in db]))

# The UEs ask before the gNB has anything, so each stream starts at sample 0.
for f, a in [(ue_tx, (0,)), (ue_tx, (1,)), (ue_rx, (0,)), (ue_rx, (1,)), (gnb_rx, ())]:
    threading.Thread(target=f, args=a, daemon=True).start()
time.sleep(0.5)
threading.Thread(target=gnb_tx, daemon=True).start()

ctl = ctx.socket(zmq.REQ)
ctl.setsockopt(zmq.RCVTIMEO, 5000)
ctl.connect("tcp://127.0.0.1:2300")


def ask(**req):
    ctl.send_json(req)
    r = ctl.recv_json()
    if not r["ok"]:
        raise SystemExit(f"replay: {r}")
    return r


sets = []
first = (head[0], time.time())
for n, (t, g) in enumerate(trace):
    at = {} if LEAD_MS is None else {"at": round(t * SRATE) + 1 + 997 * n % CHUNK}
    while True:
        before = head[0]
        wait = t - (LEAD_MS or 0) / 1000 - before / SRATE
        if wait <= 0:
            break
        time.sleep(min(0.2, max(0.0002, wait / K * 0.9)))
    ask(cmd="set_gains", dl=g, ul=g, **at)
    sets.append({"t": t, "gain": g, "before": before, "after": head[0], **at})
time.sleep((0.5 + (LEAD_MS or 0) / 1000) / K)
late = None
if LEAD_MS is not None:
    ctl.send_json({"cmd": "set_gains", "at": sets[0]["at"], "dl": [0.5, 0.5], "ul": [0.5, 0.5]})
    late = ctl.recv_json()
    time.sleep(0.2 / K)   # long enough to see it in the samples, were it applied
last, state = (head[0], time.time()), ask(cmd="get_state")
stop.set()
time.sleep(0.3)
json.dump({"srate": SRATE, "k": K, "lead_ms": LEAD_MS, "late": late, "ul_short": ul_short[0], "sets": sets, "streams": got,
           "pace": (last[0] - first[0]) / SRATE / (last[1] - first[1]),
           "up": state["ue_dl_up"] + state["ue_ul_up"]}, open(OUT, "w"))
