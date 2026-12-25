#!/usr/bin/env python3
"""read.py <folder>...: frame times of the scene and the card's state while it ran, one line each."""
import csv, os, sys
from statistics import median

NAMES = "at state gr mem sm watts limit default max temp busy membusy gen width reasons used".split()

def num(x):
    try: return float(x)
    except ValueError: return None

for d in sys.argv[1:]:
    if not os.path.exists(f"{d}/frames.csv"): print(d, "no result"); continue
    rows = list(csv.DictReader(open(f"{d}/frames.csv")))
    ms = sorted(float(r["ms"]) for r in rows)
    mid = lambda k: median(float(r[k]) for r in rows) if k in rows[0] else 0
    line = f"{1000 * len(ms) / sum(ms):.1f} fps, median {median(ms):.2f} 99% {ms[int(len(ms) * .99)]:.2f}; picture gpu {mid('gpu_ms'):.2f} cpu {mid('cpu_ms'):.2f} ms"
    card = []
    for l in open(f"{d}/card.csv", errors="replace") if os.path.exists(f"{d}/card.csv") else []:
        v = [x.strip() for x in l.split(",")]
        if len(v) == len(NAMES) and num(v[2]) is not None: card.append(dict(zip(NAMES, v)))
    card = [c for c in card if (num(c['busy']) or 0) > 80][3:-1]   # the scene itself, without start and end
    if card:
        m = lambda k: median(num(c[k]) or 0 for c in card)
        line += f"; card {m('busy'):.0f}% busy {m('gr'):.0f}/{m('mem'):.0f} MHz {m('watts'):.0f} of {m('limit'):.0f} W (max {m('max'):.0f}) {m('temp'):.0f} C"
        line += f" {'/'.join(sorted({c['state'] for c in card}))} gen {m('gen'):.0f} x{m('width'):.0f} reasons {'/'.join(sorted({c['reasons'] for c in card}))}"
    log = open(f"{d}/log", errors="replace").read() if os.path.exists(f"{d}/log") else ""
    if ", driver" in log and "(2560, 1440)" not in log and "(320, 180)" not in log: line = "VOID, the picture had another size: " + line
    print(os.path.basename(d.rstrip('/')) + ":", line)
