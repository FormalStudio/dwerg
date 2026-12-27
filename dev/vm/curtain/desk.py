"""A bare compositor in a login session of greetd's, which shows one still picture on a card it has from logind, and leaves it
to the curtain. As the greeter it logs the user in before that.

  desk.py greeter|session <card> [cursor] [no-curtain] [closefb] [dwerg]"""
import array, ctypes, fcntl, json, mmap, os, socket, struct, subprocess, sys, time
import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

ROLE, CARD, WITH = sys.argv[1], sys.argv[2], sys.argv[3:]
VT = {"greeter": 7, "session": 8}[ROLE]


def say(text):
    with open("/run/spike/log/desk", "a") as log:
        log.write(f"{time.monotonic():.4f} {ROLE} {text}\n")


def ioctl(fd, number, size, data, direction=3):
    data = bytearray(data)
    fcntl.ioctl(fd, direction << 30 | size << 16 | ord("d") << 8 | number, data)
    return bytes(data)


class Logind:
    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
        self.path = self.call("/org/freedesktop/login1", "Manager", "GetSession", "(s)", os.environ["XDG_SESSION_ID"])[0].unpack()[0]
        self.call(self.path, "Session", "TakeControl", "(b)", False)

    def call(self, path, interface, name, kind, *args):
        return self.bus.call_with_unix_fd_list_sync("org.freedesktop.login1", path, "org.freedesktop.login1." + interface, name,
                                                    GLib.Variant(kind, args), None, 0, 5000, None, None)

    def take(self, path):
        number = os.stat(path).st_rdev
        reply, fds = self.call(self.path, "Session", "TakeDevice", "(uu)", os.major(number), os.minor(number))
        index, inactive = reply.unpack()
        return fds.get(index), inactive


def tell(order, fd=None):
    """Says something to the curtain, and waits until it is done."""
    if "no-curtain" in WITH:
        return False
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as s:
            s.settimeout(3)
            s.connect("/run/spike/curtain")
            s.sendmsg([order.encode()], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [fd]))] if fd is not None else [])
            answer = s.recv(100).decode()
    except OSError as error:
        answer = str(error)
    say(f"curtain, {order}: {answer}")
    return answer == "yes"


def picture(fd):
    """Of the first display: its pipe, connector, mode and a framebuffer with a picture that is the same in both roles."""
    ids = [array.array("I", [0] * 16) for _ in range(4)]
    ask = struct.pack("4Q8I", *(a.buffer_info()[0] for a in ids), 0, 16, 16, 16, 0, 0, 0, 0)
    ioctl(fd, 0xA0, 64, ask)
    crtc, connector = ids[1][0], ids[2][0]
    modes = array.array("B", bytes(68 * 64))
    count = struct.unpack("4Q12I", ioctl(fd, 0xA7, 80, struct.pack("4Q12I", 0, 0, 0, 0, *([0] * 4), connector, *([0] * 7))))[4]
    ioctl(fd, 0xA7, 80, struct.pack("4Q12I", 0, modes.buffer_info()[0], 0, 0, count, 0, 0, 0, connector, *([0] * 7)))
    mode = bytes(modes[:68])
    width, height = struct.unpack_from("H", mode, 4)[0], struct.unpack_from("H", mode, 14)[0]
    fb, _ = buffer(fd, width, height, lambda x, y: bytes((x * 255 // width, y * 255 // height, 90, 255)))
    return crtc, connector, mode, fb


def buffer(fd, width, height, colour):
    *_, handle, pitch, size = struct.unpack("6IQ", ioctl(fd, 0xB2, 32, struct.pack("6IQ", height, width, 32, 0, 0, 0, 0)))
    offset = struct.unpack("2IQ", ioctl(fd, 0xB3, 16, struct.pack("2IQ", handle, 0, 0)))[2]
    with mmap.mmap(fd, size, offset=offset) as memory:
        for y in range(0, height, 16):
            row = b"".join(colour(x, y) * 16 for x in range(0, width, 16))[: width * 4].ljust(pitch, b"\0")
            memory[y * pitch: min(y + 16, height) * pitch] = row * (min(y + 16, height) - y)
    return struct.unpack("7I", ioctl(fd, 0xAE, 28, struct.pack("7I", 0, width, height, pitch, 32, 24, handle)))[0], handle


def show(fd):
    crtc, connector, mode, fb = picture(fd)
    link = array.array("I", [connector])
    order = struct.pack("Q7I", link.buffer_info()[0], 1, crtc, fb, 0, 0, 0, 1) + mode
    begin = time.monotonic()
    while True:
        try:
            ioctl(fd, 0xA2, 104, order)
            break
        except OSError as error:
            if time.monotonic() - begin > 5:
                say(f"gets no picture on the display: {error}")
                raise
            time.sleep(0.002)
    if "cursor" in WITH:
        _, handle = buffer(fd, 64, 64, lambda x, y: b"\xff\xff\xff\xff")
        ioctl(fd, 0xA3, 28, struct.pack("3I2i2I", 1 | 2, crtc, 100, 100, 64, 64, handle)[:28])
    say(f"shows its picture, {time.monotonic() - begin:.3f} s after it could")
    return fb


def login():
    with socket.socket(socket.AF_UNIX) as s:
        s.connect(os.environ["GREETD_SOCK"])

        def ask(**request):
            text = json.dumps(request).encode()
            s.sendall(struct.pack("=I", len(text)) + text)
            size = struct.unpack("=I", s.recv(4, socket.MSG_WAITALL))[0]
            return json.loads(s.recv(size, socket.MSG_WAITALL))

        answer = ask(type="create_session", username="lab")
        while answer["type"] == "auth_message":
            secret = answer["auth_message_type"] in ("secret", "visible")
            answer = ask(type="post_auth_message_response", response="lab" if secret else None)
        say(f"login: {answer}")
        answer = ask(type="start_session", cmd=["python3", "/run/spike/desk.py", "session", CARD, *WITH],
                     env=["XDG_VTNR=8", "XDG_SESSION_TYPE=wayland"])
        say(f"start: {answer}")


def dwerg():
    """Dwerg's own compositor in place of this one."""
    folder = os.environ["XDG_RUNTIME_DIR"]
    child = subprocess.Popen(["/run/spike/dwerg-tty-desk", folder + "/control", "wayland-test"], stderr=open("/run/spike/log/dwerg", "w"),
                             env={**os.environ, "DWERG_GPU": f"/dev/dri/card{CARD}", "LIBSEAT_BACKEND": "logind"})
    mode = array.array("i", [0])
    begin = time.monotonic()
    while mode[0] != 1 and time.monotonic() - begin < 5:
        time.sleep(0.005)
        try:
            with open(f"/dev/tty{VT}") as terminal:
                fcntl.ioctl(terminal, 0x4B3B, mode)
        except PermissionError:
            continue  # logind gives the terminal away when somebody takes control of the session
    say("Dwerg has the terminal" if mode[0] == 1 else f"Dwerg has no terminal: {child.poll()}")
    tell(f"show {VT}")
    time.sleep(2)
    tell("seen")
    time.sleep(1)
    files = f"/proc/{child.pid}/fd"
    number = next(int(it) for it in os.listdir(files) if os.readlink(f"{files}/{it}") == f"/dev/dri/card{CARD}")
    card = ctypes.CDLL(None, use_errno=True).syscall(438, os.pidfd_open(child.pid), number, 0)  # pidfd_getfd
    if card < 0:
        raise OSError(ctypes.get_errno(), "no file of its card")
    tell("hold", card)
    child.terminate()
    say(f"Dwerg ends with {child.wait()}")


def main():
    say(f"begins, terminal {os.environ.get('XDG_VTNR')}, session {os.environ.get('XDG_SESSION_ID')}, uid {os.getuid()}")
    if ROLE == "session" and "dwerg" in WITH:
        return dwerg()
    logind = Logind()
    fd, inactive = logind.take(f"/dev/dri/card{CARD}")
    say(f"has the card, {'not active yet' if inactive else 'active'}")
    if not tell(f"show {VT}"):
        os.system(f"echo {VT} >/run/spike/please")
    fb = show(fd)
    tell("seen")
    time.sleep(1.5)
    if ROLE == "greeter":
        login()
    if "closefb" in WITH:
        ioctl(fd, 0xD0, 8, struct.pack("2I", fb, 0))
    tell("hold", fd)
    say("ends")


try:
    main()
except BaseException as error:
    say(f"failed: {error!r}")
    raise
