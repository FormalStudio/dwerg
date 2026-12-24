#!/usr/bin/env python3
"""Runs one desktop on this machine's own screens, on a VT beside the owner's locked session.

  real.py <lab dir> up [--beat] [--tree <dir>] -- <command...>
                              start it, print {"dir": ..., "user": ...}, serve until stdin closes
      --beat                  end it as well when nothing came on stdin for 20 s: a network that is gone
                              closes nothing
      --tree <dir>            a build to copy beside the session, {root} in the command
  real.py <lab dir> stop      end the one that has the screens; those that wait in line stay

On stdin: `take <n>`, answered with n bytes of pictures from labd, and `beat`, which has no answer.

The session is a systemd unit of its own, and labd is bound to it. This script ends it as soon as the owner's
session is unlocked or another VT is shown. The session ends itself when this script is gone, however that
happened: it waits for the lock that this script holds on <dir>/alive. When the unit has ended for whatever
reason, systemd runs after.sh as root, which gives the owner his VT and ends what the desktop left behind.
Other people log in to the same account, so that ends only what this session started, see after.sh. <dir> stays
until nothing of the session is left, and `stop` and the next `up` try again with one that stayed.
"""
import argparse, contextlib, fcntl, json, os, re, select, shutil, signal, subprocess, sys, tempfile, threading, time
from pathlib import Path

UNIT = "dwerg-lab-session.service"
ACTIVE = Path("/sys/class/tty/tty0/active")
HOLDER = Path(f"/run/user/{os.getuid()}/dwerg-lab-real.pid")
WORK = "/tmp/dwerg-lab-real-"
SILENCE = 20  # seconds


def out_of(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True).stdout.strip()


def sudo(*cmd):
    return subprocess.run(["sudo", "-n", *cmd], stdout=sys.stderr, stdin=subprocess.DEVNULL).returncode


def say(*words):
    """Tells the driver, if it is still there: a connection that was cut leaves a closed pipe."""
    with contextlib.suppress(OSError):
        print(*words, file=sys.stderr, flush=True)


def owner(user):
    """The owner's desktop session: the one on a seat that is not the lab's."""
    for s in json.loads(out_of("loginctl", "list-sessions", "--json=short")):
        if s.get("seat") and s["user"] != user:
            return s["session"], s["tty"]
    raise SystemExit("the owner's session is gone")


def locked(session):
    return out_of("loginctl", "show-session", session, "-p", "LockedHint", "--value") == "yes"


def shown():
    return ACTIVE.read_text().strip()


def manager(user, *args):
    """What systemctl says to the slot user about the account's systemd manager."""
    uid = out_of("id", "-u", user)
    p = subprocess.run(["sudo", "-n", "runuser", "-u", user, "--", "env", "-i", "PATH=/usr/bin", "LC_ALL=C", f"XDG_RUNTIME_DIR=/run/user/{uid}",
                        "systemctl", "--user", *args], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    if p.returncode:
        raise SystemExit(f"no answer from the systemd manager of {user}: {p.stderr}")
    return p.stdout


def loaded():
    """The folder of the session that has the unit, or nothing."""
    return re.search(r"DWERG_LAB=(\S+)|$", out_of("systemctl", "show", UNIT, "-p", "Environment", "--value"))[1]


def left_behind():
    """The folders of sessions that began and have no real.py any more."""
    for work in Path(WORK).parent.glob(Path(WORK).name + "*"):
        try:
            if work.stat().st_uid == os.getuid() and (work / "units").exists():
                with open(work / "alive") as alive:
                    fcntl.flock(alive, fcntl.LOCK_EX | fcntl.LOCK_NB)
                yield work
        except OSError:
            pass  # Its real.py still runs, or it has just gone.


def finish(work, user, script):
    """Sees one session to its end, and returns whether nothing is left of it."""
    for _ in range(90):
        if loaded() != str(work):
            break
        time.sleep(0.5)
    if work.exists():
        sudo("/bin/bash", str(script), str(work), user)
    return not work.exists()


class WhileAsked:
    """Around a wait: ends this script when the driver at the other end of stdin is gone."""

    def __init__(self, leave):
        self.leave = leave

    def __enter__(self):
        self.over = threading.Event()
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        end = select.poll()
        end.register(0, select.POLLHUP)
        while not self.over.is_set():
            if end.poll(500):
                self.leave()
                os._exit(1)

    def __exit__(self, *_):
        self.over.set()


def hold(measuring, screens):
    """Waits in line for the lock on measuring, but gives that up again while the screens are taken, so
    that two who each wait for the other's cannot happen."""
    say("waiting for the screens and for others who measure here")
    while True:
        first, second = open(measuring, "a"), open(screens, "a")
        fcntl.flock(first, fcntl.LOCK_EX)
        try:
            fcntl.flock(second, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return first, second
        except BlockingIOError:
            first.close()
            time.sleep(1)


def tell(well, back):
    """Says how it ended."""
    if not well:
        say("STILL RUNNING: something of the session, see above. `real.py stop` tries again")
    say(f"{shown()} is back" if back else f"{shown()} IS STILL SHOWN")
    return well and back


def up(lab, args, command):
    real = json.loads((lab / "bin/host.json").read_text())
    measuring, real = real["lock"], real["real"]
    user, vt = real["user"], str(real["vt"])
    # Copied before the wait, so whoever puts another version there meanwhile changes nothing here. The slot
    # user cannot look into this account's home, and only this account can write in the copy, except for the
    # one file that labd puts its pictures in.
    work = Path(tempfile.mkdtemp(prefix=Path(WORK).name, dir=Path(WORK).parent))
    drop = lambda: shutil.rmtree(work, ignore_errors=True)  # noqa: E731
    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, lambda *_: sys.exit("ended while it waited"))
    try:
        work.chmod(0o755)
        shutil.copytree(lab / "real", work, dirs_exist_ok=True)
        if args.tree:
            shutil.copytree(args.tree, work / "root", symlinks=True)
        (work / "pictures").touch()
        alive = open(work / "alive", "w")
        fcntl.flock(alive, fcntl.LOCK_EX)
        with WhileAsked(drop):
            locks = hold(measuring, real["screens_lock"])  # Let go when this process ends.
        # One whose real.py was killed is still ending, and its locks are free already.
        for _ in range(90):
            if not loaded():
                break
            time.sleep(0.5)
        if not all([finish(w, user, lab / "real/after.sh") for w in left_behind()]):
            raise SystemExit(f"something of an earlier session of {user} still runs")
        session, home = owner(user)
        if not locked(session) or shown() != home:
            raise SystemExit("the owner is at the machine, so nothing starts on his screens")
        old = out_of("pgrep", "-U", user).split()
        (work / "environment").write_text("".join(
            line for line in manager(user, "show-environment").splitlines(True) if not line.startswith("DWERG_LAB=")))
        units = manager(user, "list-units", "--state=active,activating", "--plain", "--no-legend", "--full")
        (work / "units").write_text("".join(line.split()[0] + "\n" for line in units.splitlines()))
    except BaseException:
        drop()
        raise
    HOLDER.write_text(str(os.getpid()))
    home = home.removeprefix("tty")
    ending = threading.RLock()
    asked = []
    heard = time.monotonic()

    def clean(why=None):
        ending.acquire()
        well = False
        try:
            if why:
                say(why)
            # The owner's VT comes first, and nobody who went to a third one is pulled off it.
            if shown() == f"tty{vt}":
                sudo("chvt", home)
            if loaded() == str(work):
                sudo("systemctl", "stop", UNIT)
            well = tell(finish(work, user, work / "after.sh"), shown() != f"tty{vt}")
            HOLDER.unlink(missing_ok=True)
        finally:
            # Whatever went wrong, this leaves: others wait for its locks, and the session ends without it.
            os._exit(0 if well else 1)

    # While systemd starts it there is nothing to end yet, so that comes right after.
    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, lambda *_: asked.append(1))
    try:
        uid = out_of("id", "-u", user)
        env = {"XDG_SESSION_TYPE": "wayland", "XDG_SESSION_CLASS": "user", "XDG_SEAT": "seat0", "XDG_VTNR": vt, "DWERG_LAB": str(work),
               "XDG_RUNTIME_DIR": f"/run/user/{uid}", "DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{uid}/bus"}
        unit = {"PAMName": "login", "TTYPath": f"/dev/tty{vt}", "StandardInput": "tty", "StandardOutput": "journal",
                "StandardError": "journal", "TTYReset": "yes", "TTYVHangup": "yes", "RuntimeDirectory": "dwerg-lab",
                "RuntimeDirectoryMode": "0700", "KillMode": "mixed", "TimeoutStopSec": "30", "RuntimeMaxSec": real["limit"],
                "Type": "exec", "TimeoutStartSec": "20", "ExecStartPre": f"+/usr/bin/chvt {vt}",
                "ExecStopPost": f"+/bin/bash {work}/after.sh {work} {user} {vt} {home}"}
        failed = sudo("systemd-run", "--quiet", "--collect", f"--unit={UNIT}", f"--uid={user}",
                      *[a for k, v in unit.items() for a in ("-p", f"{k}={v}")],
                      *[a for k, v in env.items() for a in ("-E", f"{k}={v}")],
                      "/bin/bash", str(work / "session.sh"), str(work), *command)
        # Not in an ExecStartPost, because every command of the unit hangs up its terminal first. Type=exec has
        # systemd-run wait until the login scope is there.
        with contextlib.suppress(OSError):
            (work / "scope").write_text(Path("/proc", out_of("systemctl", "show", UNIT, "-p", "MainPID", "--value") or "0", "cgroup").read_text())
        for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            signal.signal(s, lambda *_: clean())
        if failed or asked:
            clean("the session did not start" if failed else None)
        for _ in range(100):
            if shown() == f"tty{vt}":
                break
            time.sleep(0.05)

        def watch():
            while True:
                if not locked(session):
                    clean("the owner is back, so this ends")
                if shown() != f"tty{vt}":
                    clean(f"{shown()} is shown and not tty{vt}, so this ends")
                if args.beat and time.monotonic() - heard > SILENCE:
                    clean(f"nothing came from the driver for {SILENCE} s, so this ends")
                time.sleep(1)

        threading.Thread(target=watch, daemon=True).start()
        print(json.dumps({"dir": str(work), "user": user, "vt": f"tty{vt}", "skip": ",".join(old)}), flush=True)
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
            heard = time.monotonic()
    finally:
        clean()


def stop(lab):
    """Ends the session that is there now, and what earlier ones left. The next in line can start meanwhile, so
    this never touches the unit, and the VT only when no session has it."""
    real = json.loads((lab / "bin/host.json").read_text())["real"]
    user, vt = real["user"], str(real["vt"])
    pid = HOLDER.read_text() if HOLDER.exists() else "none"
    if pid in out_of("pgrep", "-f", "real.py .* up").split():
        os.kill(int(pid), signal.SIGTERM)
        for _ in range(500):
            if not Path("/proc", pid).exists():
                break
            time.sleep(0.1)
        else:
            os.kill(int(pid), signal.SIGKILL)  # The session ends without it, and its locks are free.
            time.sleep(0.5)
    well = all([finish(w, user, lab / "real/after.sh") for w in left_behind()])
    # In this order: a session only starts from the owner's VT, so one that is shown without a unit has ended.
    stuck = shown() == f"tty{vt}" and not loaded()
    if stuck:
        try:
            home = owner(user)[1].removeprefix("tty")
        except SystemExit:
            home = "1"  # He logged out, and a greeter is there.
        stuck = sudo("chvt", home) != 0
    print(json.dumps({"back": tell(well, not stuck)}))


if __name__ == "__main__":
    cut = sys.argv.index("--") if "--" in sys.argv else len(sys.argv)
    p = argparse.ArgumentParser()
    p.add_argument("dir", type=Path)
    p.add_argument("verb", choices=["up", "stop"])
    p.add_argument("--beat", action="store_true")
    p.add_argument("--tree")
    a = p.parse_args(sys.argv[1:cut])
    stop(a.dir) if a.verb == "stop" else up(a.dir, a, sys.argv[cut + 1:])
