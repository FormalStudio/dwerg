# Foundation spike

Code to answer questions with, not to build on. The results are in [ARCHITECTURE.md](../../docs/ARCHITECTURE.md#measurements).

```
spikes/foundation/run.sh                                            # everything
spikes/foundation/run.sh artifacts/foundation.json two_outputs      # one part; the names are in measure.py
BUILD_ONLY=1 spikes/foundation/run.sh
```

It needs the `dwerg-dev` image and a NativeDesktop checkout beside this one. The build takes at most four cores at the lowest priority. The
measurement has no limit, and the load of the host is written beside its results.

| | |
| --- | --- |
| `comp` | `spike-comp`: a headless compositor with the role protocol, one output. `spike-outputs`: two outputs, one thread against several |
| `shell` | A GPUI client with a panel, a dash, a popup and a spectrum |
| `windows` | shm clients: plain windows, and one that redraws a full screen for every frame |
| `measure.py` | Runs the parts and writes the numbers |

## What the two outputs assume

* **Both are on one GPU.** The spike has one EGL display, contexts that share their textures, and one queue for the GPU. A laptop with two GPUs is not covered: there each GPU has its
  own queue, textures are not shared, and one of the two may have to copy the other's picture.
* **The GPU is a number,** 0.75, 1.5 or 2.5 ms a frame, 20% up or down. The work of the real driver on the processor is missing.
* Mesa's driver thread is off, because its no-op driver crashes with it, so that work counts on the output's thread.
* The replay takes the processor times of all runs of a load as one pool, since each arrangement draws with the same code.
