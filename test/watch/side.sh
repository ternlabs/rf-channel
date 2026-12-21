#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# One robot ROS side for the watcher test, in namespace /a: vclock_bridge
# on /a/clock and clock_probe listening to it, both reporting to the watch.
source /opt/ros/jazzy/setup.bash  # not -u safe
set -u
cd /opt/rf-channel
trap 'kill $(jobs -p) 2>/dev/null' TERM INT
CLOCK_TOPIC=/a/clock python3 vclock_bridge.py --ros-args -r __ns:=/a &
DURATION_S=0 python3 clock_probe.py --ros-args -r __ns:=/a -r /clock:=/a/clock &
wait
