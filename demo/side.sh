#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# One robot's body, in its phone's network (namespace /r$ROBOT): its own
# clock /r$ROBOT/clock (vclock_bridge) and clock_probe on it, both reporting
# to the watcher; ros_gz_bridge between Gazebo's robot$ROBOT and ROS
# (cmd_vel in, odometry out). DDS reaches the core side only over the
# phone's session (dds.py). With TALKER=1 also the stock talker on
# /chatter: a wall-timer node, outside the virtual clock.
source /opt/ros/jazzy/setup.bash  # not -u safe
set -u
: "${ROBOT:?}" "${SELF:?}" "${CLOCK_K:?}"
dev=$(python3 /demo/wait_addr.py "$SELF")
echo "side r$ROBOT: session address $SELF up on $dev"
python3 /demo/dds.py "$SELF" 10.45.0.1 "$CLOCK_K" > /tmp/fastdds.xml
export FASTRTPS_DEFAULT_PROFILES_FILE=/tmp/fastdds.xml RMW_IMPLEMENTATION=rmw_fastrtps_cpp
export SIDE=r$ROBOT
ns=/r$ROBOT m=/model/robot$ROBOT
cd /opt/rf-channel
trap 'kill -TERM $(jobs -p) 2>/dev/null' TERM INT
CLOCK_TOPIC=$ns/clock python3 vclock_bridge.py --ros-args -r __ns:=$ns &
DURATION_S=0 python3 clock_probe.py --ros-args -r __ns:=$ns -r /clock:=$ns/clock &
ros2 run ros_gz_bridge parameter_bridge \
    $m/cmd_vel@geometry_msgs/msg/Twist]gz.msgs.Twist \
    $m/odometry@nav_msgs/msg/Odometry[gz.msgs.Odometry \
    --ros-args -r __ns:=$ns -r $m/cmd_vel:=$ns/cmd_vel -r $m/odometry:=$ns/odometry &
[ "${TALKER:-0}" = 1 ] && ros2 run demo_nodes_cpp talker > /dev/null &
wait
wait
