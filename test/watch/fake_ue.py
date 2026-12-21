#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""A fake UE for the watcher test: its RX pulls the DL from the broker's
UE_DL_BINDS leg (REQ, a 1-byte request), and its TX
is a REP socket answering the broker's UL requests with zero cf32 items.

    fake_ue.py <broker DL leg addr> <own TX bind>"""
import struct
import sys
import threading

import zmq

ctx = zmq.Context()


def rx():
    s = ctx.socket(zmq.REQ)
    s.connect(sys.argv[1])
    while True:
        s.send(b"\x00")
        s.recv()


threading.Thread(target=rx, daemon=True).start()
tx = ctx.socket(zmq.REP)
tx.bind(sys.argv[2])
zeros = {}
while True:
    req = tx.recv()
    (n,) = struct.unpack("<i", req[:4]) if len(req) >= 4 else (11520,)
    n = max(1, n)
    if n not in zeros:
        zeros[n] = bytes(8 * n)
    tx.send(zeros[n], copy=False)
