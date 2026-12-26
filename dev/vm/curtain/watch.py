"""Writes down each change of what the kernel scans out: its checksum, the terminal, and the state of the pipe.

  watch.py <card> <seconds> <log>"""
import re, sys, threading, time

card, seconds, path = sys.argv[1], float(sys.argv[2]), sys.argv[3]
debug, end = f"/sys/kernel/debug/dri/{card}", time.monotonic() + float(sys.argv[2])
log = open(path, "w", buffering=1)


def note(what, text):
    log.write(f"{time.monotonic():.4f} {what} {text}\n")


def states():
    last = None
    while time.monotonic() < end:
        state = open(f"{debug}/state").read()
        pipe = state[state.index("crtc["):]
        fbs = re.findall(r"plane\[\d+\]: (\S+)\n\s*crtc=(\S+)\n\s*fb=(\d+)(?:\n\s*allocated by = (\S+))?", state)
        now = (open("/sys/class/tty/tty0/active").read().strip(), "on" if "active=1" in pipe else "off", fbs)
        if now != last:
            note("state", now)
        last = now
        time.sleep(0.002)


threading.Thread(target=states, daemon=True).start()
last, count = None, 0
while time.monotonic() < end:
    try:
        open(f"{debug}/crtc-0/crc/control", "w").write("auto")
        with open(f"{debug}/crtc-0/crc/data") as lines:
            for line in lines:
                now = line.split()[-1]
                if now != last:
                    note("frame", f"{now} after {count} of {last}")
                    count = 0
                last, count = now, count + 1
                if time.monotonic() > end:
                    break
            else:
                note("frame", f"no more after {count} of {last}")
                last, count = None, 0
    except OSError as error:
        if last != str(error):
            note("frame", str(error))
        last = str(error)
    time.sleep(0.002)
note("frame", f"{count} of {last} at the end")
