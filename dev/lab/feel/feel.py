#!/usr/bin/env python3
"""How a game feels: the time between the frames that reach the screen, and where it breaks.

  feel.py record <dir>               write flips and GPU readings to <dir> until stdin closes or a signal comes
  feel.py report <dir> [--json]      the numbers of one run, and <dir>/feel.svg
  feel.py compare <dir>...           runs named <arrangement>-<n>, a line per arrangement with the spread

Works beside any compositor and touches neither it nor the game: a flip is the kernel's
`drm_vblank_event_delivered`, read from a trace instance of its own. `record` needs sudo for that.

What else it finds in <dir> it uses:
  window.json   {"from": <epoch s>, "to": <epoch s>}, the part of the run that counts
  game.csv      the game's own frame times: one column of ms, or a CSV with a `frametime` or
                `Frame time (ms)` column
  events.txt    `<epoch s> <what happened>`, set beside the hitches
  presentmon.csv  a run on Windows, from `PresentMon --v1_metrics --date_time`: used for the flips and the game

FEEL_CRTC names the game's output when that is not the busiest one. FEEL_HZ is the rate of a screen that refreshes at a fixed
one and whose driver does not count its refreshes, as NVIDIA's does not.
"""
import bisect, csv, itertools, json, math, os, re, signal, statistics, subprocess, sys, threading, time
from pathlib import Path

TRACE = "/sys/kernel/tracing/instances/dwerg-feel"
HITCH = 25.0  # ms, and any frame over twice the running median
FLIP = re.compile(r"(\d+\.\d+): (drm_vblank_event_(?:delivered|queued)): file=(\w+), crtc=(\d+)(?:, seq=(\d+))?")
# time, energy of the package in uJ, its heat in 0.001 degrees, busy and all ticks, mean MHz of the six fastest cores,
# busy ticks of the fast cores alone
CPU = r"""h=$(grep -l coretemp /sys/class/hwmon/*/name | head -1)
fast=$(grep . /sys/devices/system/cpu/cpu*/cpufreq/cpuinfo_max_freq | sed 's/.*cpu\([0-9]*\)\/.*:/\1 /' | sort -k2 -rn | awk 'NR==1{m=$2} $2>m*0.95{printf " cpu%s ", $1}')
while read -r _; do
  echo "$(date +%s.%N),$(cat /sys/class/powercap/intel-rapl:0/energy_uj),$(cat "${h%name}temp1_input"),$(awk '/^cpu /{print $2+$3+$4+$7+$8 "," $2+$3+$4+$5+$6+$7+$8}' /proc/stat),$(cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq | sort -rn | head -6 | awk '{s+=$1} END {print int(s/6000)}'),$(awk -v f="$fast" 'index(f, " " $1 " ") {s+=$2+$3+$4+$7+$8} END {print s}' /proc/stat)"
done"""


def held_back():
    """Microseconds the driver has held the GPU's clock back since it was loaded, by reason."""
    names = ("sw_power_cap", "sw_thermal_slowdown", "hw_thermal_slowdown", "hw_power_brake_slowdown")
    q = ",".join("clocks_event_reasons_counters." + n for n in names)
    said = subprocess.run(["nvidia-smi", "--format=csv,noheader,nounits", "--query-gpu=" + q], capture_output=True, text=True).stdout
    return dict(zip(names, said.strip().split(", ")))


def record(out):
    out.mkdir(parents=True, exist_ok=True)
    setup = f"""rmdir {TRACE} 2>/dev/null; mkdir {TRACE} && cd {TRACE} && echo mono > trace_clock && echo 8192 > buffer_size_kb
echo 1 > events/drm/drm_vblank_event_delivered/enable; echo 1 > events/drm/drm_vblank_event_queued/enable
exec cat trace_pipe"""
    with open(out / "flips.txt", "wb") as flips, open(out / "gpu.csv", "wb") as gpu:
        trace = subprocess.Popen(["sudo", "-n", "sh", "-c", setup], stdout=flips, stdin=subprocess.DEVNULL)
        clock = {"wall_minus_mono": time.time() - time.clock_gettime(time.CLOCK_MONOTONIC)}
        (out / "clock.json").write_text(json.dumps(clock))
        before = held_back()
        smi = subprocess.Popen(["nvidia-smi", "--format=csv,noheader,nounits", "-lms", "1000", "--query-gpu=timestamp,"
                                "utilization.gpu,power.draw,clocks.gr,temperature.gpu,memory.used"],
                               stdout=gpu, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
        with open(out / "cpu.csv", "wb") as cpu:
            ask = subprocess.Popen(["sudo", "-n", "sh", "-c", CPU], stdout=cpu, stdin=subprocess.PIPE)
        over = threading.Event()
        for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(s, lambda *_: over.set())
        threading.Thread(target=lambda: (sys.stdin.read(), over.set()), daemon=True).start()
        print("recording", flush=True)
        while not over.wait(1):
            ask.stdin.write(b"\n")
            ask.stdin.flush()
        ask.stdin.close()
        (out / "held-back.json").write_text(json.dumps({"before": before, "after": held_back()}))
        smi.terminate()
        subprocess.run(["sudo", "-n", "sh", "-c", f"echo 0 > {TRACE}/events/enable; pkill -f '^cat trace_pipe$'"])
        trace.wait(5)
        subprocess.run(["sudo", "-n", "rmdir", TRACE])


def at(values, share):
    """The value under which `share` of a sorted list lies."""
    return values[min(len(values) - 1, int(len(values) * share))]


def running_median(gaps, width=61):
    window = sorted(gaps[:width])
    out = []
    for i in range(len(gaps)):
        if width // 2 < i < len(gaps) - width // 2:
            window.pop(bisect.bisect_left(window, gaps[i - width // 2 - 1]))
            bisect.insort(window, gaps[i + width // 2])
        out.append(window[len(window) // 2])
    return out


def refresh_of(flips, counts):
    """Milliseconds between two refreshes of a screen that has a fixed rate, by how many of them its flips were apart. None
    when its flips tear, for then no refresh makes a frame longer."""
    if hz := os.environ.get("FEEL_HZ"):
        steps = [(b - a) * float(hz) for a, b in zip(flips, flips[1:])]
        between = sum(step < .5 or abs(step - round(step)) > .2 for step in steps)
        return None if between > len(steps) / 10 else 1000 / float(hz)
    each = sorted((b - a) * 1000 / (n - m) for a, b, m, n in zip(flips, flips[1:], counts, counts[1:]) if n > m)
    if len(each) < len(flips) * .9 or at(each, .95) > 1.05 * at(each, .05):
        return None
    return at(each, .5)


def breaks(gaps, refresh=None):
    """Which gaps the game panel counts as hitches, by the rule in crates/dwerg-comp/src/game_panel/history.rs. Dwerg takes
    those out as well that its panel caused, which no flip tells."""
    def usual(i):
        start = max(0, min(i - 8, len(gaps) - 17))
        beside = sorted(gaps[start:i] + gaps[i + 1:start + 17], reverse=True)
        return beside[2] if len(beside) > 2 else math.inf

    def in_step(i):
        if not refresh or not usual(i) + .9 * refresh <= gaps[i] <= usual(i) + 1.1 * refresh:
            return False
        longer = usual(i) + .9 * refresh
        is_alike = lambda n: gaps[n] >= longer and abs(gaps[n] - gaps[i]) < refresh / 2
        alike = lambda numbers: list(itertools.islice(filter(is_alike, numbers), 3))
        beats = alike(range(i - 1, -1, -1))[::-1] + [i] + alike(range(i + 1, len(gaps)))
        for first in range(len(beats) - 3):
            apart = [b - a for a, b in zip(beats[first:first + 4], beats[first + 1:first + 4])]
            if max(apart) - min(apart) <= max(2, max(apart) // 5):
                return True
        return False

    return [i for i, g in enumerate(gaps) if g > max(1.5 * usual(i), usual(i) + 3) and not in_step(i)]


def shape(gaps, refresh=None):
    s = sorted(gaps)
    slow = lambda share: statistics.fmean(s[-max(1, int(len(s) * share)):])
    mid = running_median(gaps)
    hitches = [(i, g) for i, (g, m) in enumerate(zip(gaps, mid)) if g > HITCH or g > 2 * m]
    steps = sorted(abs(b - a) for a, b in zip(gaps, gaps[1:]))
    return {"frames": len(s), "fps": 1000 / statistics.fmean(s), "median": at(s, .5), "p95": at(s, .95), "p99": at(s, .99),
            "p999": at(s, .999), "worst": s[-1], "low1": 1000 / slow(.01), "low01": 1000 / slow(.001),
            "step": at(steps, .5), "step99": at(steps, .99), "hitches": len(hitches),
            "breaks": len(breaks(gaps, refresh)),
            "hitch_ms": sum(g - m for (_, g), m in ((h, mid[h[0]]) for h in hitches)), "over25": sum(g > HITCH for g in s)}, hitches


def presentmon(out):
    """What Windows saw of the game: when each present was made and when its frame reached the screen, in epoch
    seconds, zero for a frame that never did."""
    rows = [{k.lower(): v for k, v in r.items() if k} for r in csv.DictReader(open(out / "presentmon.csv", encoding="utf-8-sig"))]
    chains = {}
    for r in rows:
        chains.setdefault(r["swapchainaddress"], []).append(r)
    rows = max(chains.values(), key=len)
    made, shown = [], []
    for r in rows:
        day, _, clock = r["timeinseconds"].strip().partition(" ")
        whole, _, part = clock.partition(".")
        t = time.mktime(time.strptime(f"{day} {whole}", "%Y-%m-%d %H:%M:%S")) + float(f"0.{part or 0}")
        made.append(t)
        shown.append(0.0 if r["dropped"] == "1" else t + float(r["msuntildisplayed"]) / 1000)
    return made, shown, sorted({r["presentmode"] for r in rows})


def flips_of(out):
    """Flip times by output in epoch seconds, each with the count of refreshes. An output is a DRM file and one of its CRTCs."""
    if (out / "presentmon.csv").exists():
        return {("game", 0): sorted((t, 0) for t in presentmon(out)[1] if t)}, {}
    shift = json.loads((out / "clock.json").read_text())["wall_minus_mono"]
    outputs, asked = {}, {}
    for line in open(out / "flips.txt", errors="replace"):
        if m := FLIP.search(line):
            into = outputs if m[2].endswith("delivered") else asked
            into.setdefault((m[3], int(m[4])), []).append((float(m[1]) + shift, int(m[5] or 0)))
    # An event a compositor asked for without a flip arrives as delivered too, so such an output is marked.
    return outputs, {k: len(v) for k, v in asked.items()}


def game_of(out):
    path = out / "game.csv"
    if not path.exists() and (out / "presentmon.csv").exists():
        start, stop = window_of(out)
        made = [t for t in presentmon(out)[0] if start <= t <= stop]
        return [(b - a) * 1000 for a, b in zip(made, made[1:])]
    if not path.exists():
        return []
    rows = list(csv.reader(open(path, errors="replace")))
    for i, row in enumerate(rows):
        names = [c.strip().lower() for c in row]
        for name in ("frametime", "frame time (ms)", "msbetweenpresents", "frametime (ms)"):
            if name in names:
                return [float(r[names.index(name)]) for r in rows[i + 1:] if len(r) > names.index(name)]
    return [float(r[0]) for r in rows if r]


def pace(flips, game):
    """Sets the game's frames against the flips: the offset that explains most of them, then how much longer or
    shorter each frame stood on the screen than the game's own clock had moved for it."""
    clock = [0.0]
    for g in game:
        clock.append(clock[-1] + g / 1000)
    base = flips[0]

    def lateness(offset, step=1):
        late = []
        for c in clock[::step]:
            i = bisect.bisect_left(flips, base + offset + c)
            if i == len(flips):
                break
            late.append(flips[i] - base - offset - c)
        return late

    def cost(offset):
        late = sorted(lateness(offset, 7))
        return at(late, .9) - at(late, .1) if len(late) > len(clock) / 9 else math.inf

    slack = max(1.0, flips[-1] - base - clock[-1])
    coarse = min((x / 1000 for x in range(int(-slack * 1000) - 1000, int(slack * 1000) + 1000, 4)), key=cost)
    def set_against(offset):
        shown = []
        for c in clock:
            i = bisect.bisect_left(flips, base + offset + c)
            if i == len(flips):
                break
            if shown and shown[-1][0] == i:
                shown[-1] = (i, c)  # A newer frame took its place before the flip.
            else:
                shown.append((i, c))
        off = sorted(abs((flips[b[0]] - flips[a[0]]) - (b[1] - a[1])) * 1000 for a, b in zip(shown, shown[1:]))
        return off, len(clock) - len(shown)

    tries = [set_against(coarse + x / 2000) for x in range(-24, 25)]
    off, lost = min(tries, key=lambda t: sum(min(o, 8) for o in t[0]) + 8 * t[1])
    return {"offbeat": at(off, .5), "offbeat99": at(off, .99), "offbeat_over_4ms": sum(o > 4 for o in off),
            "never_shown": lost} if off else {}


def window_of(out):
    path = out / "window.json"
    w = json.loads(path.read_text()) if path.exists() else {}
    return w.get("from", 0), w.get("to", math.inf)


def report(out, draw=True):
    start, stop = window_of(out)
    outputs, asked = flips_of(out)
    cut = {k: [(t, n) for t, n in v if start <= t <= stop] for k, v in outputs.items()}
    cut = {k: v for k, v in cut.items() if len(v) > 20}
    result = {"run": out.name}
    if cut:
        # The game's output is the busiest one, unless the run says which.
        named = os.environ.get("FEEL_CRTC")
        key = next((k for k in cut if named and str(k[1]) == named), max(cut, key=lambda k: len(cut[k])))
        flips, counts = zip(*cut[key])
        gaps = [(b - a) * 1000 for a, b in zip(flips, flips[1:])]
        result["screen"], hitches = shape(gaps, refresh_of(flips, counts))
        result["screen"]["other_outputs"] = {f"{k[0][-4:]}/{k[1]}": len(v) for k, v in cut.items() if k != key}
        if asked.get(key):
            result["screen"]["events_without_a_flip"] = asked[key]
    game = game_of(out)
    if game:
        result["game"], _ = shape(game)
    if cut and game:
        result["pace"] = pace(flips, game)
    gpu = [r for r in csv.reader(open(out / "gpu.csv")) if len(r) == 6 and r[0][:2] == "20"] if (out / "gpu.csv").exists() else []
    rows = []
    for r in gpu:
        t = time.mktime(time.strptime(r[0].split(".")[0], "%Y/%m/%d %H:%M:%S"))
        if start <= t <= stop:
            rows.append([float(x) if x.strip()[:1].isdigit() else 0.0 for x in r[1:]])
    if rows:
        names = ("busy", "watts", "mhz", "celsius", "mib")
        result["gpu"] = {n: round(statistics.fmean(r[i] for r in rows), 1) for i, n in enumerate(names)}
    if (out / "held-back.json").exists():
        h = json.loads((out / "held-back.json").read_text())
        result["held_back"] = {n: round((int(h["after"][n]) - int(h["before"][n])) / 1e6, 1) for n in h["before"]}
    if (out / "cpu.csv").exists():
        rows = [[float(x) for x in r] for r in csv.reader(open(out / "cpu.csv")) if len(r) in (6, 7) and all(r)]
        rows = [r for r in rows if start <= r[0] <= stop]
        if len(rows) > 1:
            a, b = rows[0], rows[-1]
            result["cpu"] = {"cores_busy": round((b[3] - a[3]) / (b[4] - a[4]) * os.cpu_count(), 1),
                             "fast_cores_busy": round((b[6] - a[6]) / (b[4] - a[4]) * os.cpu_count(), 1) if len(a) == 7 else None,
                             "watts": round((b[1] - a[1]) % 262143328850 / 1e6 / (b[0] - a[0]), 1), "celsius": round(statistics.fmean(r[2] for r in rows) / 1000, 1),
                             "mhz": round(statistics.fmean(r[5] for r in rows))}
    if cut:
        events = []
        if (out / "events.txt").exists():
            for line in open(out / "events.txt", errors="replace"):
                t, _, what = line.strip().partition(" ")
                if t.replace(".", "").isdigit():
                    events.append((float(t), what))
        worst = sorted(hitches, key=lambda h: -h[1])[:8]
        result["worst"] = [{"at": round(flips[i] - (start or flips[0]), 2), "ms": round(g, 1),
                            "beside": [w for t, w in events if -0.1 < flips[i + 1] - t < 0.3]} for i, g in sorted(worst)]
        if draw:
            (out / "feel.svg").write_text(graph(out.name, flips, gaps, game, start or flips[0], events))
    return result


def graph(name, flips, gaps, game, zero, events):
    """Every frame as a point by its time on the screen, the game's own frame times under it on the same scale."""
    w, h, top = 1200, 260, 50.0
    end = max(flips[-1] - zero, 1)
    x = lambda t: 50 + t / end * (w - 60)
    y = lambda ms, base: base - min(ms, top) / top * (h - 40)
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {2 * h + 20}" font-family="sans-serif" font-size="12">'
             '<style>.a{fill:#1f6feb}.b{fill:#6e7781}text{fill:#57606a}line{stroke:#d0d7de}@media(prefers-color-scheme:dark)'
             '{text{fill:#9198a1}line{stroke:#3d444d}}</style>'
             f'<text x="50" y="14">{name}: ms between frames on the screen (above), as the game made them (below); over 50 is drawn at 50</text>']
    rows = [("a", h, [(b - zero, g) for b, g in zip(flips[1:], gaps)])]
    if game:
        t, own = 0.0, []
        for g in game:
            t += g / 1000
            own.append((t, g))
        rows.append(("b", 2 * h + 10, own))
    for cls, base, points in rows:
        for ms in (0, 8.33, 16.67, 25, 50):
            parts.append(f'<line x1="50" x2="{w - 10}" y1="{y(ms, base):.1f}" y2="{y(ms, base):.1f}"/>'
                         f'<text x="8" y="{y(ms, base) + 4:.1f}">{ms:g}</text>')
        parts += [f'<circle class="{cls}" cx="{x(t):.1f}" cy="{y(g, base):.1f}" r="{2.2 if g > HITCH else 0.9}"/>'
                  for t, g in points if t <= end]
    parts += [f'<line x1="{x(t - zero):.1f}" x2="{x(t - zero):.1f}" y1="20" y2="{h}" stroke-dasharray="3"><title>{re.sub("[<>&]", " ", e)}</title></line>'
              for t, e in events if 0 <= t - zero <= end]
    return "".join(parts) + "</svg>\n"


def line(r):
    out = [f"== {r['run']}"]
    for part, label in (("screen", "on the screen"), ("game", "from the game")):
        if s := r.get(part):
            out.append(f"  {label}: {s['frames']} frames, {s['fps']:.1f} fps; median {s['median']:.2f}, 95% {s['p95']:.2f}, 99% {s['p99']:.2f}, "
                       f"99.9% {s['p999']:.2f}, worst {s['worst']:.1f} ms; lows 1% {s['low1']:.1f}, 0.1% {s['low01']:.1f} fps; "
                       f"neighbours differ {s['step']:.2f}, 99% {s['step99']:.2f} ms; {s['hitches']} hitches ({s['hitch_ms']:.0f} ms lost), {s['over25']} over 25 ms, "
                       f"{s['breaks']} by the game panel's rule")
    if p := r.get("pace"):
        out.append(f"  off the game's beat: median {p['offbeat']:.2f}, 99% {p['offbeat99']:.2f} ms, {p['offbeat_over_4ms']} frames by over 4 ms; {p['never_shown']} never shown")
    if g := r.get("gpu"):
        out.append(f"  gpu: {g['busy']} %, {g['watts']} W, {g['mhz']} MHz, {g['celsius']} C, {g['mib']} MiB")
    if h := r.get("held_back"):
        out.append("  the driver held the GPU's clock back for " + ", ".join(f"{v} s ({n})" for n, v in h.items()))
    if c := r.get("cpu"):
        out.append(f"  cpu: {c['cores_busy']} cores busy ({c['fast_cores_busy']} of them fast ones), {c['watts']} W, fastest cores {c['mhz']} MHz, {c['celsius']} C")
    if o := r.get("screen", {}).get("other_outputs"):
        out.append(f"  flips on other outputs: {o}")
    out += [f"    {w['at']:7.2f} s  {w['ms']:6.1f} ms  {'; '.join(w['beside'])}" for w in r.get("worst", [])]
    return "\n".join(out)


def compare(dirs):
    groups = {}
    for d in dirs:
        groups.setdefault(d.name.rsplit("-", 1)[0], []).append(report(d))
    print(f"{'arrangement':28} runs  {'fps':>15} {'median ms':>13} {'99% ms':>15} {'99.9% ms':>15} {'worst ms':>15} {'step99':>13} {'hitches':>11} {'offbeat99':>13}")
    for name, runs in groups.items():
        def span(part, key, digits=1):
            v = sorted(r[part][key] for r in runs if part in r and key in r[part])
            return f"{at(v, .5):.{digits}f} ({v[0]:.{digits}f}-{v[-1]:.{digits}f})" if v else "-"
        print(f"{name:28} {len(runs):4}  {span('screen', 'fps'):>15} {span('screen', 'median', 2):>13} {span('screen', 'p99'):>15} "
              f"{span('screen', 'p999'):>15} {span('screen', 'worst'):>15} {span('screen', 'step99'):>13} {span('screen', 'hitches', 0):>11} {span('pace', 'offbeat99'):>13}")


if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in ("record", "report", "compare"):
        sys.exit(__doc__)
    what, dirs = sys.argv[1], [Path(a) for a in sys.argv[2:] if a != "--json"]
    if what == "record":
        record(dirs[0])
    elif what == "compare":
        compare(dirs)
    else:
        for d in dirs:
            r = report(d)
            print(json.dumps(r) if "--json" in sys.argv else line(r))
