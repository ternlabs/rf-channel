# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""Reports to vclock_watch, the watcher.

A part (gz_stepper, vclock_bridge, clock_probe) that has WATCH_ADDR set
sends its own time to the watcher every REPORT_MS wall ms (default 100), as
one JSON message on a ZMQ PUSH socket:

    {"part": "gazebo", "t_ns": 1234000000, ...extra counters}

The watcher pairs it with the broker's virtual time when it arrives. The
socket never blocks: with no watcher, or a slow one, reports are dropped.
Without WATCH_ADDR, report() does nothing.
"""
import json
import os
import time

import zmq


class Reporter:
    def __init__(self, part):
        self.part = os.environ.get("WATCH_PART", part)
        addr = os.environ.get("WATCH_ADDR", "")
        self.every = float(os.environ.get("REPORT_MS", "100")) / 1e3
        self.next = 0.0
        self.s = None
        if addr:
            self.s = zmq.Context.instance().socket(zmq.PUSH)
            self.s.setsockopt(zmq.LINGER, 0)
            self.s.setsockopt(zmq.SNDHWM, 10)
            self.s.connect(addr)

    def report(self, t_ns, **extra):
        """Send if due; t_ns is the part's own time (None: none yet)."""
        if self.s is None:
            return
        now = time.monotonic()
        if now < self.next:
            return
        self.next = now + self.every
        try:
            self.s.send(json.dumps({"part": self.part, "t_ns": t_ns, **extra}).encode(),
                        zmq.NOBLOCK)
        except zmq.Again:
            pass
