#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The robot's ROS side for the Gazebo test, all in namespace /a: its own
# vclock_bridge on /a/clock, the stock ros_gz_bridge for vehicle_blue's
# cmd_vel and odometry, and drive_check on virtual time.
source /opt/ros/jazzy/setup.bash  # not -u safe
set -u
cd /opt/rf-channel
CLOCK_TOPIC=/a/clock python3 vclock_bridge.py --ros-args -r __ns:=/a &
m=/model/vehicle_blue
ros2 run ros_gz_bridge parameter_bridge \
    $m/cmd_vel@geometry_msgs/msg/Twist]gz.msgs.Twist \
    $m/odometry@nav_msgs/msg/Odometry[gz.msgs.Odometry \
    --ros-args -r __ns:=/a -r $m/cmd_vel:=/a/cmd_vel -r $m/odometry:=/a/odometry \
    >/dev/null 2>&1 &
python3 drive_check.py --ros-args -r __ns:=/a -r /clock:=/a/clock
rc=$?
kill $(jobs -p) 2>/dev/null
wait
exit $rc
