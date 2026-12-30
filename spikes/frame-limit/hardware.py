"""Measure the same No Claims tour on Wayland and Proton in the g815 lab."""
import argparse
import json
from pathlib import Path
import runpy
import shutil
import subprocess
import time
import uuid

repo = Path(__file__).resolve().parents[2]
lab = runpy.run_path(str(repo / "dev/lab/lab"))
feel = repo / "dev/lab/feel/feel.py"


def one(host, run, output, game, mode):
    path = f"/home/fstest1/dwerg-two-gpus/runs/{run}"
    slot = {"real": ["bash", "{root}/session.sh", "{root}", game, run]}
    read = lambda cmd: host.read(f"sudo -n -u fstest1 {cmd}")
    with lab["Real"](host, "panel", slot, run) as guest:
        host.run(f"sudo -n -u fstest1 timeout 50 bash -c 'until test -s {path}/start; do sleep .25; done'")
        start = float(read(f"cat {path}/start"))
        remote = f"~/build/dwerg-feel-runs/{run}"
        recorder = subprocess.Popen(host.shell(f"exec python3 {remote}/feel.py record {remote}"),
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            if recorder.stdout.readline().strip() != "recording":
                raise RuntimeError("flip recorder did not start")
            def until(t):
                left = start + t - float(host.read("date +%s.%N"))
                if left < 0:
                    raise RuntimeError(f"missed the {t} second mark")
                time.sleep(left)
            until(18)
            if mode != "base":
                guest("key", keys="Super+g")
            until(21)
            if mode == "closed":
                guest("key", keys="Super+g")
            until(76)
            read(f"test ! -e {path}/done")
            log = read(f"cat {path}/desktop.log")
            (output / "desktop.log").write_text(log)
            if (log.count("game panel opened"), log.count("game panel closed")) != (int(mode != "base"), int(mode == "closed")):
                raise RuntimeError(f"unexpected panel state in {output}")
        finally:
            recorder.stdin.close()
            if recorder.wait(15):
                raise RuntimeError("flip recording failed")
    subprocess.run(["rsync", "-a", f"g815:build/dwerg-feel-runs/{run}/", str(output)], check=True)
    (output / "window.json").write_text(json.dumps({"from": start + 25, "to": start + 75}))
    result = runpy.run_path(str(feel))["report"](output, draw=False)
    if "screen" not in result:
        raise RuntimeError(f"no flips in {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path, help="directory with dwerg, dwerg-shell and labd")
    args = parser.parse_args()
    tag = "game3m-" + uuid.uuid4().hex[:10]
    folder = repo / "artifacts/game-runs" / tag
    folder.mkdir()
    host = lab["Host"]("g815")
    host.labd = args.binaries / "labd"
    host.freeze(folder / "tools", {})
    host.payloads["panel"] = folder / "payload"
    root = folder / "payload/root"
    root.mkdir(parents=True)
    for name in ("dwerg", "dwerg-shell"):
        shutil.copy2(args.binaries / name, root / name)
        (root / name).chmod(0o755)
    host.labd.chmod(0o755)
    shutil.copy2(Path(__file__).with_name("session.sh"), root)
    runs = []
    for game in ("native", "proton"):
        modes = ["base", "closed", "open"]
        for n in range(3):
            for mode in modes[n:] + modes[:n]:
                output = folder / f"{game}-{mode}-{n+1}"
                output.mkdir()
                run = f"{tag}-{output.name}"
                print(output, flush=True)
                dest = f"build/dwerg-feel-runs/{run}"
                host.run(f"mkdir -p ~/build/dwerg-feel-runs && mkdir ~/{dest}")
                subprocess.run(["rsync", "-a", str(feel), f"g815:{dest}/"], check=True)
                one(host, run, output, game, mode)
                runs.append(output)
    subprocess.run(["python3", str(feel), "compare", *runs], check=True)


if __name__ == "__main__":
    main()
