# How early a layout plugin should answer

[The question](../design/tiling.md#what-the-spike-has-to-settle) is whether a window has to move twice while the compositor waits for a new arrangement. In this experiment **a prediction for the next window was enough for openings**. Only adding a prediction for each possible close also avoided a second movement on every close. At 64 windows those extra trees missed the next refresh in all 200 trials under load.

I would keep `next` and allow optional close predictions within a size and work budget. For a common closing order, a prediction for the focused window may be enough. That narrower variant still needs measuring. The compositor must keep going with the current tree when no prediction fits. A full table of close predictions should never be required.

## What ran

The [spike](../../spikes/plugins/layout) uses three Linux processes. A Rust driver sends JSON over pipes through a Rust broker to a QuickJS 0.15 worker. The [fixture](../../spikes/plugins/layout/src/plugin.js) bisects the ordered windows, alternating axes. The broker and driver each check the serial, the IDs, the shares and the depth of every returned tree. The driver uses Dwerg's own `Field::resolve`, `Dwindle` and `Spring::MOVE`. Only the fixture runs JavaScript. The processes have separate address spaces and no production sandbox. The harness trusts its own fixture, aborts on unexpected replies and is unsuitable for running third-party code.

The driver opened windows 1 through 20 and closed the oldest first on a 3840 × 2160 workspace. For each change it used the previous prediction or Dwindle immediately. The worker waited 0, 20 or 200 ms before computing the reply. Each event had a fresh prediction from the preceding answer, and motion started from settled geometry. This measures the best case for predictions. It leaves out overlapping requests, coalescing and changes in window limits. The request carries ordered IDs and the previous tree, without application metadata.

**The delay experiment deliberately accepted the 200 ms reply** to expose the cost of a late correction. Under the proposed 100 ms rule that reply is stale, and the next request must use the newest state. The trace is a comparison of message designs, not the production timeout policy.

The measurements below are from an x86-64 Core Ultra 9 285H, Rust 1.99.1, release profile, on the shared skaibox. All three processes of each run shared one logical CPU. The baseline had no added load on CPU 14. CPU 15 had a continuously runnable competitor, and the broker held replies during the first 4 ms of each 16.67 ms period to model a busy shell. Both CPUs report a 2.5 GHz maximum. I repeated the baseline on CPU 14 after finding that CPU 13 had a different ceiling. Other activity and clock frequency were uncontrolled.

## What the windows would show

The configure log records the initial size of a new window and each subsequent distinct target size. A movement counts for a window when a rounded coordinate or dimension changes by at least one pixel. A change of target with visible movement both before and after the reply counts as two legs, even if the spring blends them smoothly. A frame counts once per refresh with any changed rectangle. Appearing and disappearing alone do not count. The driver samples these values on a simulated 60 Hz clock using measured reply times. There were no real app configures, rendered frames, Wayland clients or observers.

The two frame counts in each row are baseline and busy. The other columns agreed across both runs. The two correction columns count events with at least one window moving twice, out of 20 each.

| Prediction | Delay (ms) | Sizes | Movement legs | Opens corrected | Closes corrected | Changed frames |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| None | 0 | 454 | 398 | 0 | 0 | 800 / 808 |
| None | 20 | 454 | 434 | 18 | 18 | 839 / 848 |
| None | 200 | 454 | 434 | 18 | 18 | 1225 / 1230 |
| Next | 0 | 418 | 380 | 0 | 0 | 811 / 812 |
| Next | 20 | 418 | 398 | 0 | 18 | 827 / 830 |
| Next | 200 | 418 | 398 | 0 | 18 | 1008 / 1020 |
| Next and every close | 0 | 400 | 380 | 0 | 0 | 809 / 808 |
| Next and every close | 20 | 400 | 380 | 0 | 0 | 802 / 809 |
| Next and every close | 200 | 400 | 380 | 0 | 0 | 801 / 807 |

The per-app size counts stayed the same across delays. The raw traces contain each width and height in order, keyed by window ID.

| Prediction | Window 1 | Window 2 | Each of 3 through 19 | Window 20 |
| --- | ---: | ---: | ---: | ---: |
| None | 20 | 22 | 23 | 21 |
| Next | 20 | 21 | 21 | 20 |
| Next and every close | 20 | 20 | 20 | 20 |

## Round trips and processor cost

Each row has 200 warmed round trips per condition with no artificial plugin delay. The driver varied the send phase, measured wall time from serialization through resolution and compared it with time remaining to the next tick on its own 60 Hz clock. A missed tick means a correction could arrive after the next frame. The compositor need not drop that frame. At 64 windows there is no prediction for a 65th, so the first two methods send the same size reply. Their timing variation illustrates the limits of a single run.

| Windows | Prediction | Reply bytes¹ | Median µs, baseline / busy | p99 µs, baseline / busy | Misses, baseline / busy |
| ---: | --- | ---: | ---: | ---: | ---: |
| 20 | None | 305 | 130 / 122 | 228 / 6445 | 6 / 4 |
| 20 | Next | 618 | 181 / 177 | 271 / 6745 | 0 / 6 |
| 20 | Next and every close | 5966 | 1261 / 2692 | 3204 / 10609 | 17 / 38 |
| 64 | None | 729 | 456 / 303 | 496 / 6745 | 7 / 5 |
| 64 | Next | 729 | 293 / 291 | 523 / 7252 | 5 / 6 |
| 64 | Next and every close | 48801 | 11635 / 22589 | 21108 / 36730 | 155 / 200 |

¹ JSON payload for serial 1. The two timing fields and line terminator are excluded.

The slowest of these 2400 replies arrived in 38.34 ms. All deliberate 20 and 200 ms replies missed the next tick. **Keep the 100 ms deadline and three consecutive misses for now.** That leaves room for the contention measured here and still gives a bounded recovery. These samples cannot establish the best deadline on other machines.

Median process CPU time per 64-window answer, in µs, baseline / busy. The worker includes request parsing, JavaScript and JSON output generation. The broker includes parsing, forwarding and validation before the artificial draw slot. The driver includes IPC, validation and resolving the current tree. Process clocks exclude time asleep and waiting to be scheduled.

| Prediction | QuickJS worker | Broker | Driver |
| --- | ---: | ---: | ---: |
| None | 352 / 197 | 33 / 38 | 48 / 43 |
| Next | 191 / 192 | 33 / 35 | 47 / 42 |
| Next and every close | 9362 / 9277 | 1049 / 1079 | 1076 / 1037 |

A tree with a duplicate ID at leaf 64 took 3.3 to 3.7 µs per rejection across six batches of 1000 checks. This times the tree walk on parsed values, excluding parsing. The validator requires every ID exactly once for this fixture. A production validator must also allow deliberate floating windows and bound input before parsing.

## Losing the worker

The worker wrote half an answer, flushed and paused. The driver killed that process during the partial reply, during a 138 × 89 px drag and during a swipe of 150 units over a 400-unit step. In a fourth trial the driver queued retries after 100 and 200 ms and killed the stalled worker after the third interval. The broker discarded the incomplete line. The final trial took 302.21 ms from the partial-reply checkpoint through the fallback checks.

In all four trials the maximum change at handoff was **0 px** across 20 rectangles. Dwindle adopted the last complete tree via an unchanged limits event, then accepted the next close and placed the other 19 windows. The signal, pipe EOF and partial record were real. The driver preserved the hand and tracker offsets at the same simulated instant on both sides. This checks adoption of the tree and gesture continuity in the model. It does not exercise production input dispatch, the shell's crash recovery or a live deadline scheduler.

## Reproduce

From the repository root with Rust, a C compiler, Python 3 and Linux `taskset` available, choose two allowed CPUs of the same kind.

```sh
export CARGO_TARGET_DIR="$PWD/target/layout-plugin-runs"
cd spikes/plugins/layout
cargo test --locked --release -j2
cargo clippy --locked --release --all-targets -- -D warnings
./measure.sh 14 15
```

The script leaves `rest.jsonl` and `loaded.jsonl` in the target directory. Run `python3 report.py "$CARGO_TARGET_DIR"` to check the counts and summarize them again. Methods 0, 1 and 2 mean no prediction, next, and next with every close respectively. Times in the JSON are nanoseconds except for `delay`, which is in milliseconds. The `verify` subcommand of the release binary runs only the four handoffs.
