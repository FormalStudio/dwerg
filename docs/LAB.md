# The comparison lab

One command boots a virtual machine with GNOME Shell and Dwerg installed as two sessions, drives each with the
same scripted input, and writes a page with pictures and numbers side by side. Dwerg does not run yet, so both
slots hold GNOME, and the difference between them is the lab's own noise.

```
dev/lab/lab image            # once: QEMU, the guest tool and the VM image, from nothing
dev/lab/lab run              # all scenarios, one fresh VM per slot
dev/lab/lab run overview snap --times 2 --rounds 5
dev/lab/lab run --times 4    # enough fresh VMs to compare memory and idle work too
dev/lab/lab --host studio run
dev/lab/lab run --gl         # g815 only: the guest draws with the host's GPU
dev/lab/lab run two-gpus     # one screen on each of two graphics cards
dev/lab/lab stop             # end anything left on the VM host
```

`dev/lab/lab.just` has the same as recipes: `mod lab 'dev/lab/lab.just'` in the root justfile gives `just lab run`.
Results go to `artifacts/lab/<time>/`: `report.html` (everything inside one file), `report.json`, `results.json` with
every sample, and the original pictures.

## Where it runs

`lab` and `report` run on the skaibox in this checkout, and need Docker with the `dwerg-dev` image and Python with
Pillow and numpy. The VM runs on a host from `dev/lab/hosts/`, reached over ssh. `labd` is pushed into the guest at the
start of every run, so a change to it needs no new image.

| Host | Guest | Use it for |
| --- | --- | --- |
| `studio` | Arch Linux ARM on Apple's hypervisor, drawn in software | The reference: the MacBook's architecture and distribution |
| `g815` | Arch Linux x86_64 on KVM, drawn in software or by the Intel GPU | Quick runs, and seeing a build work on a GPU |

Without `--host` (or `LAB_HOST`) the g815 is used while it runs Linux, else the studio. Never compare numbers from one with
numbers from the other. Both guests have the same GNOME, mutter and Mesa; the kernels differ, because each distribution has its own.

| | studio | g815 |
| --- | --- | --- |
| Folder | `~/build-ext/dwerg-lab`, 8 GB, 7.2 GB of it the image | `~/build/dwerg-lab`, 8 GB, 6.4 GB of it the image |
| QEMU | built from its release: Homebrew's only runs from `/opt/homebrew`, someone else's on that Mac | the system's |
| Image from nothing | 305 s, QEMU included | 132 s |
| A run starts from | a snapshot of the login screen, 9 s | a boot, 7 s |
| All scenarios, one session | 340 s | |
| Stays out of the way by | `taskpolicy -c utility` | the limits below |

The g815 is the owner's laptop, and his session may be live. Every VM there runs in a systemd scope at nice 19, with half the memory at
most and an hour to live: 18 cores while his session is locked and 12 when it is not, adjusted during the run. Nothing starts beside a
game or with less than 6 GB of memory to spare. Runs hold `/tmp/dwerg-g815.lock`, which everyone who measures
on that machine takes. The six processors are pinned to the fast cores.

No VM has a window. The guest's network ends at an ssh port on the host's loopback, which takes one key, in
`~/.local/state/dwerg-lab` on the skaibox.

The guest has 6 processors, 4 GB of memory, no swap, and the owner's docked screens: 2560x1440 at scale 1 as the
primary, 3024x1964 at scale 2 below it, both at 60 Hz. The clock starts at 10:00 on 2026-12-24 in every run.

A run uses a private copy of the image that is deleted afterwards. When the `lab` command ends, for whatever reason, its
ssh connection closes, and the wrapper on the host kills QEMU. QEMU also exits by itself when the wrapper dies.

## Drop in a Dwerg build

Put the build in `artifacts/lab-payload/aarch64/` for the studio and `artifacts/lab-payload/x86_64/` for the g815, either as

* `*.pkg.tar.*`: Arch packages, installed with `pacman -U`, or
* `root/`: a tree that is copied over `/`.

It has to bring `/usr/local/share/wayland-sessions/dwerg.desktop`, which replaces the stand-in that starts GNOME. Then
edit `dev/lab/slots/dwerg.toml`: `title`, and `shell` with the names of Dwerg's own processes. Nothing else changes, and
the image stays as it is. The guest has no network, so a library that is not in `dev/lab/vm/packages` goes there first,
followed by a new image.

What the lab expects of a session, all of which `docs/research/session-services.md` already asks for:

* it opens input devices through logind and draws through KMS,
* `WAYLAND_DISPLAY` is in the systemd user manager's environment,
* the lock screen sets logind's `LockedHint`,
* a window loses the keyboard while the overview is open, and a new window on an empty desktop gets it,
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
fails ends its scenario, with a picture, and the run goes on to the next. After each scenario the lab opens a window and
presses Super or Escape until it has the focus, so the next one starts from an empty desktop.

A scenario with `gpus = 2` gets a VM of its own with one screen on each of two cards, and `only_by_name = true` keeps one out of a
run that names none.

## Refresh the image

`lab image` again, with `--host`. It installs today's packages, which is how the guest follows the target machine; Arch Linux
ARM keeps no old versions, so an image cannot be rebuilt as it was. The versions are in every report. `lab image --keep-disk` only
repeats the first logins. To start from truly nothing, delete the host's folder first. The signatures of the root filesystems and of
Arch's kernel are checked against `dev/lab/vm/alarm.asc` and `dev/lab/vm/arch.asc`; the studio's QEMU and libslirp are pinned by hash in
`dev/lab/vm/qemu.sh`.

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
is a virtio-gpu whose refresh is a 60 Hz timer in the guest's kernel. The gaps between frames come out as whole multiples
of 16.67 ms, so a missed refresh is a real one. So:

* The numbers can prove a **ratio**: with the same input, screens, processors and Mesa, one desktop needs fewer refreshes or less memory
  than the other. They can prove a **regression** between two builds of Dwerg in the same way.
* They cannot prove an **absolute time**. Blur, shadows and large areas cost far more here than on the M4's GPU, so a desktop that
  fills many pixels looks worse than it is, and one that is slow on the processor looks relatively better than it is.
* A VM says nothing about 120 or 144 Hz, variable refresh, direct scanout, overlay planes, tearing or power. Those need the MacBook.
* Memory is honest for processes, but textures that would live with a GPU driver are ordinary memory of the shell here, and Mesa's software
  renderer brings its own compiler and thread stacks. Both desktops carry both, and the owner's machine has neither in this form.
* Both hosts have other work. It takes processor time from the guest, so a session waits for a calm host, and the report's `results.json` holds the load at its start.

GNOME turns its animations off when it has no graphics chip, so the image starts it with `--force-animations`.

**With `--gl`** the guest's OpenGL runs on the g815's Intel GPU through virgl. That shows that a build works on a GPU, and what
memory it takes without a software renderer inside. It says nothing about time: QEMU copies every finished frame back to memory on the
thread that also executes the guest's drawing, 10 to 20 ms per frame, so the report names no winner on time there. With two cards, the
second stays a plain one, because QEMU drives only one accelerated card.

## The noise floor

GNOME against itself on the studio, two sessions in each slot, three rounds, 2026-12-24. All 38 pairs of pictures were identical to
the pixel, and no scenario failed.

| Number | How far apart the medians of the four sessions are |
| --- | --- |
| First changed frame | 20% for a typical step, up to 50% for one in ten |
| Settled | 16% for a typical step, up to 42% for one in ten |
| Memory of the whole session after login | 722 to 724 MiB in three, 824 MiB in the fourth |
| Memory of the shell after long use | 527 to 612 MiB |
| Wakeups at rest, whole session | 16.4 to 17.1 a second |

A single session therefore proves nothing about a difference below about a half, and memory differs by 100 MiB from one login to the
next because Mesa's software renderer and GNOME's garbage collector do. The report names a winner only when the two ranges do not
overlap, the medians are further apart than either range is wide, and each side has at least four samples. By chance that happens less
than once in a hundred numbers; with two samples it is one in five. Memory and idle work give one sample per session, so they need
`--times 4`.
