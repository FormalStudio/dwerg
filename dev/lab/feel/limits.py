#!/usr/bin/env python3
"""limits.py <seconds> <file>: what holds an Intel processor back, ten times a second, as root (needs the msr module).

Columns: wall clock, package watts, CORE_PERF_LIMIT_REASONS now, PACKAGE_THERM_STATUS now, degrees, battery watts."""
import os, struct, sys, time

msr = os.open("/dev/cpu/0/msr", os.O_RDONLY)
read = lambda a: struct.unpack("<Q", os.pread(msr, 8, a))[0]
NAMES = {0: "prochot", 1: "thermal", 4: "residency", 5: "average-thermal", 6: "vr-hot", 7: "vr-current", 8: "other-electrical",
         10: "pl1", 11: "pl2", 12: "max-turbo", 13: "turbo-steps"}
top = read(0x1A2) >> 16 & 0xFF
energy = open("/sys/class/powercap/intel-rapl:0/energy_uj")
battery = open("/sys/class/power_supply/BAT0/power_now")


def number(f):
    f.seek(0)
    return int(f.read())


end, last, was = time.time() + float(sys.argv[1]), number(energy), time.time()
with open(sys.argv[2], "w", 1) as out:
    while time.time() < end:
        time.sleep(0.1)
        now, e, why, heat = time.time(), number(energy), read(0x64F), read(0x1B1)
        out.write(f"{now:.2f},{(e - last) / 1e6 / (now - was):.0f},{'+'.join(v for k, v in NAMES.items() if why >> k & 1)},"
                  f"{heat & 0xFFF:#x},{top - (heat >> 16 & 0x7F)},{number(battery) / 1e6:.0f}\n")
        last, was = e, now
