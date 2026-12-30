# A limit from outside a game

**Decision for 3M** Leave the limit out. A compositor that sends callbacks late can pace a cooperating client. It cannot enforce a ceiling on the pictures that other clients submit. No buffers were withheld and the timestamps in presentation feedback stayed truthful.

## Measurement

On 2026-12-30 both architectures in [run 52658711308](https://github.com/FormalStudio/dwerg/actions/runs/52658711308) reported the same numbers. From the repository root, against the tree before the panel was integrated, the command was

```sh
dev/ci-run game-1 --patch spikes/frame-limit/callback.patch 'dev/box bash -ec "export CARGO_BUILD_JOBS=4; cargo build --locked -p dwerg-test --bin dwerg-desk && cargo test --locked -p dwerg-test --test desk -- limit_spike:: --nocapture"'
```

Use a fresh run name for a repeat. The patch is only for the build copy. It delays callbacks by one 10 ms refresh after presenting at 100 Hz, aiming for 50 fps. Each client draws for 500 ms and the display drains for 50 ms. The two reference clients change colour every 20 ms. The waiting Wayland client draws when its frame callback arrives. The other Wayland client and the X11 client draw every 5 ms, the latter by clearing a window through a real Xwayland. The virtual clock advances in steps of 1 ms. The first key transition is at 1 ms and the rest every 47 ms.

| Client | Pictures | Interval median / worst (ms) | Input to next picture median / worst (ms) |
| --- | ---: | ---: | ---: |
| Wayland, own limit | 25 | 20 / 20 | 9 / 20 |
| Wayland, waits | 25 | 20 / 20 | 9 / 20 |
| Wayland, free | 50 | 10 / 10 | 6 / 10 |
| X11, own limit | 25 | 20 / 20 | 12 / 20 |
| X11, free | 27 | 20 / 20 | 12 / 20 |

The native waiting case added 0 ms at the median and maximum. The native free case reached double the target. Xwayland paced much of the stream but delivered extra pictures. The delay is measured to the next flip containing a client commit, even if the application has yet to react to the input.

## Still for a real GPU

The X11 client used window damage. An X11 Vulkan game using Present with a queue can behave differently. Repeat with a native game and Cyberpunk 2077 under Proton, VSync on and off, comparing each game's own cap to a callback cap on the same display. Test input to visible response as well as flip intervals and queue depth. The acceptance threshold for waiting games is at most 2 ms more input delay, and in any case no more than one extra frame. This headless run supplies no GPU, VRR, hardware scanout or real-game latency evidence. The test patch delays callbacks globally for the isolated single-client desk only.

## Panel cost on g815

Run only after the owner has made g815 available for lab work. This pass uses the lab's own account on VT 8 and needs its existing No Claims Linux and Windows installations and Proton prefix. The lab checks that the owner is away. Run from the repository root on the skaibox with 3M integrated.

```bash
set -euo pipefail
meshtop hosts status
name="game3m-$(date -u +%Y%m%d%H%M%S)"
cat artifacts/mission/builds.md
dev/ci-run "$name" 'dev/box bash -ec "export CARGO_BUILD_JOBS=4; cargo build --release --locked -p dwerg -p dwerg-shell --bins; cargo build --release --locked --manifest-path dev/lab/guest/Cargo.toml --target-dir target/game-lab; mkdir -p artifacts/game-runs/hardware; cp target/release/dwerg target/release/dwerg-shell target/game-lab/release/labd artifacts/game-runs/hardware/"'
bin=$(find artifacts/ci-runs/"$name"-*/artifacts-x86_64 -type f -path '*/hardware/dwerg' -printf '%h\n' -quit)
test -f "$bin/labd"
ssh g815 "g815-test begin $name"
trap 'ssh g815 "g815-test end $name"' EXIT
ssh g815 "g815-test status $name"
python3 spikes/frame-limit/hardware.py "$bin" | tee "artifacts/game-runs/$name.txt"
ssh g815 "g815-test status $name"
```

The same seeded tour runs natively and under Proton. Three rotations change the order of baseline, open then closed, and open throughout measurement. Each result uses the 50 seconds from second 25 to second 75. A missing panel transition, early game exit or missing flip trace invalidates a run. Keep the six rows from `feel.py compare` and the underlying traces in `artifacts/game-runs`. For each game compare the median, p99 and worst flip gaps against the spread of the three baseline runs. The closed result must stay within run-to-run variation. Record the open deltas in the game's design page. The 10 Hz, 8 MiB and 50 ms budgets are for panel updates, buffers and opening respectively. This pass measures panel cost, separate from the VSync and frame-cap experiment above.
