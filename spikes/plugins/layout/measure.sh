#!/usr/bin/env bash
# Pass two different, allowed logical CPUs. Only our own synthetic workers use them.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$(git rev-parse --show-toplevel)/target/layout-plugin-runs"
out=$CARGO_TARGET_DIR
mkdir -p "$out"
read -r available _ < <(df -BG --output=avail "$out" | tail -1)
(( ${available%G} > 21 )) || exit 1
cargo build -j 2 --locked --release
bin="$out/release/layout-spike"
"$bin" verify
taskset -c "${1:-14}" "$bin" rest >"$out/rest.jsonl" &
base=$!
taskset -c "${2:-15}" timeout 120s sh -c 'while :; do :; done' &
load=$!
trap 'kill "$load" 2>/dev/null || true' EXIT
taskset -c "${2:-15}" "$bin" loaded >"$out/loaded.jsonl"
kill "$load" 2>/dev/null || true
wait "$load" || true
trap - EXIT
wait "$base"
python3 report.py "$out"
