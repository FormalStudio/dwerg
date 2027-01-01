#!/usr/bin/env python3
"""What the lab must hold to, as far as that can be tried without a VM or a second screen: `just lab test`.
tests/on-a-vt tries the same session handling with a real logind, in a VM."""
import importlib.machinery
import importlib.util
import itertools
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent.parent


def script(name, path):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / path))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(name, loader))
    loader.exec_module(module)
    return module


lab = script("lab", "lab")
real = script("real", "real/real.py")
feel = script("feel", "feel/feel.py")
MS = 1_000_000


def until(what, seconds=5):
    end = time.time() + seconds
    while time.time() < end:
        if what():
            return True
        time.sleep(0.02)
    return False


class Folder(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="lab-test-"))
        self.addCleanup(shutil.rmtree, self.dir, True)

    def program(self, name, text):
        """A stand-in for a command, first in the PATH."""
        file = self.dir / "bin" / name
        file.parent.mkdir(exist_ok=True)
        file.write_text("#!/bin/bash\n" + text)
        file.chmod(0o755)

    def env(self, **more):
        return os.environ | {"PATH": f"{self.dir}/bin:{os.environ['PATH']}", **more}


class Report(Folder):
    def winners(self, sessions, a, b):
        """`a` and `b`: for each session of a slot the first frame of its rounds."""
        def session(slot, n, rounds):
            m = [{"first_ms": r, "settled_ms": 300, "missed_pct": 0, "worst_ms": 17, "cost_us": 5} for r in rounds]
            return {"slot": slot, "number": n, "folder": f"{slot}-{n}", "payload": [], "measures": {"x/open": m},
                    "shots": {}, "films": {}, "memory": {}, "idle": {}, "failures": []}
        run = {"started": "now", "host": "test", "scenarios": {"x": {"title": "X"}},
               "slots": {s: {"title": s, "shell": []} for s in ("gnome", "dwerg")},
               "sessions": [session(s, n, rounds) for s, v in (("gnome", a), ("dwerg", b)) for n, rounds in enumerate(v)]}
        (self.dir / "results.json").write_text(json.dumps(run))
        subprocess.run([str(HERE / "report"), str(self.dir)], check=True)
        numbers = json.loads((self.dir / "report.json").read_text())["numbers"]
        return next(n for n in numbers if n["metric"] == "first_ms")

    def test_rounds_of_one_session_name_no_winner(self):
        n = self.winners(1, [[20, 20.1, 20.2, 20.3, 20.4]], [[30, 30.1, 30.2, 30.3, 30.4]])
        self.assertIsNone(n["winner"])
        self.assertEqual((n["gnome"]["n"], n["gnome"]["low"], n["gnome"]["high"]), (1, 20, 20.4))

    def test_four_sessions_name_one(self):
        # A slow first round, as there is in every session, does not count as spread between them.
        n = self.winners(4, [[40, 20 + i / 10, 20] for i in range(4)], [[50, 30 + i / 10, 30] for i in range(4)])
        self.assertEqual(n["winner"], "gnome")

    def test_a_time_that_is_not_sure_is_left_out(self):
        self.assertEqual(self.numbers_of(sure=False), {"cost_us", "unsure", "settled_ms", "shown", "missed", "worst_ms", "missed_pct"})

    def numbers_of(self, sure):
        frames = [{"t": 10 * MS, "output": 0, "ppm": 900, "cost": 5, "sure": sure},
                  {"t": 27 * MS, "output": 0, "ppm": 900, "cost": 5, "sure": True}]
        return set(lab.numbers(0, frames, [], [{"slot": 0, "hz": 60}], 60))


class Numbers(unittest.TestCase):
    """60 Hz, a frame each 1/60 s. An entry is what a refresh brought: `new`, the `same` picture again, a flip that
    was not looked at, or nothing."""

    def missed(self, *screens):
        frames, flips = [], []
        for output, screen in enumerate(screens):
            for n, what in enumerate(screen.split()):
                t = 5 * MS + n * 16_666_667
                if what != "-":
                    flips.append({"t": t, "output": output, "looked": what != "unseen"})
                if what in ("new", "same"):
                    frames.append({"t": t, "output": output, "ppm": 900 * (what == "new"), "cost": 5 * (what == "new"), "sure": True})
        frames.sort(key=lambda f: f["t"])
        n = lab.numbers(0, frames, flips, [{"slot": i, "hz": 60} for i in range(len(screens))], 60)
        return n["shown"], n["missed"]

    def test_the_same_picture_again_is_a_missed_refresh(self):
        self.assertEqual(self.missed("new new same same new"), (3, 2))
        self.assertEqual(self.missed("new new - - new"), (3, 2))

    def test_an_unseen_flip_is_not(self):
        self.assertEqual(self.missed("new unseen new"), (3, 0))

    def test_a_screen_with_nothing_to_draw_misses_nothing(self):
        self.assertEqual(self.missed("new new new new", "- same - same"), (4, 0))

    def test_a_long_wait_is_meant(self):
        self.assertEqual(self.missed("new " + "- " * 15 + "new"), (2, 0))


class Runs(Folder):
    def test_slots_take_turns_at_going_first(self):
        self.assertEqual([lab.order(["a", "b"], n) for n in (1, 2, 3)], [["a", "b"], ["b", "a"], ["a", "b"]])

    def test_a_build_that_is_replaced_later_is_not_this_runs(self):
        host = lab.Host("g815")
        host.labd, host.window = self.dir / "live-labd", self.dir / "live-window"
        tree = self.dir / "payload" / host.arch / "root"
        tree.mkdir(parents=True)
        for f in (host.labd, host.window, tree / "dwerg"):
            f.write_text("mine")
        live = [self.dir / "session.sh", self.dir / "local.d"]
        live[0].write_text("mine")
        live[1].mkdir()
        was, lab.REAL = lab.REAL, live
        self.addCleanup(setattr, lab, "REAL", was)
        host.freeze(self.dir / "frozen", {"dwerg": {"payload": str(self.dir / "payload")}, "gnome": {}})
        for f in (self.dir / "live-labd", self.dir / "live-window", tree / "dwerg", live[0]):
            f.write_text("another run's")
        self.assertEqual([f.read_text() for f in (host.labd, host.window, host.payloads["dwerg"] / "root/dwerg", host.real / "session.sh")], ["mine"] * 4)
        self.assertEqual((host.bin / "real.py").read_bytes(), (HERE / "real/real.py").read_bytes())
        self.assertEqual(json.loads((host.bin / "host.json").read_text()), host.settings)
        self.assertNotIn("gnome", host.payloads)


class Session(Folder):
    """session.sh with a stand-in for the account's systemd."""

    def start(self, *command, supervisor):
        for d in ("state", "work/local.d"):
            (self.dir / d).mkdir(parents=True)
        self.program("systemctl", "exit 0")
        self.program("dconf", "exit 0")
        alive = self.dir / "work/alive"
        alive.touch()
        # Holds the lock as real.py does, and says when.
        self.holder = subprocess.Popen(["flock", str(alive), "sh", "-c", "echo held; exec sleep 60"], stdout=subprocess.PIPE,
                                       start_new_session=True)
        self.holder.stdout.readline()
        self.addCleanup(self.holder.stdout.close)
        self.addCleanup(self.holder.wait)
        self.addCleanup(self.kill_holder)
        if not supervisor:
            self.kill_holder()
        p = subprocess.Popen(["bash", str(HERE / "real/session.sh"), str(self.dir / "work"), *command], start_new_session=True,
                             env=self.env(RUNTIME_DIRECTORY=str(self.dir / "state"), DWERG_LAB="x"))
        self.addCleanup(p.wait)
        self.addCleanup(lambda: subprocess.run(["pkill", "-9", "-s", str(p.pid)]))
        return p

    def kill_holder(self):
        try:
            os.killpg(self.holder.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass

    def test_it_ends_when_its_supervisor_is_killed(self):
        p = self.start("sleep", "50", supervisor=True)
        time.sleep(0.5)
        self.assertIsNone(p.poll())
        self.kill_holder()
        self.assertTrue(until(lambda: p.poll() is not None, 3))

    def test_it_ends_when_the_supervisor_was_gone_before_it_began(self):
        p = self.start("sleep", "50", supervisor=False)
        self.assertTrue(until(lambda: p.poll() is not None, 3))

    def test_it_does_not_wait_for_ever_for_a_desktop_that_ignores_it(self):
        p = self.start("bash", "-c", "trap '' TERM; while :; do sleep 1; done", supervisor=True)
        time.sleep(0.5)
        p.terminate()
        self.assertTrue(until(lambda: p.poll() is not None, 11))


OWN = Path(f"/sys/fs/cgroup/user.slice/user-{os.getuid()}.slice/user@{os.getuid()}.service")


@unittest.skipUnless(OWN.exists(), "needs a systemd manager of this account's own")
class After(Folder):
    """after.sh on control groups of this account's own, which it may kill like root may the slot user's."""

    def setUp(self):
        super().setUp()
        self.slice, self.units = f"dwergtest{os.getpid()}.slice", 0
        self.addCleanup(subprocess.run, ["systemctl", "--user", "stop", self.slice])
        (self.dir / "active").write_text("tty8\n")
        for name in ("units", "environment"):
            (self.dir / name).touch()
        self.program("chvt", f'echo "$1" >>"{self.dir}/chvt"')
        self.program("id", "echo 1")
        self.program("runuser", "cat >/dev/null")

    def group(self, *command, **env):
        self.units += 1
        unit = f"dwerg-lab-test-{os.getpid()}-{self.units}.scope"
        p = subprocess.Popen(["systemd-run", "--user", "--scope", "--quiet", "--collect", f"--slice={self.slice}", f"--unit={unit}", *command],
                             env=os.environ | env)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        self.top = next(iter(OWN.rglob(self.slice)), None) if until(lambda: any(OWN.rglob(self.slice))) else None
        self.assertTrue(until(lambda: "dwerg-lab-test" not in Path(f"/proc/{p.pid}/cmdline").read_text()))
        return p, self.top / unit

    def after(self, *vts):
        return subprocess.run(["bash", str(HERE / "real/after.sh"), str(self.dir), "someone", *vts], text=True, capture_output=True, timeout=20,
                              env=self.env(LAB_SLICE=str(self.top), LAB_ACTIVE=str(self.dir / "active")))

    def test_only_what_the_session_started_is_ended(self):
        rig, _ = self.group("sleep", "60")
        other, _ = self.group("sleep", "60", DWERG_LAB="/tmp/dwerg-lab-real-another")
        login, scope = self.group("bash", "-c", "trap '' TERM HUP; while :; do sleep 1; done")
        (self.dir / "scope").write_text(f"0::{str(scope).removeprefix('/sys/fs/cgroup')}\n")
        stubborn, _ = self.group("bash", "-c", "trap '' TERM HUP; while :; do sleep 1; done", DWERG_LAB=str(self.dir))
        done = self.after("8", "1")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(until(lambda: None not in (stubborn.poll(), login.poll())))
        self.assertEqual((rig.poll(), other.poll()), (None, None))

    def test_it_says_when_the_account_is_not_as_it_was(self):
        marked, _ = self.group("sleep", "60", DWERG_LAB=str(self.dir))
        self.program("runuser", "exit 1")
        self.assertEqual(self.after().returncode, 1)
        self.assertTrue(until(lambda: marked.poll() is not None))

    def test_only_a_shown_session_gives_the_vt_back(self):
        self.group("sleep", "60")
        self.after("8", "1")
        self.assertEqual((self.dir / "chvt").read_text(), "1\n")
        self.after()
        (self.dir / "active").write_text("tty3\n")
        self.after("8", "1")
        self.assertEqual((self.dir / "chvt").read_text(), "1\n")


class Restore(Folder):
    """restore.sh with a stand-in for the account's systemd."""

    def test_units_that_ran_before_are_kept(self):
        # Sorted as en_US does, which C would not.
        (self.dir / "units").write_text("a.service\nB.socket\nc-d.service\nC.timer\nold.target\n")
        (self.dir / "environment").write_text("A=1\n")
        self.program("systemctl", f"""shift; case $1 in
            list-units) printf '%s loaded active active x\n' new.target old.target ;;
            list-unit-files) printf '%s disabled\\n' gone.target old.target at@.target ;;
            show) [ "$*" = 'show --value -p Wants -p Requires -- gone.target' ] && printf 'new.socket new.service\\n\\nB.socket\\n' ;;
            show-environment) printf 'A=1\nDWERG_LAB=x\n' ;;
            *) echo "$*" >>'{self.dir}/said' ;; esac""")
        top = "/sys/fs/cgroup/user.slice/user-1.slice"
        groups = [f"{top}/session-3.scope", f"{top}/user@1.service/app.slice/app-x.slice/c-d.service", f"{top}/user@1.service/session.slice/shell.service/sub"]
        done = subprocess.run(["bash", str(HERE / "real/restore.sh"), str(self.dir)], input="".join(g + "\n" for g in groups), text=True, env=self.env())
        self.assertEqual(done.returncode, 0)
        self.assertEqual((self.dir / "said").read_text().splitlines(), [
            "stop -- shell.service new.target new.socket", "stop -- shell.service new.target new.socket",
            "reset-failed -- shell.service new.target new.socket", "unset-environment A DWERG_LAB", "set-environment A=1", "restart -- c-d.service"])

    def test_without_its_record_it_fails(self):
        self.assertEqual(subprocess.run(["bash", str(HERE / "real/restore.sh"), str(self.dir)], input="", text=True).returncode, 1)


class Feel(Folder):
    """The hitches by the rule of the game panel, whose own tests are in crates/dwerg-comp/src/game_panel/history.rs."""

    def steady(self, rate, hz, frames=1200):
        """When the frames of a game that draws so many a second are on a screen: at its first refresh after each."""
        shown = [-(-(number * hz) // rate) for number in range(frames)]
        return [(b - a) * 1000 / hz for a, b in zip(shown, shown[1:])]

    def test_a_steady_rate_has_none(self):
        for rate, hz in [(30, 60), (50, 60), (55, 60), (60, 60), (60, 144), (100, 144), (144, 144), (200, 240), (240, 240)]:
            gaps = self.steady(rate, hz)
            self.assertEqual(feel.breaks(gaps, 1000 / hz), [], f"{rate} on {hz}")
            gaps[700] += 100
            self.assertEqual(feel.breaks(gaps, 1000 / hz), [700], f"{rate} on {hz}")

    def test_early_ones_count_and_each_once(self):
        gaps = [1000 / 60] * 40
        gaps[1] = 100
        self.assertEqual(feel.breaks(gaps, 1000 / 60), [1])
        self.assertEqual(feel.breaks([1.6] * 20 + [5.767] * 2 + [1.6] * 20), [20, 21])

    def test_less_than_a_refresh_is_no_beat(self):
        gaps = [4.0] * 600
        gaps[300] = 8.0
        self.assertEqual(feel.breaks(gaps, 1000 / 60), [300])
        late = range(7, 600, 20)
        self.assertEqual(feel.breaks([13.0 if n in late else 4.0 for n in range(600)], 1000 / 60), list(late))

    def test_a_game_that_tears_has_no_beat(self):
        late = range(7, 600, 20)
        gaps = [4 + 1000 / 60 if n in late else 4.0 for n in range(600)]
        flips = list(itertools.accumulate([1000.0] + [gap / 1000 for gap in gaps]))
        with unittest.mock.patch.dict(feel.os.environ, {"FEEL_HZ": "60"}):
            self.assertEqual(feel.breaks(gaps, feel.refresh_of(flips, [0] * len(flips))), list(late))
            held = [1000 + n / 60 for n in range(600)]
            self.assertAlmostEqual(feel.refresh_of(held, [0] * 600), 1000 / 60)
            # Most of these are nearer to no refresh at all than to a part of one.
            fast = [2 + 1000 / 60 if n in late else 2.0 for n in range(600)]
            flips = list(itertools.accumulate([1000.0] + [gap / 1000 for gap in fast]))
            self.assertEqual(feel.breaks(fast, feel.refresh_of(flips, [0] * len(flips))), list(late))

    def test_the_rate_of_the_screen_is_read_where_the_driver_counts(self):
        def flips(counts):
            """50 frames a second on a screen of 60."""
            lines, at = [], 1000.0
            for number in range(300):
                lines.append(f"  a-1 [000] ..1. {at:.6f}: drm_vblank_event_delivered: file=0000000000000000, crtc=0, seq={round(at * 60) if counts else 0}\n")
                at += (2 if number % 5 == 4 else 1) / 60
            (self.dir / "flips.txt").write_text("".join(lines))
            (self.dir / "clock.json").write_text('{"wall_minus_mono": 0}')
            return feel.report(self.dir, draw=False)["screen"]

        self.assertEqual(flips(True)["breaks"], 0)
        # Without the rate those frames are longer than others, and nothing tells why.
        self.assertGreater(flips(False)["breaks"], 50)
        self.assertEqual(flips(False)["over25"], flips(True)["over25"])


if __name__ == "__main__":
    unittest.main()
