#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""gen_diagrams.py: the README's diagrams, fig-<name>.svg beside this file.

  gen_diagrams.py

Boxes are sized from their text with a generous width per character, so the
text fits in whatever sans-serif font the viewer has. Lines are split by hand
and positions are placed by hand: there is no layout engine.
"""
import os
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
CHAR_W = 8.5      # pixels per character at 14 px sans-serif, on the wide side
LINE_H = 18
PAD_X, PAD_Y = 12, 10
MAX_CHARS = 28
BG, LINE, TEXT, DIM, EDGE, FILL = "#161b22", "#6e7681", "#f0f6fc", "#9198a1", "#9198a1", "#21262d"


def width(lines):
    return max(len(s) for s in lines) * CHAR_W


class Figure:
    def __init__(self, w, h, title):
        self.w, self.h, self.title = w, h, title
        # drawn in this order: groups, edges, boxes, labels
        self.groups, self.edges, self.boxes, self.labels = [], [], [], []

    def text(self, layer, cx, cy, lines, cls="t"):
        """Lines centred on (cx, cy)."""
        assert all(len(s) <= MAX_CHARS for s in lines), lines
        top = cy - (len(lines) - 1) * LINE_H / 2
        for i, s in enumerate(lines):
            layer.append(f'<text x="{cx:g}" y="{top + i * LINE_H + 5:g}" class="{cls}">{escape(s)}</text>')

    def box(self, cx, cy, *lines, min_w=0):
        w = max(width(lines) + 2 * PAD_X, min_w)
        h = len(lines) * LINE_H + 2 * PAD_Y
        assert 0 <= cx - w / 2 and cx + w / 2 <= self.w and cy + h / 2 <= self.h, lines
        self.boxes.append(f'<rect x="{cx - w / 2:g}" y="{cy - h / 2:g}" width="{w:g}" height="{h:g}" '
                          f'rx="6" fill="{FILL}" stroke="{LINE}" stroke-width="1.5"/>')
        self.text(self.boxes, cx, cy, lines)

    def diamond(self, cx, cy, line):
        w, h = width([line]) + 90, 70
        self.boxes.append(f'<path d="M{cx - w / 2:g} {cy}L{cx:g} {cy - h / 2:g}L{cx + w / 2:g} {cy}'
                          f'L{cx:g} {cy + h / 2:g}Z" fill="{FILL}" stroke="{LINE}" stroke-width="1.5"/>')
        self.text(self.boxes, cx, cy, [line])

    def group(self, x, y, w, h, *title):
        """A dashed frame; its title sits inside, at the top."""
        self.groups.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="8" fill="none" '
                           f'stroke="{LINE}" stroke-dasharray="3 3"/>')
        assert width(title) <= w, title
        self.text(self.groups, x + w / 2, y + 8 + len(title) * LINE_H / 2, title, "d")

    def edge(self, *points, style="solid", start=False, end=True):
        """A line through the points. style: solid, dotted or thick."""
        d = "M" + "L".join(f"{x:g} {y:g}" for x, y in points)
        extra = {"solid": 'stroke-width="1.5"', "dotted": 'stroke-width="1.5" stroke-dasharray="2 4"',
                 "thick": 'stroke-width="4"'}[style]
        heads = (' marker-start="url(#a)"' if start else "") + (' marker-end="url(#a)"' if end else "")
        self.edges.append(f'<path d="{d}" fill="none" stroke="{EDGE}" {extra}{heads}/>')

    def label(self, cx, cy, *lines):
        """Text on a patch of background, to sit on or beside an edge."""
        w, h = width(lines) + 6, len(lines) * LINE_H
        assert 0 <= cx - w / 2 and cx + w / 2 <= self.w, lines
        self.labels.append(f'<rect x="{cx - w / 2:g}" y="{cy - h / 2:g}" width="{w:g}" height="{h:g}" '
                           f'fill="{BG}"/>')
        self.text(self.labels, cx, cy, lines, "d")

    def svg(self):
        head = [
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{self.w}" height="{self.h}" '
            f'viewBox="0 0 {self.w} {self.h}" role="img" aria-label="{escape(self.title)}">',
            '<style>text{font-family:-apple-system,"Segoe UI",Helvetica,Arial,sans-serif;'
            f'font-size:14px;text-anchor:middle}}.t{{fill:{TEXT}}}.d{{fill:{DIM}}}</style>',
            '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerUnits="userSpaceOnUse" '
            f'markerWidth="11" markerHeight="11" orient="auto-start-reverse"><path d="M0 0L10 5L0 10Z" '
            f'fill="{EDGE}"/></marker></defs>',
            f'<rect width="{self.w}" height="{self.h}" rx="8" fill="{BG}"/>']
        return "\n".join(head + self.groups + self.edges + self.boxes + self.labels + ["</svg>"]) + "\n"


def system():
    f = Figure(840, 700, "rf-channel between a base station, phones, ROS 2, Gazebo and the watcher")
    f.group(300, 16, 300, 310, "rf-channel broker")
    f.box(90, 115, "5G base station", "(gNB)")
    f.box(450, 90, "Downlink: one copy per UE", "gain, noise, delay")
    f.box(450, 170, "Uplink: sum of the UEs")
    f.box(450, 270, "Virtual time", "stream position /", "sample rate")
    f.box(670, 135, "UE 1", "(phone)")
    f.box(775, 135, "UE 2", "(phone)")

    f.edge((166, 105), (235, 105), (235, 90), (331.25, 90))
    f.label(235, 70, "I/Q downlink")
    f.edge((568.75, 90), (670, 90), (670, 107))
    f.edge((568.75, 72), (775, 72), (775, 107))
    f.edge((670, 163), (670, 170), (556, 170))
    f.edge((775, 163), (775, 190), (556, 190))
    f.edge((344, 170), (235, 170), (235, 125), (166, 125))
    f.label(235, 190, "I/Q uplink")

    f.box(300, 430, "ROS 2 clock bridge")
    f.box(600, 430, "Gazebo stepper")
    f.box(300, 540, "ROS 2 nodes")
    f.box(600, 540, "Gazebo")
    f.box(450, 655, "Watcher: OK, VOID or FAIL")
    f.edge((400, 307), (400, 365), (300, 365), (300, 411))
    f.label(300, 385, "get_clock")
    f.edge((500, 307), (500, 365), (600, 365), (600, 411))
    f.label(600, 385, "get_clock")
    f.edge((300, 449), (300, 521))
    f.label(300, 483, "/clock")
    f.edge((600, 449), (600, 521))
    f.label(600, 483, "physics steps")

    f.edge((450, 326), (450, 636), style="dotted")
    f.label(450, 590, "clock and UE state")
    f.edge((211, 430), (130, 430), (130, 655), (331, 655), style="dotted")
    f.label(130, 540, "reports")
    f.edge((672, 430), (760, 430), (760, 655), (569, 655), style="dotted")
    f.label(760, 540, "reports")
    return f


def clock():
    f = Figure(600, 470, "The gNB's downlink samples set the virtual time that the ROS 2 clock bridges, "
               "the Gazebo stepper and the watcher read")
    f.box(300, 40, "gNB", min_w=110)
    f.box(300, 140, "Broker", min_w=110)
    f.box(300, 260, "Virtual time", "samples / sample rate", "paced by CLOCK_K")
    f.box(105, 420, "ROS 2 clock bridges")
    f.box(320, 420, "Gazebo stepper")
    f.box(500, 420, "Watcher", min_w=110)
    f.edge((300, 59), (300, 121))
    f.label(300, 89, "downlink samples")
    f.edge((300, 159), (300, 223))
    f.edge((240, 297), (240, 340), (105, 340), (105, 401))
    f.label(105, 368, "get_clock")
    f.edge((320, 297), (320, 401))
    f.label(320, 368, "get_clock")
    f.edge((370, 297), (370, 340), (500, 340), (500, 401))
    f.label(500, 368, "get_clock")
    return f


def ros():
    f = Figure(690, 300, "One broker gives its clock to a separate vclock_bridge on each ROS side, "
               "which publishes it to that side's nodes")
    f.group(215, 16, 455, 126, "ROS side A")
    f.group(215, 158, 455, 126, "ROS side B")
    f.box(60, 150, "Broker")
    for side, y in (("a", 100), ("b", 242)):
        f.box(310, y, "vclock_bridge")
        f.box(565, y, f"Nodes of side {side.upper()}")
        f.edge((378, y), (489, y))
        f.label(434, y - 18, f"/{side}/clock")
    f.edge((60, 131), (60, 100), (242, 100))
    f.label(145, 82, "get_clock")
    f.edge((60, 169), (60, 242), (242, 242))
    f.label(145, 224, "get_clock")
    return f


def gazebo_steps():
    f = Figure(720, 370, "While the run lasts, the stepper reads the virtual time from the broker, "
               "asks Gazebo for physics steps and sees the new sim time")
    b, s, g = 110, 340, 590
    for x, name in ((b, "Broker"), (s, "Stepper"), (g, "Gazebo")):
        f.edge((x, 45), (x, 350), end=False)
        f.box(x, 35, name, min_w=100)
    f.groups.append(f'<rect x="20" y="75" width="690" height="275" rx="6" fill="none" '
                    f'stroke="{LINE}" stroke-dasharray="3 3"/>')
    f.text(f.labels, 115, 90, ["loop while the run lasts"], "d")
    f.edge((s, 140), (b, 140))
    f.label((b + s) / 2, 125, "get_clock")
    f.edge((b, 185), (s, 185), style="dotted")
    f.label((b + s) / 2, 170, "vt_ns")
    f.edge((s, 240), (g, 240))
    f.label((s + g) / 2, 225, "WorldControl multi_step n")
    f.edge((g, 315), (s, 315), style="dotted")
    f.label((s + g) / 2, 285, "clock topic confirms", "sim time")
    return f


def watcher():
    f = Figure(690, 330, "vclock_watch takes input from the broker, the Gazebo stepper, the clock bridges "
               "and the clock probes, and ends a run as OK, VOID or FAIL")
    f.box(360, 165, "vclock_watch")
    for y, name in ((45, "Broker"), (125, "Gazebo stepper"), (205, "Clock bridges"), (285, "Clock probes")):
        f.box(100, y, name, min_w=145)
    for y in (45, 125, 205, 285):
        f.edge((172.5, y), (235, y), (235, 165), end=False)
    f.edge((235, 165), (297, 165))
    for y, lines in ((65, ("OK", "exit 0")), (165, ("VOID and the part", "exit 2")),
                     (265, ("FAIL and the part", "exit 1"))):
        f.box(580, y, *lines, min_w=170)
        f.edge((423, 165), (460, 165), (460, y), (495, y))
    return f


def demo():
    f = Figure(890, 660, "The demo: core side, gNB, broker, one network namespace per phone, "
               "Gazebo, the stepper and the watcher, and the links between them")
    f.group(12, 20, 256, 345, "Core side")
    f.group(612, 140, 232, 240, "Phone i network namespace,", "one per phone")
    f.box(140, 85, "Open5GS core")
    f.box(140, 330, "demo/dn.sh", "drive_check on /dn/clock")
    f.box(430, 85, "gNB", min_w=90)
    f.box(430, 215, "Broker", min_w=90)
    f.box(728, 215, "rust-ue", min_w=100)
    f.box(728, 325, "demo/side.sh", "clock bridge, probe,", "ROS-Gazebo bridge")
    f.box(728, 475, "Gazebo", "one robot per phone")
    f.box(430, 475, "Stepper", min_w=90)
    f.box(430, 610, "Watcher", min_w=140)

    f.edge((203, 85), (385, 85), start=True)
    f.label(326, 66, "NGAP, GTP-U")
    f.edge((430, 104), (430, 196), style="thick", start=True)
    f.label(500, 150, "I/Q over ZMQ")
    f.edge((475, 215), (678, 215), style="thick", start=True)
    f.label(543, 196, "I/Q over ZMQ")
    f.edge((728, 234), (728, 288), start=True)
    f.label(776, 260, "rue0 TUN")
    f.edge((254, 345), (631, 345), start=True)
    f.label(530, 345, "ROS 2 and iperf3")
    f.edge((728, 362), (728, 447), start=True)
    f.label(646, 415, "cmd_vel, odometry")

    # the virtual clock
    f.edge((460, 234), (460, 270), (660, 270), (660, 288), style="dotted")
    f.label(545, 252, "virtual clock")
    f.edge((400, 234), (400, 265), (170, 265), (170, 301), style="dotted")
    f.label(204, 245, "virtual clock")
    f.edge((430, 234), (430, 456), style="dotted")
    f.label(430, 388, "virtual clock")
    f.edge((475, 475), (635, 475), style="dotted")
    f.label(555, 456, "physics steps")

    # to the watcher
    f.edge((385, 215), (310, 215), (310, 565), (385, 565), (385, 591))
    f.label(310, 440, "clock, UE state")
    f.edge((430, 494), (430, 591))
    f.label(430, 535, "reports")
    f.edge((825, 325), (866, 325), (866, 610), (500, 610))
    f.label(680, 610, "reports")
    f.edge((100, 359), (100, 610), (360, 610))
    f.label(100, 500, "reports")
    return f


def scoring():
    f = Figure(590, 550, "score.py takes a watched run at each of two speeds; a VOID run gives VOID, "
               "otherwise seven verdicts give PASS or FAIL")
    f.box(115, 50, "Run at K_A = 0.5", "watcher on")
    f.box(315, 50, "Run at K_B = 0.25", "watcher on")
    f.box(215, 150, "demo/score.py")
    f.diamond(215, 255, "A run VOID?")
    f.box(490, 255, "VOID, exit 2")
    f.box(215, 370, "Seven verdicts")
    f.box(115, 500, "PASS, exit 0")
    f.box(315, 500, "FAIL, exit 1")
    f.edge((115, 78), (115, 105), (195, 105), (195, 131))
    f.edge((315, 78), (315, 105), (235, 105), (235, 131))
    f.edge((215, 169), (215, 220))
    f.edge((307, 255), (427, 255))
    f.label(367, 236, "yes")
    f.edge((215, 290), (215, 351))
    f.label(215, 318, "no")
    f.edge((195, 389), (195, 420), (115, 420), (115, 481))
    f.label(115, 448, "all pass")
    f.edge((235, 389), (235, 420), (315, 420), (315, 481))
    f.label(315, 448, "any fails")
    return f


FIGURES = {"system": system, "clock": clock, "ros-sides": ros, "gazebo-steps": gazebo_steps,
           "watcher": watcher, "demo": demo, "scoring": scoring}


def main():
    for name, draw in FIGURES.items():
        with open(os.path.join(HERE, f"fig-{name}.svg"), "w", encoding="utf-8") as out:
            out.write(draw().svg())


if __name__ == "__main__":
    main()
