# rf-channel contract

Scripts, test harnesses and control tools talk to the broker through four
interfaces: its environment, the lines it prints, its control socket, and
the ZMQ sample sockets. This file is the reference for all four. Scripts parse
them, so they are kept **byte for byte**. Python-style number formats,
list formats and error texts are deliberate. Change one only with every
reader that depends on it.

Anything new goes in a new line, a new key at the end of a reply, or a new
variable whose default keeps the old behaviour.

## 1. Environment

Required. A missing one prints `error: <NAME> is required` and exits 1:

| Variable | Meaning |
|---|---|
| `GNB_TX_ADDR` | gNB transmit side; the broker **connects** a REQ |
| `GNB_RX_BIND` | gNB receive side; the broker **binds** a REP |
| `UE_DL_BINDS` | comma list, one per UE; the broker **binds** a ROUTER for UE i's receiver |
| `UE_UL_ADDRS` | comma list, one per UE; the broker **connects** a REQ to UE i's transmitter |

Every address starts with `tcp://`. The number of UEs, N, is the length of
`UE_DL_BINDS`. Every per-UE list must have N entries.

Optional:

| Variable | Default | Meaning |
|---|---|---|
| `UE_DL_DELAYS` | `0,...` | per-UE downlink delay in samples, ≥ 0 |
| `CHANNEL_GAINS_DL` | `1.0,...` | per-UE downlink amplitude gain, finite, in [0, 1] |
| `CHANNEL_GAINS_UL` | `1.0,...` | per-UE uplink gain before the sum, in [0, 1] |
| `NOISE_AMPLITUDE_DL` | `0.0` | Gaussian noise per UE receiver; 0 builds no noise source |
| `NOISE_AMPLITUDE_UL` | `0.0` | Gaussian noise added once, after the uplink sum |
| `NOISE_POOL` | `0` | > 0: draw this many samples once and read them from a random offset; 0: draw every sample |
| `NOISE_SEED` | `0` | seed base, 0 to 999999999 (see below) |
| `FADING_SEED` | `NOISE_SEED` | seed base of the fading patterns, 0 to 999999999 (section 4) |
| `SAMPLE_RATE` | `11.52e6` | samples per virtual second |
| `CLOCK_K` | unset | virtual seconds per wall second; sets both paces |
| `DL_THROTTLE_SPS` | `11.52e6` | downlink pace in samples/s; 0 disables |
| `UL_PACE_SPS` | `5.76e6` | pace of substituted uplink zeros; 0 disables |
| `UL_PACE_BURST_MS` | `1.0` | size of one substituted-zeros chunk, > 0 |
| `ZMQ_TIMEOUT_MS` | `100` | send timeout on a UE's downlink socket, > 0 |
| `UE_FAIL_MS` | `1000` | a UE leg with no answer this long goes down, > 0 |
| `UE_RETRY_MS` | `2000` | a down uplink leg re-arms this often, > 0 |
| `REJOIN_RATE_LOG_S` | `30` | after a leg comes up, log every leg's rate for this long; 0 disables |
| `CHANNEL_CTRL_BIND` | empty | bind address of the control socket; empty: none |
| `BROKER_PROBE` | unset | `1` prints the timing probe lines (for debugging, not a contract) |

With `CLOCK_K` set, the downlink pace is `K x SAMPLE_RATE` and the uplink
substitution pace is half of that. Setting `DL_THROTTLE_SPS` or
`UL_PACE_SPS` as well is an error.

Noise seeds: each generator has the seed `NOISE_SEED x 1000 + leg`. The
leg is i for UE i's downlink (0-based) and 99 for the uplink. Runs with the
same base get the same noise. Runs with different bases share no
generator.

Errors: every problem is one line on stderr, `error: <text>`, and the exit
code is 1. Unparsable numbers are reported as
`<NAME> is not an integer: '<value>'` or `<NAME> is not a number: '<value>'`,
with the value quoted as Python's `repr` would quote it.

## 2. Start lines (stdout)

Printed in this order:

```
zmq broker up: DL <gnb_tx> -> [<dl binds>] (delays [<d>, ...], gains [<g>, ...], noise <a>, throttle <sps> S/s), UL [<ul addrs>] (gains [<g>, ...]) -> sum -> <gnb_rx> (noise <a>, substitution pace <sps> S/s in <ms> ms chunks), ue leg fail/retry <fail>/<retry> ms, rejoin rate log <s> s
zmq broker build: rs <build id>
zmq broker noise: pool of <n> samples per source[, seed base <b>]
zmq broker noise: every sample drawn[, seed base <b>]
zmq broker fading: seed base <b>
zmq broker clock: K <k> at <srate> S/s (DL throttle <sps> S/s, UL pace <sps> S/s)
channel control listening on <bind>
```

- **Banner:** always printed. Lists print as Python lists of strings (`['tcp://...', ...]`).
  Floats in lists and `noise` use Python's `repr` (`1.0`, `0.25`). Rates
  and `ms` use Python's `%g` (`1.152e+07`, `5.76e+06`, `1`, `30`).
- **Build line:** always printed. The build id is a hash of the crate
  sources, set at image build (`Dockerfile`). Outside an image it is `dev`.
- **Noise line:** printed only when a noise amplitude is > 0. It is one of
  the two forms above. `, seed base <b>` appears only when `NOISE_SEED` is
  not 0.
- **Fading line:** printed only when `FADING_SEED` is set.
- **Clock line:** printed only when `CLOCK_K` is set.
- **Control line:** printed only when `CHANNEL_CTRL_BIND` is set.

## 3. Run lines (stdout)

`<ue>` is `ue1`, `ue2`, ... (1-based). The dash in the DOWN lines is
U+2014.

```
<ue> DL leg UP
<ue> DL leg DOWN — discarding
<ue> UL leg UP
<ue> UL leg DOWN — substituting zeros
<ue> UL re-anchored <+n> samples (DL epoch moved)
<ue> left: TCP close on its <UL|DL> leg — both legs down
<ue> <UL|DL> leg: TCP close of a process already counted gone
rate log: <ue> <UL|DL> UP — every leg's rate, 1/s for <s> s
rate <ue>: UL <x.xx> (UE <x.xx>, subst <x.xx>) DL <x.xx> MS/s, UL <up|down> DL <up|down>
rate log: crawl over after <n> s (chain below <x.xx> MS/s)
```

A second's `rate` lines are written in one write, so they are never mixed
with other lines. Warnings go to stderr as `warning: <text>`.

## 4. Control socket

There is a REP socket on `CHANNEL_CTRL_BIND`. Each request is one JSON
object, and each reply is one JSON object. Replies are formatted as
Python's `json.dumps` formats them: `", "` and `": "` separators, keys in
the order below, and floats in `repr` form.

| Request | Reply |
|---|---|
| `{"cmd": "get_state"}` | the state |
| `{"cmd": "get_clock"}` | the clock |
| `{"cmd": "set_gains", "dl": [..], "ul": [..]}` | the state after the change |
| `{"cmd": "set_gains", "at": n, "dl": [..], "ul": [..]}` | the state now; the change comes at sample `n` |
| `{"cmd": "set_fading", "at": n, "dl": [..], "ul": [..], "k_db": [..]}` | `{"ok": true, "at": m}`: fading changes at sample `m` |
| `{"cmd": "set_noise", "dl": a, "ul": a}` | the state after the change |

In `set_*`, `dl` and `ul` are each optional. In `set_noise`, and in
`set_gains` without `at`, they are applied dl first, and the first error
stops the request.

**Without `at`**, a gain takes effect on each leg at the next reply it
sends. **With `at`**, it takes effect at exactly sample `n`, even inside a
reply:

- `n` counts as `get_clock`'s `samples` does. A downlink leg uses the
  position at the UE's receiver, its `UE_DL_DELAYS` included; an uplink leg
  uses the position of the sum.
- Send it ahead of time: read `samples`, add a lead. If a leg the command
  names has already handed out sample `n`, the whole command is refused and
  nothing changes. So is a command with any other error.
- Commands may arrive in any order. At the same `n`, the later one wins.
- A gain set without `at` holds until the next timed change comes due.
- `gains_dl` and `gains_ul` in the state are the gains in force, so a
  timed change shows there only once its sample has been handed out.
- `set_noise` ignores `at`.

### Fading

`set_fading` multiplies a leg's samples by a moving complex factor, after
the gain and before the noise. It is a model (Clarke / Jakes), not a
measurement of any place. With no `set_fading` sent, no sample changes.

- `dl` and `ul` hold one entry per UE: the Doppler in Hz, 0 to 500, or
  `null` for no fading. 0 keeps the factor where it is (a UE that stopped).
  At least one of the two is needed; a direction left out does not change.
- `k_db` holds one entry per UE: the power of a direct path over the
  reflections', in dB, -100 to 100, or `null` for none. Left out, it is all
  `null`. It applies to the directions named in the same command.
- `at` is needed. It counts and is refused when late as for `set_gains`.
  The change comes at the first multiple of 256 at or after it, which the
  reply gives. Of two commands for the same multiple, the last sent wins.

The factor at a leg's position p is a function of the distance travelled d,
in wavelengths: the sum of Doppler x samples / `SAMPLE_RATE` since the
fading was last turned on. So d is 0 there, and a change of Doppler does
not make the factor jump. With u1, u2, ... the leg's random numbers:

```
wave m = 0..31:  a = 2 pi (m + u[2m+1]) / 32,  b = 2 pi u[2m+2]
direct path:     a = 2 pi u[65],               b = 2 pi u[66]
R(d) = sum over the waves of exp(i (2 pi d cos(a) + b)) / sqrt(32)
D(d) = exp(i (2 pi d cos(a) + b)) of the direct path
factor = R                                     (k_db null)
factor = (sqrt(K) D + R) / sqrt(K + 1)         (K = 10^(k_db / 10))
```

It is worked out at every multiple of 256 and follows a straight line
between them. Its mean power is 1 over many patterns; one pattern's own
mean over a short distance is not.

The random numbers are SplitMix64's outputs, each shifted right by 11 and
divided by 2^53. The generator starts from the seed `FADING_SEED x 1000 +
leg`, the leg being 100 + i for UE i's downlink (0-based) and 200 + i for
its uplink. So the two directions fade independently. The same seed and the
same commands (`at` included) give the same factors whatever `CLOCK_K` and
the request sizes are.

State:

```
{"ok": true, "n_ues": N, "gains_dl": [..], "gains_ul": [..], "noise_dl": a, "noise_ul": a, "noise_blocks_dl": bool, "noise_blocks_ul": bool, "ue_ul_up": [bool..], "ue_dl_up": [bool..], "ue_ul_dropped": [n..], "ue_ul_padded": [n..], "ue_ul_substituted": [n..], "ue_dl_served": [n..]}
```

Clock:

```
{"ok": true, "samples": n, "wall": t, "k": k|null, "srate": s, "vt_ns": n, "ul_samples": n, "dl_served": [n..], "ue_ul_downs": [n..], "ue_dl_downs": [n..]}
```

- `samples`: samples taken from the gNB so far, which is the downlink
  stream position.
- `wall`: Unix time of the read.
- `k`: `CLOCK_K`, or else the downlink throttle divided by `srate`; `null`
  when the throttle is off.
- `vt_ns`: virtual time, `samples / srate` in ns, rounded down.
- `ue_*_downs`: how many times each leg has gone down.

`samples` and `wall` keep their names and places. New keys go at the end.

Errors: `{"ok": false, "error": "<text>"}`. The texts are:

- `bad json`
- `unknown cmd <repr>`
- `<dir> expects N gains, got M`
- `<dir> gains must be finite and within [0, 1]: <value>`
- `at must be a sample position, an integer >= 0: <value>`
- `at <n> is too late: samples before <m> are already handed out`
- `too many gain changes waiting (4096)`, `too many fading changes waiting (4096)`
- `<dl|ul|k_db> must be a list of N entries, each null or <range>: <value>`
- `set_fading needs dl or ul`
- `at <n> is too large` (`set_fading`)
- `<dir> noise amplitude must be finite and >= 0`
- `<dir> noise blocks not instantiated (NOISE_AMPLITUDE_<DIR> was 0 at start)`

Values are quoted in Python `str`/`repr` format. The broker rejects `NaN` and
`Infinity` as `bad json`.

## 5. ZMQ sample sockets

Samples are complex float32, interleaved I/Q, little-endian, 8 bytes per
sample. This is the format of the ZMQ radio drivers of open-source gNBs
and UEs.

Each request asks for an item count. A body of 4 or more bytes is read as
a little-endian int32. A count > 0 is capped at 65536. A shorter body, or
a count ≤ 0, means "whatever is available", which is also capped at 65536.
A reply holds at most the requested count and is sent as soon as anything
is there.

| Socket | Broker side | Peer side |
|---|---|---|
| gNB transmit | REQ, connect `GNB_TX_ADDR` | REP |
| gNB receive | REP, bind `GNB_RX_BIND` | REQ |
| UE i receive | ROUTER, bind `UE_DL_BINDS[i]` | REQ |
| UE i transmit | REQ, connect `UE_UL_ADDRS[i]` | REP |

- **Downlink:** every UE gets the gNB's stream, delayed by
  `UE_DL_DELAYS[i]` and scaled by its gain, plus its own noise.
- **Uplink:** the gNB gets the gain-weighted sum of the UEs that are up,
  plus one noise source. When no UE is up, the gNB gets zeros at the
  substitution pace.

Stream position is time. When a UE joins or rejoins, its first sample is
placed at the position the downlink anchored for it. A UE that left has
its queued requests dropped.

## 6. Stop

On SIGTERM or SIGINT, every thread stops within one 100 ms poll, and the
process exits 0.
