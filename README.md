# rf-channel

**A virtual 5G radio channel and clock that keeps the radio, ROS 2 and Gazebo in
step.**

rf-channel sits between one 5G base station (gNB) and several phones (UEs) that
exchange I/Q samples over ZMQ. Each phone gets its own copy of the downlink, with
its own gain, delay and noise. The phones' uplinks are summed for the base
station. No radio hardware is involved.

It is for testing robots and ROS 2 applications over a 5G link in software. The
position in the sample stream is the clock. ROS 2 nodes and Gazebo follow that
clock, so a run can be slowed to a fraction of real time and repeated.

- One broker serves several UEs in one cell
- One virtual clock for the radio, ROS 2 and Gazebo
- A watcher that marks a run VOID when a part falls behind the clock
- Gain, delay and fast fading set per UE, and seeded noise
- A demo that drives 2 or 3 simulated robots, each over its own phone

> **Status:** v0.1.0. Verified over emulated radio with rust-ue v0.4.0 phones, an
> ocudu gNB and an Open5GS core. See [Limitations](#limitations).

![The output of make demo-check: each speed runs, then seven PASS verdicts](demo/media/demo-check.svg)

*Recorded from a run of `make demo-check` with N=2. The output is shortened.*

```mermaid
flowchart LR
    gnb["5G base station (gNB)"]
    subgraph broker["rf-channel broker"]
        dl["Downlink: one copy per UE<br/>gain, noise, delay"]
        sum["Uplink: sum of the UEs"]
        clk["Virtual time<br/>stream position / sample rate"]
    end
    ue1["UE 1 (phone)"]
    ue2["UE 2 (phone)"]

    gnb -- "I/Q downlink" --> dl
    dl --> ue1
    dl --> ue2
    ue1 --> sum
    ue2 --> sum
    sum -- "I/Q uplink" --> gnb

    clk -- "get_clock" --> bridge["ROS 2 clock bridge"]
    bridge -- "/clock" --> ros["ROS 2 nodes"]
    clk -- "get_clock" --> stepper["Gazebo stepper"]
    stepper -- "physics steps" --> gz["Gazebo"]

    watch["Watcher: OK, VOID or FAIL"]
    broker -. "clock and UE state" .-> watch
    bridge -. reports .-> watch
    stepper -. reports .-> watch
```

## Contents

| Folder | Holds |
|---|---|
| [`src/`](src/) | The broker, in Rust |
| [`ros/`](ros/) | The ROS 2 clock bridge, clock probe and watcher |
| [`gz/`](gz/) | The Gazebo stepper and the drive script |
| [`demo/`](demo/) | The full demo and its scoring |
| [`test/`](test/) | The checks run by `make` |
| [`docs/`](docs/) | The interface contract and design notes |

## Features

| Area | Implemented |
|---|---|
| Broker | One gNB and several UEs. The downlink is copied to each UE and the uplinks are summed |
| Clock | Virtual time from the downlink stream position, paced by `CLOCK_K` |
| Noise | Gaussian noise on each UE's downlink and on the summed uplink, with fixed seeds |
| Fading | Clarke / Jakes fast fading per UE, with a Doppler in Hz and an optional direct path |
| Gain and delay | Gain per UE in both directions, changeable at an exact sample. Downlink delay per UE, set at start |
| Control socket | JSON requests for state, clock, gains, noise and fading |
| ROS 2 clock bridge | Publishes the virtual clock as `/clock` |
| Gazebo stepper | Steps a paused world up to the virtual time |
| Watcher | Ends a run as OK, VOID or FAIL |
| Demo | Open5GS, a gNB, rust-ue phones, Gazebo robots and ROS 2 over the radio, with a scored check |

## Quick start

You need Docker, `make` and `python3` with its standard library. Everything else,
ROS 2 Jazzy and Gazebo included, builds in images.

```sh
make image ros-image    # the broker and the ROS 2 image
make check-free         # unit, noise, fading and gain checks
make check-sim          # clock, Gazebo and watcher checks
make demo-check         # the full demo, scored
```

`check-free` needs no 5G stack and no ROS nodes. `check-sim` has lag and rate
limits, so rerun a failure on a quiet machine. `demo-check` starts the full stack
on the subnet 10.63.1.0/24. Run only one at a time per machine. Its first run
compiles the gNB and takes a while.

## The clock

Virtual time is the gNB's downlink stream position divided by the sample rate. It
starts at 0 when the broker starts and only goes up. `CLOCK_K` sets how many
virtual seconds pass in one wall second.

```mermaid
flowchart LR
    gnb["gNB"] -- "downlink samples" --> broker["Broker"]
    broker --> vt["Virtual time<br/>samples / sample rate<br/>paced by CLOCK_K"]
    vt -- "get_clock" --> bridge["ROS 2 clock bridges"]
    vt -- "get_clock" --> stepper["Gazebo stepper"]
    vt -- "get_clock" --> watch["Watcher"]
```

| Variable | Default | Effect |
|---|---|---|
| `CLOCK_K` | unset | Paces the downlink at `K x SAMPLE_RATE` and the substituted uplink at half that. Fixed for a run |
| `SAMPLE_RATE` | `11.52e6` | Samples per virtual second |
| `NOISE_AMPLITUDE_DL` | `0.0` | Noise at each UE receiver. 0 adds none |
| `NOISE_AMPLITUDE_UL` | `0.0` | Noise added once to the summed uplink. 0 adds none |
| `NOISE_SEED` | `0` | Seed base. The same base repeats the same noise |
| `FADING_SEED` | `NOISE_SEED` | Seed base of the fading patterns |

`CLOCK_K` cannot be combined with `DL_THROTTLE_SPS` or `UL_PACE_SPS`.

## Configuration

The broker requires `GNB_TX_ADDR`, `GNB_RX_BIND`, `UE_DL_BINDS` and
`UE_UL_ADDRS`. The two UE lists have one entry per UE. `CHANNEL_GAINS_DL`,
`CHANNEL_GAINS_UL` and `UE_DL_DELAYS` set each UE's gain and downlink delay.
`CHANNEL_CTRL_BIND` opens the control socket, which the clock bridge, stepper and
watcher need.

| Control command | Does |
|---|---|
| `get_state` | Returns gains, noise, leg state and counters |
| `get_clock` | Returns the stream position and virtual time |
| `set_gains` | Changes per-UE gains, now or at a given sample |
| `set_noise` | Changes the noise amplitudes |
| `set_fading` | Turns per-UE fading on, off or to a new Doppler at a given sample |

[`docs/CONTRACT.md`](docs/CONTRACT.md) lists every variable, log line, request and
reply.

## Running with ROS 2

Run one `vclock_bridge` on each ROS side, and remap `/clock` on every node of
that side to the bridge's topic. Do not share one `/clock` across a link. A copy
that arrives late makes time go back on the far side.

```mermaid
flowchart LR
    broker["Broker"]
    subgraph a["ROS side A"]
        ba["vclock_bridge"] -- "/a/clock" --> na["Nodes of side A"]
    end
    subgraph b["ROS side B"]
        bb["vclock_bridge"] -- "/b/clock" --> nb["Nodes of side B"]
    end
    broker -- "get_clock" --> ba
    broker -- "get_clock" --> bb
```

`make ros-image` builds `rf-channel-ros`, with the scripts in `/opt/rf-channel`.
For side A, run the bridge in one shell of an `rf-channel-ros` container:

```sh
BROKER_CTRL=tcp://<broker>:5555 CLOCK_TOPIC=/a/clock python3 /opt/rf-channel/vclock_bridge.py
```

and the side's nodes in another, on the same `/clock` topic:

```sh
ros2 run demo_nodes_cpp listener --ros-args -p use_sim_time:=true -r /clock:=/a/clock
```

Nodes built on wall timers, such as the stock `talker`, keep their wall rate at
any `CLOCK_K`.

## Running with Gazebo

Start Gazebo (Harmonic, gz-sim 8) paused and run `gz/gz_stepper.py` beside it.
The stepper asks for physics steps up to the broker's virtual time. Gazebo may
lag the clock but never leads it.

```mermaid
sequenceDiagram
    participant B as Broker
    participant S as Stepper
    participant G as Gazebo
    loop while the run lasts
        S->>B: get_clock
        B-->>S: vt_ns
        S->>G: WorldControl multi_step n
        G-->>S: clock topic confirms sim time
    end
```

`make gz-image` builds `rf-channel-gz`, which holds Gazebo and the stepper. Set
`BROKER_CTRL` to the control socket and `WORLD` to the world's name. The robot
side bridges its topics with the stock `ros_gz_bridge`.

## Watching a run

A part that falls behind the clock keeps running but sees less of it. Such a run
is not a valid result. `ros/vclock_watch.py` marks it VOID. A part that breaks
the clock is a FAIL, which outranks VOID.

```mermaid
flowchart LR
    broker["Broker"] --> watch["vclock_watch"]
    stepper["Gazebo stepper"] --> watch
    bridges["Clock bridges"] --> watch
    probes["Clock probes"] --> watch
    watch --> ok["OK<br/>exit 0"]
    watch --> voided["VOID and the part<br/>exit 2"]
    watch --> failed["FAIL and the part<br/>exit 1"]
```

| Part | VOID when | FAIL when |
|---|---|---|
| Broker | The clock goes back, or no answer for 0.5 s | |
| Broker pace | Measured K over any 5 s window is more than 10 % off | |
| Host | Virtual time does not move for 2 s | |
| UE | A leg goes down, or uplink samples are substituted, padded or dropped | |
| gNB | Its uplink falls more than one slot further behind its downlink for more than 1 s | |
| Gazebo | More than 20 ms behind, or more than 5 % of samples over 5 ms behind | Ahead by more than one physics step |
| ROS side | More than 2 ticks behind | `/clock` goes back or repeats |
| Any part | No report for 1 s | |

Lags are in virtual time. The silence, pace and hold windows are in wall time.
These are the defaults. Scoring starts 5 s after every expected part has
reported.

## Demo

`make demo-check` runs the whole system on one host with 2 phones. Set `N=3` for
three.

```mermaid
flowchart TB
    subgraph coreside["Core side"]
        core["Open5GS core"]
        dn["demo/dn.sh<br/>drive_check on /dn/clock"]
    end
    gnb["gNB"]
    broker["Broker"]
    subgraph phone["Phone i network namespace, one per phone"]
        ue["rust-ue"]
        side["demo/side.sh<br/>clock bridge, probe,<br/>ROS-Gazebo bridge"]
    end
    gz["Gazebo<br/>one robot per phone"]
    stepper["Stepper"]
    watch["Watcher"]

    core <-- "NGAP, GTP-U" --> gnb
    gnb <== "I/Q over ZMQ" ==> broker
    broker <== "I/Q over ZMQ" ==> ue
    ue <-- "rue0 TUN" --> side
    dn <-- "ROS 2 and iperf3 over the PDU session<br/>5QI 9: bulk, the default<br/>5QI 5: commands, UDP 5300 down<br/>5QI 6: discovery, UDP 7410-7420" --> side
    side <-- "cmd_vel, odometry" --> gz

    broker -. "virtual clock" .-> side
    broker -. "virtual clock" .-> dn
    broker -. "virtual clock" .-> stepper
    stepper -. "physics steps" .-> gz

    broker -- "clock, UE state" --> watch
    stepper -- "reports" --> watch
    side -- "reports" --> watch
    dn -- "reports" --> watch
```

Thick links carry I/Q samples, solid links carry IP, and dotted links follow the
virtual clock. ROS 2 traffic between a robot and the core side crosses the radio.
Clock, Gazebo and watcher traffic use the Docker network, because they belong to
the test rig and not to the robot.

The demo gives each phone three data bearers, so it needs rust-ue v0.3.0 or
later. For a phone that handles only one, set `BEARERS=1`. The demo's drives send
nothing on UDP 5300.

### Scoring

```mermaid
flowchart LR
    a["Run at K_A = 0.5<br/>watcher on"] --> score["demo/score.py"]
    b["Run at K_B = 0.25<br/>watcher on"] --> score
    score --> voided{"A run VOID?"}
    voided -- "yes" --> rvoid["VOID, exit 2"]
    voided -- "no" --> seven["Seven verdicts"]
    seven -- "all pass" --> rpass["PASS, exit 0"]
    seven -- "any fails" --> rfail["FAIL, exit 1"]
```

| Check | Passes when |
|---|---|
| `attach` | Every phone brings up its TUN interface in both runs |
| `clock` | The watcher says OK. Every ROS side's `/clock` only goes up, on the tick grid, within 10 % of K. Every phone counts one slot per 11 520 samples |
| `loop` | Every robot finishes the script within 1 cm and 0.01 rad of the computed path's end |
| `ran_same` | Each phone's events from its winning PRACH to Msg3 fall on the same slot offsets at both speeds |
| `world_same` | Each robot's end poses at the two speeds agree within 5 mm and 0.01 rad, and its start of motion within 20 ms of virtual time |
| `air_path` | Each phone's `rue0` byte counts cover the odometry sent up and the commands sent down |
| `load` | iperf3 runs to its end for each phone and direction with at most 2 % of datagrams lost |

![Computed path of the drive script, and where each robot ended at K=0.5 and K=0.25](demo/media/robots.svg)

*`loop` and `world_same` compare these end poses. This is one run with two
robots. The path is computed from the drive script and the robot's limits. The
end poses come from odometry. The logs keep no driven path.*

| Setting | Default | Effect |
|---|---|---|
| `N` | `2` | Number of phones and robots, 2 or 3 |
| `K_A`, `K_B` | `0.5`, `0.25` | The two speeds |
| `LOAD` | `1` | 1 Mbit/s up and 2 Mbit/s down of UDP per phone, in virtual time. `0` leaves it out, and `load` is not scored |
| `RUST_UE_REF` | `v0.4.0` | The rust-ue release that the phone, gNB and core images build from |

Logs and the summary go to `check-out/<time>/`.

## Verification

| Capability | Result | Check |
|---|---|---|
| Noise seeds | The same seed base gives the same bytes. Different bases share no stream. Noise power is within 5 % of the set value | `make check-free` |
| Fading | Samples match a separate model within 1e-4, and are identical at K = 1, 0.5 and 0.25 | `make check-free` |
| Timed gain changes | Every change lands on its exact sample in both directions at K = 0.5 and 0.25. A late command is refused | `make check-free` |
| ROS 2 clock | At K = 1 and 0.5, `/clock` only goes up, K is within 5 %, a ROS-time timer keeps its virtual rate, and each side's clock stays on that side | `make clock-test` |
| Gazebo stepping | Never ahead of the clock. Lag p99 at most 50 ms and maximum 200 ms virtual. Same pose at K = 0.5 and 0.25 within 0.05 m and 0.05 rad. A free-running Gazebo gives a different pose | `make gz-test` |
| Watcher | Four injected faults each end VOID naming the part. Ten clean runs end OK | `make watch-test` |
| Full system | The seven verdicts above | `make demo-check` |

Every row runs from this repository with Docker. The demo also builds images from
the public rust-ue repository.

## Limitations

- One base station only. There is no multi-cell and no handover.
- The speed K is fixed for a run. The checks run at K = 1, 0.5 and 0.25, and the
  demo at 0.5 and 0.25. Speeds below 0.25 are not promised.
- At full speed, K = 1, radio events are not promised to fall on the same slots
  as at a slower speed. `ran_same` compares 0.5 with 0.25.
- ROS 2 nodes built on wall timers keep their wall rate at any K.
- Fading is the textbook model, not a measurement of any place.
- The demo sends nothing to UDP port 5300, so its verdicts do not test the
  command bearer.

## Contributing

The repository is published one way, one commit per release. Read
[`CONTRIBUTING.md`](CONTRIBUTING.md) before opening a pull request. Bug reports
are welcome as issues. Design notes are in [`docs/DESIGN.md`](docs/DESIGN.md).

## License

Copyright © Tern Labs.

rf-channel is licensed under Apache-2.0. See [`LICENSE`](LICENSE) and
[`NOTICE`](NOTICE).
