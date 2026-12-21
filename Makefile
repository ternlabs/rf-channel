# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# No Rust on the hosts: everything builds in Docker.
#   make test    unit tests (cargo test) in the image's test stage
#   make image   the runtime image rf-channel:latest
#   make ros-image  rf-channel-ros:latest (vclock_bridge, clock_probe)
#   make clock-test the clock test, test/clock/run.sh
#   make gz-test    the Gazebo test, test/gz/run.sh
#   make watch-test the watcher test, test/watch/run.sh
#   make noise-test the noise seed test, test/noise/run.sh
#   make gain-test  live gain changes, checked in the samples, test/gain/run.sh
#   make fading-test set_fading against a numpy model, test/fading/run.sh
#   make demo-check the full demo, scored, demo/check.sh;
#                   N=3 for three phones
#
# The checks in three groups, by what they need from the machine:
#   make check-free   no 5G stack, no ROS: unit tests and the broker with fake
#                     gNB and UEs on --network none. Runs beside anything.
#   make check-sim    no 5G stack, but ROS, Gazebo and lag or rate limits
#                     (clock, gz, watch). Runs beside builds; a heavily loaded
#                     machine can fail them, so rerun a FAIL on a quiet one.
#   make check-stack  the full stack: core, gNB, phones, Gazebo (demo-check).
#                     One full stack per machine at a time. Its subnet
#                     is 10.63.1.0/24.
.PHONY: test image ros-image gz-image clock-test gz-test watch-test noise-test gain-test fading-test demo-check check-free check-sim check-stack
check-free: test noise-test fading-test gain-test
check-sim: clock-test gz-test watch-test
check-stack: demo-check
test:
	docker build --progress=plain --target test -t rf-channel-test .
image:
	docker build -t rf-channel:latest .
ros-image:
	docker build -t rf-channel-ros:latest ros
clock-test: image ros-image
	test/clock/run.sh
gz-image: ros-image
	docker build -t rf-channel-gz:latest gz
gz-test: image gz-image
	test/gz/run.sh
watch-test: image gz-image
	test/watch/run.sh
noise-test: image
	test/noise/run.sh
gain-test: image ros-image
	test/gain/run.sh
fading-test: image ros-image
	test/fading/run.sh
demo-check: image gz-image
	demo/check.sh
