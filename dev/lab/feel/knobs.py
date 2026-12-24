#!/usr/bin/env python3
"""knobs.py <seconds> <log> <hold> <name>...: as root, turns one thing about the processor for <hold> seconds, puts it back
for as long, and goes on with the next. Everything is put back at the end, also after a signal. Needs the msr module. The log tells which
part of a run had what, so one run compares several. Names: idle c1 c2 teo clock uncore limit."""
import glob, os, signal, struct, sys, time

CPU = "/sys/devices/system/cpu"
latency = None


def files(pattern): return sorted(glob.glob(pattern))
def read(p): return open(p).read().strip()


def write(p, v):
    with open(p, "w") as f: f.write(str(v))


# How long waking up may take, in microseconds: a request to the kernel that ends with this program.
WAKE = {"idle": 0, "c1": 1, "c2": 200}
# name: what it writes.
KNOBS = {
    "teo": [("/sys/devices/system/cpu/cpuidle/current_governor", "teo")],
    "clock": [(f"{CPU}/intel_pstate/max_perf_pct", 80)],
    "uncore": [(p, read(p.replace("min_freq", "max_freq"))) for p in files("/sys/devices/system/cpu/intel_uncore_frequency/uncore*/min_freq_khz")],
    "limit": [("/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw", 45000000), ("/sys/class/powercap/intel-rapl-mmio:0/constraint_1_power_limit_uw", 45000000)],
}
before = {p: read(p) for k in KNOBS.values() for p, _ in k}


def back(name):
    global latency
    if name in WAKE:
        if latency is not None: os.close(latency); latency = None
        return
    for p, _ in KNOBS[name]: write(p, before[p])


def turn(name):
    global latency
    if name in WAKE:
        latency = os.open("/dev/cpu_dma_latency", os.O_WRONLY); os.write(latency, struct.pack("<i", WAKE[name]))
        return
    for p, v in KNOBS[name]: write(p, v)


def wait(log, seconds):
    """Waits, and logs the clock of the uncore every half second. It is read from its status register."""
    until = time.time() + seconds
    while (left := until - time.time()) > 0:
        time.sleep(min(0.5, left))
        log.write(f"{time.time():.3f} uncore-mhz {struct.unpack('<Q', os.pread(msr, 8, 0x621))[0] % 128 * 100}\n")


def stop(*_): raise SystemExit


signal.signal(signal.SIGTERM, stop); signal.signal(signal.SIGINT, stop)
end, hold, names = time.time() + float(sys.argv[1]), float(sys.argv[3]), sys.argv[4:]
now, msr = None, os.open("/dev/cpu/0/msr", os.O_RDONLY)
with open(sys.argv[2], "w", 1) as log:
    try:
        while time.time() < end:
            for n in names:
                log.write(f"{time.time():.3f} none\n"); wait(log, hold)
                now = n; turn(n); log.write(f"{time.time():.3f} {n}\n"); wait(log, hold); back(n); now = None
    finally:
        if now: back(now)
        log.write(f"{time.time():.3f} end {'as before' if all(read(p) == v for p, v in before.items()) else 'NOT AS BEFORE'}\n")
