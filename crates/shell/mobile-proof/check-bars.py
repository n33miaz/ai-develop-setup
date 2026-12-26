"""Fails when an Android bar or the camera cutout covers an interface text.
usage: check-bars.py <result.txt of android.sh>"""

import re
import sys

BOX = r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]"
# The page rounds its size up to a whole CSS pixel, 2.625 pixels on this screen; the window cuts what passes its edge.
ROUNDING = 3
AREAS = {"statusBars", "navigationBars", "displayCutout"}

layouts = {}
for line in open(sys.argv[1], encoding="utf-8"):
    if line.startswith("layout "):
        name = line.split()[1].rstrip(":")
        areas = {area: tuple(map(int, box)) for area, *box in re.findall(rf"type=(\w+) frame={BOX}", line)}
        texts = layouts.setdefault(name, (areas, []))[1]
    elif layouts and (text := re.fullmatch(rf"  {BOX} (.+)\n", line)):
        *box, words = text.groups()
        texts.append((tuple(map(int, box)), words))

problems = [f"no measures in {shape}" for shape in ("portrait", "landscape") if shape not in layouts]
for name, (areas, texts) in layouts.items():
    problems += [f"{name}: no {area}" for area in sorted(AREAS - areas.keys())]
    # Texts scrolled out of the window come with no size.
    drawn = [(box, words) for box, words in texts if box[2] > box[0] and box[3] > box[1]]
    if not drawn:
        problems.append(f"{name}: no text")
    for (left, top, right, bottom), words in drawn:
        for area, (x1, y1, x2, y2) in areas.items():
            if min(right, x2) - max(left, x1) >= ROUNDING and min(bottom, y2) - max(top, y1) >= ROUNDING:
                problems.append(f"{name}: {area} covers [{left},{top}][{right},{bottom}] {words}")
for problem in problems:
    print(f"::error::{problem}")
if problems:
    sys.exit(1)
print("No system bar covers the interface")
