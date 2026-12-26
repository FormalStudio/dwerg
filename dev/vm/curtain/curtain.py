"""Holds the last picture of who leaves, and has the terminal in between. Runs as its own user, with a terminal from systemd."""
import array, fcntl, os, pwd, signal, socket, struct, time

KDSETMODE, VT_SETMODE, VT_RELDISP, VT_ACTIVATE, VT_WAITACTIVE = 0x4B3A, 0x5602, 0x5605, 0x5606, 0x5607
OURS = 9


def say(text):
    with open("/run/spike/log/curtain", "a") as log:
        log.write(f"{time.monotonic():.4f} curtain {text}\n")


def change(to):
    fcntl.ioctl(0, VT_ACTIVATE, to)
    begin = time.monotonic()
    while open("/sys/class/tty/tty0/active").read().strip() != f"tty{to}":
        if time.monotonic() - begin > 2:
            return False
        time.sleep(0.001)
    return True


signal.signal(signal.SIGUSR1, lambda *_: fcntl.ioctl(0, VT_RELDISP, 1))
signal.signal(signal.SIGUSR2, lambda *_: fcntl.ioctl(0, VT_RELDISP, 2))
fcntl.ioctl(0, KDSETMODE, 1)
fcntl.ioctl(0, VT_SETMODE, struct.pack("bbhhh", 1, 0, signal.SIGUSR1, signal.SIGUSR2, 0))
listener = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
listener.bind("/run/spike/curtain")
os.chmod("/run/spike/curtain", 0o666)
listener.listen()
say(f"runs as {pwd.getpwuid(os.getuid()).pw_name}")
held = None
while True:
    peer, _ = listener.accept()
    with peer:
        order, more, *_ = peer.recvmsg(100, 100)
        order = order.decode()
        try:
            if order == "hold":
                fd = array.array("i", more[0][2])[0]
                if held is not None:
                    os.close(held)
                held, done = fd, change(OURS)
            elif order == "seen":
                done = held is None or os.close(held) is None
                held = None
            else:
                done = change(int(order.split()[1]))
        except Exception as error:
            say(repr(error))
            done = False
        say(f"{order}: {done}")
        peer.send(b"yes" if done else b"no")
