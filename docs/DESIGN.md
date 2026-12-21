# Design notes

These notes explain how the parts of rf-channel behave. You do not need them to
run it. The broker's interfaces are specified in [`CONTRACT.md`](CONTRACT.md).

## Clock and ROS 2

`ros/vclock_bridge.py` polls `get_clock` and publishes `rosgraph_msgs/Clock` on
the tick grid. The tick is `TICK_MS`, 10 ms by default. If virtual time goes
back, the broker has restarted. The bridge then prints a `VOID` line and exits 2.

`ros/clock_probe.py` checks `/clock` from inside ROS. Its docstring lists what it
measures.

`rf-channel-ros` is built on the official ROS 2 Jazzy image (`ros/Dockerfile`).
`rf-channel-gz` adds Gazebo on top of it (`gz/Dockerfile`).

### The clock test

`make clock-test` runs `test/clock/run.sh`. A fake gNB drives the broker at K =
1.0 and 0.5. Two ROS sides each run their own bridge. The script prints numbered
verdicts for a monotonic on-grid clock, measured K, a ROS-time timer, locality and
a control run. It also reports, without scoring, which clock the stock `talker`
and `cam2image` nodes follow.

In the control run both sides share one `/clock`, and the locality check must
fail. In a 20 s control run each side saw about a thousand back steps. The script
prints the count but does not score it.

## Gazebo stepper

`gz/gz_stepper.py` calls the world control service with
`WorldControl{pause: true, multi_step: n}`. The target is the virtual time rounded
down to the physics step. The service may reply before the steps are done, so the
stepper confirms sim time on the world's clock topic before it asks again.

- Gazebo publishes its clock on every update loop, paused or not, at about 1 kHz.
  Reading it in the same Python process makes service replies time out. The
  stepper reads it in a child process.
- At real-time factor 1, Gazebo spends about 1 ms of wall time on each 1 ms step,
  even in a burst. The stepper sets a factor of 100 (`RTF`) so that it catches up
  quickly. `set_physics` replies false even when it applies the change.
- A request whose reply is lost may still have been applied. The stepper waits
  for the clock and sends the request again only after a second without progress.
- Across containers, gz-transport needs the same `GZ_PARTITION` everywhere,
  because the default partition is per host. Discovery works on a Docker bridge
  network.

### The Gazebo test

`make gz-test` runs `test/gz/run.sh` on the stock `diff_drive` example world. One
velocity script drives `vehicle_blue` stepped at K = 0.5 and 0.25. A third run at
K = 0.25 leaves Gazebo free-running as the control.

## Watcher

`ros/vclock_watch.py` polls the broker's control socket. The stepper, clock
bridges and probes send it reports over ZMQ (`WATCH_ADDR`,
`ros/watch_report.py`). It pairs each report with the broker's virtual time on
arrival. A report never blocks the sender.

Every limit is an environment variable, listed in the script's docstring. The gNB
limit compares the uplink's lag with the smallest lag seen since scoring started.
The Gazebo share of late samples is judged from 20 samples on. A watcher that
never started scoring reports VOID.

### The fault test

`make watch-test` runs `test/watch/run.sh` with a fake gNB, the broker, a fake UE,
a stepped Gazebo, one ROS side and the watcher. Each fault run injects one fault
after the warm-up and must end VOID naming that part:

| Fault | Part named |
|---|---|
| Gazebo container paused | `gazebo` |
| ROS side's CPU throttled | `side_a` |
| UE killed | `ue1` |
| Broker restarted | `broker` |

Ten clean runs follow, and all must end OK.

## Demo

Each robot's side (`demo/side.sh`) runs in its phone's network namespace. The
core side (`demo/dn.sh`) drives every robot with `gz/drive_check.py` on its own
clock. The demo sets noise of 0.02 on the downlink and 0.01 on the uplink, with
seed base 7, the same at both speeds.

iperf3 starts once every phone is up and runs for 30 virtual seconds
(`LOAD_S`). The drives start 10 virtual seconds into it (`LOAD_LEAD_S`).
`LOAD_UL` and `LOAD_DL` set the rates.

### DDS periods

DDS keeps time on the wall clock. `demo/dds.py` divides its discovery and
heartbeat periods by K, so that each keeps the same length in virtual time. The
participant lease is 60 virtual seconds instead of the default 20, so that a few
seconds of lost signal do not drop a robot. Peers are found by unicast on the
session addresses.

### Bearers

`demo/mongo-init/` provisions the subscribers. With `BEARERS=3`, the default,
each phone has the default flow (5QI 9) and two more. Robot commands on UDP 5300
down use 5QI 5. ROS 2 discovery uses 5QI 6, on the even UDP ports from 7410 to
7420. Bulk traffic therefore does not crowd out a new controller's discovery, and
commands have a bearer apart from discovery. `BEARERS=2` puts commands and
discovery on one 5QI 5 bearer. `BEARERS=1` gives the default flow only.

### README pictures

`demo/media/gen_demo_check.py` and `demo/media/gen_robots.py` build the pictures
from a run's folder, `check-out/<time>`.
