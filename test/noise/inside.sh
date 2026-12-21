#!/usr/bin/env bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
# Inside one rf-channel container: the broker in the background, then the
# capture; prints the broker's noise line and the capture's JSON line.
set -u
N=${N:-2}
binds=$(seq -s, -f 'tcp://127.0.0.1:%g' 2101 $((2100 + N)))
uls=$(seq -s, -f 'tcp://127.0.0.1:%g' 2201 $((2200 + N)))
GNB_TX_ADDR=tcp://127.0.0.1:2000 GNB_RX_BIND=tcp://127.0.0.1:2001 \
UE_DL_BINDS=$binds UE_UL_ADDRS=$uls REJOIN_RATE_LOG_S=0 \
    /usr/local/bin/rf-channel > /tmp/broker.log 2>&1 &
b=$!
timeout 90 python3 /test/capture.py "$N" "${M:-200000}"
kill $b 2>/dev/null; wait $b 2>/dev/null
grep -m1 '^zmq broker noise' /tmp/broker.log || echo "no noise line"
