#!/usr/bin/env python3
"""Drives the foundation spike inside the dwerg-dev container and prints its numbers as JSON.

measure.py <output.json> [part...] runs only the named parts and keeps the other results in the file.

Every part has a compositor of its own. The memory parts run side by side and the timed parts one at a
time. The two 20 s idle counts run beside the timed parts: an idle session uses no processor time.
"""
import collections, concurrent.futures, json, os, re, signal, socket, subprocess, sys, tempfile, time

BIN = os.environ.get("CARGO_TARGET_DIR", "/src/target/spike") + "/release/"
SHOTS = "/src/artifacts/foundation"
os.makedirs(SHOTS, exist_ok=True)
ENV = dict(
    os.environ, WAYLAND_DISPLAY="dwerg-spike", LP_NUM_THREADS="4", RUST_BACKTRACE="1",
    VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.x86_64.json", DBUS_SESSION_BUS_ADDRESS="unix:path=/nonexistent",
)
ENV.pop("DISPLAY", None)
SUPER, F1, F2, F3, F4, F5, F6, F7 = 125, 59, 60, 61, 62, 63, 64, 65


class Ctl:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        for _ in range(200):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.05)
        self.f = self.s.makefile("r")

    def __call__(self, *words):
        self.s.sendall((" ".join(map(str, words)) + "\n").encode())
        return json.loads(self.f.readline())

    def key(self, code):
        return self("key", code, time.monotonic_ns())


def memory(pid):
    """PSS in MB: the total, then the Mesa and LLVM part, which a GPU driver would replace."""
    out = {"total": 0, "software_gl": 0, "anon": 0, "shmem": 0}
    lib = ""
    for line in open(f"/proc/{pid}/smaps"):
        if re.match(r"[0-9a-f]+-[0-9a-f]+ ", line):
            lib = line.split(None, 5)[5].strip() if len(line.split(None, 5)) > 5 else ""
        elif line.startswith("Pss:"):
            kb = int(line.split()[1])
            out["total"] += kb
            if re.search(r"LLVM|gallium|lvp|libEGL|libGLES", lib):
                out["software_gl"] += kb
            elif "memfd" in lib or "/shm" in lib or "SYSV" in lib:
                out["shmem"] += kb
            elif lib == "" or lib.startswith("["):
                out["anon"] += kb
    return {k: round(v / 1024, 1) for k, v in out.items()}


def by_thread(pid):
    n = {}
    for tid in os.listdir(f"/proc/{pid}/task"):
        text = open(f"/proc/{pid}/task/{tid}/status").read()
        n[tid + " " + text.split("\n")[0][6:]] = int(re.search(r"\nvoluntary_ctxt_switches:\s*(\d+)", text)[1])
    return n


def switches(pid):
    return sum(by_thread(pid).values())


def by_kind(before, after, seconds):
    """Voluntary switches a second, summed over threads of one name (`llvmpipe-3` counts as `llvmpipe`)."""
    kinds = collections.Counter()
    for thread, n in after.items():
        kinds[re.sub(r"[-:# ]*\d*$", "", thread.split(" ", 1)[1])] += n - before.get(thread, 0)
    return {k: round(n / seconds) for k, n in kinds.most_common() if n}


def cpu_ms(pid, main=False):
    tids = [pid] if main else os.listdir(f"/proc/{pid}/task")
    return sum(int(open(f"/proc/{pid}/task/{t}/schedstat").read().split()[0]) for t in tids) / 1e6


class Session:
    """A compositor with the two windows, and a shell unless `roles` is empty."""

    def __init__(self, name, roles="panel,dash,popup", windows=True, **env):
        self.name, self.dir, self.procs = name, tempfile.mkdtemp(), {}
        os.chmod(self.dir, 0o700)
        self.comp = self.start("spike-comp", self.dir + "/ctl")
        self.ctl = Ctl(self.dir + "/ctl")
        if windows:
            self.start("spike-windows")
            wait_for(self.ctl, 0, 2)
        self.windows = 2 if windows else 0
        if roles:
            self.start_ms = self.start_shell(roles, **env)
        time.sleep(1.5)

    def start(self, binary, *args, **env):
        p = subprocess.Popen([BIN + binary, *args], env={**ENV, "XDG_RUNTIME_DIR": self.dir, **env},
                             stderr=open(f"{SHOTS}/{self.name}-{binary}.log", "w"))
        self.procs[binary] = p
        return p

    def start_shell(self, roles, **env):
        self.shell = self.start("spike-shell", SPIKE_ROLES=roles, **env)
        return wait_for(self.ctl, roles.count(",") + 1 - ("SPIKE_COLD_POPUP" in env), self.windows)

    def shot(self, name):
        self.ctl("shot", f"{SHOTS}/{name}.png")

    def close(self):
        for p in self.procs.values():
            p.kill()
            p.wait()


def wait_for(ctl, shell, windows, limit=20):
    t = time.monotonic()
    while time.monotonic() - t < limit:
        r = ctl("ready")
        if r["shell"] >= shell and r["windows"] >= windows:
            return round((time.monotonic() - t) * 1000)
        time.sleep(0.005)
    raise SystemExit(f"not ready: {r}")


def latency(ctl, code, n=12):
    """Median and tail of a key's way to the first frame it changed."""
    ctl("reset")
    for _ in range(n):
        ctl.key(code)
        time.sleep(0.45)
    r = ctl("stats")
    return {k: r[k] for k in ("key_to_start_ms", "key_to_ready_ms", "key_to_scanout_ms")}


def both(s, f):
    return {"compositor": f(s.comp), "shell": f(s.shell)}


def pss(s):
    return both(s, lambda p: memory(p.pid))


def alone():
    s = Session("alone", roles="", windows=False)
    r = memory(s.comp.pid)
    s.close()
    return {"compositor_alone_pss_mb": r}


def surfaces(roles):
    s = Session("surfaces-" + roles.replace(",", "-"), roles=roles)
    r = {**memory(s.shell.pid), "start_ms": s.start_ms}
    s.close()
    return {"shell_pss_by_surfaces_mb": {roles: r}}


def idle(s, name):
    before = both(s, lambda p: by_thread(p.pid))
    time.sleep(20)
    after = both(s, lambda p: by_thread(p.pid))
    s.close()
    woken = {k: {t: n - before[k].get(t, 0) for t, n in v.items() if n != before[k].get(t, 0)} for k, v in after.items()}
    return {name: {**{k: sum(v.values()) for k, v in woken.items()}, "threads": woken}}


def pictures():
    s = Session("pictures")
    s.shot("desktop")
    for name, p in (("half", 0.5), ("overview", 1)):
        s.ctl("progress", p); time.sleep(0.1); s.shot(name)
    s.ctl("progress", 0); s.ctl("popup", 1); time.sleep(0.6); s.shot("popup")
    s.close()
    return {}


def animations():
    """200 animations, one in four reversed on its way. Leaves the session open for the idle count."""
    s = Session("animations")
    ctl, comp, shell = s.ctl, s.comp, s.shell
    before = pss(s)
    ctl("reset")
    c0, s0 = cpu_ms(comp.pid, True), cpu_ms(shell.pid)
    for i in range(100):
        for what in ("overview", "popup"):
            ctl(what, 1 - i % 2)
            time.sleep(0.05 if i % 4 == 0 else 0.12)
    time.sleep(0.6)
    r = ctl("stats")
    r["cpu_total_ms"] = {"compositor_main": round(cpu_ms(comp.pid, True) - c0), "shell_all": round(cpu_ms(shell.pid) - s0)}
    return s, {"animations_200": r, "pss_mb_before_200": before, "pss_mb_after_200": pss(s)}


def latencies():
    s = Session("latency")
    r = {
        "overview, bound in the compositor": latency(s.ctl, SUPER),
        "popup kept mapped, bound in the compositor": latency(s.ctl, F4),
        "popup kept mapped, the shell asks": latency(s.ctl, F2),
        "panel redraw by the shell": latency(s.ctl, F1),
    }
    s.ctl("reset")
    for i in range(60):
        s.ctl("progress", i / 60)
        time.sleep(1 / 120)
    gesture = s.ctl("stats")
    s.close()
    s = Session("cold", SPIKE_COLD_POPUP="1")
    r["popup window made on the key"] = latency(s.ctl, F2)
    s.close()
    return {"latency": r, "gesture": gesture}


def popups(s, n=8):
    s.ctl("reset")
    main, all_ = cpu_ms(s.shell.pid, True), cpu_ms(s.shell.pid)
    for _ in range(n):
        s.ctl.key(F2)
        time.sleep(0.45)
    r = s.ctl("stats")
    return {"interval_ms": r["interval_ms"], "compositor_cpu_ms": r["cpu_ms"],
            "shell_main_ms_per_popup": round((cpu_ms(s.shell.pid, True) - main) / n, 2),
            "shell_all_ms_per_popup": round((cpu_ms(s.shell.pid) - all_) / n, 2)}


def busy(s, code):
    """The longest gap between frames of an animation when the shell's main thread blocks 50 ms into it."""
    s.ctl("reset")
    for _ in range(5):
        s.ctl.key(code)
        time.sleep(0.05)
        s.ctl.key(F3)
        time.sleep(0.8)
    return s.ctl("stats")["stall_ms"]


def who_animates():
    s = Session("owner")
    drawn = {"compositor": popups(s)}
    block = {"overview": busy(s, SUPER), "popup, compositor animates": busy(s, F2)}
    s.ctl.key(F5); s.ctl("client-anim", 1)
    drawn["shell"] = popups(s)
    block["popup, shell animates"] = busy(s, F2)
    s.close()
    return {"popup_drawn_by": drawn, "shell_busy": block}


def small_animation():
    """A six-bar spectrum at 30 Hz: what each second costs in a surface of its own and inside the panel."""
    s = Session("meter")
    r = {}
    for name, code in (("own surface", F6), ("inside the panel", F7)):
        before = memory(s.shell.pid)["total"]
        s.ctl.key(code)
        time.sleep(1)
        s.shot("meter-" + name.replace(" ", "-"))
        s.ctl("reset")
        c0, w0 = both(s, lambda p: cpu_ms(p.pid)), both(s, lambda p: by_thread(p.pid))
        time.sleep(6)
        c1, w1 = both(s, lambda p: cpu_ms(p.pid)), both(s, lambda p: by_thread(p.pid))
        stats = s.ctl("stats")
        r[name] = {
            "cpu_ms_per_s": {k: round((c1[k] - c0[k]) / 6, 1) for k in c1},
            "wakeups_per_s": {k: sum(by_kind(w0[k], w1[k], 6).values()) for k in w1},
            "wakeups_per_s_by_thread": {k: by_kind(w0[k], w1[k], 6) for k in w1},
            "frames_per_s": round(stats["cpu_ms"]["n"] / 6, 1),
            "damage_mpx": stats["damage_mpx"]["p50"], "compositor_frame_cpu_ms": stats["cpu_ms"]["p50"],
            "shell_pss_added_mb": round(memory(s.shell.pid)["total"] - before, 1),
        }
        s.ctl.key(code)
        time.sleep(0.5)
    c0 = both(s, lambda p: switches(p.pid))
    time.sleep(3)
    c1 = both(s, lambda p: switches(p.pid))
    r["wakeups_3s_after_stopping"] = {k: c1[k] - c0[k] for k in c1}
    s.close()
    return {"small_animation": r}


def crash():
    s = Session("crash")
    s.shell.send_signal(signal.SIGKILL); s.shell.wait()
    time.sleep(0.2)
    s.ctl("reset"); s.ctl("overview", 1); time.sleep(0.5); s.shot("no-shell")
    r = {"after": s.ctl("ready"), "overview_frames_without_shell": s.ctl("stats")["interval_ms"]["n"]}
    r["restart_to_content_ms"] = s.start_shell("panel,dash,popup")
    s.close()
    return {"shell_crash": r}


def two_outputs(seconds=4):
    """One thread against a thread per output. Each run is real: threads, shared contexts, the shell with its
    spectrum, and for "full" a client redrawing a 2560x1440 shm buffer. The replay of their processor costs
    then says which deadlines are missed without the load of this host. Mesa's driver thread is off, because the
    no-op driver crashes with it, so its work counts as the output's own."""
    real, replays = {}, {}
    with tempfile.TemporaryDirectory() as folder:
        for load in ("windows", "full"):
            paths = {}
            for mode in ("separate", "joint", "joint-worker", "threads", "threads-joint"):
                if mode == "joint-worker" and load == "windows":
                    continue
                run = f"{folder}/{load}-{mode}"
                os.mkdir(run, 0o700)
                env = {**ENV, "XDG_RUNTIME_DIR": run}
                log = open(f"{SHOTS}/outputs-{load}-{mode}.log", "w")
                start = lambda *a, **e: subprocess.Popen([BIN + a[0], *a[1:]], env={**env, **e}, stderr=log)
                paths[mode] = run + ".json"
                comp = start("spike-outputs", "run", mode, str(int(load == "full")), str(seconds), "1.5", paths[mode],
                             GALLIUM_NOOP="1", GALLIUM_THREAD="0")
                while not os.path.exists(run + "/dwerg-spike"):
                    assert comp.poll() is None, f"see outputs-{load}-{mode}.log"
                    time.sleep(0.02)
                clients = [start("spike-shell", SPIKE_ROLES="panel,popup")]
                if load == "full":
                    clients.append(start("spike-windows", "full", "2560", "1440"))
                try:
                    assert comp.wait(60) == 0, f"see outputs-{load}-{mode}.log"
                finally:
                    for p in [comp, *clients]:
                        p.kill()
                        p.wait()
                result = json.load(open(paths[mode]))
                result.pop("samples")
                real[f"{load}, {mode}"] = result
            out = subprocess.run([BIN + "spike-outputs", "replay", "5", *(f"{m}={p}" for m, p in paths.items())],
                                 capture_output=True, text=True, check=True).stdout
            replays[load] = json.loads(out)
    return {"two_outputs": {"real_time": real, "replay": replays}}


TIMED = [latencies, who_animates, small_animation, crash, two_outputs]
PARTS = ["memory", "idle", "animations"] + [f.__name__ for f in TIMED]
wanted = sys.argv[2:] or PARTS
assert set(wanted) <= set(PARTS), PARTS
out = json.load(open(sys.argv[1])) if sys.argv[2:] and os.path.exists(sys.argv[1]) else {}
out.setdefault("host", {"cpus": os.cpu_count()})["load " + " ".join(sys.argv[2:])] = os.getloadavg()


def add(r):
    for k, v in r.items():
        out[k] = {**out.get(k, {}), **v} if k == "shell_pss_by_surfaces_mb" else v


with concurrent.futures.ThreadPoolExecutor() as pool:
    waiting = []
    if "idle" in wanted:
        waiting.append(pool.submit(idle, Session("wakeups"), "idle_wakeups_20s"))
    if "memory" in wanted:
        jobs = [pool.submit(f, *a) for f, *a in (
            (alone,), (surfaces, "panel"), (surfaces, "panel,dash"), (surfaces, "panel,dash,popup"), (pictures,))]
        for j in jobs:
            add(j.result())
    if "animations" in wanted:
        used, r = animations()
        add(r)
        waiting.append(pool.submit(idle, used, "idle_wakeups_20s_after_200"))
    for part in TIMED:
        if part.__name__ in wanted:
            add(part())
    for j in waiting:
        add(j.result())
text = json.dumps(out, indent=1)
open(sys.argv[1], "w").write(text)
print(text)
