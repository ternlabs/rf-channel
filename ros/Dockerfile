# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# rf-channel's ROS 2 side: vclock_bridge (the broker's clock as /clock) and
# clock_probe (checks it from inside ROS). The official ROS 2 Jazzy image,
# pinned by digest (the multi-arch index of ros:jazzy-ros-base), plus pyzmq
# and the stock demo nodes the clock test uses as its wall-timer control.
FROM ros:jazzy-ros-base@sha256:c7f97b40c5f31c00622bad14535a1fda6cc4d650f3c4c1b21e898cb68e68f75c
RUN apt-get update && apt-get install -y --no-install-recommends \
        python3-zmq ros-jazzy-demo-nodes-cpp ros-jazzy-image-tools \
    && rm -rf /var/lib/apt/lists/*
COPY vclock_bridge.py clock_probe.py watch_report.py vclock_watch.py /opt/rf-channel/
