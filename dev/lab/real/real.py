#!/usr/bin/env python3
"""Runs one desktop on this machine's own screens, on a VT beside the owner's locked session.

  real.py <lab dir> up -- <command...>      start it, print {"dir": ..., "user": ...}, serve until stdin closes
  real.py <lab dir> stop                    end the one that has the screens; those that wait in line stay

On stdin: `take <n>`, answered with n bytes of pictures from labd.

The session is a systemd unit of its own. However it ends, by itself, by its time limit, or because this
script or the ssh connection to it died, systemd switches back to the owner's VT as the last step. labd is
bound to that unit. This script ends both as soon as the owner's session is unlocked or another VT is shown.
"""
import fcntl, json, os, select, shutil, signal, subprocess, sys, tempfile, threading, time
from pathlib import Path

LAB = Path(sys.argv[1])
HOST = json.loads((LAB / "bin/host.json").read_text())
REAL = HOST["real"]
UNIT = "dwerg-lab-session.service"
VT = f"tty{REAL['vt']}"
ACTIVE = Path("/sys/class/tty/tty0/active")
HOLDER = LAB / "real.pid"


def out_of(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True).stdout.strip()


def sudo(*cmd):
    return subprocess.run(["sudo", "-n", *cmd], stdout=sys.stderr, stdin=subprocess.DEVNULL).returncode


def owner():
    """The owner's desktop session: the one on a seat that is not the lab's."""
    for s in json.loads(out_of("loginctl", "list-sessions", "--json=short")):
        if s.get("seat") and s["user"] != REAL["user"]:
            return s["session"], s["tty"]
    raise SystemExit("the owner's session is gone")


def locked(session):
    return out_of("loginctl", "show-session", session, "-p", "LockedHint", "--value") == "yes"


def shown():
    return ACTIVE.read_text().strip()


class WhileAsked:
    """Around a wait: ends this script when the driver at the other end of stdin is gone."""

    def __enter__(self):
        self.over = threading.Event()
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        end = select.poll()
        end.register(0, select.POLLHUP)
        while not self.over.is_set():
            if end.poll(500):
                os._exit(1)

    def __exit__(self, *_):
        self.over.set()


def hold(measuring, screens):
    """Waits in line for the lock on measuring, but gives that up again while the screens are taken, so
    that two who each wait for the other's cannot happen."""
    print("waiting for the screens and for others who measure here", file=sys.stderr, flush=True)
    while True:
        first, second = open(measuring, "a"), open(screens, "a")
        fcntl.flock(first, fcntl.LOCK_EX)
        try:
            fcntl.flock(second, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return first, second
        except BlockingIOError:
            first.close()
            time.sleep(1)


def end(home):
    """Ends the session, and labd with it because that is bound to it, and makes sure of the owner's VT."""
    if out_of("systemctl", "show", UNIT, "-p", "LoadState", "--value") == "loaded":
        sudo("systemctl", "stop", UNIT)
    if shown() != home:
        sudo("chvt", home.removeprefix("tty"))
    return shown() == home


def up(command):
    with WhileAsked():
        locks = hold(HOST["lock"], REAL["screens_lock"])  # Let go when this process ends.
    HOLDER.write_text(str(os.getpid()))
    session, home = owner()
    if not locked(session) or shown() != home:
        raise SystemExit("the owner is at the machine, so nothing starts on his screens")
    work = Path(tempfile.mkdtemp(prefix="dwerg-lab-real-", dir="/tmp"))
    ending = threading.RLock()

    def clean(why=None):
        ending.acquire()
        if why:
            print(why, file=sys.stderr, flush=True)
        back = end(home)
        shutil.rmtree(work, ignore_errors=True)
        print(f"{home} is back, {'locked' if locked(session) else 'UNLOCKED'}" if back else f"{shown()} IS STILL SHOWN",
              file=sys.stderr, flush=True)
        os._exit(0)

    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, lambda *_: clean())
    try:
        # The slot user cannot look into this account's home, so its programs are read from here. Only this
        # account can write here, except for the one file that labd puts its pictures in.
        work.chmod(0o755)
        shutil.copytree(LAB / "real", work, dirs_exist_ok=True)
        (work / "pictures").touch()
        old = out_of("pgrep", "-U", REAL["user"]).split()
        uid = out_of("id", "-u", REAL["user"])
        env = {"XDG_SESSION_TYPE": "wayland", "XDG_SESSION_CLASS": "user", "XDG_SEAT": "seat0", "XDG_VTNR": REAL["vt"],
               "XDG_RUNTIME_DIR": f"/run/user/{uid}", "DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{uid}/bus"}
        failed = sudo("systemd-run", "--quiet", "--collect", f"--unit={UNIT}", f"--uid={REAL['user']}",
                      "-p", "PAMName=login", "-p", f"TTYPath=/dev/{VT}", "-p", "StandardInput=tty",
                      "-p", "StandardOutput=journal", "-p", "StandardError=journal", "-p", "TTYReset=yes",
                      "-p", "TTYVHangup=yes", "-p", "RuntimeDirectory=dwerg-lab", "-p", "RuntimeDirectoryMode=0700",
                      "-p", "KillMode=mixed", "-p", "TimeoutStopSec=20", "-p", f"RuntimeMaxSec={REAL['limit']}", "-p", f"ExecStartPre=+/usr/bin/chvt {REAL['vt']}",
                      "-p", f"ExecStopPost=+/usr/bin/chvt {home.removeprefix('tty')}",
                      *[a for k, v in env.items() for a in ("-E", f"{k}={v}")],
                      "/bin/bash", str(work / "session.sh"), str(work), *command)
        if failed:
            raise SystemExit("the session did not start")
        for _ in range(100):
            if shown() == VT:
                break
            time.sleep(0.05)

        def watch():
            while True:
                if not locked(session):
                    clean("the owner is back, so this ends")
                if shown() != VT:
                    clean(f"{shown()} is shown and not {VT}, so this ends")
                time.sleep(1)

        threading.Thread(target=watch, daemon=True).start()
        print(json.dumps({"dir": str(work), "user": REAL["user"], "vt": VT, "skip": ",".join(old)}), flush=True)
        taken = 0
        for line in sys.stdin.buffer:
            verb, _, arg = line.decode().strip().partition(" ")
            if verb == "take":
                size = int(arg)
                with open(work / "pictures", "rb") as f:
                    f.seek(taken)
                    sys.stdout.buffer.write(f.read(size))
                    sys.stdout.buffer.flush()
                taken += size
    finally:
        clean()


if __name__ == "__main__":
    if sys.argv[2] == "stop":
        pid = HOLDER.read_text() if HOLDER.exists() else "none"
        if pid in out_of("pgrep", "-f", f"real.py {LAB} up").split():
            os.kill(int(pid), signal.SIGTERM)
            time.sleep(1)
        print(json.dumps({"back": end(owner()[1])}))
    else:
        up(sys.argv[4:])
