#!/usr/bin/env python3
"""threads.py <seconds> <file> [name]: where a game's six busiest threads run, every 5 ms, as root.

Columns: wall clock, then for each thread name:state:cpu:MHz:ms of processor time since it started."""
import os, sys, time
from pathlib import Path

want = sys.argv[3] if len(sys.argv) > 3 else "Cyberpunk2077.exe"
end = time.time() + float(sys.argv[1])


def stat(path):
    head, tail = path.read_text().rsplit(")", 1)
    f = tail.split()
    return head.split("(", 1)[1], f[0], int(f[36]), int(f[11]) + int(f[12])


def biggest():
    found = [(int((p / "statm").read_text().split()[1]), p) for p in Path("/proc").glob("[0-9]*")
             if want.encode() in (p / "cmdline").read_bytes()]
    return max(found)[1]


def busiest(p):
    def ticks():
        return {t: stat(t / "stat")[3] for t in (p / "task").iterdir()}
    a = ticks(); time.sleep(1); b = ticks()
    return sorted(b, key=lambda t: a.get(t, b[t]) - b[t])[:6]


mhz = {c: os.open(f"/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_cur_freq", os.O_RDONLY) for c in range(os.cpu_count())}
tasks, chosen = [], 0
with open(sys.argv[2], "w", 1) as out:
    while (now := time.time()) < end:
        try:
            if now - chosen > 20:
                tasks, chosen = busiest(biggest()), time.time()
            row = []
            for t in tasks:
                name, state, cpu, ticks = stat(t / "stat")
                ran = int((t / "schedstat").read_text().split()[0]) / 1e6
                row.append(f"{name}/{t.name}:{state}:{cpu}:{int(os.pread(mhz[cpu], 16, 0)) // 1000}:{ran:.2f}")
            out.write(f"{now:.4f}," + ",".join(row) + "\n")
        except (OSError, ValueError, IndexError):
            time.sleep(0.5)
        time.sleep(0.004)
