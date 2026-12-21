#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The Gazebo test. Needs the images rf-channel, rf-channel-ros
# and rf-channel-gz (`make gz-image`). Runs the same velocity script on
# vehicle_blue (stock diff_drive world, no radio):
#   k05  K = 0.5,  Gazebo paused and stepped by gz_stepper
#   k025 K = 0.25, the same
#   ctl  K = 0.25, Gazebo free-running in real time (-r), no stepper
# and prints numbered verdicts:
#   1 Gazebo never ahead of the broker's clock (stepped runs)
#   2 lag behind the clock: p99 <= 50 ms and max <= 200 ms virtual
#   3 the same pose at K = 0.5 and 0.25 (within 0.05 m and 0.05 rad),
#     and the robot moved more than 1 m
#   4 control: free-running Gazebo gives a different pose (> 0.2 m or rad)
# Logs: $OUT (default ./gz-test-out).
set -u
cd "$(dirname "$0")"
OUT=${OUT:-$PWD/gz-test-out}
mkdir -p "$OUT"

run() { # name K stepped(1|0)
    local name=$1 svcs="gnb broker gz"
    export CLOCK_K=$2 GZ_FLAGS=
    if [ "$3" = 1 ]; then svcs="$svcs stepper"; else GZ_FLAGS=-r; fi
    docker compose down -t 2 >/dev/null 2>&1
    docker compose up -d $svcs >/dev/null 2>&1
    docker compose run --rm side > "$OUT/$name.side.log" 2>&1
    docker compose stop -t 10 stepper >/dev/null 2>&1
    docker compose logs --no-color --no-log-prefix stepper > "$OUT/$name.stepper.log"
    docker compose logs --no-color --no-log-prefix gz > "$OUT/$name.gz.log"
    docker compose down -t 2 >/dev/null 2>&1
    echo "ran $name (K=$2, stepped=$3)"
}

run k05 0.5 1
run k025 0.25 1
run ctl 0.25 0

python3 - "$OUT" <<'PY'
import json, math, sys, os
out = sys.argv[1]
def result(name, what):
    for line in open(os.path.join(out, f"{name}.{what}.log")):
        if line.startswith(what.replace("side", "drive_check").replace(
                "stepper", "gz_stepper") + " "):
            return json.loads(line.split(" ", 1)[1])
    return None
D = {n: result(n, "side") for n in ("k05", "k025", "ctl")}
S = {n: result(n, "stepper") for n in ("k05", "k025")}
missing = [n for n, v in list(D.items()) + list(S.items()) if not v]
if missing or not all(d.get("ok") for d in D.values()):
    print(f"FAIL missing or failed result from {missing or list(D)}"); sys.exit(1)
ok_all = True
def verdict(num, ok, text):
    global ok_all
    ok_all &= ok
    print(f"{num} {'PASS' if ok else 'FAIL'} {text}")
def diff(a, b):
    dyaw = math.atan2(math.sin(a["yaw"] - b["yaw"]), math.cos(a["yaw"] - b["yaw"]))
    return math.hypot(a["x"] - b["x"], a["y"] - b["y"]), abs(dyaw)

verdict(1, all(s["leads"] == 0 and s["caught_up"] and not s["void"] for s in S.values()),
        "Gazebo never ahead: " + ", ".join(
            f"{n} leads {s['leads']} over {s['lag_ms']['n']} reads" for n, s in S.items()))
verdict(2, all(s["lag_ms"]["p99"] <= 50 and s["lag_ms"]["max"] <= 200 for s in S.values()),
        "lag (virtual ms): " + ", ".join(
            f"{n} p50 {s['lag_ms']['p50']:.1f} p99 {s['lag_ms']['p99']:.1f} "
            f"max {s['lag_ms']['max']:.1f}" for n, s in S.items()))
a, b = D["k05"], D["k025"]
dp, dy = diff(a, b)
moved = math.hypot(a["x"], a["y"])
verdict(3, dp <= 0.05 and dy <= 0.05 and moved > 1.0,
        f"same pose: K=0.5 ({a['x']:.3f}, {a['y']:.3f}, {a['yaw']:.3f}) vs "
        f"K=0.25 ({b['x']:.3f}, {b['y']:.3f}, {b['yaw']:.3f}): "
        f"{dp * 1000:.1f} mm, {dy * 1000:.1f} mrad; moved {moved:.2f} m")
c = D["ctl"]
cp, cy = diff(c, b)
verdict(4, cp > 0.2 or cy > 0.2,
        f"control (free-running) differs: ({c['x']:.3f}, {c['y']:.3f}, {c['yaw']:.3f}), "
        f"{cp:.2f} m, {cy:.2f} rad from the stepped K=0.25 run")
print(f"Gazebo test: {'PASS' if ok_all else 'FAIL'}")
sys.exit(0 if ok_all else 1)
PY
