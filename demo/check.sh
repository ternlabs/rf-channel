#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The demo check: run the demo (compose.yml) from a clean stack at K_A, then
# at K_B, and score both runs (score.py: verdicts 1 to 7, INFO lines).
#
#   demo/check.sh      # 2 phones, K_A=0.5, K_B=0.25
#   N=3 demo/check.sh  # 3 phones, the same speeds
#
# The load: once every phone is up, iperf3 sends UDP over each phone's
# session for LOAD_S virtual s, LOAD_UL bit/s up and LOAD_DL bit/s down per
# phone (virtual rates: the wall rate is that times K), and the drives start
# LOAD_LEAD_S into it (10 virtual s, so the start-up burst of the load and
# the drives do not land in one pace window). LOAD=0 runs without it, the
# drives as soon as they can.
# The broker's noise and NOISE_SEED come from compose.yml (same at both K).
#
# BEARERS=3 (default) gives each phone two flows beside the default one:
# commands (UDP 5300, 5QI 5) and ROS 2 discovery (5QI 6), mongo-init/. An
# older phone (rust-ue v0.2.1) needs BEARERS=1.
#
# Exit 0 all PASS, 1 a FAIL, 2 VOID (a part fell behind the clock: the run
# says nothing either way). RUN_DIR keeps every log (default
# check-out/<time>). The images come from compose.yml's build links; on
# a first run `docker compose -f demo/compose.yml build` compiles the gNB.
set -uo pipefail
# One full stack per machine at a time. If a scripts/machine_lock.sh is present
# (not part of the published files), it is taken and held until exit.
lock="$(dirname "$0")/../scripts/machine_lock.sh"
case ${MACHINE_LOCK:-on} in off) ;; *) [ -r "$lock" ] && { . "$lock"; machine_lock stack || exit; } ;; esac
cd "$(dirname "$0")"
N=${N:-2} K_A=${K_A:-0.5} K_B=${K_B:-0.25}
RUN_DIR=${RUN_DIR:-$PWD/../check-out/$(date -u +%Y%m%d-%H%M%S)}
ATTACH_WALL_S=${ATTACH_WALL_S:-60}   # per phone, in virtual s: scaled by 1/K below
DRIVE_WALL_S=${DRIVE_WALL_S:-120}    # the same, for all drives after attach
LOAD=${LOAD:-1} LOAD_S=${LOAD_S:-30} LOAD_LEAD_S=${LOAD_LEAD_S:-10}
LOAD_UL=${LOAD_UL:-1000000} LOAD_DL=${LOAD_DL:-2000000}
DRIVE_GO=; [ "$LOAD" = 1 ] && DRIVE_GO=/tmp/drive_go
[ "$N" = 2 ] || [ "$N" = 3 ] || { echo "check: N is 2 or 3" >&2; exit 2; }
mkdir -p "$RUN_DIR"
log() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" | tee -a "$RUN_DIR/check.log"; }

prof=(); [ "$N" = 3 ] && prof=(--profile n3)
dc() { docker compose "${prof[@]}" "$@"; }
c() { docker compose "${prof[@]}" ps -aq "$1"; }   # a service's container id
wall() { awk -v s="$1" -v k="$K" 'BEGIN { printf "%d", s / k + 0.5 }'; }

load_start() {   # OUT: iperf3 servers in dn, clients in the sides, then the drives' go
    local i t ul dl
    t=$(wall "$LOAD_S")
    ul=$(awk -v r="$LOAD_UL" -v k="$K" 'BEGIN { printf "%d", r * k }')
    dl=$(awk -v r="$LOAD_DL" -v k="$K" 'BEGIN { printf "%d", r * k }')
    for i in $(seq 1 "$N"); do
        docker exec -d "$(c dn)" iperf3 -s -1 -p "520$i"
        docker exec -d "$(c dn)" iperf3 -s -1 -p "521$i"
    done
    sleep 1
    load_pids=()
    for i in $(seq 1 "$N"); do
        docker exec "$(c side$i)" timeout $((t + 30)) iperf3 -c 10.45.0.1 -B "10.45.0.1$i" -p "520$i" \
            -u -b "$ul" -l 1200 -t "$t" -J > "$1/iperf_ul$i.json" 2> "$1/iperf_ul$i.err" &
        load_pids+=($!)
        docker exec "$(c side$i)" timeout $((t + 30)) iperf3 -c 10.45.0.1 -B "10.45.0.1$i" -p "521$i" \
            -u -b "$dl" -l 1200 -t "$t" -J -R > "$1/iperf_dl$i.json" 2> "$1/iperf_dl$i.err" &
        load_pids+=($!)
    done
    log "K=$K: load on for $t wall s, $ul bit/s up and $dl bit/s down per phone (wall)"
    sleep "$(wall "$LOAD_LEAD_S")"
    docker exec "$(c dn)" touch "$DRIVE_GO"
}

one_run() {   # K OUT
    K=$1 out=$2
    mkdir -p "$out"
    local i dl="" ul="" expect="gazebo,side_dn/bridge,side_dn/probe" ues=""
    for i in $(seq 1 "$N"); do
        dl+="${dl:+,}tcp://10.63.1.5:210$i"; ul+="${ul:+,}tcp://10.63.1.2$i:2001"
        expect+=",side_r$i/bridge,side_r$i/probe"; ues+="${ues:+,}$i"
    done
    export N CLOCK_K=$K UE_DL_BINDS=$dl UE_UL_ADDRS=$ul EXPECT=$expect UES=$ues DRIVE_WALL_S DRIVE_GO
    load_pids=()
    log "K=$K: clean start, N=$N"
    docker compose --profile n3 down -v -t 5 > /dev/null 2>&1
    if ! dc up -d > "$out/compose-up.log" 2>&1; then
        log "K=$K: docker compose up failed (see compose-up.log)"; return 1
    fi

    local t=0 lim; lim=$(wall $((ATTACH_WALL_S * N)))
    until [ "$(for i in $(seq 1 "$N"); do docker logs "$(c ue$i)" 2>&1 | grep -c '^tun up'; done | grep -c '^[1-9]')" = "$N" ]; do
        [ "$t" -ge "$lim" ] && { log "K=$K: not every phone attached in $lim wall s"; break; }
        sleep 2; t=$((t + 2))
    done
    log "K=$K: attach wait over after ${t} s; waiting for the drives"
    [ "$LOAD" = 1 ] && load_start "$out"
    t=0; lim=$(wall "$DRIVE_WALL_S")
    until [ "$(docker logs "$(c dn)" 2>&1 | grep -c ' drive_check {')" -ge "$N" ]; do
        [ "$t" -ge "$lim" ] && { log "K=$K: drives not done in $lim wall s"; break; }
        sleep 2; t=$((t + 2))
    done
    log "K=$K: drives over after ${t} s"
    if [ "${#load_pids[@]}" -gt 0 ]; then
        wait "${load_pids[@]}"; log "K=$K: load over"
    fi
    log "K=$K: stopping"

    # The watcher first, while every part still runs; then the sides (their
    # probes print on SIGTERM); rue0's counters before the phones stop.
    docker stop -t 20 "$(c watch)" > /dev/null
    for i in $(seq 1 "$N"); do docker exec "$(c side$i)" cat /proc/net/dev > "$out/net$i.txt" 2>&1; done
    docker stop -t 20 "$(c dn)" $(for i in $(seq 1 "$N"); do c side$i; done) > /dev/null
    docker stop -t 10 "$(c stepper)" "$(c gz)" $(for i in $(seq 1 "$N"); do c ue$i; done) > /dev/null
    docker stop -t 10 "$(c gnb)" "$(c broker)" "$(c 5gc)" > /dev/null
    for s in watch dn gz stepper broker gnb 5gc mongo; do docker logs "$(c $s)" > "$out/$s.log" 2>&1; done
    for i in $(seq 1 "$N"); do
        docker logs "$(c side$i)" > "$out/side$i.log" 2>&1
        docker logs "$(c ue$i)" > "$out/ue$i.log" 2>&1
        docker cp "$(c ue$i):/tmp/events.txt" "$out/events$i.txt" > /dev/null 2>&1
    done
    docker cp "$(c watch):/tmp/samples.csv" "$out/samples.csv" > /dev/null 2>&1
    docker cp "$(c gnb):/tmp/gnb.log" "$out/gnb_file.log" > /dev/null 2>&1
    docker compose --profile n3 down -v -t 5 > /dev/null 2>&1
    grep -E '^(VOID|FAIL|OK)' "$out/watch.log" | tail -1 | sed "s/^/$(date +%H:%M:%S) K=$K: watch /" | tee -a "$RUN_DIR/check.log"
}

{
    echo "n=$N k_a=$K_A k_b=$K_B"
    echo "load=$LOAD load_s=$LOAD_S load_ul=$LOAD_UL load_dl=$LOAD_DL noise_dl=${NOISE_AMPLITUDE_DL:-0.02} noise_ul=${NOISE_AMPLITUDE_UL:-0.01} noise_seed=${NOISE_SEED:-7} bearers=${BEARERS:-3}"
    echo "rf-channel $(git -C .. rev-parse --short HEAD 2>/dev/null)$(git -C .. diff --quiet 2>/dev/null || echo +dirty)"
    for im in rf-channel:latest rf-channel-gz:latest "${UE_IMAGE:-rust-ue:${RUST_UE_REF:-v0.4.0}}" \
        "rust-ue-demo-gnb:${RUST_UE_REF:-v0.4.0}" "rust-ue-demo-5gc:${RUST_UE_REF:-v0.4.0}"; do
        echo "$im $(docker image inspect -f '{{.Id}}' "$im" 2>/dev/null | cut -c8-19)"
    done
} > "$RUN_DIR/versions.txt"
one_run "$K_A" "$RUN_DIR/K_$K_A"
one_run "$K_B" "$RUN_DIR/K_$K_B"
python3 score.py "$N" "$RUN_DIR/K_$K_A" "$K_A" "$RUN_DIR/K_$K_B" "$K_B" | tee "$RUN_DIR/summary.txt"
rc=${PIPESTATUS[0]}
word=([0]=PASS [1]=FAIL [2]=VOID); log "result ${word[$rc]:-ERROR} (exit $rc); logs in $RUN_DIR"
exit "$rc"
