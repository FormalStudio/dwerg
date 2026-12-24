# Architecture

How Dwerg is built, and why. Numbers name the command or file they come from. The spike behind most of them is
`spikes/foundation/run.sh`; its results are in [Measurements](#measurements).

## Decisions

| | Decision | Lost to it |
| --- | --- | --- |
| 1 | A new compositor on the owner's Smithay fork, with about 10,000 lines of ShojiWM's modules lifted in | Depending on `shojiwm_lib`; forking cosmic-comp or anvil |
| 2 | Two processes. The shell supplies pictures as Wayland surfaces with a role; the compositor owns where they are, how large, how opaque, what is blurred behind them, and every animation between those | GPUI inside the compositor; plain layer-shell |
| 3 | The shell is raw GPUI from NativeDesktop's pinned fork, with `nd-theme` for colours. Apps, Settings included, use `nd` | The shell on `nd`; a toolkit of our own |
| 4 | Shell popups stay mapped while closed, so the compositor opens them on the frame after the key | Making a window when it is asked for |
| 5 | One compositor thread for protocol, layout and drawing; one redraw loop per output | A render thread per output |
| 6 | X11 through xwayland-satellite, a process of its own, started by the first X11 client | An X11 window manager inside the compositor |
| 7 | A shell crash costs nothing but a moment of a still panel. A compositor crash ends the session at the login screen | Restarting the compositor under running apps |
| 8 | Now Playing and the emoji picker are part of the shell, on from the first login (owner, 2026-12-24). The compositor is an input method for the shell from the first version | Both as plugins |
| 9 | FormalShell's service crates as a pinned dependency, inside the shell process | A daemon per service |

## A. What the compositor stands on

**Decision: a compositor of our own on `FormalSnake/smithay`.**

| | Frame path | What fights a GNOME-shaped scene | Upkeep |
| --- | --- | --- | --- |
| **`shojiwm_lib`** | Mature: scanout, VRR, colour, NVIDIA. But `render_surface_frame` is one function of 2,442 lines | Windows are decorated by a tree a config runtime produces; that runtime is named 188 times in the 19,746-line `backend/tty.rs` and 227 times in `input.rs`, and the state type cannot be built without it. An overview would be written against that tree | 128,800 lines we do not control, or a hard fork of them |
| **Smithay fork, own compositor** | Ours, about 1,000 lines for the first version | Nothing | The fork: about 14 patches of its own on 169 commits behind upstream on 2026-12-24; it has to be rebased first, then kept as a small queue |
| **cosmic-comp** | Good | Tiling and COSMIC's own shell protocols | **GPL-3.0.** Dwerg is MIT, so it is out before the technical question |
| **anvil** | Smithay's demo | A demo's structure: every feature in one state type | The same dependency as our own compositor, plus code we would replace |

niri is GPL as well: its behaviour may be studied, its code may not be used.

**Lifted from ShojiWM** (MIT, notice kept in each file), chosen because they name its state type rarely or never:
screencopy (821 lines), colour management (1,038), presentation (1,697), the xwayland-satellite launcher (1,126),
VRR (363), foreign buffers (1,151), scanout feedback (331), DRM colour metadata (1,115) and ICC (403), tearing (262),
gamma (270), output power (243), GPU memory accounting (618), thread priority (262), and the flip clock from `tty.rs`.
Not lifted: its renderer, input, window decoration, effects, config and portal (which brings a second toolkit, iced).

**Lessons taken without code**, all from ShojiWM's and FormalShell's notes:

* A frame without damage still has to wait for the estimated vblank before the next callback, and a surface gets one
  callback per refresh. Otherwise a client that redraws on callbacks spins a core.
* The cursor keeps its buffer identity between frames, or the cursor plane is reprogrammed each time.
* The clear colour is black behind a fullscreen window, or scanout is refused at the edges.

## B. How the shell draws

**Decision: two processes and a private protocol of roles.** The spike attacked it; it held.

| | Role protocol (chosen) | GPUI in the compositor | Layer-shell |
| --- | --- | --- | --- |
| Animation while the shell is busy | Unaffected | Stops: layout and drawing share the thread | Stops: the client moves its own surface |
| Shell crash | Panel stands still, comes back | The session is gone | Panel disappears, comes back |
| Key to first frame of a popup | Next frame, the picture is already there | Next frame, if layout fits in it | A round trip, and layout, and a buffer |
| Overview: windows and shell in one motion | One progress value moves both | Same | Two clocks that drift |
| Memory | A second process, a buffer per surface | Saves the second GPU context | As the role protocol |
| Work | 103 lines in GPUI | A GPUI platform for a foreign event loop, and Vulkan pictures shared with a GLES renderer | None |

**What GPUI allows**, read in `gpui-pre` 0.3.11 as NativeDesktop vendors it, and tried in the spike:

* Many surfaces from one process, transparent, at fractional scale. Layer-shell and anchored popups exist already.
* A role of our own is one more `WindowKind` and one more surface state. `spikes/foundation/gpui-shell-role.patch` is
  all of it.
* Its frame loop runs on `wl_surface.frame`. With nothing dirty it stops, and a surface that is not shown gets no
  callbacks and costs no time.
* Every window has an atlas of its own (1024x1024, 1 MB for text and 4 MB for colour), its own pipelines, and a path
  texture with four times multisampling: 20 bytes per pixel on top of the swapchain. A surface as large as the
  built-in panel (3024x1964) allocates about 190 MB. That is the one real cost of the design, so:
  1. No shell surface covers a screen. The overview's background, scrims, dimming and wallpaper are the compositor's.
  2. Three patches for NativeDesktop's GPUI queue, which its apps gain from too: one atlas and one set of pipelines
     per process, path textures only once a scene has a path, and no swapchain for a surface that is hidden and not
     prewarmed.

**Raw GPUI, not `nd`.** `nd` keeps a retained copy of every window's tree for its element updates and has no place for
a role in its window kinds. The shell needs neither its native controls nor its cross-platform layer. It does take
`nd-gpui` (the pinned GPUI, so there is one fork and one patch queue) and `nd-theme`, which
brings only `nd-core` with it.

### The role protocol

`protocol/dwerg-shell-v1.xml`. One global, `dwerg_shell_v1`, on a socket of its own (`$XDG_RUNTIME_DIR/dwerg/shell`),
so sandboxed apps never see it.

* **Surfaces** have a role: `panel`, `dash`, `popup`, `banner`, `osd`, `switcher`, `grid-page`, `search`, `labels`,
  `dialog`, `bar-item`, `lock`. A role says which layer it lives in, what material is behind it and which motion opens it. The
  shell never sends a position.
* **Parts.** A surface can be cut into rectangles that the compositor places one by one. The labels under all window
  previews are one surface with a part per window, not a surface per window.
* **Size** is negotiated: the compositor offers a maximum, the shell answers with what the content takes. A change of
  size while open is shown by clipping and a cross-fade, so the shell draws the new content once.
* **State** goes one way each. The compositor sends `opened`, `closed`, `progress` at rest points only (never each
  frame), and the desktop's model: windows, workspaces, outputs, focus. The shell sends commands: open this, activate
  that window, move it there.
* **Triggers.** A key or a hot corner opens a popup in the compositor, and the shell is told. The shell can refresh
  what the popup shows a frame later; the motion does not wait for it.

* **Typing without focus.** One popup at a time may borrow the keyboard: it gets keys while the app keeps its focus, and
  it can commit text into that app. See [the emoji picker](#the-emoji-picker).
* **Shown or not.** The compositor says when a surface cannot be seen: covered, output off, locked, or closed. Frame
  callbacks stopping would halt its drawing, but not the work behind it, such as listening to audio.

### Memory of closed popups

Keeping a popup mapped buys the first frame and costs its buffers. Small ones that open from a key or a click (quick
settings, calendar, OSD, switcher) stay. Large ones (app grid pages, search results) are made when the overview starts
to open, which leaves the length of its motion to draw them, and are dropped 10 s after it closes.

## Processes and threads

| Process | Threads | Lives |
| --- | --- | --- |
| `dwerg-comp` | **main**: Wayland, input, layout, scene, GL, DRM (real-time priority). **work**: decoding the wallpaper, encoding screenshots, writing files. **pipewire**: only while something is cast | the session |
| `dwerg-shell` | GPUI's main thread, its pool, one for D-Bus, one for PipeWire volume | restarted when it fails |
| `dwerg-shell --lock` | the same binary, only the lock | while locked |
| `dwerg-portal` | one | started by D-Bus, leaves when idle |
| `xwayland-satellite`, `Xwayland` | theirs | from the first X11 client to a while after the last |
| `dwerg-plugin-host` | see `docs/research/plugins.md` | while a plugin is on |

**Why one compositor thread.** The spike's frame takes 0.27 ms of processor time on that thread, and `formalwm`'s
takes under a millisecond of GPU time on the integrated Intel chip of the owner's g815 (0.72 to
0.75 ms, `FormalShell/wm/VERIFIED.md`), and the budgets are 8.3 and 6.9 ms. Two outputs fit on one thread, and the scene
needs no locks and no copies. What does block a thread is reading a file, compiling a shader or waiting for a client's
buffer. Those are kept off it: files go to the worker, shaders are compiled at start and checked by a test that counts
compilations after the first frame, and a buffer that is not ready keeps the previous one on screen.

## Crates

```
crates/
  dwerg-anim       curves, springs, finger trackers, clocks               no dependencies
  dwerg-layout     outputs, workspaces, windows, focus, tiling, placement anim
  dwerg-scene      nodes, materials, sampling at a time, damage           anim, layout
  dwerg-render     drawing a sampled scene with GLES, counters            scene, smithay's renderer
  dwerg-protocol   the XML and both generated sides                       wayland-scanner
  dwerg-comp       state, protocols, input, headless and nested backends  all above, smithay
  dwerg-tty        DRM, planes, VRR, flip clock                           render, smithay
  dwerg-ui         tokens and controls for GNOME's look                   nd-gpui, nd-theme
  dwerg-shell      panel, dash, popups, lock, greeter                     ui, protocol, services, settings
  dwerg-services   audio, network, power, tray, notifications             FormalShell's fs-* crates
  dwerg-settings   the typed settings file, watched by both processes     serde
  dwerg-session    the systemd session, crash policy, restore, report     zbus
  dwerg-portal     the portal backend                                     protocol, zbus
  dwerg-plugin-host  placeholder until docs/research/plugins.md is in
  dwerg-test       virtual clock, scripted clients, golden images, gates  comp, render
```

The first three know no Wayland and no GPU. `dwerg-layout` takes a command and returns what changed; the compositor and
the tests are two callers of the same function. `dwerg-comp` is a library with one state type and a trait for
backends, and the binary is a `main` that picks one.

One async stack: async-io, with a calloop executor in the compositor and GPUI's in the shell. No tokio.

**Settings** are one typed TOML file in `~/.config/dwerg`, with defaults in code. Both processes watch it and swap
the whole value; an invalid file leaves the last good one in place. Settings of an output (scale, rate, brightness, white
point, HDR gain, safe area, workspace pins) are one record, because the owner's four extensions for them are one
subject.

## The scene and its motion

The scene is a small tree: outputs, workspaces, windows, shell surfaces, wallpaper. A node has a rectangle and a transform
in floating point, opacity, a rounded clip, a shadow and a material. Nothing in it is animated in place. Each animated
value is a function of time, and `Scene::sample(output, time)` returns the flat list to draw for the moment that output's
next frame will be seen.

* **GNOME's curve when undisturbed, a spring when not.** GNOME animates with fixed times and five curves
  (`docs/research/gnome/foundation.md`), so a motion that starts at rest and is left alone follows that curve exactly, and
  looks like GNOME frame by frame. When it is reversed or flung, GNOME starts a new curve from the current value and
  forgets the speed, or jumps to the end. There Dwerg takes the value and the speed and hands both to a critically damped
  spring. Both are closed formulas of time: no steps are added up, so a missed frame changes nothing about the next one,
  and there is no jump at any moment.
* **Gestures set the value.** While fingers are down, the progress is the finger's, with no filter behind it: filtering
  is lag. On release the speed comes from the last 150 ms, as in GNOME, the target from where that speed would end, and
  the spring starts with it.
* **One progress for the overview.** Windows, workspaces, dash, search, panel corners and blur all read the same value. A
  finger, a key and a click on the hot corner drive the same thing and can take it from each other.
* **Moving pictures are not snapped to pixels.** Smithay's rescale element rounds its rectangle, which makes slow zooms
  tremble; `dwerg-render` draws quads with float corners. At rest every rectangle is on whole pixels.
* **Small previews use mipmaps**, made when the overview opens and again when the window commits. Without them text in a
  preview at a quarter of its size flickers while it moves.

## Two built-in features that set requirements

Now Playing looks and works like the owner's GNOME extension (`docs/design/now-playing`); the emoji picker's look is
in `docs/design/emoji-picker`. What follows is what they need from the core.

### Now Playing

Cover, title and a live spectrum in the bar, wrapped around the notch, with a popup for the cover and the controls.

**The slot.** One `bar-item` surface cut into a left and a right part. The compositor knows the notch from the output's
safe area and places one part at each side of it; without a notch the parts meet. The title that slides out under the
notch on hover is a third part, moved by the compositor.

**A small animation that runs for hours** is a different problem from a large one that runs for a third of a second. It
costs wakeups and commits, not pixels:

* **It has surfaces of its own.** The spectrum and the cover are each a surface the size of what moves. The panel behind
  them is not laid out, drawn or committed. In the spike: the bars in their own surface cost the shell 36 ms
  of processor time a second and damage 1,056 pixels a tick; the same bars inside the panel cost 76 ms and damage 61,440.
  Those figures include software drawing, which a GPU takes over.
* **One clock at 30 Hz**, for both. The spectrum is drawn when a new audio block has been analysed, and the cover takes
  its next picture at the same moment, so the shell and the compositor wake once per tick and not twice.
* **Damage is those surfaces only**, a few thousand pixels, and nothing behind them has a live blur: the bar's material
  is opaque there.
* **Animated covers play from pictures, not from a video decoder.** At bar size a loop is decoded once, scaled down and
  kept as one texture with its frames side by side, at most 4 MB, then the decoder is gone. The large cover decodes video
  only while its popup is open. Still covers cost nothing.
* **The spectrum listens passively**: one PipeWire capture of the output's monitor, marked passive so that it never keeps
  the sound card awake, analysed on PipeWire's thread with `fs-media`'s model. No child processes.
* **It stops.** Paused or no player: the last picture stays, the capture stream is closed, no timer is left. The same when
  the compositor says the surface is not shown (fullscreen, output off, lock) and with the power-saver profile or reduced
  motion, where the spectrum gives way to a still mark. Playback position in the popup is one timer a second, only while
  it is open.

### The emoji picker

Opens at the text caret on the frame after the key, is searched by typing, and puts the emoji into the app.

**The compositor is an input method from the start of the session.** A text field only tells where its caret is after the
compositor has sent it `text-input` `enter`. If that waited for the picker, the first frame would have no place to open
at. So `enter` is always sent, and the caret rectangle, the content type and whether a field is active are always known.
`FormalSnake/smithay` already has this mode (`TextInputHandle::set_compositor_input_method`). It keeps the caret without
offering it, and drops the content type when no other input method runs: a patch to its queue, in WP 0.

**The role**, `dwerg_input_method_v1`, part of the shell protocol and given to one popup at a time:

| Direction | Message | Meaning |
| --- | --- | --- |
| to the shell | `field(active, purpose)` | Whether a text field listens, and what kind |
| to the shell | `key(keysym, text, modifiers, state)` | A key while the popup borrows the keyboard, repeats included |
| to the compositor | `borrow`, `give_back` | Start and stop receiving keys |
| to the compositor | `commit(text)` | Put this into the app |

1. The key opens the mapped `popup` at the caret, above or below it by the room there is, in the compositor. Without a
   caret it opens at the pointer if that is over the focused window, else in the middle of it.
2. The keyboard is borrowed in the same step, so no letter typed fast after the shortcut reaches the app. The app gets
   neither `wl_keyboard.leave` nor `text-input` `leave`: its caret stays, and so does its selection.
3. `commit` becomes `commit_string` and `done` on the app's text input.
4. **Fallback** for a field that never enabled text-input, X11 apps above all: the compositor offers the emoji as the
   clipboard, sends the paste shortcut, waits until the app has read it (at most 500 ms) and puts the old clipboard back.
   The history skips both changes. Terminals get Ctrl+Shift+V, by app id.

A user's own input method (ibus, fcitx5) keeps working: it holds `input-method-v2`, and the picker borrows the keyboard in
front of it. In a password field the picker does not remember what was used.

GPUI needs `key` delivered as its ordinary key events, which joins the role patch. The same path serves the clipboard
history, and later the on-screen keyboard.

## From a finger to the screen

```
input event -> main thread, stamped with its kernel time
            -> layout or tracker changes, output marked dirty
            -> wait until the output's latch: next vblank - (slowest of the last frames + 1 ms)
            -> sample the scene for that vblank, damage against the buffer's age
            -> scanout, or draw
            -> atomic commit -> page flip -> presentation feedback, frame callbacks
```

* **Late latch.** Drawing starts as late as is safe, so the newest input is in the frame. The margin is measured, per
  output, and grows at once after a miss and shrinks slowly.
* **Two outputs, two clocks.** Each output has its own state (idle, queued, waiting for the flip, waiting for an estimated
  vblank), its own damage and its own sample time. A window that spans both gets callbacks from the faster one that is
  awake, and the scale of the one that shows most of it. Nothing waits for the other output.
* **Direct scanout.** A fullscreen opaque window whose buffer the plane takes goes to the primary plane, and the compositor
  draws nothing. The cursor has its own plane. Entering and leaving happens on whole frames, tested with an atomic test
  commit first. Other overlay planes are not used until a measurement on the machine asks for them.
* **VRR** is on while a fullscreen window that asks for it covers the output. Any animation of ours runs the output at its
  full rate. Between animations the built-in panel may fall to its lowest rate, because nothing is committed.
* **Damage** is per output and per buffer age. The union of node rectangles before and after, clipped by what opaque
  windows cover. Full redraws happen on a mode change and in the frames of an overview motion, where everything does move.
* **Blur** is a dual Kawase at the owner's radius of 30. A material reads the picture behind it at a quarter size and
  halves it again. Its result is kept, and made again only when damage behind it, grown by the radius, touches it. The
  wallpaper behind the overview is blurred once per wallpaper and size. While the overview moves, the blurred picture is
  faded in and the radius is not animated: animating the radius is a full blur each frame for a difference nobody sees.
  Measured in `formalwm`: 0.243 ms of GPU per frame for a toast, 0.575 ms for a window dragged under quick settings, at
  240 Hz on an Intel chip. It is off in the power-saver profile, as the owner has it now.
* **Rendering is GLES** through Smithay, GL 3.2 features at most, since that is what every target driver has in common.

## Budgets

`budgets.toml`, checked by `just ci`. Counts are exact and equal on every machine, so CI fails on any excess. Times under
software rendering on a shared host are only compared with a generous limit; the strict ones are checked by `dwerg-session
report` on hardware.

**Exact, in CI:**

| | Budget | Spike |
| --- | --- | --- |
| Wakeups in 20 s at rest, compositor | 0 | 0, also after 200 animations |
| Wakeups in 20 s at rest, shell | 0, and one a minute for the clock | 0, also after 200 animations |
| Key to the frame that shows it, bound in the compositor | the next frame | the next frame |
| Key to the frame that shows it, drawn by the shell | the second frame | 5.0 ms to the start of the frame |
| Surface commits by the shell while a popup or the overview moves | 0 | 0.5 ms of processor time a popup in all |
| Compositor memory growth over 200 animations (anonymous) | 3 MB | 2.3 MB |
| Shell memory growth over 200 animations (anonymous) | 1 MB | 0 |
| Compositor alone, PSS | 60 MB | 42.9 MB |
| Shell with bar, dash and one popup, PSS | 100 MB in M1, 150 MB with everything in M3 | 75.1 MB |
| Shader compilations after the first frame | 0 | not counted |

**Now Playing:**

| | Idle: nothing plays, paused, not shown, power saver | Playing |
| --- | --- | --- |
| Wakeups | 0 | 30 ticks a second, shared by cover and spectrum |
| Compositor frames | 0 | 30 a second |
| Damage a tick, scale 1 | 0 | 3,000 pixels, cover included |
| Shell layout and drawing of the panel | 0 | 0 |
| Audio capture streams | 0 | 1, passive |
| Processor time, on hardware | 0 | 10 ms a second in each process (1% of a core) |
| Memory over a shell without it | 2 MB | 12 MB, of which 4 MB for an animated cover |

**On hardware**, from `dwerg-session report` on the owner's MacBook with both displays on, beside what GNOME used there on
2026-12-24 (read from `smaps_rollup` and DRM `fdinfo`):

| | Budget | GNOME |
| --- | --- | --- |
| Compositor and shell, PSS and swap, after a day | 250 MB | 642 MB |
| Compositor and shell, GPU memory | 350 MB | 982 MB |
| Session helpers, without Xwayland | 80 MB | 338 MB |
| Missed frames in 200 overview motions, at 120 and 144 Hz | 1 in 1,000 | to be measured in the VM |
| Compositor processor time a frame | 0.5 ms | to be measured in the VM |

The GPU figure adds up: three buffers for each display (115 MB), wallpaper and its blurred copy (50 MB), mipmaps for
about ten large windows (80 MB), and 100 MB for the shell's surfaces.

## X11

**xwayland-satellite, as a process of its own** (MPL-2.0, run and not linked). It turns X11 windows into ordinary Wayland
toplevels, so the scene, the overview and tiling know one kind of window. The compositor holds the X11 socket itself and
starts it on the first connection. An idle Xwayland is 49 MB on the owner's machine, which a day without Steam then does
not pay. Smithay's own `X11Wm` loses because it puts an X11 window manager, with its own stacking and focus rules, into
the process that must not fail. What is given up: X11 clients that place their windows themselves, since Wayland has no
absolute positions, and sharpness on mixed displays. The satellite uses the smallest monitor's scale for all of them (its
README), so with the owner's scale 2 panel beside a scale 1 monitor an X11 app is enlarged and soft on the panel. Steam is
the one to check first; the fix would go into the satellite, upstream.

## When something crashes

**The shell.** Windows, focus, input and motion do not notice. The compositor keeps the last picture of the panel and drops
open popups. systemd starts the shell again at once; it gets the model of windows and workspaces in its first message and
holds no state that is not in settings or the compositor. After three crashes in a minute it starts without plugins, and
the compositor says so in a message it draws itself. In the spike the overview kept animating with the shell killed, and a new
shell showed its content 0.7 s after it was started, on a host at load 60.

**The compositor.** Every app loses its connection, and nearly all toolkits then exit. So the session ends and the login
screen returns, which is also the only state that cannot show a locked desktop. systemd does not restart it in place.
What makes that rare matters more:

* A panic while handling a client's request disconnects that client. The owner's wayland-rs fork catches it at the
  dispatch boundary; Dwerg pins it.
* The scene and the layout have no `unsafe` and no indexing by a client's numbers.
* A lost GPU context is rebuilt from shm and dmabufs the clients still hold; it is not a crash.
* Windows' places are written when they change, so session restore works after a crash too.

**The lock.** Locked is a state of the compositor, not of a surface. The compositor starts `dwerg-shell --lock` with an
inherited socket, and only that connection can unlock. If the process dies the outputs show a plain screen and it starts
again. Nothing the user's other programs send can end the lock.

## Tests

| Layer | How | Where |
| --- | --- | --- |
| Motion, layout | Unit and property tests with a virtual clock: random interruptions never jump, random commands never lose a window | `dwerg-anim`, `dwerg-layout` |
| Protocols | `dwerg-test`'s scripted client against the compositor in the same process; wlcs as its own job; a client that sends nonsense | `dwerg-comp/tests` |
| Picture | Golden images from the headless backend at fixed times, dark and light, scale 1 and 2, llvmpipe pinned by the container image. A partial redraw equals a full one | `dwerg-render/tests`, `tests/golden` |
| Likeness to GNOME | Rectangles of the shell's elements against `docs/research/gnome/geometry.json`, which came out of a real GNOME Shell 51.2, within 1 px; the rows of `features.md` as test names; then the shots side by side for a person to judge. Pixels are not compared across the two, since the text renderers differ | `tests/gnome` |
| Whole desktop | `Desk`: compositor, real shell and clients in one container, driven by keys and finger traces | `tests/desk` |
| Against GNOME | Both desktops in one VM, the same scripted input; pictures, latency and memory after each milestone | `dev/lab` |
| Hardware paths | A VM with `vkms` outputs at two rates and recorded libinput traces through `uinput` | `dev/vm` |
| Speed and memory | The budgets above, in each of the runs above | `budgets.toml` |

The virtual clock is the point of the headless backend: a test asks for the frame at 83 ms and gets the same one each
time, however busy the host is. Wall-clock runs exist only for the latency numbers.

## Measurements

**Command:** `spikes/foundation/run.sh`. It builds the spike in the `dwerg-dev` container and writes
`artifacts/foundation.json` and pictures to `artifacts/foundation/`. Run on 2026-12-24 from a clean unpack.

**Read them with this in mind.** The skaibox has no usable GPU, so Mesa draws in software (llvmpipe, 1920x1080, a simulated
120 Hz vblank), and other people's work kept the 16-thread host at load 58 to 65. Counts, memory and processor time of the
main threads carry over to hardware. Time spent drawing does not, so "start" (when the compositor begins the
first frame that shows the change) is separate from "ready" (when llvmpipe has finished it).

**From a key to the first changed frame**, 12 presses each, median and 95th percentile in ms:

| | Start | Ready |
| --- | --- | --- |
| Overview, key bound in the compositor | 0.2, 2.5 | 12.2, 18.6 |
| Popup kept mapped, key bound in the compositor | 0.1, 1.0 | 13.1, 20.8 |
| Popup kept mapped, the shell gets the key and asks | 0.8, 3.5 | 13.1, 39.0 |
| Panel redrawn by the shell | 5.0, 10.5 | 7.5, 12.3 |
| Popup window made when the key comes | 33.5, 103.1 | 51.8, 126.4 |

Asking the shell costs under a millisecond while the shell is free. The case for binding keys in the compositor is the next
table, where it is not.

**Who animates**, a popup of 388x440:

| | Compositor | Shell |
| --- | --- | --- |
| Shell processor time a popup, all threads | 0.5 ms | 99 ms |
| of which its main thread | 0.3 ms | 15.5 ms |
| Median time between frames | 8.3 ms | 36.8 ms |
| Longest gap in the first 250 ms when the shell blocks for 500 ms | 27 ms | 194 ms |

For the overview under the same block the longest gap was 31 ms, which is llvmpipe drawing 2 megapixels, not the shell.

**Frame cost.** Over 200 animations, one in four reversed on its way: 1,442 frames, compositor processor time 0.27 ms a
frame (95%: 0.39), the shell under 1 ms in total. A finger-driven overview: 0.32 ms.

**Memory**, PSS in MB. "Software GL" is LLVM and Mesa's code, which a GPU driver replaces:

| | Total | Anonymous | Software GL |
| --- | --- | --- | --- |
| Compositor alone | 42.9 | 34.7 | 6.5 |
| Compositor with two 1280x800 windows and the shell | 74.4 | 45.2 | 17.5 |
| the same after 200 animations | 93.9 | 47.5 | 32.0 |
| Shell: panel | 56.9 | 33.7 | 14.0 |
| Shell: panel, dash | 60.1 | 44.0 | 9.7 |
| Shell: panel, dash, popup | 75.1 | 58.4 | 9.5 |

PSS splits shared pages between the processes alive at that moment, and other parts of the run ended in between, so the
growth in "software GL" is mostly accounting. Anonymous memory is the number to compare. Each further GPUI surface adds 10 to
14 MB of it, mostly the atlas, pipelines and path textures the patches in [section B](#b-how-the-shell-draws) remove.

**Idle.** No wakeups in 20 s in either process, before and after the 200 animations. The first runs had 2 a second for each
worker thread of the shell. The cause was `blocking` 1.7.0, whose idle threads no longer end but wake every 500 ms. The
spike pins 1.6.2. NativeDesktop's lock file has 1.7.0, so its apps are expected to do the same until it is pinned there.

**Real GPU memory**, read from running NativeDesktop apps on the owner's MacBook on 2026-12-24 through `smaps_rollup` and DRM
`fdinfo`, counting each process's own DRM client only (children inherit the shell's): Kopuz 147 MB of PSS and swap and 206 MB
of GPU memory, 35 MB of it resident; Messages 93 MB and 125 MB, 28 MB resident.

## Open questions

* **Frame cost on the Apple GPU** is not measured, because nothing may start on the owner's session. The first hardware
  session in M2 answers it. Until then the design leans on counts and on `formalwm`'s Intel figures.
* **How far Smithay's upstream has moved** in the 169 commits the fork is behind. WP 0 finds out first, before the
  interfaces are fixed.
* **Plugins**: one process for all or one each, and what they may draw with. `docs/research/plugins.md` decides; the role
  protocol already allows a surface that belongs to neither the shell nor an app.
* **X11 apps on mixed scales**, see [X11](#x11).
