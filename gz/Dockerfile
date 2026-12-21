# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# rf-channel's Gazebo side: Gazebo Harmonic (gz-sim 8) with ros_gz, the
# official pairing for ROS 2 Jazzy, on top of rf-channel-ros. Adds
# gz_stepper (Gazebo in lockstep with the broker's clock) and drive_check,
# and iperf3 for the demo's load (demo/check.sh). iperf3 is built from
# the release, pinned by hash, rather than taken from Ubuntu 24.04, whose
# older version (3.16) uses much more CPU per sender.
FROM rf-channel-ros:latest AS iperf3
ADD --checksum=sha256:de018b5252e2a7068c89fac8b35a295d83334f2b7814aa9532a2a8107b04a4a9 \
    https://github.com/esnet/iperf/releases/download/3.22.1/iperf-3.22.1.tar.gz /tmp/iperf3.tar.gz
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev make \
    && mkdir /tmp/iperf3 && tar -xzf /tmp/iperf3.tar.gz -C /tmp/iperf3 --strip-components=1 \
    && cd /tmp/iperf3 && ./configure --disable-shared --without-openssl --without-sctp \
    && make -j"$(nproc)" && make install

FROM rf-channel-ros:latest
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ros-jazzy-ros-gz \
    && rm -rf /var/lib/apt/lists/*
COPY --from=iperf3 /usr/local/bin/iperf3 /usr/local/bin/iperf3
COPY *.py /opt/rf-channel/
