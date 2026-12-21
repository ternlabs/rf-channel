#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""The fading of docs/CONTRACT.md section 4 in numpy, written from that text
and not from the broker's code, so that the two can be compared."""
import numpy as np

GRID, SRATE = 256, 11.52e6
MASK = (1 << 64) - 1


def uniforms(seed, n):
    out, state = [], seed
    for _ in range(n):
        state = (state + 0x9E3779B97F4A7C15) & MASK
        z = state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
        out.append(((z ^ (z >> 31)) >> 11) / 2.0**53)
    return np.array(out)


class Pattern:
    def __init__(self, base, leg):
        u = uniforms(base * 1000 + leg, 66)
        self.cos = np.cos(2 * np.pi * (np.arange(32) + u[0:64:2]) / 32)
        self.b = 2 * np.pi * u[1:64:2]
        self.direct = np.cos(2 * np.pi * u[64]), 2 * np.pi * u[65]

    def factor(self, d, k_db=None):
        d = np.asarray(d, float)
        r = sum(np.exp(1j * (2 * np.pi * d * c + b)) for c, b in zip(self.cos, self.b)) / np.sqrt(32)
        if k_db is None:
            return r
        k = 10 ** (k_db / 10)
        return (np.sqrt(k) * np.exp(1j * (2 * np.pi * d * self.direct[0] + self.direct[1])) + r) / np.sqrt(k + 1)


def expected(base, leg, changes, positions):
    """The factor at each position. changes: (at, doppler or None, k_db)."""
    p = Pattern(base, leg)
    out = np.ones(len(positions), complex)
    spans = [(-(-at // GRID) * GRID, f, k) for at, f, k in changes]
    d, on = 0.0, False
    for i, (start, f, k) in enumerate(spans):
        end = spans[i + 1][0] if i + 1 < len(spans) else (int(positions[-1]) // GRID + 1) * GRID
        if f is None:
            on = False
            continue
        if not on:
            d, on = 0.0, True
        pts = np.arange(start, end + 1, GRID)
        h = p.factor(d + f * (pts - start) / SRATE, k)
        here = (positions >= start) & (positions < end)
        x = positions[here]
        out[here] = np.interp(x, pts, h.real) + 1j * np.interp(x, pts, h.imag)
        d += f * (end - start) / SRATE
    return out
