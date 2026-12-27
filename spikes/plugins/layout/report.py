"""Summarize timings in microseconds and aggregate the per-window configure log."""
import json
from pathlib import Path
from statistics import median
import sys


def us(ns):
    return round(ns / 1000, 1)


def report(path):
    print(path.stem)
    all_rows = [json.loads(line) for line in path.read_text().splitlines()]
    samples = [row for row in all_rows if row["kind"] == "sample"]
    assert len(samples) == 1200
    print("method n p50 p99 max missed >100ms plugin broker core bytes")
    for method in range(3):
        for n in (20, 64):
            data = [r for r in samples if r["method"] == method and r["n"] == n]
            times = sorted(r["rtt"] for r in data)
            assert len(times) == 200
            print(method, n, us(median(times)), us(times[197]), us(max(times)),
                  sum(r["miss"] for r in data), sum(t >= 100_000_000 for t in times),
                  *(us(median(r[key] for r in data)) for key in ("plugin", "broker", "core")),
                  data[0]["bytes"])
    print("duplicate at leaf 64", [us(r["ns"]) for r in all_rows if r["kind"] == "hostile"])
    print("method delay sizes max/app moves twice_open twice_close frames missed median")
    for method in range(3):
        for delay in (0, 20, 200):
            rows = [r for r in all_rows if r.get("method") == method and r.get("delay") == delay]
            obs = [r for r in rows if r["kind"] == "model"]
            trace = [r for r in rows if r["kind"] == "trace"]
            assert len(obs) == len(trace) == 40
            by_app = [sum(len(r["sizes"].get(str(i), [])) for r in obs) for i in range(1, 21)]
            print(method, delay, sum(by_app), max(by_app),
                  sum(sum(pair) for r in obs for pair in r["moves"].values()),
                  sum(r["second"] for r in obs[:20]), sum(r["second"] for r in obs[20:]),
                  sum(r["frames"] for r in obs), sum(r["miss"] for r in trace),
                  us(median(r["rtt"] for r in trace)))
            assert sum(by_app) == (454, 418, 400)[method]
            if method >= 1:
                assert not any(r["second"] for r in obs[:20])
            if method == 2:
                assert not any(r["second"] for r in obs)
            if delay == 200:
                assert sum(r["second"] for r in obs) == (36, 18, 0)[method]


for name in ("rest", "loaded"):
    report(Path(sys.argv[1]) / (name + ".jsonl"))
