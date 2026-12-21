#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""Score the captures: score.py DIR, with one <name>-s<seed>.npz per run.

1. Every capture matches the numpy model, within LIMIT of the mean amplitude.
2. Captures with one seed are byte-identical; another seed gives others.
3. The model's statistics over many seeds match the Clarke / Jakes theory."""
import glob
import json
import os
import re
import sys

import numpy as np

from model import Pattern, expected

LIMIT = 1e-4
fails = []


def check(ok, what):
    print(f"   {'ok  ' if ok else 'FAIL'} {what}")
    if not ok:
        fails.append(what)


plan = json.load(open(os.path.join(os.path.dirname(__file__), "schedule.json")))
pos = np.arange(0, plan["samples"], plan["step"])


def want(seed, way, ue):
    changes = [(c["at"], c[way][ue], c.get("k_db", [None] * 2)[ue]) for c in plan["commands"] if way in c]
    h = expected(seed, {"dl": 100, "ul": 200}[way] + ue, changes, pos)
    return plan["gains_" + way][ue] * h


hashes, models = {}, {}
for path in sorted(glob.glob(sys.argv[1] + "/*.npz")):
    name, seed = re.match(r"(.*)-s(\d+)\.npz", os.path.basename(path)).groups()
    seed, r = int(seed), np.load(path)
    if seed not in models:
        ul = np.where(pos % 2 == 0, want(seed, "ul", 0), 2 * want(seed, "ul", 1))
        models[seed] = {"dl1": want(seed, "dl", 0), "dl2": want(seed, "dl", 1), "ul": ul}
    for s, m in models[seed].items():
        e = np.abs(r[s] - m) / np.abs(m).mean()
        bad = np.flatnonzero(e > LIMIT)
        check(not len(bad), f"{name} seed {seed} {s}: {len(pos)} samples, worst {e.max():.1e} of the mean amplitude"
              + (f", first wrong at {pos[bad[0]]}" if len(bad) else ""))
    hashes.setdefault(seed, {})[name] = tuple(str(r["sha_" + s]) for s in ("dl1", "dl2", "ul"))
for seed, by in hashes.items():
    check(len(set(by.values())) == 1, f"seed {seed}: {', '.join(by)}: every sample of every stream identical")
first = [next(iter(by.values())) for by in hashes.values()]
check(len(first) > 1 and all(len(set(s)) == len(first) for s in zip(*first)), f"seeds {list(hashes)}: every stream differs")

# Statistics, over 400 seeds x 50 wavelengths. Theory: power is exponential,
# fades below rho are sqrt(2 pi) rho exp(-rho^2) per wavelength, correlation
# is J0(2 pi d).
d = np.arange(0, 50, 0.005)
h = np.array([Pattern(s, 100).factor(d) for s in range(400)])
p = np.abs(h) ** 2
check(abs(p.mean() - 1) < 0.02, f"mean power {p.mean():.4f}, theory 1")
for db in (-10, -20):
    lim = 10 ** (db / 10)
    share, theory = (p < lim).mean(), 1 - np.exp(-lim)
    check(abs(share / theory - 1) < 0.1, f"below {db} dB: {share:.5f} of the way, theory {theory:.5f}")
    rate = ((p[:, :-1] >= lim) & (p[:, 1:] < lim)).sum() / (len(h) * d[-1])
    theory = np.sqrt(2 * np.pi * lim) * np.exp(-lim)
    check(abs(rate / theory - 1) < 0.1, f"fades below {db} dB: {rate:.4f} per wavelength, theory {theory:.4f}")
lags = np.arange(0, 800, 10)
corr = np.array([(h[:, : len(d) - k] * h[:, k:].conj()).mean() for k in lags])
ring = np.cos(2 * np.pi * (np.arange(4096) + 0.5) / 4096)
j0 = np.array([np.cos(2 * np.pi * d[k] * ring).mean() for k in lags])
e = np.abs(corr - j0).max()
check(e < 0.05, f"correlation out to {d[lags[-1]]:.1f} wavelengths: at most {e:.3f} from theory")
print("fading test:", "FAIL" if fails else "PASS")
sys.exit(bool(fails))
