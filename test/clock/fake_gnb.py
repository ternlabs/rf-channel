#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""A fake gNB for the clock tests: its TX is a REP socket answering each ZMQ
RF request (a native 4-byte item count) with that many zero cf32 items, as
fast as asked. The broker's DL throttle sets the pace, so the stream
position runs at K x srate.

With a second address (the broker's GNB_RX_BIND) it also pulls the UL, as a
real gNB does: after each DL reply of n items it asks for n UL items and
waits until it has them all (the broker may answer in parts), so its DL
stalls when the UL does."""
import struct
import sys

import zmq

ctx = zmq.Context()
s = ctx.socket(zmq.REP)
s.bind(sys.argv[1] if len(sys.argv) > 1 else "tcp://*:2000")
rx = None
if len(sys.argv) > 2:
    rx = ctx.socket(zmq.REQ)
    rx.connect(sys.argv[2])
zeros = {}
while True:
    req = s.recv()
    (n,) = struct.unpack("=i", req[:4])
    if n not in zeros:
        zeros[n] = bytes(8 * n)
    s.send(zeros[n], copy=False)
    got = 0
    while rx is not None and got < n:  # the UL may come in parts, as a gNB pulls
        rx.send(struct.pack("=i", n - got))
        got += len(rx.recv()) // 8
