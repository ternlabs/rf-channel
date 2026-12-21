#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""world.py: the demo world, made from Gazebo's own diff_drive example.

Keeps the example's physics, plugins, light and ground plane, drops its two
vehicles, and puts in N copies of its vehicle_blue (robot1 .. robotN, one
per phone) SPACING_M apart along y, plus a few static boxes off their path.
Each robot keeps the example's DiffDrive plugin, so it listens on
/model/robot<i>/cmd_vel and publishes /model/robot<i>/odometry.

  world.py N OUT.sdf [SRC.sdf]
"""
import re
import sys

SRC = "/opt/ros/jazzy/opt/gz_sim_vendor/share/gz/gz-sim8/worlds/diff_drive.sdf"
SPACING_M = 8.0
ODOM_HZ = 50  # the stock robot publishes odometry at 1 Hz: too coarse to time a start
# The stock robot's drive limits (its DiffDrive block); score.py drives its
# reference path with the same limits. main() fails if the stock world changes.
LIMITS = {"max_linear_acceleration": 1.0, "max_angular_acceleration": 2.0,
          "max_linear_velocity": 0.5, "max_angular_velocity": 1.0}
BOXES = [(-4.0, 3.0), (-4.0, -7.0), (-4.0, -17.0)]  # behind the start line

BOX = """    <model name="box{i}">
      <static>true</static>
      <pose>{x} {y} 0.5 0 0 0</pose>
      <link name="link">
        <collision name="collision"><geometry><box><size>1 1 1</size></box></geometry></collision>
        <visual name="visual"><geometry><box><size>1 1 1</size></box></geometry></visual>
      </link>
    </model>
"""


def main(n, out, src=SRC):
    text = open(src).read()
    m = re.search(r"\n    <model name='vehicle_blue'>.*?\n    </model>\n", text, re.S)
    g = re.search(r"\n    <model name='vehicle_green'>.*?\n    </model>\n", text, re.S)
    if not m or not g:
        sys.exit("world.py: the example world changed; vehicle models not found")
    blue = m.group(0)
    for k, v in LIMITS.items():
        if not re.search(rf"<{k}>{v:g}</{k}>", blue):
            sys.exit(f"world.py: the example robot's {k} is no longer {v:g}")
    blue, k = re.subn(r"<odom_publish_frequency>[^<]*</odom_publish_frequency>",
                      f"<odom_publish_frequency>{ODOM_HZ}</odom_publish_frequency>", blue)
    if k != 1:
        sys.exit("world.py: the example robot's odom_publish_frequency not found")
    head, tail = text[:m.start()], text[g.end():]
    head = head.replace('<world name="diff_drive">', '<world name="demo">')
    robots = ""
    for i in range(1, n + 1):
        r = blue.replace("name='vehicle_blue'", f"name='robot{i}'")
        r = re.sub(r"<pose>0 2 0.325 0 -0 0</pose>",
                   f"<pose>0 {-(i - 1) * SPACING_M:g} 0.325 0 -0 0</pose>", r, count=1)
        robots += r
    boxes = "".join(BOX.format(i=i, x=x, y=y) for i, (x, y) in enumerate(BOXES, 1))
    open(out, "w").write(head + robots + "\n" + boxes + tail)


if __name__ == "__main__":
    main(int(sys.argv[1]), sys.argv[2], *sys.argv[3:4])
