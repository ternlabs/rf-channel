#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""gen_demo_check.py: demo-check.svg, an animated terminal of one demo check.

  gen_demo_check.py RUN_DIR      # RUN_DIR: check-out/<time>

Every line comes from the run's check.log and summary.txt, shortened: the
times of day and the log folder are removed, the INFO verdicts are left out,
and "…" marks text cut from the longest lines.
"""
import os
import re
import sys
import textwrap
from xml.sax.saxutils import escape

COLS = 104        # wrap width in characters
LINE_H = 18
TOP = 58          # baseline of the first line
WIDTH = 860
KEEP = ("clean start", "attach wait over", "load on", "drives over", ": watch ")


def read(run_dir, name):
    with open(os.path.join(run_dir, name), encoding="utf-8") as f:
        return f.read().splitlines()


def log_lines(run_dir):
    """check.log without the time of day: (progress lines, result line)."""
    body = [re.sub(r"^\d\d:\d\d:\d\d ", "", ln) for ln in read(run_dir, "check.log")]
    result = next(ln for ln in body if ln.startswith("result "))
    return [ln for ln in body if any(k in ln for k in KEEP)], result.split(";")[0]


def shorten(line):
    """The air_path and load verdicts list every phone: keep the first entry."""
    if " air_path: " in line:
        return line.split("; ")[0] + "; …"
    if " load: " in line:
        return line.split("; ")[0] + "; … " + line[line.rindex("(limit"):]
    return line


def screen(run_dir):
    """[(class, text, seconds before it appears)]"""
    progress, result = log_lines(run_dir)
    out = [("cmd", "$ make demo-check", 0.6)]
    out += [("dim", ln, 0.45) for ln in progress]
    pause = 1.0
    for ln in read(run_dir, "summary.txt"):
        if not re.match(r"\d ", ln):
            continue
        cls = {"PASS": "ok", "FAIL": "bad"}.get(ln.split()[1], "out")
        for n, part in enumerate(textwrap.wrap(shorten(ln), COLS, subsequent_indent="    ")):
            out.append((cls, part, pause if n == 0 else 0.0))
        pause = 0.5
    out.append(("res", result, 0.8))
    return out


def svg(lines):
    total = sum(d for _, _, d in lines) + 8.0   # hold the last frame
    height = TOP + LINE_H * len(lines) + 8
    title = "make demo-check, N=2: the demo's verdicts"
    s = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{height}" '
         f'viewBox="0 0 {WIDTH} {height}" role="img" aria-label="{escape(title)}">',
         '<style>text{font-family:"DejaVu Sans Mono",Menlo,Consolas,"Liberation Mono",monospace;'
         'font-size:13px;white-space:pre}.cmd{fill:#f0f6fc;font-weight:bold}.dim{fill:#9198a1}'
         '.out{fill:#f0f6fc}.ok{fill:#7ee787}.bad{fill:#ff7b72}.res{fill:#7ee787;font-weight:bold}</style>',
         f'<rect width="{WIDTH}" height="{height}" rx="8" fill="#161b22"/>',
         '<circle cx="20" cy="17" r="6" fill="#c85a50"/><circle cx="40" cy="17" r="6" fill="#d9b45a"/>'
         '<circle cx="60" cy="17" r="6" fill="#8cc063"/>',
         f'<text x="{WIDTH / 2:g}" y="22" text-anchor="middle" class="dim">{escape(title)}</text>']
    t = 0.0
    for i, (cls, text, delay) in enumerate(lines):
        t += delay
        # textLength is not set: the longest line fits with any monospace font
        # visible without the animation: a still viewer shows the finished terminal
        s.append(f'<text x="18" y="{TOP + i * LINE_H}" class="{cls}" xml:space="preserve">'
                 f'<animate attributeName="opacity" values="0;1" keyTimes="0;{t / total:.4f}" '
                 f'dur="{total:.2f}s" repeatCount="indefinite" calcMode="discrete"/>{escape(text)}</text>')
    s.append("</svg>")
    return "\n".join(s) + "\n"


def main(run_dir):
    out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "demo-check.svg")
    with open(out, "w", encoding="utf-8") as f:
        f.write(svg(screen(run_dir)))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
