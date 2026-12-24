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
"""
import argparse, contextlib, fcntl, json, os, select, shutil, signal, subprocess, sys, tempfile, threading, time
from pathlib import Path

UNIT = "dwerg-lab-session.service"
ACTIVE = Path("/sys/class/tty/tty0/active")
HOLDER = Path(f"/run/user/{os.getuid()}/dwerg-lab-real.pid")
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


def groups(user):
    """The control groups in which processes of the account run. Its systemd manager is not one that counts."""
    top = Path(f"/sys/fs/cgroup/user.slice/user-{out_of('id', '-u', user)}.slice")
    found = set()
    for file in top.rglob("cgroup.procs"):
        try:
            if file.parent.name != "init.scope" and file.read_text().strip():
                found.add(str(file.parent))
        except OSError:
            pass  # It ended while this looked.
    return found


def sessions_in(found):
    return {g for g in found if "/session-" in g}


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


def end(vt, home):
    """Ends the session, and labd with it because that is bound to it. The owner's VT comes first, and nobody
    who went to a third one is pulled off it."""
    if shown() == f"tty{vt}":
        sudo("chvt", home)
    if out_of("systemctl", "show", UNIT, "-p", "LoadState", "--value") == "loaded":
        sudo("systemctl", "stop", UNIT)


def tell(left, vt):
    """Says how it ended, and returns whether all is well."""
    if left:
        say("STILL RUNNING:", *sorted(left))
    say(f"{shown()} IS STILL SHOWN" if shown() == f"tty{vt}" else f"{shown()} is back")
    return not left and shown() != f"tty{vt}"


def up(lab, args, command):
    real = json.loads((lab / "bin/host.json").read_text())
    measuring, real = real["lock"], real["real"]
    user, vt = real["user"], str(real["vt"])
    # Copied before the wait, so whoever puts another version there meanwhile changes nothing here. The slot
    # user cannot look into this account's home, and only this account can write in the copy, except for the
    # one file that labd puts its pictures in.
    work = Path(tempfile.mkdtemp(prefix="dwerg-lab-real-", dir="/tmp"))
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
        session, home = owner(user)
        if not locked(session) or shown() != home:
            raise SystemExit("the owner is at the machine, so nothing starts on his screens")
        before, old = groups(user), out_of("pgrep", "-U", user).split()
        if sessions_in(before):
            raise SystemExit(f"an earlier session of {user} still runs, `real.py stop` ends it: {sessions_in(before)}")
    except BaseException:
        drop()
        raise
    (work / "before").write_text("".join(g + "\n" for g in sorted(before)))
    HOLDER.write_text(str(os.getpid()))
    home = home.removeprefix("tty")
    ending = threading.RLock()
    heard = time.monotonic()

    def clean(why=None):
        ending.acquire()
        well = False
        try:
            if why:
                say(why)
            end(vt, home)
            well = tell(groups(user) - before, vt)
            HOLDER.unlink(missing_ok=True)
            drop()
        finally:
            # Whatever went wrong, this leaves: others wait for its locks, and the session ends without it.
            os._exit(0 if well else 1)

    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, lambda *_: clean())
    try:
        uid = out_of("id", "-u", user)
        env = {"XDG_SESSION_TYPE": "wayland", "XDG_SESSION_CLASS": "user", "XDG_SEAT": "seat0", "XDG_VTNR": vt,
               "XDG_RUNTIME_DIR": f"/run/user/{uid}", "DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{uid}/bus"}
        unit = {"PAMName": "login", "TTYPath": f"/dev/tty{vt}", "StandardInput": "tty", "StandardOutput": "journal",
                "StandardError": "journal", "TTYReset": "yes", "TTYVHangup": "yes", "RuntimeDirectory": "dwerg-lab",
                "RuntimeDirectoryMode": "0700", "KillMode": "mixed", "TimeoutStopSec": "30", "RuntimeMaxSec": real["limit"],
                "ExecStartPre": f"+/usr/bin/chvt {vt}", "ExecStopPost": f"+/bin/bash {work}/after.sh {work} {user} {vt} {home}"}
        failed = sudo("systemd-run", "--quiet", "--collect", f"--unit={UNIT}", f"--uid={user}",
                      *[a for k, v in unit.items() for a in ("-p", f"{k}={v}")],
                      *[a for k, v in env.items() for a in ("-E", f"{k}={v}")],
                      "/bin/bash", str(work / "session.sh"), str(work), *command)
        if failed:
            raise SystemExit("the session did not start")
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
    real = json.loads((lab / "bin/host.json").read_text())["real"]
    user, vt = real["user"], str(real["vt"])
    pid = HOLDER.read_text() if HOLDER.exists() else "none"
    if pid in out_of("pgrep", "-f", "real.py .* up").split():
        os.kill(int(pid), signal.SIGTERM)
        for _ in range(400):
            if not Path("/proc", pid).exists():
                break
            time.sleep(0.1)
        else:
            os.kill(int(pid), signal.SIGKILL)  # The session ends without it, and its locks are free.
    try:
        home = owner(user)[1].removeprefix("tty")
    except SystemExit:
        home = "1"  # He logged out, and a greeter is there.
    end(vt, home)
    # What a version without after.sh, or one that was killed itself, left on the VT.
    if left := sessions_in(groups(user)):
        work = Path(tempfile.mkdtemp(prefix="dwerg-lab-real-", dir="/tmp"))
        (work / "before").write_text("".join(g + "\n" for g in sorted(groups(user) - left)))
        sudo("/bin/bash", str(lab / "real/after.sh"), str(work), user, vt, home)
        left = sessions_in(groups(user))
    print(json.dumps({"back": tell(left, vt)}))


if __name__ == "__main__":
    cut = sys.argv.index("--") if "--" in sys.argv else len(sys.argv)
    p = argparse.ArgumentParser()
    p.add_argument("dir", type=Path)
    p.add_argument("verb", choices=["up", "stop"])
    p.add_argument("--beat", action="store_true")
    p.add_argument("--tree")
    a = p.parse_args(sys.argv[1:cut])
    stop(a.dir) if a.verb == "stop" else up(a.dir, a, sys.argv[cut + 1:])
