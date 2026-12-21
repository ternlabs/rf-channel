#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The watcher test. Each fault run injects one fault after the
# watcher's warm-up and must end VOID naming that part; each clean run
# must end OK.
#   test/watch/run.sh            all four faults, then CLEAN (10) clean runs
#   test/watch/run.sh gz ue      just those faults
#   CLEAN=3 test/watch/run.sh clean
# Faults: gz (pause the Gazebo container), side (throttle the ROS side's
# CPU), ue (kill the UE), broker (restart the broker).
set -u
cd "$(dirname "$0")"
OUT=${OUT:-$PWD/../../watch-test-out}
mkdir -p "$OUT"
export OUT
P=rf-watch
dc() { docker compose -p $P "$@"; }
c() { echo ${P}-$1-1; }
CLEAN=${CLEAN:-10}
CLEAN_S=${CLEAN_S:-40}
SETTLE_S=${SETTLE_S:-15}   # start-up + the watcher's warm-up, wall s

expect_part() {
    case $1 in gz) echo gazebo;; side) echo side_a/;; ue) echo ue1;; broker) echo broker;; esac
}

inject() {
    case $1 in
    gz) docker pause "$(c gz)" >/dev/null; sleep 3; docker unpause "$(c gz)" >/dev/null;;
    side) docker update --cpus 0.05 "$(c side)" >/dev/null; sleep 6;;
    ue) docker kill "$(c ue)" >/dev/null; sleep 3;;
    broker) docker restart -t 0 "$(c broker)" >/dev/null; sleep 3;;
    esac
}

one() {  # one run: $1 = clean | a fault; prints and checks its result
    local what=$1 log="$OUT/$1-$2.log" res want got rc=0
    dc down -t 1 >/dev/null 2>&1
    if [ "$what" = clean ]; then
        RUN_S=$CLEAN_S dc up -d >/dev/null 2>&1
        dc wait watch >/dev/null 2>&1
    else
        RUN_S=0 dc up -d >/dev/null 2>&1
        sleep "$SETTLE_S"
        inject "$what"
        dc kill -s SIGTERM watch >/dev/null 2>&1
        dc wait watch >/dev/null 2>&1
    fi
    dc logs --no-color --no-log-prefix watch >"$log" 2>&1
    cp "$OUT/samples.csv" "$OUT/$1-$2.csv" 2>/dev/null
    dc down -t 1 >/dev/null 2>&1
    res=$(grep -E '^(OK|VOID|FAIL)' "$log" | tail -1)
    if [ "$what" = clean ]; then
        [ "$res" = OK ] || rc=1
    else
        want=$(expect_part "$what")
        got=$(awk '{print $2}' <<<"$res")
        [[ "$res" == VOID* && "$got" == "$want"* ]] || rc=1
    fi
    printf '%-7s %-2s %-4s %s\n' "$what" "$2" "$([ $rc = 0 ] && echo ok || echo BAD)" "${res:-no result}"
    return $rc
}

runs=("$@"); [ ${#runs[@]} = 0 ] && runs=(gz side ue broker clean)
bad=0
for r in "${runs[@]}"; do
    if [ "$r" = clean ]; then
        for i in $(seq 1 "$CLEAN"); do one clean "$i" || bad=$((bad+1)); done
    else
        one "$r" 1 || bad=$((bad+1))
    fi
done
echo "watch-test: $bad bad"
[ $bad = 0 ]
