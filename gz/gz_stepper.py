#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""gz_stepper: keep a paused Gazebo world in lockstep with rf-channel's clock.

Gazebo starts paused. The stepper polls the broker's virtual time (`vt_ns`
from `get_clock`) and asks the world control service for the physics steps
that bring sim time up to it, rounded down to the step:

    /world/<WORLD>/control  WorldControl{pause: true, multi_step: n}

The service may reply before the steps are done, so sim time is confirmed
from the world's clock topic before the next request. A request whose reply
is lost may still have been applied, so it too waits for the clock (and is
only sent again after a second without progress); sending it again at once
would step Gazebo past the target.

Gazebo publishes the clock on every update loop, paused or not (about
1 kHz, more while stepping fast). In one Python process those callbacks
crowd out the service replies, so the clock is read in a child process
that shares only the latest sim time; the parent sends the requests.

At its world's real-time factor (1.0 in the stock worlds) Gazebo spends a
wall millisecond on each 1 ms step, even when asked for a burst, so the
stepper first raises the factor to RTF over /world/<WORLD>/set_physics.
The physics step stays the world's, so the motion is the same; only how
fast a burst runs changes. Gazebo answers that request with false even
when it applies it, so the reply is not checked. Gazebo can lag the
broker but never lead it: the target is never above a virtual time already
read, and virtual time only goes up.

Measured as it runs (sim time read first, then virtual time):
  leads   sim time above the virtual time read after it: must stay 0
  lag     virtual minus sim time, in virtual ms, once first caught up

On SIGTERM/SIGINT (or after RUN_S wall seconds, if set) it prints one line
`gz_stepper {json}` and exits. If virtual time goes back (a broker
restart) it prints a VOID line and exits 2.

Environment:
  BROKER_CTRL   broker control endpoint (default tcp://127.0.0.1:5555)
  WORLD         Gazebo world name (default diff_drive)
  STEP_MS       physics step in virtual ms (default 1, the world's
                max_step_size)
  MAX_BURST     most steps in one request (default 100)
  POLL_MS       wall ms between polls (default 1)
  CLOCK_HZ      optional cap on clock messages per wall second (default
                0: no cap)
  REPLY_MS      wall ms to wait for a step request's reply (default 20;
                a late reply costs nothing, the clock confirms the steps)
  RTF           real-time factor set at start (default 100; 0 leaves the
                world's own)
  RUN_S         optional: stop after this many wall seconds
  WATCH_ADDR    optional: report sim time and leads to vclock_watch
                (watch_report.py), as part gazebo
"""
import json
import os
import signal
import sys
import multiprocessing as mp
import threading
import time

import zmq
from gz.msgs10.boolean_pb2 import Boolean
from gz.msgs10.clock_pb2 import Clock
from gz.msgs10.physics_pb2 import Physics
from gz.msgs10.world_control_pb2 import WorldControl
from gz.transport13 import Node, SubscribeOptions

from watch_report import Reporter


def pct(xs, q):
    if not xs:
        return None
    s = sorted(xs)
    return s[min(len(s) - 1, int(q * len(s)))]


def clock_reader(topic, clock_hz, ns, msgs):
    """Child process: the world clock into shared memory (-1: none yet)."""
    signal.signal(signal.SIGINT, signal.SIG_IGN)  # the parent's to handle
    signal.signal(signal.SIGTERM, signal.SIG_DFL)  # the parent's exit stops it

    def on_clock(msg):
        ns.value = msg.sim.sec * 1_000_000_000 + msg.sim.nsec
        msgs.value += 1

    node = Node()
    opts = SubscribeOptions()
    if clock_hz > 0:
        opts.msgs_per_sec = int(clock_hz)
    if not node.subscribe(Clock, topic, on_clock, opts):
        print(f"error: cannot subscribe {topic}", file=sys.stderr, flush=True)
        return
    while True:
        time.sleep(3600)


def main():
    addr = os.environ.get("BROKER_CTRL", "tcp://127.0.0.1:5555")
    world = os.environ.get("WORLD", "diff_drive")
    step_ns = int(float(os.environ.get("STEP_MS", "1")) * 1e6)
    max_burst = int(os.environ.get("MAX_BURST", "100"))
    poll_s = float(os.environ.get("POLL_MS", "1")) / 1e3
    run_s = float(os.environ.get("RUN_S", "0"))
    clock_hz = float(os.environ.get("CLOCK_HZ", "0"))
    rtf = float(os.environ.get("RTF", "100"))
    reply_ms = int(os.environ.get("REPLY_MS", "20"))

    stop = threading.Event()
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: stop.set())

    # one 64-bit store per message: a read sees an old or a new value
    sim_ns = mp.Value("q", -1, lock=False)
    sim_msgs = mp.Value("q", 0, lock=False)
    reader = mp.get_context("fork").Process(
        target=clock_reader, daemon=True,
        args=(f"/world/{world}/clock", clock_hz, sim_ns, sim_msgs))
    reader.start()  # before this process makes its own Node
    node = Node()
    rep = Reporter("gazebo")
    service = f"/world/{world}/control"
    if rtf > 0:
        node.request(f"/world/{world}/set_physics",
                     Physics(real_time_factor=rtf, max_step_size=step_ns / 1e9),
                     Physics, Boolean, 3000)

    ctx = zmq.Context()

    def req_socket():
        s = ctx.socket(zmq.REQ)
        s.setsockopt(zmq.LINGER, 0)
        s.setsockopt(zmq.RCVTIMEO, 500)
        s.connect(addr)
        return s

    broker = req_socket()

    def vt_now():
        nonlocal broker
        try:
            broker.send(b'{"cmd": "get_clock"}')
            r = json.loads(broker.recv())
            return r.get("vt_ns")
        except zmq.Again:
            broker.close()
            broker = req_socket()
            return None

    print(f"gz_stepper: {addr} -> {service}, step {step_ns / 1e6:g} ms, "
          f"burst <= {max_burst}", flush=True)

    leads, lead_max = 0, 0
    lags = []               # virtual ns, after first caught up
    lag_worst = (0, None)   # (lag, vt at it)
    caught_up = False
    requests = steps = retries = failed = 0
    pending = None          # (target sim ns, wall deadline)
    last_vt = -1
    t_start = time.monotonic()
    report = t_start
    void = None
    while not stop.is_set():
        if run_s and time.monotonic() - t_start >= run_s:
            break
        s_ns = sim_ns.value
        if s_ns < 0:
            s_ns = None
        vt = vt_now()
        if vt is None:
            rep.report(s_ns, leads=leads, lead_max_ns=lead_max)  # alive, broker silent
            continue
        if vt < last_vt:
            void = f"clock went back {last_vt} -> {vt} ns (broker restart?)"
            break
        last_vt = vt
        if s_ns is None:            # no clock yet: Gazebo not found
            time.sleep(poll_s)
            continue
        cur = s_ns
        if s_ns is not None and s_ns > vt:
            leads += 1
            lead_max = max(lead_max, s_ns - vt)
        target = vt - vt % step_ns
        if not caught_up and s_ns is not None and vt - s_ns <= 2 * step_ns + vt % step_ns:
            caught_up = True
            print(f"gz_stepper: caught up at vt_ns={vt} sim_ns={s_ns}", flush=True)
        if caught_up and s_ns is not None:
            lags.append(vt - s_ns)
            if vt - s_ns > lag_worst[0]:
                lag_worst = (vt - s_ns, vt)
        if pending is not None:
            if cur >= pending[0]:
                pending = None
            elif time.monotonic() > pending[1]:
                retries += 1
                pending = None
        if pending is None and cur < target:
            n = min((target - cur) // step_ns, max_burst)
            ok, reply = node.request(service, WorldControl(pause=True, multi_step=int(n)),
                                   WorldControl, Boolean, reply_ms)
            requests += 1
            steps += n
            pending = (cur + n * step_ns, time.monotonic() + 1.0)
            if not (ok and reply.data):
                failed += 1
        rep.report(s_ns, leads=leads, lead_max_ns=lead_max)
        now = time.monotonic()
        if now - report >= 5.0:
            print(f"gz_stepper: vt_ns={vt} sim_ns={s_ns} lag_ms="
                  f"{(vt - cur) / 1e6:.1f} leads={leads} requests={requests}", flush=True)
            report = now
        time.sleep(poll_s)

    if void:
        print(f"gz_stepper: VOID {void}", flush=True)
    msgs = sim_msgs.value
    out = {
        "leads": leads, "lead_max_ns": lead_max,
        "lag_ms": {"n": len(lags),
                   "p50": pct(lags, 0.5) / 1e6 if lags else None,
                   "p99": pct(lags, 0.99) / 1e6 if lags else None,
                   "max": max(lags) / 1e6 if lags else None},
        "lag_max_at_vt_ns": lag_worst[1], "caught_up": caught_up, "requests": requests, "steps": steps,
        "retries": retries, "failed": failed, "clock_msgs": msgs,
        "void": void,
    }
    print("gz_stepper " + json.dumps(out, sort_keys=True), flush=True)
    return 2 if void else 0


if __name__ == "__main__":
    sys.exit(main())
