#!/usr/bin/env python3
"""Clicks a mouse of its own and says when, for the delay from a click to the frame that answers it.

  click.py <file> <clicks> [ms between them]            as root; writes the time of each press, ms, CLOCK_MONOTONIC
  click.py answer <presses file> <answers file>         the delays: each press against the next answer
"""
import fcntl, os, random, struct, sys, time

EV_SYN, EV_KEY, EV_REL, BTN_LEFT = 0, 1, 2, 0x110
UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_RELBIT = 0x40045564, 0x40045565, 0x40045566
UI_DEV_SETUP, UI_DEV_CREATE, UI_DEV_DESTROY = 0x405C5503, 0x5501, 0x5502


ACTIVE = "/sys/class/tty/tty0/active"
LAB = "tty8\n"


def click(path, count, gap):
    vt = open(ACTIVE).read()
    if vt != LAB:
        sys.exit("the lab's session is not on the screen")
    fd = os.open("/dev/uinput", os.O_WRONLY)
    for request, values in ((UI_SET_EVBIT, (EV_KEY, EV_REL)), (UI_SET_KEYBIT, (BTN_LEFT,)), (UI_SET_RELBIT, (0, 1))):
        for v in values:
            fcntl.ioctl(fd, request, v)
    fcntl.ioctl(fd, UI_DEV_SETUP, struct.pack("HHHH80sI", 3, 0x1209, 0x1, 1, b"dwerg feel mouse", 0))
    fcntl.ioctl(fd, UI_DEV_CREATE)

    def send(*events):
        os.write(fd, b"".join(struct.pack("qqHHi", 0, 0, *e) for e in (*events, (EV_SYN, 0, 0))))

    time.sleep(1.5)  # The compositor has to find the device first.
    for step in (20, -19):  # A pointer that never moved is over no window in some compositors.
        send((EV_REL, 0, step), (EV_REL, 1, step))
        time.sleep(0.05)
    with open(path, "w") as log:
        for _ in range(count):
            # An uneven pause, so that the clicks do not lock onto the refresh.
            time.sleep((gap + random.uniform(0, 40)) / 1000)
            if open(ACTIVE).read() != vt:
                break  # Another session is shown, and the clicks are not meant for it.
            log.write(f"{time.clock_gettime(time.CLOCK_MONOTONIC) * 1000:.3f}\n")
            send((EV_KEY, BTN_LEFT, 1))
            time.sleep(0.02)
            send((EV_KEY, BTN_LEFT, 0))
    fcntl.ioctl(fd, UI_DEV_DESTROY)


def answer(presses, answers):
    seen = sorted(float(x) for x in open(answers))
    delays = []
    for press in (float(x) for x in open(presses)):
        after = [t for t in seen if 0 < t - press < 200]
        if after:
            delays.append(after[0] - press)
    delays.sort()
    at = lambda share: delays[min(len(delays) - 1, int(len(delays) * share))]
    print(f"  click to screen: {len(delays)} answered, median {at(.5):.2f}, 99% {at(.99):.2f}, least {delays[0]:.2f}, most {delays[-1]:.2f} ms"
          if delays else "  click to screen: no click was answered")


if len(sys.argv) < 3:
    sys.exit(__doc__)
if sys.argv[1] == "answer":
    answer(*sys.argv[2:4])
else:
    click(sys.argv[1], int(sys.argv[2]), float(sys.argv[3]) if len(sys.argv) > 3 else 120)
