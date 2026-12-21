#!/usr/bin/env bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The gain test: a gain trace sent live with set_gains comes out of the
# samples as sent. One trace is replayed at each K, its times read as
# virtual time, and for every stream the test checks:
#   - every change appears, with the exact float32 value, in order, none
#     lost and none extra, so no UE gets another UE's gain;
#   - no downlink sample is lost, repeated or moved, and a change falls
#     between two replies, never inside one;
#   - a downlink change lands within LAND_MS virtual ms of its time.
# Then again with timed changes ("at"), where every change must be on its
# exact sample on every stream, up and down, and a late one is refused.
# MODES=live skips that.
# The default trace is invented: two slow random drifts, 10 changes per
# virtual second, then single steps of up to 15 dB on one UE at a time, and
# gains sent again unchanged. TRACE=<csv> replays another (t_s,ue1_db,ue2_db).
# K=1 is real time, set with DL_THROTTLE_SPS.
#   test/gain/run.sh     IMAGE=rf-channel:latest PY_IMAGE=rf-channel-ros:latest KS="0.5 0.25"
set -u
cd "$(dirname "$0")"
IMAGE=${IMAGE:-rf-channel:latest} PY_IMAGE=${PY_IMAGE:-rf-channel-ros:latest} KS=${KS:-0.5 0.25}
MODES=${MODES:-live timed} LEAD_MS=${LEAD_MS:-50}
OUT=${OUT_DIR:-$(mktemp -d)}
mkdir -p "$OUT"; chmod 777 "$OUT"
name=rf-gain-test-$$
trap 'docker rm -f $name > /dev/null 2>&1' EXIT
if [ -n "${TRACE:-}" ]; then
    cp "$TRACE" "$OUT/trace.csv" || exit 2
else
    python3 -I - > "$OUT/trace.csv" <<'PY'
import random
rnd, db = random.Random(7), [-10.0, -10.0]
for n in range(200):
    db = [-10 + 0.97 * (d + 10) + rnd.gauss(0, 1) for d in db]
    print(f"{1 + n / 10:.3f}," + ",".join(f"{min(0, d):.4f}" for d in db))
steps = [(0, 0), (-15, 0), (-15, 0), (0, 0), (0, -15), (0, -15), (0, 0), (-7.5, 0), (-7.5, -15), (-15, 0), (0, 0)]
for n, (a, b) in enumerate(steps):
    print(f"{21.5 + n / 2:.3f},{a},{b}")
PY
fi
echo "gain test: $IMAGE, K $KS, $MODES, $(grep -c '^[0-9]' "$OUT/trace.csv") lines"
files=()
for k in $KS; do for mode in $MODES; do
    lead=(); [ "$mode" = timed ] && lead=("$LEAD_MS")
    pace=CLOCK_K=$k; [ "$k" = 1 ] && pace=DL_THROTTLE_SPS=11520000
    docker run -d --name $name --network none -e "$pace" \
        -e GNB_TX_ADDR=tcp://127.0.0.1:2000 -e GNB_RX_BIND=tcp://127.0.0.1:2001 \
        -e UE_DL_BINDS=tcp://127.0.0.1:2101,tcp://127.0.0.1:2102 \
        -e UE_UL_ADDRS=tcp://127.0.0.1:2201,tcp://127.0.0.1:2202 \
        -e CHANNEL_CTRL_BIND=tcp://127.0.0.1:2300 -e REJOIN_RATE_LOG_S=0 "$IMAGE" > /dev/null || exit 2
    docker run --rm --network container:$name -v "$PWD:/test:ro" -v "$OUT:/out" --entrypoint python3 \
        "$PY_IMAGE" /test/replay.py /out/trace.csv "/out/k$k-$mode.json" "$k" "${lead[@]}" || { docker logs $name | tail -5; exit 1; }
    docker rm -f $name > /dev/null
    files+=("/out/k$k-$mode.json")
done; done
docker run --rm --network none -e LAND_MS="${LAND_MS:-10}" -v "$PWD:/test:ro" -v "$OUT:/out:ro" \
    --entrypoint python3 "$PY_IMAGE" /test/score.py "${files[@]}"
rc=$?
[ -n "${OUT_DIR:-}" ] || rm -rf "$OUT"
exit $rc
