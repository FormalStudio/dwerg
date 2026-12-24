# The comparison lab

One command boots a virtual machine with GNOME Shell and Dwerg installed as two sessions, drives each with the
same scripted input, and writes a page with pictures and numbers side by side. Dwerg does not run yet, so both
slots hold GNOME, and the difference between them is the lab's own noise.

```
dev/lab/lab image            # once: QEMU, the guest tool and the VM image, from nothing
dev/lab/lab run              # all scenarios, one fresh VM per slot
dev/lab/lab run overview snap --times 2 --rounds 5
dev/lab/lab stop             # end anything left on the VM host
```

`dev/lab/lab.just` has the same as recipes: `mod lab 'dev/lab/lab.just'` in the root justfile gives `just lab run`.
Results go to `artifacts/lab/<time>/`: `report.html` (everything inside one file), `report.json`, `results.json` with
every sample, and the original pictures.

## Where it runs

| Part | Where |
| --- | --- |
| `lab`, `report` | the skaibox, in this checkout. Needs `ssh studio`, Docker with the `dwerg-dev` image, Python with Pillow and numpy |
| QEMU and the image | the studio, in `~/build-ext/dwerg-lab` on the external disk. `LAB_HOST` and `LAB_DIR` change that |
| `labd` | the guest. Pushed into it at the start of every run, so a change to it needs no new image |

The guest is Arch Linux ARM on Apple's hypervisor: the target machine's architecture and distribution. QEMU is
built from its release because Homebrew's bottle only runs from `/opt/homebrew`, which belongs to someone else on
that Mac. It has no window, no network of its own beyond an ssh port on the studio's loopback, and takes one ssh key,
in `~/.local/state/dwerg-lab` on the skaibox. It runs under `taskpolicy -c utility`, below everyone else's work.

The guest has 6 processors, 4 GB of memory, no swap, and the owner's docked screens: 2560x1440 at scale 1 as the
primary, 3024x1964 at scale 2 below it, both at 60 Hz. The clock starts at 10:00 on 2026-12-24 in every run.

A run starts from a snapshot of the login screen, in a private copy of the image that is deleted afterwards. When
the `lab` command ends, for whatever reason, its ssh connection closes, and the wrapper on the studio kills QEMU.
QEMU also exits by itself when the wrapper dies.

## Drop in a Dwerg build

Put the build in `artifacts/lab-payload/`, either as

* `*.pkg.tar.*`: aarch64 Arch packages, installed with `pacman -U`, or
* `root/`: a tree that is copied over `/`.

It has to bring `/usr/local/share/wayland-sessions/dwerg.desktop`, which replaces the stand-in that starts GNOME. Then
edit `dev/lab/slots/dwerg.toml`: `title`, and `shell` with the names of Dwerg's own processes. Nothing else changes, and
the image stays as it is. The guest has no network, so a library that is not in `dev/lab/vm/packages` goes there first,
followed by a new image.

What the lab expects of a session, all of which `docs/research/session-services.md` already asks for:

* it opens input devices through logind and draws through KMS,
* `WAYLAND_DISPLAY` is in the systemd user manager's environment,
* the lock screen sets logind's `LockedHint`,
* GNOME's default shortcuts do what they do in GNOME.

## Add a scenario

A file in `dev/lab/scenarios/`. It names no desktop, and runs unchanged in both.

```toml
title = "Quick settings"
about = "Super+S opens the menu in the top corner, Escape closes it."
order = 25                  # place in the run
windows = ["1"]             # test windows opened first, closed after

[[step]]
do = "key"
keys = "Super+s"
measure = "open"            # take the numbers of this step under this name
film = "open"               # keep every frame, in the first round
shot = "open"               # picture of both screens, in the first round
```

| `do` | Takes |
| --- | --- |
| `key` | `keys`: a chord, pressed and let go |
| `hold`, `release` | `keys`: one key |
| `type` | `text`, and `gap` between the keys in ms |
| `point`, `click` | `x`, `y` as fractions of the whole desktop |
| `swipe` | `fingers`, `dx`, `dy` in mm on the touchpad, `ms` |
| `open`, `close` | `window`: a name; `close` also takes `"all"` |
| `notify` | `title`, `body` |
| `wait` | nothing, only the conditions below |
| `repeat` | `times`, and steps as `[[step.step]]` |
| `memory` | `label` |
| `idle` | `label`, `seconds` |

There is no sleep. Every step ends when the picture has not changed for `quiet` ms (400 unless given), and fails after
`timeout` ms (10,000). `expect = false` allows a step that changes nothing. `app = { event = "focus", window = "3" }` waits
for the test window to report `mapped`, `focus`, `blur`, `size`, `key` or `unmapped`, and `locked = true` for logind. A step that
fails ends its scenario, with a picture, and the run goes on to the next.

## Refresh the image

`lab image` again. It installs today's packages, which is how the guest follows the target machine; Arch Linux ARM keeps
no old versions, so an image cannot be rebuilt as it was. The versions are in every report. `lab image --keep-disk` only
repeats the first logins and the snapshot. To start from truly nothing, delete `~/build-ext/dwerg-lab` on the studio first.
The root filesystem's signature is checked against Arch Linux ARM's key (`dev/lab/vm/alarm.asc`); QEMU and libslirp are
pinned by hash in `dev/lab/vm/qemu.sh`.

## What the numbers mean

| Number | How it is taken |
| --- | --- |
| First changed frame | From just before the input event is written to `/dev/uinput` until the kernel reports the first flip whose picture differs. For a chord that is its last key going down; for a lone modifier it is the key coming up, because a desktop cannot know before that; for a swipe, the first movement |
| Settled | The same start, until the last frame that changed before the picture stood still. It includes the length of the animation, so shorter is not always better |
| Refreshes missed | Between those two frames, refreshes of a moving screen that brought no new frame, as a share of all |
| Longest gap | The longest time between two frames in there |
| Memory | `Pss + SwapPss` of every process in the test user's systemd slice, the same sum as `docs/research/session-services.md`. The test windows and `labd` run outside the slice |
| Wakeups, processor time | `/proc/<pid>/task/*/schedstat` over 20 s: times any thread was put on a processor, and for how long |

**Input.** Events go in through uinput, so they pass the kernel, libinput and the desktop exactly like a keyboard's. The
kernel stamps an evdev event (what `evtest` prints) within microseconds of the write. What is missing is the hardware in
front of it: the key switch, the keyboard's scan and USB, a few milliseconds that are the same for both desktops.

**Output.** The `drm_vblank_event_delivered` tracepoint gives the time of each completed flip, for any compositor and without
its cooperation. Wayland's presentation feedback gives the same time, but only to a client about its own surface, so it
cannot see a shell's panels. After each flip `labd` reads one row in eight of the buffer that is on screen and compares it
with the one before: a frame that changed under 60 pixels in a million is a blinking caret or the clock and starts or ends
nothing. A moving pointer is not counted if the desktop uses the cursor plane.

**What software rendering and QEMU do to it.** The guest has no graphics chip. Mesa draws on the processors, and the display
is a virtio-gpu whose refresh is a 60 Hz timer in the guest's kernel. So:

* The numbers can prove a **ratio**: with the same input, screens, processors and Mesa, one desktop needs fewer refreshes or less memory
  than the other. They can prove a **regression** between two builds of Dwerg in the same way.
* They cannot prove an **absolute time**. Blur, shadows and large areas cost far more here than on the M4's GPU, so a desktop that
  fills many pixels looks worse than it is, and one that is slow on the processor looks relatively better than it is.
* They say nothing about 120 or 144 Hz, variable refresh, direct scanout, overlay planes, tearing or power. Those need the MacBook.
* Memory is honest for processes, but textures that would live with a GPU driver are ordinary memory of the shell here, and Mesa's software
  renderer brings its own compiler and thread stacks. Both desktops carry both, and the owner's machine has neither in this form.
* The studio is shared. Another job there takes processor time from the guest, and the report holds the load at the start of each session.

GNOME turns its animations off when it has no graphics chip, so the image starts it with `--force-animations`.
