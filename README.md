**rf-channel: repeatable 5G radio runs, with the radio, ROS 2 and Gazebo on one virtual clock.**

Version 0.1.0. Licence: Apache-2.0 (`LICENSE`, `NOTICE`).

rf-channel sits between one 5G base station and several phones (UEs) that
talk the ZMQ I/Q sample protocol. Each phone gets its own copy of the
downlink with its own gain, noise and delay; the phones' uplinks are summed
for the base station. The stream position (samples / sample rate) is the
clock, and ROS 2 nodes and Gazebo follow it, so a run does not depend on how
fast the machine is: it can be repeated, and run at a fraction of real time
with the same result.

- One broker serves several UEs in one cell.
- One virtual clock for the radio, ROS 2 (`/clock`) and Gazebo (stepped).
- A watcher marks a run VOID when any part falls behind the clock.
- Per-UE gain, noise (with a seed) and fast fading (with a seed).
- A demo: 2 or 3 simulated robots, each driven over its own phone.

## Status

Release 0.1.0. The environment, log lines, control socket and wire are a
contract: `docs/CONTRACT.md`. Contributing: `CONTRIBUTING.md`.

## Contents

- `src/`: the broker (Rust).
- `docs/CONTRACT.md`: environment, log lines, control socket and wire.
- `ros/`: the ROS 2 clock bridge, clock probe and watcher.
- `gz/`: the Gazebo stepper and the demo's drive script.
- `demo/`: the full demo and its scoring.
- `test/`: the checks run by the `make` targets below.

## Quick start

You need Docker, `make` and `python3` (standard library only, for the
checks' scoring); everything else builds in images.

    make image ros-image    # broker, and the ROS 2 image
    make check-free         # unit tests, noise, fading and gain checks
    make check-sim          # clock, Gazebo and watcher checks
    make demo-check         # the full demo, scored; N=3 for three phones

ROS 2 and Gazebo need not be installed: the images bring them. The ROS 2
image starts from the official ROS 2 Jazzy image (`ros/Dockerfile`), and the
targets that need Gazebo build an image with it on top (`gz/Dockerfile`).

`check-free` runs no 5G stack and no ROS nodes, and runs beside anything.
`check-sim` runs ROS and Gazebo and keeps to lag and rate limits, so rerun a
failure on a quiet machine. `demo-check` needs the full stack (core, base
station, phones, Gazebo); run only one at a time per machine, as it uses the
subnet 10.63.1.0/24.

## The clock

Virtual time is the gNB's downlink stream position divided by the sample
rate. It starts at 0 when the broker starts and only goes up.

- `CLOCK_K` (virtual seconds per wall second) sets the pace: the downlink
  throttle becomes `K x SAMPLE_RATE` and the uplink substitution pace
  `K x SAMPLE_RATE / 2`. Setting `CLOCK_K` together with `DL_THROTTLE_SPS`
  or `UL_PACE_SPS` is a config error. K is fixed for the run.
- `SAMPLE_RATE` (default `11.52e6`).
- `get_clock` on the control socket returns `samples`, `wall`, then `k`
  (null when the downlink throttle is off), `srate`, `vt_ns` (virtual time
  in ns, rounded down), `ul_samples` (sent to the gNB) and `dl_served` per
  phone.

## Noise

`NOISE_AMPLITUDE_DL` and `NOISE_AMPLITUDE_UL` add Gaussian noise (0, the
default, adds none). Every generator has a fixed seed, so a run's noise
repeats run to run: phone i's downlink uses seed i, the uplink seed 99.
`NOISE_SEED` (default 0) moves them all to the block `base x 1000`: runs
with the same base get the same noise, runs with different bases share no
generator. The noise line at start names the base when it is not 0.

## Fading

The control command `set_fading` multiplies a phone's samples by a moving
random factor, set by a Doppler in Hz, with an optional direct path. It is
the textbook model (Clarke / Jakes), not a measurement of any place, and off
until the command is sent. It follows the sample count, so runs with the
same `FADING_SEED` and the same commands get the same fading at any clock
speed. `test/fading/run.sh` checks it against a separate version of the
formula. Details: `docs/CONTRACT.md`, section 4.

## ROS 2

`ros/` builds `rf-channel-ros` (`make ros-image`), the official ROS 2 Jazzy
image plus two nodes:

- `vclock_bridge.py` polls `get_clock` and publishes `rosgraph_msgs/Clock`
  on the tick grid (`TICK_MS`, default 10). If virtual time goes back (a
  broker restart) it prints a `VOID` line and exits 2.
- `clock_probe.py` checks `/clock` from inside ROS (see its docstring).

Run one bridge per ROS side, with `/clock` remapped to a topic of that side
on every node there (`--ros-args -r /clock:=/a/clock`). A shared `/clock`
across a link makes time go back: in the clock test's control run, each
side saw about a thousand back steps in 20 s.

Stock nodes built on wall timers (the demo `talker`, `cam2image`) keep
their wall rate at any K: they do not follow the virtual clock.

### The clock test

`make clock-test` (`test/clock/run.sh`): a fake gNB drives the broker at
K = 1.0 and 0.5, two ROS sides each run their own bridge, and the script
prints numbered verdicts (clock monotonic and on grid, measured K, a
ROS-time timer, locality, the shared-`/clock` control, the stock timer
report).

## Gazebo

Gazebo (Harmonic, gz-sim 8) starts paused. `gz/gz_stepper.py` polls the
broker's `vt_ns` and asks the world control service
(`WorldControl{pause: true, multi_step: n}`) for the physics steps that
bring sim time up to it, rounded down to the step. It confirms sim time
from the world's clock topic before it asks again, so Gazebo can lag the
clock but never lead it. The robot side bridges its topics with the stock
`ros_gz_bridge` and runs on `/clock` from its own `vclock_bridge`.

Notes:
- Gazebo publishes its clock on every update loop, paused or not (about
  1 kHz). Reading it in the same Python process makes service replies
  time out, so the stepper reads it in a child process.
- At real-time factor 1 Gazebo spends about 1 ms of wall time per 1 ms
  step, even in a burst. The stepper sets RTF 100 (`RTF`) so a burst
  catches up fast; `set_physics` replies false even when it applies.
- A request whose reply is lost may still be applied: the stepper waits
  for the clock instead of sending it again.
- Across containers, gz-transport needs the same `GZ_PARTITION` everywhere
  (the default partition is per host). Discovery works on a Docker bridge
  network.

`make gz-test` (`test/gz/run.sh`) builds the `rf-channel-gz` image and
drives the stock `diff_drive` example world. The same velocity script runs
on `vehicle_blue` at K = 0.5 and 0.25 (stepped) and at K = 0.25 with Gazebo
free-running (the control). It prints verdicts: Gazebo never ahead, lag
p99 <= 50 ms and max <= 200 ms virtual, the same pose at both speeds
(within 0.05 m and 0.05 rad), and a different pose in the control.

## The watcher

A part that falls behind the virtual clock does not break it: it simply
sees less of it. A run where that happened is not a valid result, so
`ros/vclock_watch.py` marks it VOID instead of scoring it. It polls the
broker's control socket and takes reports over ZMQ (`WATCH_ADDR`,
`ros/watch_report.py`) from `gz_stepper`, `vclock_bridge` and
`clock_probe`, pairing each with the broker's virtual time. Its docstring
holds the full table; in short:

- broker: restarted (the clock went back), silent, or pace off K by more
  than 10 % over 5 s; the host: virtual time still for 2 s.
- a UE: a leg went down, or the UL splice substituted, padded or dropped
  samples (`get_clock`'s `ue_ul_downs` / `ue_dl_downs` and `get_state`).
- the gNB: its UL more than one slot further behind its DL than usual,
  for 1 s.
- Gazebo: more than 20 ms behind, or more than 5 % of samples over 5 ms;
  a FAIL if it is ever ahead by more than one step.
- a ROS side: more than 2 ticks behind; a FAIL if `/clock` goes back or
  repeats.

It ends with `OK` (exit 0), `VOID <part> ...` (exit 2) or `FAIL <part>
...` (exit 1). Scoring starts 5 s after every expected part has reported.

`make watch-test` (`test/watch/run.sh`) runs the whole rig (fake gNB with
its UL, broker, fake UE, stepped Gazebo, one ROS side, the watcher). It
injects one fault per run after the warm-up and checks that the run is
VOID naming that part: Gazebo paused, the ROS side's CPU throttled, the UE
killed, the broker restarted. It then runs 10 clean runs, which must all be
OK.

## The full demo

`demo/` is the whole system on one host: Open5GS, the gNB, N = 2 or 3
rust-ue phones, the broker, Gazebo with one robot per phone, and ROS 2
over the radio. Each robot's side (`demo/side.sh`: its clock, ROS-Gazebo
bridge and probe) runs in its phone's network namespace and reaches the
core only through the phone's PDU session. The core's side
(`demo/dn.sh`) drives every robot with `drive_check`, on its own clock.
DDS uses unicast peers on the session addresses, and its discovery and
heartbeat periods are scaled by 1/K (`demo/dds.py`).

`demo/check.sh` (`make demo-check`; `N=3` for three phones) runs the
demo at K_A = 0.5, then at K_B = 0.25 (set `K_A` and `K_B` to change
them), with the watcher on, and scores the pair with
`demo/score.py`. Once every phone is up, iperf3 sends UDP both ways
over each phone's session (by default 1 Mbit/s up and 2 Mbit/s down, in
virtual time) while the robots drive; `LOAD=0` leaves it out. The verdicts:

1. attach: every phone attached (TUN up) at both K.
2. clock: the watcher said OK, and every ROS side and phone kept to the
   virtual clock (no back steps, on the tick grid, pace K).
3. loop: every robot drove the script and stopped where the script, run
   on a unicycle with the robot's own speed and acceleration limits, ends.
4. ran_same: each phone's RAN events, from its winning PRACH to Msg3,
   fall on the same slots at both K.
5. world_same: each robot ends at the same pose and starts moving at the
   same virtual time at both K.
6. air_path: the odometry and the commands went over the phones' radio
   links (rue0 byte counts).
7. load: each phone's iperf3 ran to its end in both directions, with the
   datagram loss under the limit.

It exits 0 PASS, 1 FAIL or 2 VOID (the watcher voided a run: a part fell
behind the clock). Logs, event files and the summary go to
`check-out/<time>/`. The UE, gNB and core images come from rust-ue
(`RUST_UE_REF`, default v0.4.0).

Each phone gets three data bearers (`BEARERS=3`, the default): the
default flow (5QI 9) for the bulk traffic, robot commands on UDP 5300 down
(the bridge's control port) on 5QI 5, and ROS 2 discovery (UDP 7410 to
7420) on 5QI 6, so that bulk traffic does not crowd out a new controller's
discovery, and commands have a bearer apart from discovery. `BEARERS=2` puts
commands and discovery on one 5QI 5 bearer, `BEARERS=1` gives the default
flow only. The phone must handle the extra bearers: rust-ue v0.3.0 does,
v0.2.1 does not (it refuses them and keeps reconnecting), so an older
phone needs `BEARERS=1`.

## Known limits

- One base station only: no multi-cell and no handover.
- The speed K is fixed for a run. The checks run at K = 1.0, 0.5 and 0.25
  (the demo at 0.5 and 0.25). Speeds below 0.25 are not promised.
- At full speed (K = 1) the demo does not promise that radio events fall on
  the same slots as at a slower speed; the demo's `ran_same` check compares
  0.5 and 0.25.
- Stock ROS 2 nodes built on wall timers keep their wall rate at any K.
- Fading is the textbook model, not a measurement of any place.
- The demo's own drives send nothing to UDP port 5300, so its verdicts do not
  test the command bearer.

## Contributing

The repository is published one way, one commit per release: see
`CONTRIBUTING.md` before opening a pull request. Bug reports are welcome as
issues.

## Licence

Apache-2.0 (`LICENSE`, `NOTICE`).
