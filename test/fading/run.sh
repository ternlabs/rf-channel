#!/usr/bin/env bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The fading test: the factors that set_fading puts on the samples are those
# of docs/CONTRACT.md section 4. A fake gNB and two fake UEs send constants
# while schedule.json's commands run; each case captures every stream:
#   - K 1, 0.5 and 0.25, and K 1 with odd request sizes: byte-identical,
#     and equal to a separate numpy version (model.py) within 1e-4;
#   - another seed: equal to the model, and different from the first;
#   - the model's fades and correlation against the theory, over many seeds.
#   test/fading/run.sh     IMAGE=rf-channel:latest PY_IMAGE=rf-channel-ros:latest
set -u
cd "$(dirname "$0")"
IMAGE=${IMAGE:-rf-channel:latest} PY_IMAGE=${PY_IMAGE:-rf-channel-ros:latest}
CASES=${CASES:-1:11520:7 0.5:11520:7 0.25:11520:7 1:7001:7 1:11520:8}
OUT=${OUT_DIR:-$(mktemp -d)}
mkdir -p "$OUT"; chmod 777 "$OUT"
name=rf-fading-test-$$
trap 'docker rm -f $name > /dev/null 2>&1' EXIT
echo "fading test: $IMAGE, K:chunk:seed $CASES"
for c in $CASES; do
    IFS=: read -r k chunk seed <<< "$c"
    docker run -d --name $name --network none -e CLOCK_K="$k" -e FADING_SEED="$seed" \
        -e GNB_TX_ADDR=tcp://127.0.0.1:2000 -e GNB_RX_BIND=tcp://127.0.0.1:2001 \
        -e UE_DL_BINDS=tcp://127.0.0.1:2101,tcp://127.0.0.1:2102 \
        -e UE_UL_ADDRS=tcp://127.0.0.1:2201,tcp://127.0.0.1:2202 \
        -e CHANNEL_GAINS_DL=0.5,1.0 -e CHANNEL_GAINS_UL=1.0,0.25 \
        -e CHANNEL_CTRL_BIND=tcp://127.0.0.1:2300 -e REJOIN_RATE_LOG_S=0 "$IMAGE" > /dev/null || exit 2
    docker run --rm --network container:$name -v "$PWD:/test:ro" -v "$OUT:/out" --entrypoint python3 \
        "$PY_IMAGE" /test/capture.py "/out/k$k-chunk$chunk-s$seed.npz" "$chunk" || { docker logs $name | tail -5; exit 1; }
    docker rm -f $name > /dev/null
done
docker run --rm --network none -e PYTHONDONTWRITEBYTECODE=1 -v "$PWD:/test:ro" -v "$OUT:/out:ro" \
    --entrypoint python3 "$PY_IMAGE" /test/score.py /out
rc=$?
[ -n "${OUT_DIR:-}" ] || rm -rf "$OUT"
exit $rc
