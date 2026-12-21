#!/usr/bin/env bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The noise test: NOISE_SEED repeats and separates the broker's noise.
# Each case runs the broker in one container with a fake gNB and N fake UEs
# that send zeros, captures the first M samples of every downlink and of
# the uplink sum, and compares their hashes:
#   - the same base twice gives the same bytes on every stream;
#   - NOISE_SEED unset and NOISE_SEED=0 give the same bytes;
#   - different bases share no stream; within a run no two streams match;
#   - the power is amplitude^2 (within 5 %);
#   - the noise line names the base only when it is not 0;
#   - a base out of range is refused with exit 1.
# With OLD_IMAGE set (another build of the image), base 0 must also give
# the same bytes as that image.
#   test/noise/run.sh            IMAGE=rf-channel:latest, N=2, M=200000
set -u
cd "$(dirname "$0")"
IMAGE=${IMAGE:-rf-channel:latest} N=${N:-2} M=${M:-200000} A=0.1
OUT=$(mktemp -d)
run() {  # run <name> <image> [VAR=value ...]
    local name=$1 image=$2; shift 2
    local envs=(-e N="$N" -e M="$M" -e NOISE_AMPLITUDE_DL=$A -e NOISE_AMPLITUDE_UL=$A)
    for kv in "$@"; do envs+=(-e "$kv"); done
    docker run --rm --network none -v "$PWD:/test:ro" "${envs[@]}" \
        --entrypoint /test/inside.sh "$image" > "$OUT/$name" 2>&1
    echo "   $name: $(tail -1 "$OUT/$name")"
}
echo "noise test: $IMAGE, N=$N, M=$M, amplitude $A"
run a1 "$IMAGE"
run a2 "$IMAGE"
run z0 "$IMAGE" NOISE_SEED=0
run b1 "$IMAGE" NOISE_SEED=7
run b2 "$IMAGE" NOISE_SEED=7
run c1 "$IMAGE" NOISE_SEED=8
run p1 "$IMAGE" NOISE_SEED=7 NOISE_POOL=65536
[ -z "${OLD_IMAGE:-}" ] || run old "$OLD_IMAGE"
docker run --rm --network none -e NOISE_SEED=-1 -e GNB_TX_ADDR=tcp://a:1 -e GNB_RX_BIND=tcp://*:2 \
    -e UE_DL_BINDS=tcp://*:3 -e UE_UL_ADDRS=tcp://a:4 "$IMAGE" > "$OUT/bad" 2>&1
echo "exit $?" >> "$OUT/bad"
python3 -I - "$OUT" "$N" "$A" "${OLD_IMAGE:+old}" <<'PY'
import json, os, sys
out, n, a, old = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), sys.argv[4]
def load(name):
    lines = open(os.path.join(out, name)).read().splitlines()
    js = [l for l in lines if l.startswith("{")]
    return (json.loads(js[0]) if js else None), lines[-1]
runs = {k: load(k) for k in ["a1", "a2", "z0", "b1", "b2", "c1", "p1"] + (["old"] if old else [])}
streams = [f"ue{i + 1}" for i in range(n)] + ["ul"]
fails = []
def check(ok, what):
    print(f"   {'ok  ' if ok else 'FAIL'} {what}")
    if not ok: fails.append(what)
for k, (j, _) in runs.items():
    check(j is not None and all(s in j for s in streams), f"{k}: every stream captured")
if fails:
    print("noise test: FAIL"); sys.exit(1)
sha = lambda k: [runs[k][0][s]["sha"] for s in streams]
check(sha("a1") == sha("a2"), "base 0 twice: same bytes on every stream")
check(sha("a1") == sha("z0"), "NOISE_SEED unset and 0: same bytes")
check(sha("b1") == sha("b2"), "base 7 twice: same bytes on every stream")
check(not set(sha("a1")) & set(sha("b1")), "base 0 and 7 share no stream")
check(not set(sha("b1")) & set(sha("c1")), "base 7 and 8 share no stream")
for k in ["a1", "b1", "c1"]:
    check(len(set(sha(k))) == len(streams), f"{k}: no two streams alike")
if old:
    check(sha("a1") == sha("old"), "base 0 equals OLD_IMAGE's noise")
for k in ["a1", "b1", "p1"]:
    for s in streams:
        p = runs[k][0][s]["power"]
        check(abs(p - a * a) < 0.05 * a * a, f"{k} {s}: power {p} vs {a * a:g}")
check(runs["a1"][1] == "zmq broker noise: every sample drawn", "base 0: noise line names no base")
check(runs["b1"][1] == "zmq broker noise: every sample drawn, seed base 7", "base 7: noise line names it")
check(runs["p1"][1] == "zmq broker noise: pool of 65536 samples per source, seed base 7", "pool: noise line names it")
bad = open(os.path.join(out, "bad")).read()
check("error: NOISE_SEED must be 0 to 999999999" in bad and bad.rstrip().endswith("exit 1"), "NOISE_SEED=-1 refused, exit 1")
print("noise test:", "FAIL" if fails else "PASS")
sys.exit(1 if fails else 0)
PY
rc=$?
rm -rf "$OUT"
exit $rc
