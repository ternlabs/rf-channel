#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""clock_probe: check, from inside ROS, that /clock is the broker's clock.

Runs with use_sim_time, for DURATION_S wall seconds (0: until SIGTERM or
SIGINT), then prints one line `clock_probe {json}` and exits. It measures:

  clock      every Clock message on its clock topic: count, back steps
             (a value not above the one before), off-grid values (not a
             multiple of TICK_MS), and K = virtual s per wall s, the slope of
             a least-squares fit of virtual against wall time
  timer      a ROS-time timer at TIMER_HZ: its fires per virtual second
             (TIMER_HZ when it follows /clock)
  counted    for each topic in COUNT_TOPICS (name:type,...), messages per
             virtual and per wall second; a stock node on a wall timer keeps
             its wall rate at any K, one on ROS time keeps its
             virtual rate
  graph      the nodes publishing and subscribing on its clock topic, and on
             every topic in GRAPH_TOPICS, for the locality check

The clock topic is /clock remapped on the command line
(`--ros-args -r /clock:=/a/clock`); the probe reads the remapped name back.

With WATCH_ADDR set it also reports to vclock_watch (watch_report.py), as
part side_<SIDE>/probe: the last /clock received, and its back steps and
repeats so far.
"""
import importlib
import json
import os
import signal
import sys
import time

import rclpy
from rclpy.node import Node
from rclpy.parameter import Parameter
from rclpy.qos import QoSProfile, ReliabilityPolicy
from rosgraph_msgs.msg import Clock

from watch_report import Reporter


def msg_type(name):
    pkg, _, cls = name.partition("/")
    return getattr(importlib.import_module(f"{pkg}.msg"), cls)


def fit_slope(xs, ys):
    n = len(xs)
    if n < 2:
        return None
    mx, my = sum(xs) / n, sum(ys) / n
    sxx = sum((x - mx) ** 2 for x in xs)
    if sxx == 0:
        return None
    return sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sxx


def main():
    rclpy.init(args=sys.argv)
    node = Node("clock_probe", parameter_overrides=[
        Parameter("use_sim_time", Parameter.Type.BOOL, True)])
    duration = float(os.environ.get("DURATION_S", "20"))
    tick_ns = int(float(os.environ.get("TICK_MS", "10")) * 1e6)
    timer_hz = float(os.environ.get("TIMER_HZ", "10"))
    count_topics = [t for t in os.environ.get("COUNT_TOPICS", "").split(",") if t]
    graph_topics = [t for t in os.environ.get("GRAPH_TOPICS", "").split(",") if t]
    clock_topic = node.resolve_topic_name("/clock")

    clock = []  # (wall_ns, sim_ns)

    seen = {"last": None, "back": 0, "repeats": 0}

    def on_clock(m):
        ns = m.clock.sec * 1_000_000_000 + m.clock.nanosec
        clock.append((time.time_ns(), ns))
        if seen["last"] is not None:
            if ns == seen["last"]:
                seen["repeats"] += 1
            elif ns < seen["last"]:
                seen["back"] += 1
        seen["last"] = ns

    node.create_subscription(Clock, "/clock", on_clock,
                             QoSProfile(depth=100, reliability=ReliabilityPolicy.BEST_EFFORT))

    fires = []  # sim_ns of each timer fire

    def on_timer():
        fires.append(node.get_clock().now().nanoseconds)

    node.create_timer(1.0 / timer_hz, on_timer)

    counts = {}
    for spec in count_topics:
        topic, _, tname = spec.partition(":")
        counts[topic] = []

        def cb(_m, topic=topic):
            counts[topic].append((time.time_ns(), node.get_clock().now().nanoseconds))

        node.create_subscription(msg_type(tname), topic, cb, 10)

    rep = Reporter(f"side_{os.environ.get('SIDE', '0')}/probe")
    stop = []
    signal.signal(signal.SIGTERM, lambda *_: stop.append(1))
    t_end = time.monotonic() + duration if duration > 0 else float("inf")
    try:
        while time.monotonic() < t_end and not stop:
            rclpy.spin_once(node, timeout_sec=0.01)
            rep.report(seen["last"], back=seen["back"], repeats=seen["repeats"])
    except KeyboardInterrupt:
        pass

    def endpoints(topic):
        def names(infos):
            return sorted(f"{i.node_namespace.rstrip('/')}/{i.node_name}" for i in infos)
        return {"pub": names(node.get_publishers_info_by_topic(topic)),
                "sub": names(node.get_subscriptions_info_by_topic(topic))}

    out = {"clock_topic": clock_topic, "tick_ns": tick_ns}
    sims = [s for _, s in clock]
    walls = [w for w, _ in clock]
    out["clock"] = {
        "n": len(clock),
        "back_steps": sum(1 for a, b in zip(sims, sims[1:]) if b <= a),
        "off_grid": sum(1 for s in sims if s % tick_ns),
        "first_ns": sims[0] if sims else None,
        "last_ns": sims[-1] if sims else None,
        "k": fit_slope([w / 1e9 for w in walls], [s / 1e9 for s in sims]),
    }
    sim_span = (sims[-1] - sims[0]) / 1e9 if len(sims) > 1 else 0
    wall_span = (walls[-1] - walls[0]) / 1e9 if len(walls) > 1 else 0
    # timer fires inside the clock's span, per virtual second
    in_span = [f for f in fires if sims and sims[0] <= f <= sims[-1]]
    out["timer"] = {"hz_set": timer_hz, "fires": len(fires),
                    "per_virtual_s": len(in_span) / sim_span if sim_span else None}
    out["counted"] = {}
    for topic, got in counts.items():
        w = [x for x, _ in got]
        span_w = (w[-1] - w[0]) / 1e9 if len(w) > 1 else 0
        s = [y for _, y in got]
        span_s = (s[-1] - s[0]) / 1e9 if len(s) > 1 else 0
        out["counted"][topic] = {
            "n": len(got),
            "per_wall_s": (len(got) - 1) / span_w if span_w else None,
            "per_virtual_s": (len(got) - 1) / span_s if span_s else None,
        }
    out["graph"] = {t: endpoints(t) for t in [clock_topic] + graph_topics}
    out["spans"] = {"virtual_s": sim_span, "wall_s": wall_span}
    print("clock_probe " + json.dumps(out, sort_keys=True), flush=True)
    node.destroy_node()
    rclpy.shutdown()
    return 0


if __name__ == "__main__":
    sys.exit(main())
