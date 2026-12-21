#!/bin/bash
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# The core's side, next to the UPF (namespace /dn): its own clock /dn/clock
# and clock_probe on it (which also counts the stock talker's /chatter from
# robot 1, in virtual and in wall time), and one drive_check per robot on
# /dn/clock. Each drive_check waits until its robot's odometry has come up
# the radio and its cmd_vel has a subscriber, drives the fixed script, and
# prints `drive_check {json}` prefixed with the robot: `r<i> drive_check ...`.
# With DRIVE_GO set, the drives wait for that file first (check.sh makes
# it once the load runs). Stays up after the drives, until stopped, so the
# probe covers the run.
source /opt/ros/jazzy/setup.bash  # not -u safe
set -u
: "${N:?}" "${SELF:?}" "${CLOCK_K:?}"
# The UPF brings up SELF on its tun after the core starts (wait_addr.py).
dev=$(python3 /demo/wait_addr.py "$SELF")
echo "side dn: UPF address $SELF up on $dev"
peers=$(seq -s, -f "10.45.0.%g" 11 $((10 + N)))
python3 /demo/dds.py "$SELF" "$peers" "$CLOCK_K" > /tmp/fastdds.xml
export FASTRTPS_DEFAULT_PROFILES_FILE=/tmp/fastdds.xml RMW_IMPLEMENTATION=rmw_fastrtps_cpp
export SIDE=dn
cd /opt/rf-channel
trap 'kill -TERM $(jobs -p) 2>/dev/null' TERM INT
CLOCK_TOPIC=/dn/clock python3 vclock_bridge.py --ros-args -r __ns:=/dn &
graph=$(seq -s, -f "/r%g/clock" 1 "$N")
DURATION_S=0 COUNT_TOPICS=/chatter:std_msgs/String GRAPH_TOPICS=$graph \
    python3 clock_probe.py --ros-args -r __ns:=/dn -r /clock:=/dn/clock &
if [ -n "${DRIVE_GO:-}" ]; then
    until [ -e "$DRIVE_GO" ]; do sleep 0.2; done
    echo "side dn: $DRIVE_GO seen, drives start"
fi
for i in $(seq 1 "$N"); do
    WAIT_PEER=1 CMD_HZ=${CMD_HZ:-100} WALL_LIMIT_S=${DRIVE_WALL_S:-600} \
        python3 drive_check.py --ros-args -r __ns:=/r$i -r /clock:=/dn/clock \
        | sed -u "s/^/r$i /" &
done
wait
wait
