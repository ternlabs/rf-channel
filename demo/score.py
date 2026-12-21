#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""score.py: the demo's verdicts, from the runs check.sh saved.

  score.py N DIR_A K_A DIR_B K_B

Each DIR holds one run at one K: watch.log, dn.log, side<i>.log,
events<i>.txt (rue-sniff --events), net<i>.txt (the phone's /proc/net/dev),
iperf_ul<i>.json and iperf_dl<i>.json (iperf3 -J, when the load ran),
broker.log.
A run the watcher marked VOID is not scored: the result is VOID, exit 2.
Otherwise the verdicts, one line each, then exit 1 on any FAIL:

  1 attach      every phone brought up its TUN, in both runs
  2 clock       the watcher says OK; every side's /clock only went up, on
                the tick grid, at K within PACE_TOL; every phone counted
                exactly one slot per 11 520 samples
  3 loop        every robot finished the script and its end pose (odometry,
                from its start) is within LOOP_M / LOOP_RAD of the script's
                ideal unicycle path
  4 ran_same    per phone, the attach from the winning PRACH to its Msg3:
                the same events at the same slot offsets at both K. That is
                the part the virtual clock decides. What follows (Msg4 after
                the gNB creates the UE, RRCSetup) waits on gNB threads that
                run in wall time, so it can land a slot or more later at the
                faster K: an INFO line, not a verdict
  5 world_same  per robot, the end poses at the two K within WORLD_M /
                WORLD_RAD, and move_ms (command out to the robot seen
                moving, virtual) within MOVE_MS
  6 air_path    per phone, rue0 carried at least the odometry up and the
                commands down that the core side counted
  7 load        per phone and direction, iperf3 ran to its end with at most
                LOAD_LOSS percent of the datagrams lost (only when the load
                ran: no iperf files at either K skips it)
  INFO          per K: core attach slots (RRCSetup to TUN up), odometry
                latency and move_ms in virtual ms, the stock talker's rate
                per virtual and per wall second (a wall-timer node, outside the
                virtual clock),
                the load's received rates in virtual Mbit/s, the noise line;
                per phone, Msg4 and RRCSetup slots from the winning PRACH

The tolerances are environment settings (defaults below).
"""
import json
import math
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from world import LIMITS, ODOM_HZ  # noqa: E402

SLOT = 11_520
RAN_END = "attach_setup"
# The limits leave room for small differences between runs. move_ms is
# quantised to the odometry period, so one period is allowed.
TOL = {k: float(os.environ.get(k, d)) for k, d in (
    ("PACE_TOL", "0.10"), ("LOOP_M", "0.01"), ("LOOP_RAD", "0.01"),
    ("WORLD_M", "0.005"), ("WORLD_RAD", "0.01"), ("MOVE_MS", f"{1000 / ODOM_HZ:g}"),
    ("LOAD_LOSS", "2"))}
ODOM_BYTES = 680   # an Odometry's pose, twist and both covariances alone
TWIST_BYTES = 48   # a Twist: six doubles

fails = 0


def verdict(n, ok, name, detail):
    global fails
    word = "INFO" if ok is None else ("PASS" if ok else "FAIL")
    if ok is False:
        fails += 1
    print(f"{n} {word} {name}: {detail}", flush=True)


def lines_json(path, tag):
    """`[prefix ]tag {json}` lines, keyed by the prefix ('' when none)."""
    out = {}
    try:
        for line in open(path, errors="replace"):
            i = line.find(tag + " {")
            if i >= 0:
                try:
                    out[line[:i].strip()] = json.loads(line[i + len(tag) + 1:])
                except ValueError:
                    pass
    except OSError:
        pass
    return out


def events(path):
    evs, clock = [], []
    try:
        for line in open(path, errors="replace"):
            w = line.split()
            if not w:
                continue
            kv = dict(t.split("=", 1) for t in w[1:] if "=" in t)
            try:
                if w[0] == "ev":
                    rest = " ".join(t for t in w[1:] if not t.startswith(("slot=", "kind=")))
                    evs.append((int(kv["slot"]), kv["kind"], rest))
                elif w[0] == "clock":
                    clock.append((int(kv["slot"]), int(kv["samples"])))
            except (KeyError, ValueError):
                continue  # a line cut short when the phone was stopped
    except OSError:
        pass
    return evs, clock


def ran_part(evs, upto="attach_msg3"):
    """The winning attempt, from its PRACH to its Msg3 (upto="attach_msg3")
    or to the RRCSetup (upto=RAN_END), as offsets from that PRACH in slot
    order; None when no attempt got through."""
    win = next((i for i, e in enumerate(evs)
                if e[1] == "attach_conres" and "match=1" in e[2]), None)
    if win is None:
        return None
    start = max((i for i in range(win) if evs[i][1] == "prach"), default=None)
    if start is None:
        return None
    t_win = evs[win][0]
    if upto == RAN_END:
        end = min((s for s, k, _ in evs[start:] if k == RAN_END and s >= t_win), default=None)
    else:
        end = max((s for s, k, _ in evs[start:win] if k == upto), default=None)
    if end is None:
        return None
    t0 = evs[start][0]
    return sorted((s - t0, k, d) for s, k, d in evs[start:] if s <= end)


def core_slots(evs):
    setup = next((s for s, k, _ in evs if k == RAN_END), None)
    tun = next((s for s, k, _ in evs if k == "tun_up"), None)
    return None if setup is None or tun is None else tun - setup


def ideal(script, dt=1e-4, settle_s=2.0):
    """End pose of the script on a unicycle with the demo robot's own speed and
    acceleration limits (world.LIMITS), ending at rest after a stop."""
    a_v, a_w = LIMITS["max_linear_acceleration"], LIMITS["max_angular_acceleration"]
    m_v, m_w = LIMITS["max_linear_velocity"], LIMITS["max_angular_velocity"]
    x = y = th = v = w = 0.0
    for d, cv, cw in list(script) + [(settle_s, 0.0, 0.0)]:
        cv, cw = max(-m_v, min(m_v, cv)), max(-m_w, min(m_w, cw))
        for _ in range(int(round(d / dt))):
            v += max(-a_v * dt, min(a_v * dt, cv - v))
            w += max(-a_w * dt, min(a_w * dt, cw - w))
            x += v * math.cos(th) * dt
            y += v * math.sin(th) * dt
            th += w * dt
    return x, y, math.atan2(math.sin(th), math.cos(th))


def ang(a, b):
    return abs(math.atan2(math.sin(a - b), math.cos(a - b)))


def rue0(path):
    """(rx bytes, tx bytes) of rue0 from a /proc/net/dev copy."""
    try:
        for line in open(path):
            name, _, rest = line.partition(":")
            if name.strip() == "rue0":
                f = rest.split()
                return int(f[0]), int(f[8])
    except (OSError, ValueError, IndexError):
        pass
    return None


def iperf(path):
    """(error or None, received bit/s, lost percent) from an iperf3 -J file;
    None when there is no file."""
    try:
        j = json.load(open(path))
    except OSError:
        return None
    except ValueError:
        return ("no json", 0.0, None)
    end = j.get("end") or {}
    s = end.get("sum_received") or end.get("sum") or {}
    return (j.get("error"), float(s.get("bits_per_second", 0.0)), s.get("lost_percent"))


def load(d, n):
    run = {"dir": d}
    watch = open(os.path.join(d, "watch.log"), errors="replace").read() \
        if os.path.exists(os.path.join(d, "watch.log")) else ""
    res = [ln for ln in watch.splitlines() if re.match(r"(VOID|FAIL|OK)\b", ln)]
    run["watch"] = res[-1] if res else "no result"
    run["drive"] = {p.split()[-1]: j for p, j in lines_json(os.path.join(d, "dn.log"), "drive_check").items()}
    run["probe"] = {"dn": lines_json(os.path.join(d, "dn.log"), "clock_probe").get("", {})}
    run["ue"] = {}
    for i in range(1, n + 1):
        run["probe"][f"r{i}"] = lines_json(os.path.join(d, f"side{i}.log"), "clock_probe").get("", {})
        evs, clock = events(os.path.join(d, f"events{i}.txt"))
        run["ue"][i] = {"evs": evs, "clock": clock, "net": rue0(os.path.join(d, f"net{i}.txt")),
                        "iperf": {w: iperf(os.path.join(d, f"iperf_{w}{i}.json")) for w in ("ul", "dl")}}
    try:
        run["noise"] = next((ln.strip() for ln in open(os.path.join(d, "broker.log"), errors="replace")
                             if "zmq broker noise:" in ln), "no noise line")
    except OSError:
        run["noise"] = "no broker.log"
    return run


def main(n, da, ka, db, kb):
    n, ka, kb = int(n), float(ka), float(kb)
    runs = [(load(da, n), ka), (load(db, n), kb)]
    for r, k in runs:
        if r["watch"].startswith("VOID"):
            print(f"VOID K={k:g}: {r['watch']} (not scored)")
            return 2
    ks = f"K={ka:g} vs {kb:g}"

    # 1 attach
    det, ok = [], True
    for r, k in runs:
        up = [i for i in range(1, n + 1) if any(e[1] == "tun_up" for e in r["ue"][i]["evs"])]
        ok &= len(up) == n
        det.append(f"K={k:g} {len(up)}/{n}")
    verdict(1, ok, "attach", ", ".join(det))

    # 2 clock
    det, ok = [], True
    for r, k in runs:
        w_ok = r["watch"].startswith("OK")
        ok &= w_ok
        bad = []
        for side, p in r["probe"].items():
            c = p.get("clock") or {}
            pk = c.get("k")
            if not c.get("n") or c.get("back_steps") or c.get("off_grid") \
                    or pk is None or abs(pk / k - 1) > TOL["PACE_TOL"]:
                bad.append(f"{side} {c or 'no probe result'}")
        for i in range(1, n + 1):
            cl = r["ue"][i]["clock"]
            offs = {s * SLOT - smp for s, smp in cl}
            if len(cl) < 2 or len(offs) != 1:
                bad.append(f"ue{i} slots vs samples: {len(cl)} lines, {len(offs)} offsets")
        ok &= not bad
        det.append(f"K={k:g} watch {r['watch']}" + (f", {'; '.join(bad)}" if bad else ", sides and phones on the clock"))
    verdict(2, ok, "clock", " | ".join(det))

    # 3 loop
    det, ok = [], True
    for r, k in runs:
        for i in range(1, n + 1):
            d = r["drive"].get(f"r{i}")
            if not d or not d.get("ok"):
                ok = False
                det.append(f"K={k:g} r{i} {d.get('why') if d else 'no result'}")
                continue
            ix, iy, ith = ideal(d["script"])
            e = math.hypot(d["x"] - ix, d["y"] - iy)
            ea = ang(d["yaw"], ith)
            ok &= e <= TOL["LOOP_M"] and ea <= TOL["LOOP_RAD"]
            det.append(f"K={k:g} r{i} {e * 100:.1f} cm {ea:.3f} rad")
    verdict(3, ok, "loop", ", ".join(det) + f" from the ideal path (limits {TOL['LOOP_M'] * 100:g} cm, {TOL['LOOP_RAD']:g} rad)")

    # 4 ran_same
    det, ok = [], True
    for i in range(1, n + 1):
        parts = [ran_part(r["ue"][i]["evs"]) for r, _ in runs]
        same = parts[0] is not None and all(p == parts[0] for p in parts)
        ok &= same
        if same:
            det.append(f"ue{i} {len(parts[0])} events equal, Msg3 at +{parts[0][-1][0]}")
        else:
            det.append(f"ue{i} differ: " + " vs ".join(
                "none" if p is None else ",".join(f"{s}:{kk}" for s, kk, _ in p) for p in parts))
    verdict(4, ok, "ran_same", "; ".join(det) + f" ({ks}, PRACH to Msg3, slots from the winning PRACH)")
    det = []
    for i in range(1, n + 1):
        offs = []
        for r, k in runs:
            p = ran_part(r["ue"][i]["evs"], RAN_END)
            get = lambda kind: next((o for o, kk, _ in p if kk == kind), None) if p else None  # noqa: E731
            offs.append(f"K={k:g} Msg4 +{get('attach_conres')} setup +{get(RAN_END)}")
        det.append(f"ue{i} " + ", ".join(offs))
    verdict("-", None, "gnb_wall", "; ".join(det) + " (gNB threads in wall time: not scored)")

    # 5 world_same
    det, ok = [], True
    for i in range(1, n + 1):
        a, b = (r["drive"].get(f"r{i}") or {} for r, _ in runs)
        if not (a.get("ok") and b.get("ok")):
            ok = False
            det.append(f"r{i} no pose at one K")
            continue
        e = math.hypot(a["x"] - b["x"], a["y"] - b["y"])
        ea = ang(a["yaw"], b["yaw"])
        ma, mb = a.get("move_ms"), b.get("move_ms")
        dm = abs(ma - mb) if ma is not None and mb is not None else None
        ok &= e <= TOL["WORLD_M"] and ea <= TOL["WORLD_RAD"] and dm is not None and dm <= TOL["MOVE_MS"]
        det.append(f"r{i} {e * 1000:.1f} mm {ea:.4f} rad, move {ma} vs {mb} ms")
    verdict(5, ok, "world_same", "; ".join(det) + f" ({ks}; limits {TOL['WORLD_M'] * 1000:g} mm, "
            f"{TOL['WORLD_RAD']:g} rad, {TOL['MOVE_MS']:g} ms)")

    # 6 air_path
    det, ok = [], True
    for r, k in runs:
        for i in range(1, n + 1):
            net, d = r["ue"][i]["net"], r["drive"].get(f"r{i}") or {}
            up_need = d.get("odom_msgs", 0) * ODOM_BYTES
            down_need = d.get("cmds", 0) * TWIST_BYTES
            good = net is not None and up_need > 0 and net[1] >= up_need and net[0] >= down_need
            ok &= good
            det.append(f"K={k:g} ue{i} " + ("no rue0" if net is None else
                       f"up {net[1]} B >= {up_need}, down {net[0]} B >= {down_need}"))
    verdict(6, ok, "air_path", "; ".join(det))

    # 7 load
    det, ok, any_load = [], True, False
    for r, k in runs:
        for i in range(1, n + 1):
            for w in ("ul", "dl"):
                res = r["ue"][i]["iperf"][w]
                any_load |= res is not None
                if res is None:
                    ok = False
                    det.append(f"K={k:g} ue{i} {w} no result")
                    continue
                err, bps, lost = res
                good = not err and lost is not None and lost <= TOL["LOAD_LOSS"]
                ok &= good
                det.append(f"K={k:g} ue{i} {w} " + (f"error {err}" if err else
                           f"{bps / k / 1e6:.2f} Mbit/s virtual, lost {lost if lost is None else f'{lost:.2f}'} %"))
    if any_load:
        verdict(7, ok, "load", "; ".join(det) + f" (limit {TOL['LOAD_LOSS']:g} % lost)")
    else:
        verdict(7, None, "load", "not run")

    # INFO
    for r, k in runs:
        cs = [core_slots(r["ue"][i]["evs"]) for i in range(1, n + 1)]
        lat = [(r["drive"].get(f"r{i}") or {}).get("odom_lat_ms") for i in range(1, n + 1)]
        mv = [(r["drive"].get(f"r{i}") or {}).get("move_ms") for i in range(1, n + 1)]
        ch = (r["probe"]["dn"].get("counted") or {}).get("/chatter") or {}
        f = lambda v: "-" if v is None else f"{v:.1f}"  # noqa: E731
        verdict("-", None, f"K={k:g}", f"core_slots {cs}; odom latency {[f(x) for x in lat]} virtual ms; "
                f"move {[f(x) for x in mv]} ms; talker {f(ch.get('per_virtual_s'))}/virtual s, "
                f"{f(ch.get('per_wall_s'))}/wall s; {r['noise']}")
    return 1 if fails else 0


if __name__ == "__main__":
    if len(sys.argv) != 6:
        sys.exit(__doc__)
    sys.exit(main(*sys.argv[1:]))
