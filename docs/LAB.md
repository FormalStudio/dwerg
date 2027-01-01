# The comparison lab

One command boots a virtual machine with GNOME Shell and Dwerg installed as two sessions, drives each with the
same scripted input, and writes a page with pictures and numbers side by side. Dwerg does not run yet, so both
slots hold GNOME, and the difference between them is the lab's own noise.

```
dev/lab/lab image            # once: QEMU, the guest tool and the VM image, from nothing
dev/lab/lab run              # all scenarios, one fresh VM per slot
dev/lab/lab run overview snap --times 2 --rounds 5
dev/lab/lab run --times 4    # enough fresh VMs for the report to name winners
dev/lab/lab --host studio run
dev/lab/lab run --gl         # g815 only: the guest draws with the host's GPU
dev/lab/lab run two-gpus     # one screen on each of two graphics cards
dev/lab/lab run --real       # no VM: the g815's own screens and GPUs, while its owner is away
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
| All scenarios, one session | 340 s | 325 s |
| Stays out of the way by | `taskpolicy -c utility` | the limits below |

The g815 is the owner's laptop, and his session may be live. Every VM there runs in a systemd scope at nice 19, with half the memory at
most and an hour to live: 18 cores while his session is locked and 12 when it is not, adjusted during the run. Nothing starts beside a
game or with less than 6 GB of memory to spare. Runs hold `/tmp/dwerg-g815.lock`, which everyone who measures
on that machine takes. The six processors are pinned to the fast cores.

One VM runs at a time on each host: `vm.lock` in the lab's folder there. The next one says whose it waits for.

No VM has a window. The guest's network ends at an ssh port on the host's loopback, which takes one key, in
`~/.local/state/dwerg-lab` on the skaibox.

The guest has 6 processors, 4 GB of memory, no swap, and the owner's docked screens: 2560x1440 at scale 1 as the
primary, 3024x1964 at scale 2 below it, both at 60 Hz. The clock starts at 10:00 on 2026-12-24 in every run.

A run uses a private copy of the image that is deleted afterwards. When the `lab` command ends, for whatever reason, its
ssh connection closes, and the wrapper on the host kills QEMU. QEMU also exits by itself when the wrapper dies.

## On real hardware

`lab run --real` runs the same scenarios on the g815's own screens: 2560x1440 on the NVIDIA GPU and 2560x2880 on the Intel one. It is
the only one of the three that can speak about real refresh rates, frame pacing on two GPUs, scanout, GPU memory and power.
The desktop is the one installed there. GNOME is CachyOS's build of the same release, so its numbers do not belong beside a VM's.

* The session belongs to a test account, `fstest1`, on VT 8, with configuration folders of its own that are deleted afterwards. The
  owner's session stays on tty1, alive and locked. Nothing starts unless it is locked and on the screen.
* The session is a systemd unit whose last step, however it ends, is to switch back to the owner's VT. It has a limit of 25 minutes, and
  it ends at once when the owner's session is unlocked or another VT is shown.
* FormalShell's rig logs in to `fstest1` as well, so the end takes only what the session started: its unit, its login scope, and every
  control group with a process that carries the session's `DWERG_LAB` variable, which its programs inherit and which the account's
  systemd manager passes to the units it starts meanwhile. Logins of others and the scopes they make do not have it and go on. A service
  that someone else has that manager start during a session does have it, and ends with the session.
* A session that left something behind keeps its folder in `/tmp`, and `real.py` exits with 1. `real.py stop` and the next session finish it.
* `labd` runs as root beside it, because the flip tracepoint, the buffers on screen and `/dev/uinput` ask for that. It is bound to the
  session's unit. Before every input report and every look at a buffer it checks that the lab's VT is the one shown.
* It takes three locks: `/tmp/dwerg-g815.lock` for measuring, `/tmp/dwerg-g815-screens.lock` for the screens, both there, and
  `/tmp/formalshell-g815-1.lock` on the skaibox for the account.
* The lock scenario is left out, because GNOME locks only under GDM and the g815 has greetd. There is no login to time either.
* A Dwerg build is not installed there. `artifacts/lab-payload/x86_64/root/` is copied beside the session, and `real` in
  `dev/lab/slots/dwerg.toml` is the command that starts it, with `{root}` for that folder.
* The wallpaper is a plain colour, because GNOME's backgrounds are not installed there. File indexing is off, because it would start
  over in every session.

Buffers there are tiled in GPU memory, so `labd` has the GPU that owns one pick out the rows it compares.

**Your own compositor on those screens, without the scenarios.** `real.py` needs only a command, and does the rest: the locks, the check
that the owner is away, the session on VT 8, the way back to his. `dev/lab/lab run --real` puts it on the g815 once, in
`~/build/dwerg-lab/bin`. Install nothing: put the build in a folder of `fstest1`. The session lives until the command ends, until 25 minutes are over, or until the stdin of `real.py` closes, so keep that
open for as long as you measure. Take the account's lock here first, and one run per turn, because others wait in the same line:

```
exec 9>>/tmp/formalshell-g815-1.lock; flock 9
ssh g815 bash -s <<'S'
sleep 60 | python3 ~/build/dwerg-lab/bin/real.py ~/build/dwerg-lab up -- env WLR_DRM_DEVICES=/dev/dri/card1:/dev/dri/card2 sway --unsupported-gpu
S
```

Its output is in the journal of `dwerg-lab-session.service`. The command runs as `fstest1` with empty configuration folders in
`$RUNTIME_DIRECTORY`, which is gone afterwards: write what you want to keep to a folder of `fstest1`. `real.py ~/build/dwerg-lab stop` ends
the run that has the screens, whoever started it, and spares those that wait in line. `spikes/two-gpus/on-screens.sh` is a complete example.

**What `labd` can tell about frames.** It reads JSON commands on stdin, and two are there for judging a game. `flips` with `after` gives every
completed flip since that moment as `t` (nanoseconds, `CLOCK_MONOTONIC`), `output` and `seq`, the screen's refresh count: the time between
flips as a series, with nothing sampled. `watch` takes `regions` of an output, in its pixels, and from then on every frame in `settle` names
the regions that changed, which tells for a window which flips brought a new frame of it. A frame that is identical to the one before
does not count as new, so give the game something that always moves, such as MangoHud's counter.

**How a game feels.** `dev/lab/feel/feel.py` stands on its own and works beside any compositor. `record <dir>` writes every flip and the
NVIDIA GPU's readings until its stdin closes, `report <dir>` turns them into the times between frames, the hitches and a graph in
`feel.svg`, and `compare <dir>...` sets runs beside each other. Put the game's own frame times (`game.csv`, from MangoHud) and the part of the run
that counts (`window.json`) in the same folder and it uses them. It has a trace instance of its own, so it can run in the same
session as `labd`. `click.py` beside it presses a mouse button and measures until the picture answers, and `windows.ps1` makes the same
recording on Windows, for the same report. None of them takes a lock: start those for Linux inside a `real.py` session, as
`spikes/two-gpus/game-on-screens.sh` does. A flip says that the screen got a frame, not that the game drew it, so read its numbers
next to the game's.

The report counts hitches in three ways. `hitches` (over 25 ms, or over twice the median of the 61 frames around) and `over25` are the
same in all runs there are. `breaks` is the rule of Dwerg's game panel: over one and a half times what is usual around it and by more than
3 ms, without the long frames that a steady rate has on a screen with another one. For those it has to know that the screen has a fixed
rate. The kernel's count of refreshes says so on Intel. NVIDIA's driver counts none, so give `FEEL_HZ=60` there, and nothing when
the rate is variable. Flips that are not whole refreshes apart tear, as those do that are less than half of one apart, and then no long frame is left out for the screen's rate. The panel itself also leaves out a frame that one of its own pictures held up, which a flip does
not tell, so with the panel open `breaks` is the higher of the two.

## On an M4 laptop

It runs Arch Linux ARM with 16 KB pages, a 120 Hz panel of 3024x1964 and at times a monitor. Dwerg runs there on a terminal of its own.

**Never beside a GNOME session that is logged in.** Start from GDM's screen with nobody logged in on the seat. On 26 December 2026 at
23:22:36 a run gave the seat back to GNOME, and GNOME ended two seconds later, with every program in it:

* The seat's change of owner had WirePlumber set up its devices again. In that moment `pipewire-pulse` logged
  `mod.protocol-pulse: card 222 port 0 profiles inconsistent (0 < 1)`, three times.
* Three programs that read sound cards through libpulse died with SIGSEGV in the callback for that answer: `gsd-media-keys`,
  `gnome-shell` (in `libgvc.so`) and one other. The rest of the session died with the shell.
* The journal has 224 switches back to that terminal since 24 December. This is the only crash that is known to come from one.

Dwerg reads PipeWire itself and not through libpulse, so it is not on this path.

**Sleep.** The machine's `rtc0` has no alarm; `rtc1` has one and wakes it, also from deep sleep. Keep an alarm set for as long as a test can
send it to sleep, from a unit outside `user.slice`, which systemd freezes meanwhile. Of six deep sleeps before these tests one did not come back,
and the next start was by hand or by the watchdog. On 26 December, with a video and WebGL on the panel and a monitor beside it:

| | Times | After it |
| --- | --- | --- |
| Light sleep (`s2idle`) | 2 | same displays, modes and processes, at most 1 frame missed in 4 s |
| Deep sleep | 2 | the same, 4 and 6 frames missed in 4 s; a fullscreen video is still scanned out by itself, with variable refresh |
| Lid shut without a monitor | 1 | sleeps; shut after the wake it sleeps again after 30 s; the panel is lit when it opens |

One deep sleep lasted 88 s with the alarm set for 20, for a reason that is not known. Sleep with the lock was not tried, because that build had no
program for it.

**With nobody logged in, GDM puts the machine to sleep after 15 minutes,** and ssh is gone while ping still gets an answer from the Wi-Fi's
firmware. A wake packet to its Wi-Fi address wakes it. Hold sleep for as long as you work there:
`sudo systemd-run --collect --unit dwerg-awake systemd-inhibit --what=sleep:idle --mode=block sleep 9h`.

**GDM's `gnome-shell` can end with SIGSEGV when a login takes its place.** It does so while it takes its JavaScript down, after its work, and
GDM goes on. That is GNOME's, and is no sign of a fault in the session that was started.

GDM's shell adds 5 of 600 to the panel's brightness each time it gets the seat back, so a run notes the value and writes it back.

## Copies between the two GPUs

What virtual displays cannot say of the ways in [ARCHITECTURE.md](ARCHITECTURE.md#two-gpus), for one sitting on the g815, from the root of a checkout on the skaibox. The Intel has `DP-2` and the NVIDIA the HDMI screen.
Each command takes the locks, waits for its turn, gives the screen back and ends with its results. **None of it has run on the g815 yet:** the builds and the report were tried, the sessions were not.

In the results, `imported`, `between`, `vulkan` and `read` are the rows of that table: read by the other card, through a buffer of ours, copied by Vulkan, through ordinary memory. Step 1 says which card is which.

1. **Build and bring it there.**

   ```
   spikes/two-gpus/build.sh
   ssh g815 'ls -l /dev/dri/by-path; sudo -n -u fstest1 mkdir -p /home/fstest1/dwerg-two-gpus'
   tar -c -C target/two-gpus . | ssh g815 'sudo -n -u fstest1 tar -x -C /home/fstest1/dwerg-two-gpus'
   ```

2. **Which pitches the NVIDIA reads right.** Windows of four widths that the Intel draws, on the NVIDIA's screen:

   ```
   spikes/two-gpus/on-screens.sh APPS=no dwerg-pitches 'a 0x8086 HDMI 8 fifo 1 1 60 1280x800' 'b 0x8086 HDMI 8 fifo 1 1 60 1201x800' 'c 0x8086 HDMI 8 fifo 1 1 60 300x300' 'd 0x8086 HDMI 8 fifo 1 1 60 1000x700'
   ```

   To beat: no copy went by `read`. Which pitches are right is the result, whatever it is.

3. **What a copy of the whole screen costs.** A window as large as the screen that is new in each frame, at 60 and at 120 frames a second:

   ```
   spikes/two-gpus/on-screens.sh APPS=no dwerg-cost 'a 0x8086 HDMI 20 fifo 1 1 60 2560x1440' 'b 0x8086 HDMI 20 fifo 1 1 120 2560x1440'
   ```

   To beat: 6.8 ms on average, by `imported` or `between`, which is what both halves took through EGL. Reading back took 5.9 ms and held a thread for 5.2 of them.
   The display's own figure: at most 0.1% of its frames missed.

4. **What it costs a game.** The stand-in for a game alone, and beside a window that is copied:

   ```
   spikes/two-gpus/on-screens.sh APPS=no dwerg-game 'alone 0x10de HDMI 20 mailbox 8 400 0' 'with 0x8086 HDMI 20 fifo 1 1 60 1280x800' 'beside 0x10de HDMI 20 mailbox 8 400 0'
   ```

   To beat: `beside` keeps 97% of the frames a second of `alone`, which is about how far runs of the same thing are apart. Set the 400 so that `alone` is near 120.

5. **From the NVIDIA to the Intel.** The same window the other way, which goes by Vulkan:

   ```
   spikes/two-gpus/on-screens.sh APPS=no SIDE=left dwerg-back 'a 0x10de DP-2 20 fifo 1 1 60 2560x1440'
   ```

   To beat: 4.4 ms on average, which is what reading back took outside of a compositor. Vulkan took 1.5 there. The results have to name `vulkan` alone, with a queue that does nothing else and each layout read right.
   If they name `read`, the lines `no copies by Vulkan`, `a pattern went by Vulkan` and `a picture goes to another GPU by the next way` in `dwerg-back.log` have the driver's error.

   Then what it costs a game, on the NVIDIA's screen with such a window beside it, against `alone` of step 4:

   ```
   spikes/two-gpus/on-screens.sh APPS=no SIDE=left dwerg-back-game 'withgame 0x10de HDMI 20 mailbox 8 400 0' 'beside 0x10de DP-2 20 fifo 1 1 60 2560x1440'
   ```

   To beat: the game keeps 97% of its frames a second there too.

6. **Old pixels, and whether the cure holds.** Without a screen, so the machine can be in use:

   ```
   ssh g815 'for f in FLUSH= FLUSH=1; do echo "== $f"; sudo -n -u fstest1 sh -c "cd /home/fstest1/dwerg-two-gpus; [ $f = FLUSH= ] || export $f; SOAK=1200 ./probe 0000:00:02.0 0000:02:00.0 soak"; done'
   ```

   To beat: 0 wrong frames of 30,000 with `FLUSH=1`. Without it there were 91.

## The shell's memory at two commits

`dev/lab/shell-memory` builds both and measures the shell alone and with seven popups kept ready, in use and at rest: its memory, and the bytes GPUI asks
`wgpu` for, which are the same with every driver. The commits are in the script, `--before` and `--after` name others. By itself it draws with the software
renderer in the build container. `--gpu <ssh>` runs it on another machine, x86-64 or ARM, and adds what that GPU's driver says. The machine needs
Python and Mesa, and gets a folder in `/var/tmp` that is removed at the end.

## A machine set up like the g815

    dev/vm/like-g815 PACKAGE [check...]

builds one on GitHub's x86_64 runners, installs the package as a user does, and checks there what needs such a machine: `boot`,
`switch`, `lit`, `tray`, `orca`, `gears`, `flatpak` and `displays`. `PACKAGE` is a `dwerg-*-x86_64.pkg.tar.zst`, its https address, or
`release`. Without a name all checks run, on three runners at once. With names they share one. It goes through `dev/ci-run`, so
this tree and the package are on GitHub for as long as the run takes.

The guest is the lab's, with what `dev/vm/g815/packages` names on top: greetd with Dwerg's login screen in place of GDM, Plymouth, Wine,
Orca with its speech, Flatpak with Flathub, and the Store's newest release. It has one display on each of two virtio cards, the real
time and the internet. `dev/vm/g815/qemu` makes those changes to the lab's command line on the runner (`dev/lab/hosts/runner.toml`).
FormalBoot is built from its source, with units that do what the g815's do. Only the second half of `boot` uses them.

Each check has a boot of its own, from a copy of the image. The table is `results.md` under `artifacts/ci-runs/like-g815-*/`, beside a
folder for each check with its pictures, the journal and who had a picture on each card since the start. The command fails when a check does.

It draws with four processors and no GPU, so its times are not the g815's. NVIDIA, HDMI and Proton stay for the real machine.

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
| Refreshes missed | Between those two frames, refreshes of a moving screen that brought no new frame, as a share of all. More than 200 ms without one counts as a wait the desktop means, such as before a popup fades |
| Longest gap | The longest time between two frames in there, waits included, so a stall that is too long to count above still shows |
| Memory | `Pss + SwapPss` of every process in the test user's systemd slice, the same sum as `docs/research/session-services.md`. The test windows and `labd` run outside the slice |
| GPU memory | What the kernel's DRM statistics (Intel) and `nvidia-smi` (NVIDIA) report for the session's processes. Only on real hardware |
| Power | The processor package's energy counter (RAPL) over the same 20 s, Intel GPU included and NVIDIA's not. Only on real hardware |
| Wakeups, processor time | `/proc/<pid>/task/*/schedstat` over 20 s: times any thread was put on a processor, and for how long |

**Input.** Events go in through uinput, so they pass the kernel, libinput and the desktop exactly like a keyboard's. The
kernel stamps an evdev event (what `evtest` prints) within microseconds of the write. What is missing is the hardware in
front of it: the key switch, the keyboard's scan and USB, a few milliseconds that are the same for both desktops.

**Output.** The `drm_vblank_event_delivered` tracepoint gives the time of each completed flip, for any compositor and without
its cooperation. Wayland's presentation feedback gives the same time, but only to a client about its own surface, so it
cannot see a shell's panels. After each flip `labd` reads one row in eight of the buffer that is on screen and compares it
with the one before: a frame that changed under 60 pixels in a million is a blinking caret or the clock and starts or ends
nothing. A moving pointer is not counted if the desktop uses the cursor plane.

The tracepoint does not say which graphics card a flip was on. A probe on the kernel's next step does, so two cards with a screen at the
same slot are told apart.

The kernel names the buffer that was committed last, and that is the next one if the desktop was quicker than `labd`. A probe on the
kernel's commit function shows when that happened. The change then goes to the next flip and is not `sure`, because what the first flip
brought was never seen. The same holds after a flip that went by without a look. When the first or last frame of a step is not sure, it
gives no number for that round.
`results.json` has how many there were as `unsure`.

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
next because Mesa's software renderer and GNOME's garbage collector do. The report takes one value from each session, the median of its
rounds for a time, because rounds in one session share its luck. It names a winner only when each side has at least four sessions, the
two ranges do not overlap, and the medians are further apart than either range is wide. By chance that happens less than once in a
hundred numbers; with two sessions it would be one in five. So a comparison needs `--times 4`, and one session shows pictures and rough
sizes. The slots take turns at going first, A B B A, so a machine that warms up favours neither.

On the g815's own screens, GNOME against itself with one session in each slot, three rounds, the same day: the medians of when a step
settles are a few percent apart, the whole session after login takes 418 and 424 MiB, and the report names no winner, as it cannot with one session each. The first round
is slower than the later two (the overview's first frame after 33 ms, then 16), so do not judge by one round. GPU memory after long
use was 616 and 398 MiB, and power at rest 10.9 and 5.8 W for the processor and its GPU: both need several sessions before they say
anything.
