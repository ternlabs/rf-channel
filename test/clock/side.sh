#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# One ROS side of the clock test, every node in namespace /$SIDE: its own
# vclock_bridge, a stock talker and cam2image on use_sim_time, and
# clock_probe. CLOCK is the side's clock topic (/$SIDE/clock); the negative
# control gives both sides CLOCK=/clock.
source /opt/ros/jazzy/setup.bash  # not -u safe
set -u
cd /opt/rf-channel
ns=(--ros-args -r __ns:=/$SIDE)
CLOCK_TOPIC=$CLOCK python3 vclock_bridge.py "${ns[@]}" &
r=("${ns[@]}" -p use_sim_time:=true -r /clock:=$CLOCK)
ros2 run demo_nodes_cpp talker "${r[@]}" >/dev/null 2>&1 &
ros2 run image_tools cam2image "${r[@]}" -p burger_mode:=true -p frequency:=5.0 \
    -p show_camera:=false >/dev/null 2>&1 &
sleep "${SETTLE_S:-3}"
COUNT_TOPICS="/$SIDE/chatter:std_msgs/String,/$SIDE/image:sensor_msgs/Image" \
    python3 clock_probe.py "${r[@]}"
kill $(jobs -p) 2>/dev/null
wait
