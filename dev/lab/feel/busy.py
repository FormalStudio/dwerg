#!/usr/bin/env python3
"""busy.py <seconds> <folder of runs> [name]: what a game does beside drawing, every 20 ms, for every run in that time.

Waits for a process of that name, then writes busy.csv: wall clock, KiB read from disks since the last line,
page faults that went to disk, then name=ms of processor time for each group of threads that did something."""
import re, sys, time
from collections import Counter
from pathlib import Path

end, runs, want = time.time() + float(sys.argv[1]), Path(sys.argv[2]), sys.argv[3] if len(sys.argv) > 3 else "Cyberpunk2077.exe"


def game():
    found = [(int((p / "statm").read_text().split()[1]), p) for p in Path("/proc").glob("[0-9]*")
             if want.encode() in (p / "cmdline").read_bytes()]
    return max(found)[1] if found and max(found)[0] > 100_000 else None


def disks():
    return sum(int(f[5]) for l in open("/proc/diskstats") if re.fullmatch(r"nvme\dn\d|sd[a-z]", (f := l.split())[2])) // 2


while time.time() < end:
    try:
        p = game()
        if not p:
            time.sleep(1); continue
        out = open(max(runs.iterdir(), key=lambda d: (d / "clock.json").stat().st_mtime if (d / "clock.json").exists() else 0) / "busy.csv", "a", 1)
        tasks, listed, ran, read, faults = {}, 0, {}, disks(), 0
        while (now := time.time()) < end:
            if now - listed > 2:
                tasks = {t: re.sub(r"\d+", "#", (t / "comm").read_text().strip()) for t in (p / "task").iterdir()}; listed = now
            did = Counter()
            for t, name in tasks.items():
                try: ns = int((t / "schedstat").read_text().split()[0])
                except OSError: continue
                did[name] += ns - ran.get(t, ns); ran[t] = ns
            major = int((p / "stat").read_text().rsplit(")", 1)[1].split()[9])
            r = disks()
            out.write(f"{now:.3f},{r - read},{major - faults if faults else 0}," + ",".join(f"{n}={v / 1e6:.1f}" for n, v in did.most_common(14) if v > 2e5) + "\n")
            read, faults = r, major
            time.sleep(max(0, 0.02 - (time.time() - now)))
    except (OSError, ValueError):
        time.sleep(1)
