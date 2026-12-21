#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""Score the replays of one gain trace at two or more K: score.py OUT...

Timed replays (LEAD_MS) must have every change on its exact sample, on every
stream. So two of them agree to the sample, whatever their K."""
import json
import os
import sys

import numpy as np

# A change may land this far (virtual ms) from its time in the trace. Landing a
# little early is normal: the gNB's stream, which sets the time, runs ahead of
# what the UEs have read.
LAND_MS = float(os.environ.get("LAND_MS", "10"))
fails = []


def check(ok, what):
    print(f"   {'ok  ' if ok else 'FAIL'} {what}")
    if not ok:
        fails.append(what)


land = {}
for path in sys.argv[1:]:
    r = json.load(open(path))
    k, ms, timed = r["k"], r["srate"] / 1000, r["lead_ms"] is not None
    print(f"   K={k}, " + (f"timed, sent {r['lead_ms']:g} ms ahead" if timed else "live"))
    check(abs(r["pace"] / k - 1) < 0.05 and all(r["up"]), f"K={k}: pace {r['pace']:.4f}, every leg up")
    if timed:
        late = r["late"]
        check(not late["ok"] and "too late" in late["error"], f"K={k}: a late command is refused: {late}")
    for name, s in sorted(r["streams"].items()):
        ue = int(name[-1]) - 1
        want, last = [], float(np.float32(1))
        for x in r["sets"]:
            g = float(np.float32(x["gain"][ue]))
            if g != last:
                want.append((x, g))
            last = g
        seen = s["changes"][1:]   # the first entry is the start value
        same = s["changes"][0][1] == 1.0 and [v for _, v in seen] == [g for _, g in want]
        check(same, f"K={k} {name}: {len(seen)} changes seen, {len(want)} asked: exact values, in order")
        if timed:
            off = [p - x["at"] for (p, _), (x, _) in zip(seen, want)] if same else []
            check(same and not any(off), f"K={k} {name}: {len(off)} changes, {sum(map(bool, off))} off their exact sample"
                  + (f", by up to {max(map(abs, off))}" if any(off) else ""))
            if name.startswith("dl"):
                check(s["misplaced"] == 0, f"K={k} {name}: {s['samples']} samples, {s['misplaced']} out of place")
                check(s["inside"] > 0 or not want, f"K={k} {name}: {s['inside']} changes fall inside a reply")
        elif name.startswith("dl"):
            check(s["misplaced"] == 0 and s["inside"] == 0,
                  f"K={k} {name}: {s['samples']} samples, {s['misplaced']} out of place, {s['inside']} changes inside a reply")
            if same and want:
                e = np.array([p / ms - x["t"] * 1000 for (p, _), (x, _) in zip(seen, want)])
                land.setdefault(name, {})[k] = e
                check(np.abs(e).max() <= LAND_MS,
                      f"K={k} {name}: lands {np.median(e):+.2f} virtual ms from its time, "
                      f"{e.min():+.2f} to {e.max():+.2f} (limit {LAND_MS:g})")
for name, by in land.items():
    ks = sorted(by)
    for k in ks[1:]:
        d = np.abs(by[k] - by[ks[0]])
        print(f"   info {name}: K={ks[0]} against K={k}: changes land up to {d.max():.2f} virtual ms apart, "
              f"{int((d == 0).sum())} of {len(d)} on the same sample")
print("gain test:", "FAIL" if fails else "PASS")
sys.exit(bool(fails))
