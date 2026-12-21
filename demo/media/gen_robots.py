#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""gen_robots.py: robots.svg, where the two demo robots ended at both speeds.

  gen_robots.py RUN_DIR      # RUN_DIR: check-out/<time>, with K_0.5 and K_0.25

Computed: the path, from the drive script on a unicycle with the robot's speed
and acceleration limits (the model of score.py's ideal()).
Measured: each robot's end pose, from the odometry in the run's drive_check
lines. The logs hold end poses only, so no driven path is drawn.
"""
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(HERE))
from score import ideal, lines_json  # noqa: E402
from world import LIMITS  # noqa: E402

SPEEDS = (("0.5", "#3987e5"), ("0.25", "#d95926"))
ROBOTS = (1, 2)
WIDTH, HEIGHT = 860, 470


def path(script, dt=1e-4, settle_s=2.0, every=500):
    """The points of the ideal path; its end is checked against ideal()."""
    a_v, a_w = LIMITS["max_linear_acceleration"], LIMITS["max_angular_acceleration"]
    m_v, m_w = LIMITS["max_linear_velocity"], LIMITS["max_angular_velocity"]
    x = y = th = v = w = 0.0
    pts, n = [(x, y)], 0
    for d, cv, cw in list(script) + [(settle_s, 0.0, 0.0)]:
        cv, cw = max(-m_v, min(m_v, cv)), max(-m_w, min(m_w, cw))
        for _ in range(int(round(d / dt))):
            v += max(-a_v * dt, min(a_v * dt, cv - v))
            w += max(-a_w * dt, min(a_w * dt, cw - w))
            x += v * math.cos(th) * dt
            y += v * math.sin(th) * dt
            th += w * dt
            n += 1
            if n % every == 0:
                pts.append((x, y))
    pts.append((x, y))
    end = ideal(script, dt, settle_s)
    assert math.hypot(x - end[0], y - end[1]) < 1e-9, "path() and score.ideal() differ"
    return pts


def poses(run_dir):
    """{(K, robot): drive_check result}"""
    out = {}
    for k, _ in SPEEDS:
        found = lines_json(os.path.join(run_dir, f"K_{k}", "dn.log"), "drive_check")
        for prefix, j in found.items():
            if not j.get("ok"):
                sys.exit(f"gen_robots: K={k} {prefix} did not finish its drive")
            out[k, int(prefix.split()[-1].lstrip("r"))] = j
        if any((k, r) not in out for r in ROBOTS):
            sys.exit(f"gen_robots: K={k}: a robot has no drive_check line")
    return out


def text(x, y, s, cls="d", anchor="start"):
    return f'<text x="{x:.1f}" y="{y:.1f}" class="{cls}" text-anchor="{anchor}">{s}</text>'


def cross(x, y):
    return f'<path d="M{x - 7:.1f} {y:.1f}h14M{x:.1f} {y - 7:.1f}v14" stroke="#f0f6fc" stroke-width="2"/>'


def marker(k, color, x, y):
    """K=0.5 a disc, K=0.25 a square: told apart without colour too."""
    ring = 'stroke="#161b22" stroke-width="2"'
    if k == "0.5":
        return f'<circle cx="{x:.1f}" cy="{y:.1f}" r="6" fill="{color}" {ring}/>'
    return f'<rect x="{x - 5.5:.1f}" y="{y - 5.5:.1f}" width="11" height="11" fill="{color}" {ring}/>'


def svg(run):
    script = run[SPEEDS[0][0], 1]["script"]
    if any(j["script"] != script for j in run.values()):
        sys.exit("gen_robots: the drives did not run the same script")
    pts = path(script)
    end = ideal(script)
    label = "Demo robots: computed path and measured end poses at K=0.5 and K=0.25"
    s = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" '
         f'viewBox="0 0 {WIDTH} {HEIGHT}" role="img" aria-label="{label}">',
         '<style>text{font-family:"DejaVu Sans",Helvetica,Arial,sans-serif;font-size:12px}'
         '.t{fill:#f0f6fc;font-size:15px;font-weight:bold}.h{fill:#f0f6fc;font-weight:bold}'
         '.d{fill:#9198a1}.v{fill:#f0f6fc}</style>',
         f'<rect width="{WIDTH}" height="{HEIGHT}" rx="8" fill="#161b22"/>',
         text(20, 28, "Same drive, two speeds: where each robot ended", "t")]

    # legend
    s += ['<path d="M20 50h28" stroke="#9198a1" stroke-width="2" stroke-dasharray="6 4"/>',
          text(56, 54, "path, computed"), cross(172, 50), text(186, 54, "end, computed")]
    x = 300
    for k, color in SPEEDS:
        s += [marker(k, color, x, 50), text(x + 12, 54, f"end at K={k}, measured")]
        x += 180

    # left: the whole path, x forward (right), y left (up), in the start frame
    scale, ox, oy = 150.0, 45.0, 400.0

    def at(px, py):
        return ox + px * scale, oy - py * scale

    for gx in (0.0, 0.5, 1.0, 1.5, 2.0):
        s += [f'<path d="M{at(gx, 0)[0]:.1f} {oy - 1.75 * scale:.1f}V{oy:.1f}" stroke="#30363d"/>',
              text(at(gx, 0)[0], oy + 18, f"{gx:g}", anchor="middle")]
    for gy in (0.0, 0.5, 1.0, 1.5):
        s += [f'<path d="M{ox:.1f} {at(0, gy)[1]:.1f}h{2.25 * scale:.1f}" stroke="#30363d"/>',
              text(ox - 8, at(0, gy)[1] + 4, f"{gy:g}", anchor="end")]
    s += [text(ox + 1.1 * scale, oy + 38, "metres from the start (both robots, same script)", anchor="middle"),
          '<polyline fill="none" stroke="#9198a1" stroke-width="2" stroke-dasharray="6 4" points="'
          + " ".join("%.1f,%.1f" % at(*p) for p in pts) + '"/>',
          '<circle cx="%.1f" cy="%.1f" r="4" fill="#f0f6fc"/>' % at(0, 0),
          text(ox + 8, oy - 8, "start"), cross(*at(end[0], end[1]))]
    ex, ey = at(end[0], end[1])
    s += [f'<rect x="{ex - 12:.1f}" y="{ey - 12:.1f}" width="24" height="24" fill="none" stroke="#f0f6fc"/>',
          text(ex, ey - 19, "end (enlarged at right)", anchor="middle")]

    # right: the end of each robot's drive, enlarged
    zoom = 9.0                      # pixels per millimetre
    for n, robot in enumerate(ROBOTS):
        top = 72 + n * 190
        cx, cy = 500.0, top + 90.0
        s += [f'<rect x="420" y="{top}" width="420" height="178" rx="6" fill="none" stroke="#30363d"/>',
              text(432, top + 20, f"Robot {robot}", "h")]
        for k, color in SPEEDS:
            j = run[k, robot]
            px = cx + (j["x"] - end[0]) * 1000 * zoom
            py = cy - (j["y"] - end[1]) * 1000 * zoom
            if not (424 < px < 576 and top + 28 < py < top + 150):
                sys.exit(f"gen_robots: K={k} robot {robot} is outside the enlarged view")
            s.append(marker(k, color, px, py))
        s += [cross(cx, cy),
              f'<path d="M432 {top + 162}h{5 * zoom:g}" stroke="#f0f6fc" stroke-width="2"/>',
              text(432 + 5 * zoom + 8, top + 166, "5 mm")]
        s.append(text(590, top + 48, "from the computed end:"))
        for i, (k, color) in enumerate(SPEEDS):
            j = run[k, robot]
            mm = math.hypot(j["x"] - end[0], j["y"] - end[1]) * 1000
            y = top + 70 + i * 22
            s += [marker(k, color, 596, y - 4), text(610, y, f"K={k}: {mm:.1f} mm", "v")]
        a, b = (run[k, robot] for k, _ in SPEEDS)
        apart = math.hypot(a["x"] - b["x"], a["y"] - b["y"]) * 1000
        turn = abs(math.atan2(math.sin(a["yaw"] - b["yaw"]), math.cos(a["yaw"] - b["yaw"])))
        s += [text(590, top + 128, "between the two speeds:"),
              text(590, top + 150, f"{apart:.1f} mm, heading {turn:.4f} rad", "v")]
    s.append("</svg>")
    return "\n".join(s) + "\n"


def main(run_dir):
    with open(os.path.join(HERE, "robots.svg"), "w", encoding="utf-8") as f:
        f.write(svg(poses(run_dir)))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
