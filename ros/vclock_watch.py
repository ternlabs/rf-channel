#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""vclock_watch: the watcher. A run where any part fell behind the
virtual clock is VOID, not scored; a part that breaks the clock is a FAIL.

It polls the broker's control socket (get_clock, get_state) every SAMPLE_MS
wall ms, and takes reports from the other parts (watch_report.py: gz_stepper,
vclock_bridge, clock_probe), pairing each with the broker's virtual time
when it arrives. Limits are in virtual time:

  part            VOID when                                  FAIL when
  broker          the clock goes back (a restart), or the
                  broker does not answer for BROKER_SILENT_S
  broker pace     measured K over any PACE_S window outside
                  K +- PACE_TOL
  host            virtual time does not move for STALL_S
  ue<i>           a leg goes down, is substituted, padded
                  or dropped (the broker's splice counters)
  gnb             the UL falls more than one slot further
                  behind the DL than at the window's start,
                  for more than GNB_HOLD_S
  gazebo          more than GZ_MAX_MS behind, or more than   ahead by more than
                  GZ_FRAC of its samples above GZ_SOFT_MS    one physics step
  side_<s>/...    more than ROS_TICKS ticks behind           /clock goes back
                                                             or repeats
  any part        no report for SILENT_S

Scoring starts WARMUP_S wall seconds after every part in EXPECT has
reported, and runs until SIGTERM/SIGINT (or RUN_S wall seconds). Every
sample is written to LOG (optional) as `part,vt_broker,t_part,wall`.

At the end it prints one line `vclock_watch {json}` (all findings), then
the run result:
  VOID <part> <worst lag ms> at vt=<ns>   exit 2 (the first part to void)
  FAIL <part> <why>                       exit 1
  OK                                      exit 0
A FAIL outranks a VOID: a clock bug is not lag.

Environment:
  BROKER_CTRL   broker control endpoint (default tcp://127.0.0.1:5555)
  WATCH_BIND    where parts report (default tcp://*:5600)
  EXPECT        parts that must report, comma separated (e.g.
                gazebo,side_a/bridge,side_a/probe)
  UES           UE legs to watch, 1-based (e.g. 1,2; default none)
  TICK_MS (10) ROS_TICKS (2) STEP_MS (1) GZ_MAX_MS (20) GZ_SOFT_MS (5)
  GZ_FRAC (0.05) PACE_S (5) PACE_TOL (0.10) STALL_S (2) GNB_HOLD_S (1)
  SILENT_S (1) BROKER_SILENT_S (0.5) WARMUP_S (5) SAMPLE_MS (100) RUN_S (0: until a signal)
  LOG           optional CSV path for every sample
"""
import collections
import json
import os
import signal
import sys
import time

import zmq

SLOT = 11_520  # samples in one 1 ms slot at 11.52 MS/s (TS 38.211 4.3)


def env(name, default):
    return float(os.environ.get(name, default))


class Broker:
    def __init__(self, addr):
        self.addr, self.ctx, self.s = addr, zmq.Context.instance(), None

    def ask(self, cmd):
        if self.s is None:
            self.s = self.ctx.socket(zmq.REQ)
            self.s.setsockopt(zmq.LINGER, 0)
            self.s.setsockopt(zmq.RCVTIMEO, 200)
            self.s.connect(self.addr)
        try:
            self.s.send(json.dumps({"cmd": cmd}).encode())
            r = json.loads(self.s.recv())
            return r if r.get("ok") else None
        except zmq.Again:
            self.s.close()
            self.s = None
            return None


class Watch:
    def __init__(self):
        self.expect = [p for p in os.environ.get("EXPECT", "").split(",") if p]
        self.ues = [int(u) - 1 for u in os.environ.get("UES", "").split(",") if u]
        self.tick_ns = env("TICK_MS", "10") * 1e6
        self.ros_max = env("ROS_TICKS", "2") * self.tick_ns
        self.step_ns = env("STEP_MS", "1") * 1e6
        self.gz_max = env("GZ_MAX_MS", "20") * 1e6
        self.gz_soft = env("GZ_SOFT_MS", "5") * 1e6
        self.gz_frac = env("GZ_FRAC", "0.05")
        self.pace_s = env("PACE_S", "5")
        self.pace_tol = env("PACE_TOL", "0.10")
        self.stall_s = env("STALL_S", "2")
        self.gnb_hold = env("GNB_HOLD_S", "1")
        self.silent_s = env("SILENT_S", "1")
        self.broker_silent = env("BROKER_SILENT_S", "0.5")
        self.warmup = env("WARMUP_S", "5")
        self.voids = {}      # part -> {"first_vt", "first_wall", "worst_ms", "why"}
        self.fails = {}      # part -> why
        self.parts = {}      # part -> {"last": wall, "n", "worst_ns", "soft", "lead"}
        self.window = None   # wall time scoring starts
        self.k = None
        self.srate = None
        self.last_vt = -1
        self.last_move = None
        self.last_answer = None
        self.pace = collections.deque()   # (wall, samples)
        self.gnb_base = None
        self.gnb_since = None
        self.ue_base = None
        self.log = open(os.environ["LOG"], "w") if os.environ.get("LOG") else None
        if self.log:
            self.log.write("part,vt_broker,t_part,wall\n")

    def scoring(self, now):
        return self.window is not None and now >= self.window

    def void(self, part, vt, lag_ns, why, now):
        v = self.voids.get(part)
        if v is None:
            self.voids[part] = {"first_vt": vt, "first_wall": now,
                                "worst_ms": lag_ns / 1e6 if lag_ns is not None else None,
                                "why": why}
            print(f"vclock_watch: VOID {part} at vt={vt}: {why}", flush=True)
        elif lag_ns is not None and (v["worst_ms"] is None or lag_ns / 1e6 > v["worst_ms"]):
            v["worst_ms"] = lag_ns / 1e6

    def fail(self, part, why):
        if part not in self.fails:
            self.fails[part] = why
            print(f"vclock_watch: FAIL {part}: {why}", flush=True)

    # -- the broker's own clock, pace, legs and gNB --------------------------
    def on_broker(self, c, st, now):
        if c is None:
            if self.last_answer is not None and self.scoring(now) \
                    and now - self.last_answer > self.broker_silent:
                self.void("broker", self.last_vt, None,
                          f"no answer for {now - self.last_answer:.1f} s", now)
            return None
        self.last_answer = now
        vt, samples = c["vt_ns"], c["samples"]
        self.k, self.srate = c.get("k"), c.get("srate")
        if vt < self.last_vt:
            self.void("broker", vt, None,
                      f"clock went back {self.last_vt} -> {vt} ns (restart)", now)
        if vt != self.last_vt:
            self.last_move = now
        self.last_vt = max(vt, self.last_vt)
        if self.log:
            self.log.write(f"broker,{vt},{samples},{now:.6f}\n")
        if not self.scoring(now):
            self.pace.clear()
            self.gnb_base = None
            self.ue_base = None
            return vt
        if now - self.last_move > self.stall_s:
            self.void("host", vt, None, f"virtual time still for {now - self.last_move:.1f} s", now)
        # pace: K over the trailing PACE_S window
        self.pace.append((now, samples))
        while len(self.pace) > 1 and now - self.pace[1][0] >= self.pace_s:
            self.pace.popleft()
        w0, s0 = self.pace[0]
        if self.k and now - w0 >= self.pace_s:
            k = (samples - s0) / (now - w0) / self.srate
            if abs(k / self.k - 1) > self.pace_tol:
                self.void("broker pace", vt, None, f"K {k:.3f} over {now - w0:.1f} s, set {self.k:g}", now)
        # gNB: the UL's lag behind the DL against the window's start
        d = samples - c.get("ul_samples", 0)
        if self.gnb_base is None:
            self.gnb_base = d
        self.gnb_base = min(self.gnb_base, d)
        if d - self.gnb_base > SLOT:
            self.gnb_since = self.gnb_since or now
            if now - self.gnb_since > self.gnb_hold:
                self.void("gnb", vt, (d - self.gnb_base) / self.srate * 1e9,
                          f"UL {(d - self.gnb_base) / SLOT:.1f} slots further behind DL", now)
        else:
            self.gnb_since = None
        # UE legs: any down, substitution or splice in the window
        if st is not None and self.ues:
            counts = {i: (c["ue_ul_downs"][i], c["ue_dl_downs"][i], st["ue_ul_substituted"][i],
                          st["ue_ul_padded"][i], st["ue_ul_dropped"][i]) for i in self.ues}
            if self.ue_base is None:
                self.ue_base = counts
            for i in self.ues:
                names = ("UL downs", "DL downs", "substituted", "padded", "dropped")
                grew = [f"{n} +{b - a}" for n, a, b in zip(names, self.ue_base[i], counts[i]) if b > a]
                if not st["ue_ul_up"][i]:
                    grew.append("UL down")
                if not st["ue_dl_up"][i]:
                    grew.append("DL down")
                if grew:
                    self.void(f"ue{i + 1}", vt, None, ", ".join(grew), now)
        return vt

    # -- a part's report ------------------------------------------------------
    def on_report(self, r, vt, now):
        part, t = r.get("part"), r.get("t_ns")
        p = self.parts.setdefault(part, {"last": now, "n": 0, "worst_ns": 0, "soft": 0, "lead_ns": 0})
        p["last"] = now
        if t is None or vt is None:
            return
        if self.log:
            self.log.write(f"{part},{vt},{t},{now:.6f}\n")
        if self.window is None and all(e in self.parts for e in self.expect):
            self.window = now + self.warmup
            print(f"vclock_watch: all parts reporting; scoring from wall +{self.warmup:g} s", flush=True)
        if not self.scoring(now):
            return
        lag = vt - t
        p["n"] += 1
        p["worst_ns"] = max(p["worst_ns"], lag)
        if part == "gazebo":
            if -lag > self.step_ns or r.get("lead_max_ns", 0) > self.step_ns:
                p["lead_ns"] = max(p["lead_ns"], -lag, r.get("lead_max_ns", 0))
                self.fail(part, f"ahead of the clock by {p['lead_ns'] / 1e6:.3f} ms")
            if lag > self.gz_soft:
                p["soft"] += 1
            if lag > self.gz_max:
                self.void(part, vt, lag, f"{lag / 1e6:.1f} ms behind", now)
            elif p["n"] >= 20 and p["soft"] > self.gz_frac * p["n"]:
                self.void(part, vt, lag, f"{p['soft']} of {p['n']} samples over "
                          f"{self.gz_soft / 1e6:g} ms behind", now)
        elif part.startswith("side_"):
            if lag > self.ros_max:
                self.void(part, vt, lag, f"{lag / 1e6:.1f} ms behind (limit "
                          f"{self.ros_max / 1e6:g})", now)
            if r.get("back") or r.get("repeats"):
                self.fail(part, f"/clock back {r.get('back', 0)}, repeats {r.get('repeats', 0)}")

    def on_tick(self, now):
        if not self.scoring(now):
            return
        for part in self.expect:
            p = self.parts.get(part)
            if p and now - p["last"] > self.silent_s:
                self.void(part, self.last_vt, None, f"no report for {now - p['last']:.1f} s", now)

    def result(self):
        parts = {k: {"n": v["n"], "worst_ms": v["worst_ns"] / 1e6,
                     **({"over_soft": v["soft"]} if k == "gazebo" else {})}
                 for k, v in self.parts.items()}
        out = {"scored": self.window is not None, "parts": parts,
               "voids": self.voids, "fails": self.fails, "k": self.k}
        print("vclock_watch " + json.dumps(out, sort_keys=True), flush=True)
        if self.fails:
            part, why = next(iter(self.fails.items()))
            print(f"FAIL {part} {why}", flush=True)
            return 1
        if self.window is None:
            missing = [e for e in self.expect if e not in self.parts]
            print(f"VOID watch never scored (no report from {missing})", flush=True)
            return 2
        if self.voids:
            part, v = min(self.voids.items(), key=lambda kv: kv[1]["first_wall"])
            worst = f"{v['worst_ms']:.1f}ms" if v["worst_ms"] is not None else "-"
            print(f"VOID {part} {worst} at vt={v['first_vt']} ({v['why']})", flush=True)
            return 2
        print("OK", flush=True)
        return 0


def main():
    broker = Broker(os.environ.get("BROKER_CTRL", "tcp://127.0.0.1:5555"))
    pull = zmq.Context.instance().socket(zmq.PULL)
    pull.bind(os.environ.get("WATCH_BIND", "tcp://*:5600"))
    sample_s = env("SAMPLE_MS", "100") / 1e3
    run_s = env("RUN_S", "0")
    stop = []
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: stop.append(1))
    w = Watch()
    print(f"vclock_watch: expect {w.expect or '-'}, UEs {[u + 1 for u in w.ues] or '-'}", flush=True)
    t0 = time.monotonic()
    next_sample = 0.0
    vt = None
    poller = zmq.Poller()
    poller.register(pull, zmq.POLLIN)
    while not stop and not (run_s and time.monotonic() - t0 >= run_s):
        now = time.monotonic()
        if now >= next_sample:
            next_sample = now + sample_s
            c = broker.ask("get_clock")
            st = broker.ask("get_state") if c is not None and w.ues else None
            vt = w.on_broker(c, st, now)
            w.on_tick(now)
        if poller.poll(timeout=max(0, int((next_sample - time.monotonic()) * 1e3))):
            while True:
                try:
                    msg = pull.recv(zmq.NOBLOCK)
                except zmq.Again:
                    break
                now = time.monotonic()
                c = broker.ask("get_clock")  # the clock at the report's arrival
                rvt = c["vt_ns"] if c else None
                if rvt is not None and rvt < w.last_vt:
                    w.on_broker(c, None, now)  # a restart: void, and nothing to pair
                    rvt = None
                w.on_report(json.loads(msg), rvt, now)
    if w.log:
        w.log.close()
    return w.result()


if __name__ == "__main__":
    sys.exit(main())
