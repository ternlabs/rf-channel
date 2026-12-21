#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The clock test. Needs the images rf-channel and rf-channel-ros
# (`make image ros-image`). Runs:
#   K = 1.0 and K = 0.5, each side on its own clock topic
#   control: K = 0.5 with both sides on /clock (locality must then fail)
# and prints numbered verdicts:
#   1 /clock only goes up and stays on the tick grid (both sides)
#   2 measured K within 5 % of CLOCK_K
#   3 a use_sim_time timer fires at its rate in virtual time (within 5 %)
#   4 locality: a side's clock topic has endpoints on that side only
#   5 control: with one shared /clock, check 4 does fail
#   6 stock timers (talker 1 Hz, cam2image 5 Hz): which clock they follow
#     (a report, not a pass/fail: a wall timer does not follow /clock)
# Logs: $OUT (default ./clock-test-out).
set -u
cd "$(dirname "$0")"
OUT=${OUT:-$PWD/clock-test-out}
mkdir -p "$OUT"
export DURATION_S=${DURATION_S:-20}

run() { # name K clockA clockB
    local name=$1
    export CLOCK_K=$2 CLOCK_A=$3 CLOCK_B=$4
    docker compose down -t 2 >/dev/null 2>&1
    docker compose up -d gnb broker >/dev/null 2>&1
    sleep 1
    docker compose up side_a side_b >/dev/null 2>&1
    docker compose logs --no-color --no-log-prefix side_a > "$OUT/$name.a.log"
    docker compose logs --no-color --no-log-prefix side_b > "$OUT/$name.b.log"
    docker compose logs --no-color --no-log-prefix broker > "$OUT/$name.broker.log"
    docker compose down -t 2 >/dev/null 2>&1
    echo "ran $name (K=$2)"
}

run k1 1.0 /a/clock /b/clock
run k05 0.5 /a/clock /b/clock
run ctl 0.5 /clock /clock

python3 - "$OUT" <<'PY'
import json, sys, os
out = sys.argv[1]
def probe(name, side):
    for line in open(os.path.join(out, f"{name}.{side}.log")):
        if line.startswith("clock_probe "):
            return json.loads(line[len("clock_probe "):])
    return None
K = {"k1": 1.0, "k05": 0.5, "ctl": 0.5}
P = {(n, s): probe(n, s) for n in K for s in "ab"}
missing = [k for k, v in P.items() if v is None]
if missing:
    print(f"FAIL no probe result from {missing}"); sys.exit(1)
ok_all = True
def verdict(num, ok, text):
    global ok_all
    ok_all &= ok
    print(f"{num} {'PASS' if ok else 'FAIL'} {text}")

runs = ["k1", "k05"]
c = [(n, s, P[n, s]["clock"]) for n in runs for s in "ab"]
verdict(1, all(x["n"] > 0 and x["back_steps"] == 0 and x["off_grid"] == 0 for _, _, x in c),
        "clock up and on grid: " + ", ".join(
            f"{n}.{s} n={x['n']} back={x['back_steps']} off={x['off_grid']}" for n, s, x in c))
verdict(2, all(x["k"] and abs(x["k"] / K[n] - 1) <= 0.05 for n, _, x in c),
        "K: " + ", ".join(f"{n}.{s} {x['k']:.4f} (set {K[n]})" for n, s, x in c if x["k"]))
t = [(n, s, P[n, s]["timer"]) for n in runs for s in "ab"]
verdict(3, all(x["per_virtual_s"] and abs(x["per_virtual_s"] / x["hz_set"] - 1) <= 0.05 for _, _, x in t),
        "ROS-time timer: " + ", ".join(
            f"{n}.{s} {x['per_virtual_s']:.2f}/virtual s (set {x['hz_set']:g})" for n, s, x in t if x["per_virtual_s"]))

def local(p, side):
    """Every endpoint on the side's clock topic is on the side; no endpoint
    of this side on the other side's topic."""
    g = p["graph"]
    own = g[p["clock_topic"]]
    other = g.get(f"/{'b' if side == 'a' else 'a'}/clock", {"pub": [], "sub": []})
    mine = all(e.startswith(f"/{side}/") for e in own["pub"] + own["sub"]) and own["pub"]
    leak = [e for e in other["pub"] + other["sub"] if e.startswith(f"/{side}/")]
    return bool(mine) and not leak, own
loc = [(n, s, *local(P[n, s], s)) for n in runs for s in "ab"]
verdict(4, all(ok for _, _, ok, _ in loc),
        "locality: " + "; ".join(f"{n}.{s} {P[n, s]['clock_topic']} pub={o['pub']}" for n, s, _, o in loc))
ctl = [local(P["ctl", s], s) for s in "ab"]
verdict(5, not any(ok for ok, _ in ctl),
        "control (shared /clock) breaks locality: pub=" + str(ctl[0][1]["pub"]) +
        f", back steps a={P['ctl','a']['clock']['back_steps']} b={P['ctl','b']['clock']['back_steps']}")
nominal = {"chatter": 1.0, "image": 5.0}
lines = []
for n in runs:
    for s in "ab":
        for topic, x in P[n, s]["counted"].items():
            base = topic.rsplit("/", 1)[-1]
            pw, pv = x["per_wall_s"], x["per_virtual_s"]
            if not pw or not pv:
                lines.append(f"{n}.{s} {base} no messages"); continue
            follows = "wall" if abs(pw / nominal[base] - 1) < abs(pv / nominal[base] - 1) else "virtual"
            lines.append(f"{n}.{s} {base} {pw:.2f}/wall s {pv:.2f}/virtual s -> {follows}")
print("6 REPORT stock timers: " + "; ".join(lines))
print("clock test:", "PASS" if ok_all else "FAIL")
sys.exit(0 if ok_all else 1)
PY
