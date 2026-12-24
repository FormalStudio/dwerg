#!/usr/bin/env python3
"""card.py <seconds> <file>: the NVIDIA card's state once a second. The same on Linux and Windows."""
import subprocess, sys, time

ASK = ("timestamp,pstate,clocks.gr,clocks.mem,clocks.sm,power.draw,enforced.power.limit,power.default_limit,power.max_limit,temperature.gpu,"
       "utilization.gpu,utilization.memory,pcie.link.gen.current,pcie.link.width.current,clocks_event_reasons.active,memory.used")
end = time.time() + float(sys.argv[1])
with open(sys.argv[2], "w", 1) as out:
    out.write(ASK + "\n")
    while time.time() < end:
        out.write(subprocess.run(["nvidia-smi", "--format=csv,noheader,nounits", "--query-gpu=" + ASK], capture_output=True, text=True).stdout)
        time.sleep(max(0, 1 - time.time() % 1))
