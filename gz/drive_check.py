#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""drive_check: drive a robot through a fixed velocity script in virtual
time, stop it, and report where it ended.

Runs with use_sim_time. The script starts at the first whole virtual second
at least START_AFTER_S after the first /clock message, and each segment
lasts a set virtual time. A ROS-time timer (CMD_HZ, virtual) publishes the
current segment's Twist on cmd_vel. After the last segment the robot is
stopped and left to settle; its final pose is read from odometry after that
(at rest, so the reading does not depend on when it is taken).

With WAIT_PEER=1 (the demo, where cmd_vel and odometry cross the radio)
the script starts only once odometry has arrived and cmd_vel has a
subscriber, so no command is lost to discovery. It also reports
move_ms (virtual ms from t0 to the first odometry that shows the robot
moving: the command's way down, the step, the odometry's way up) and
odom_lat_ms (median virtual ms from an odometry's stamp to its arrival).

Prints one line `drive_check {json}` and exits. The same script at two
values of K must give the same pose when the world follows the clock.
"""
import json
import math
import os
import statistics
import sys
import time

import rclpy
from geometry_msgs.msg import Twist
from nav_msgs.msg import Odometry
from rclpy.node import Node
from rclpy.parameter import Parameter

# (virtual seconds, linear m/s, angular rad/s)
SCRIPT = [(2.0, 0.5, 0.0), (2.0, 0.3, 0.6), (2.0, 0.5, -0.4), (1.0, 0.0, 0.8)]
SETTLE_S = 2.0


def yaw(q):
    return math.atan2(2 * (q.w * q.z + q.x * q.y), 1 - 2 * (q.y * q.y + q.z * q.z))


def main():
    rclpy.init(args=sys.argv)
    node = Node("drive_check", parameter_overrides=[
        Parameter("use_sim_time", Parameter.Type.BOOL, True)])
    cmd_hz = float(os.environ.get("CMD_HZ", "20"))
    start_after = float(os.environ.get("START_AFTER_S", "2"))
    wall_limit = float(os.environ.get("WALL_LIMIT_S", "120"))
    wait_peer = os.environ.get("WAIT_PEER", "0") == "1"
    pub = node.create_publisher(Twist, "cmd_vel", 10)
    odom = {}
    lat = []
    move = {}

    def on_odom(m):
        p = m.pose.pose
        stamp = m.header.stamp.sec * 1_000_000_000 + m.header.stamp.nanosec
        odom.update(x=p.position.x, y=p.position.y, yaw=yaw(p.orientation),
                    stamp_ns=stamp, n=odom.get("n", 0) + 1)
        now = node.get_clock().now().nanoseconds
        if now and stamp:
            lat.append((now - stamp) / 1e6)
        t0 = state["t0"]
        if t0 is not None and "ns" not in move and stamp >= t0 \
                and abs(m.twist.twist.linear.x) > 0.01:
            move["ns"] = stamp - t0

    node.create_subscription(Odometry, "odometry", on_odom, 10)

    state = {"t0": None, "sent": 0, "done_ns": None}
    ends = []
    acc = 0.0
    for d, _, _ in SCRIPT:
        acc += d
        ends.append(acc)

    def on_timer():
        now = node.get_clock().now().nanoseconds
        if now == 0:
            return
        if state["t0"] is None:
            if wait_peer and not (odom.get("n") and pub.get_subscription_count()):
                return
            state["t0"] = math.ceil(now / 1e9 + start_after) * 1_000_000_000
        t = (now - state["t0"]) / 1e9
        msg = Twist()
        if t < 0:
            return
        for (d, v, w), end in zip(SCRIPT, ends):
            if t < end:
                msg.linear.x, msg.angular.z = v, w
                break
        else:
            if state["done_ns"] is None:
                state["done_ns"] = now
        pub.publish(msg)
        state["sent"] += 1

    node.create_timer(1.0 / cmd_hz, on_timer)
    wall_end = time.monotonic() + wall_limit
    result = {"ok": False}
    while time.monotonic() < wall_end:
        rclpy.spin_once(node, timeout_sec=0.05)
        d = state["done_ns"]
        if d is not None and node.get_clock().now().nanoseconds >= d + SETTLE_S * 1e9 \
                and odom.get("stamp_ns", 0) >= d + SETTLE_S * 1e9:
            result = {"ok": True, **{k: odom[k] for k in ("x", "y", "yaw")},
                      "odom_msgs": odom["n"], "t0_ns": state["t0"], "cmds": state["sent"],
                      "script": SCRIPT, "move_ms": move["ns"] / 1e6 if move else None,
                      "odom_lat_ms": statistics.median(lat) if lat else None}
            break
    else:
        result["why"] = f"not done in {wall_limit:g} wall s (t0 {state['t0']}, odom {odom})"
    print("drive_check " + json.dumps(result, sort_keys=True), flush=True)
    node.destroy_node()
    rclpy.shutdown()
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
