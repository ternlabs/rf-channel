#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""vclock_bridge: publish rf-channel's virtual clock as ROS 2 /clock.

Polls the broker's control socket (`get_clock`, ZMQ REQ) and publishes
rosgraph_msgs/Clock whenever virtual time crosses the next tick, rounded
down to the tick grid. ROS stays out of the broker binary; the broker keeps
no ROS or DDS dependency.

Virtual time is `vt_ns` (gNB DL samples / sample rate). It only goes up
while the broker runs. If it goes back, the broker restarted: the run is
void, and the bridge says so and exits 2 rather than publish time going
backwards.

Run one bridge per ROS side, each on its own clock topic (remap /clock on
that side's nodes), so /clock never crosses the radio: a copy arriving late
would make time go back on the far side.

Environment:
  BROKER_CTRL   broker control endpoint (default tcp://127.0.0.1:5555)
  CLOCK_TOPIC   topic to publish (default /clock)
  TICK_MS       tick in virtual ms (default 10)
  POLL_MS       wall ms between polls (default 1)
  REQ_TIMEOUT_MS  one get_clock's timeout before the socket is renewed
                  (default 500)
  SIDE          optional: the node is named vclock_bridge_<SIDE>, so a
                graph check can tell which side a publisher is on
  WATCH_ADDR    optional: report the last tick published to vclock_watch
                (watch_report.py), as part side_<SIDE>/bridge
"""
import json
import os
import sys
import time

import rclpy
import zmq
from rclpy.node import Node
from rclpy.qos import QoSProfile, ReliabilityPolicy, HistoryPolicy
from rosgraph_msgs.msg import Clock

from watch_report import Reporter


class Broker:
    """A REQ socket that survives a lost reply (REQ is lockstep)."""

    def __init__(self, addr, timeout_ms):
        self.addr, self.timeout_ms = addr, timeout_ms
        self.ctx = zmq.Context.instance()
        self.s = None

    def _open(self):
        self.s = self.ctx.socket(zmq.REQ)
        self.s.setsockopt(zmq.LINGER, 0)
        self.s.setsockopt(zmq.RCVTIMEO, self.timeout_ms)
        self.s.connect(self.addr)

    def clock(self):
        if self.s is None:
            self._open()
        try:
            self.s.send(b'{"cmd": "get_clock"}')
            r = json.loads(self.s.recv())
        except zmq.Again:
            self.s.close()
            self.s = None
            return None
        return r if r.get("ok") and "vt_ns" in r else None


def main():
    addr = os.environ.get("BROKER_CTRL", "tcp://127.0.0.1:5555")
    topic = os.environ.get("CLOCK_TOPIC", "/clock")
    tick_ns = int(float(os.environ.get("TICK_MS", "10")) * 1e6)
    poll_s = float(os.environ.get("POLL_MS", "1")) / 1e3
    timeout_ms = int(os.environ.get("REQ_TIMEOUT_MS", "500"))
    if tick_ns <= 0 or poll_s <= 0:
        print("error: TICK_MS and POLL_MS must be > 0", file=sys.stderr)
        return 1

    rclpy.init(args=sys.argv)
    side = os.environ.get("SIDE", "")
    node = Node("vclock_bridge" + (f"_{side}" if side else ""))
    qos = QoSProfile(depth=1, reliability=ReliabilityPolicy.RELIABLE,
                     history=HistoryPolicy.KEEP_LAST)
    pub = node.create_publisher(Clock, topic, qos)
    broker = Broker(addr, timeout_ms)
    rep = Reporter(f"side_{side or '0'}/bridge")
    print(f"vclock_bridge: {addr} -> {topic}, tick {tick_ns / 1e6:g} ms, "
          f"poll {poll_s * 1e3:g} ms", flush=True)

    last_vt = -1        # last vt_ns read
    last_tick = -1      # last tick published (ns)
    published = 0
    misses = 0
    report = time.monotonic()
    k = None
    try:
        while rclpy.ok():
            r = broker.clock()
            if r is None:
                misses += 1
                rep.report(last_tick)  # still alive: the broker is not answering
                time.sleep(poll_s)
                continue
            vt = r["vt_ns"]
            if k is None and r.get("k") is not None:
                k = r["k"]
                print(f"vclock_bridge: broker K {k:g}, srate {r['srate']:g}", flush=True)
            if vt < last_vt:
                print(f"vclock_bridge: VOID clock went back {last_vt} -> {vt} ns "
                      f"(broker restart?)", flush=True)
                return 2
            last_vt = vt
            tick = vt - vt % tick_ns
            if tick > last_tick:
                msg = Clock()
                msg.clock.sec, msg.clock.nanosec = divmod(tick, 1_000_000_000)
                pub.publish(msg)
                last_tick = tick
                published += 1
            rep.report(last_tick)
            now = time.monotonic()
            if now - report >= 5.0:
                print(f"vclock_bridge: vt_ns={vt} tick_ns={last_tick} "
                      f"published={published} misses={misses}", flush=True)
                report = now
            time.sleep(poll_s)
    except KeyboardInterrupt:
        pass
    finally:
        node.destroy_node()
        if rclpy.ok():
            rclpy.shutdown()
    return 0


if __name__ == "__main__":
    sys.exit(main())
