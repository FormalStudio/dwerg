#!/usr/bin/env python3
"""clocks.py <seconds> <file>: the NVIDIA GPU's clock, power and reason for holding the clock back, every 10 ms.

Apart from feel.py, since asking the driver a hundred times a second can itself cost a game frames.
Columns: wall clock, MHz, mW now, reasons as in nvmlClocksEventReasons (4 software power cap, 8 hardware
slowdown, 0x20 software thermal, 0x40 hardware thermal, 0x80 hardware power brake), how long the driver took in ms."""
import ctypes, sys, time

nv = ctypes.CDLL("libnvidia-ml.so.1")
nv.nvmlInit_v2()
gpu = ctypes.c_void_p()
nv.nvmlDeviceGetHandleByIndex_v2(0, ctypes.byref(gpu))
mhz, why, mw = ctypes.c_uint(), ctypes.c_ulonglong(), ctypes.c_uint()
stop = time.time() + float(sys.argv[1])
with open(sys.argv[2], "w", 1) as out:
    while (now := time.time()) < stop:
        nv.nvmlDeviceGetClockInfo(gpu, 0, ctypes.byref(mhz))
        nv.nvmlDeviceGetCurrentClocksEventReasons(gpu, ctypes.byref(why))
        nv.nvmlDeviceGetPowerUsage(gpu, ctypes.byref(mw))
        out.write(f"{now:.4f},{mhz.value},{mw.value},{why.value:#x},{(time.time() - now) * 1e3:.2f}\n")
        time.sleep(0.01)
