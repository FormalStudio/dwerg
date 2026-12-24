# Displays that come and go

Requirement 12 of [`VISION.md`](../VISION.md): connecting and disconnecting a monitor is smooth. This says what happens from the kernel's event to the last window in its place,
and which package builds what. Drawing, scanout and the plan of frames are in [`ARCHITECTURE.md`](../ARCHITECTURE.md#from-a-finger-to-the-screen).

## In short

* **A display that stays is not touched.** No commit for another display names it, nothing it draws with is made anew, and the main thread waits for no probe and no modeset.
* **A new display is prepared in the dark** and lights up with its wallpaper and panel. Its windows are there on the next frame.
* **All displays change in one step.** The model gets the whole set at once, so a window has one old place and one new one.
* **Every window has a home.** It is remembered when its display goes and used when that display returns, unless the user has said something else since.
* **A display that vanishes is held for 1.5 s** before anything moves. One that comes needs no wait, because it takes only what is its own.
* **While nobody can look, nothing moves:** screen off, asleep, or a hand in the middle of a drag or swipe.
* **What cannot be promised:** a graphics driver may switch a staying display off for a moment by itself, and the kernel does not say so beforehand. Dwerg avoids what it can, sees it when it happens, and reports it.

## Why GNOME's feels broken

Read on 2026-12-24 in mutter `119761e` and gnome-shell `9214ce7`, both 51.1 and GPL: facts only, no code taken. What follows from the code and was not run is marked so. The [lab](#against-gnome) measures it.

| What happens | Where |
| --- | --- |
| The main thread asks the display thread for the connectors and waits for the answer | `meta-kms.c`, `update_states_sync` |
| Every event is acted on at once. A dock that announces two monitors gives two whole rounds of all that follows | `meta-monitor-manager-native.c`, `on_kms_resources_changed` |
| **All views are thrown away, those of screens that stay included,** with the frames that were under way | `meta-renderer-native.c`, `meta_renderer_native_rebuild_views` |
| **All screens are put in one commit that allows a modeset.** The first frame of each is held until the last screen has drawn, and the main thread waits until the kernel is done. So a screen that stays shows nothing new while the new one's link is set up (follows from the code) | `meta-onscreen-native.c`, "Postponing"; `meta-renderer-native.c`, `post_mode_set_updates`; `meta-kms-impl-device-atomic.c`, where such a commit goes without `NONBLOCK` |
| Every window is moved by its share of the old and the new screen, then all are resized once more. The old place is overwritten, so the way back is worked out from the moved one, rounded | `core/window.c`, `meta_window_update_for_monitors_changed`, `move_rect_between_rects`; `core/display.c` |
| What a window remembers is the monitor it was last put on by the user, by maker, model and serial. Of two monitors with the same three, the first found is taken | `core/window.c`, `find_monitor_by_id`; `meta-logical-monitor.c`, `generate_id` |
| The saved arrangement of screens is found by maker, model, serial **and connector.** The same monitor in another socket is a new arrangement | `meta-monitor.c`, `meta_monitor_spec_equals` |
| The shell destroys and loads all wallpapers, hot corners and workspace thumbnails, on every screen | gnome-shell, `layout.js`, `_monitorsChanged`; `workspaceThumbnail.js` |
| No wait anywhere between an event and moving the windows | the files above |

What people say about it, by votes on the same day:

| Issue | Votes |
| --- | --- |
| [Window placement is altered or broken after resume](https://gitlab.gnome.org/GNOME/mutter/-/work_items/230), open since 2018 | 24 |
| [Locking the screen moves windows to another monitor](https://gitlab.gnome.org/GNOME/gnome-shell/-/work_items/2092): the monitor drops its link when it is switched off | 23 |
| [Maximised windows extend under panels](https://gitlab.gnome.org/GNOME/mutter/-/work_items/1627) after a change of monitors or a resume | 21 |
| [Windows switch monitor after sleep](https://gitlab.gnome.org/GNOME/mutter/-/work_items/1419) | 19 |
| [Workspaces are lost when connecting a monitor](https://gitlab.gnome.org/GNOME/gnome-shell/-/work_items/1046): they are merged and stay merged | 13 |
| [Mutter 49 no longer remembers which window was on which monitor](https://gitlab.gnome.org/GNOME/mutter/-/work_items/4463), with lid and cable in any order | 9 |
| [Whole system hangs when a monitor is plugged in](https://gitlab.gnome.org/GNOME/mutter/-/work_items/141) | 6 |
| [A window flickers between two monitors forever](https://gitlab.gnome.org/GNOME/mutter/-/work_items/2333), at different scales | 5 |

niri (`7ad955d`, GPL, facts only) keeps workspaces apart: each has the monitor it came from and goes back when that returns (`src/layout/mod.rs`, `add_output`). That is the right idea. It sets modes on its only thread, with Smithay's blocking commit.

## A display comes

| | Step | Who |
| --- | --- | --- |
| 1 | The kernel's event. It names the connector or only says that something changed. All connectors are read without a probe, which is cheap, and only a new one, or the one named, is probed | `display` thread |
| 2 | [Which monitor it is](#which-monitor-it-is), and from its settings mode, scale, place and layout. One nobody knows gets its own best mode at its highest rate, a scale by its size, and a place to the right of the others. It never becomes the primary one by itself | main, as a pure function |
| 3 | All at the same time: the wallpaper at the display's size; buffers; pictures of the windows it will get, if it hangs on another GPU. The shell is told of the output and makes its panel at the right scale. | worker, `display`, upload, shell |
| 4 | [Whether the driver takes it](#the-displays-that-stay) | `display` thread |
| 5 | The first frame is drawn, wallpaper and panel, and goes out **in the commit that sets the mode.** No display lights up black | main draws, `display` thread commits |
| 6 | The flip event: the display is lit. Now the model gets [the new set](#the-model), its workspaces go there, and each window hears of its new scale and size, once | main |
| 7 | The next frame shows the windows, those of another size or scale stretched until they answer, as [with every command](tiling.md#what-is-drawn-while-windows-change-size), 1 s at most | main |

* **Why the windows wait for the flip:** setting up a link takes from a tenth of a second to a few. Until the light is on, a window that has left would be nowhere. So it stays where it is, usable, and changes display in one frame.
* **The limit is 500 ms** for step 3. After it the display is lit with what there is. Without a wallpaper it shows the background colour of the theme and the wallpaper fades in. Without a panel its room is already kept, so no window moves when it comes, and it fades in. The display is in use either way.
* **What the staying displays see:** a workspace that is shown there and belongs to the new one leaves by the normal switch, sideways, to the one shown there last. One that is not shown leaves unseen.
* **The first display of a session** goes the same way with no limit on the panel's side: there is nothing else to look at.
* **While the session is locked** the new display shows the lock, or its plain screen until the lock has drawn. Never a wallpaper with windows.

## A display goes

1. **For 1.5 s nothing moves.** The windows stay in the model where they are, on a display that is not lit. Their apps go on getting frame callbacks by the clock at the old rate, so a video or a game does not notice a link that drops for a second. Nobody is told of a new size.
2. If it is back by then, a new mode is set on it, the last frame is shown again, and that was all.
3. If not, the model gets the new set, and the workspaces go to the primary display, or if that is the one that went, to the one beside it.

The wait ends early when the user asks for something on the display that is gone: the overview, Alt+Tab, a click in the dash on a window there, or a number of a workspace there. It does not apply when the reason is known: the lid, "off" in Settings, Super+P, or a graphics card that is gone.

**Workspaces go over whole.** They are put behind those of the display that takes them, in their order, so its own keep their place and a swipe under way keeps its count. The display goes on showing what it showed, unless the focus was on the one that went: then it switches to that workspace, sideways, because the user was working there.

With `workspaces.displays = "primary"`, GNOME's way and the default, a secondary display has a single workspace, and its windows join the one that is shown, as in GNOME. With `"together"` they join the workspace of the same number. Each window remembers where it was in both cases, so the way back is exact.

## What returns, and what the user changed meanwhile

When a display goes, each window on it gets a **home**: display, workspace, place in the order, rectangle, the rectangle behind maximised or fullscreen, and state. A window that has one already keeps it, so two displays that go one after the other lose nothing. When the display returns:

| Meanwhile the window was | Then |
| --- | --- |
| left alone | back as it was, to the pixel, whatever it was cut down to on the smaller screen |
| moved or resized on its visiting workspace | it goes back with the workspace, keeps the size the user gave it, and the same relative place in the free area |
| maximised, tiled, made fullscreen or minimised, or the reverse | it goes back in its new state. The old rectangle is the one it restores to |
| moved by the user to a workspace of the display that stayed | it stays there, and its home is forgotten |
| closed | nothing. In a tiled workspace the others have closed up |
| opened on a visiting workspace, or put there | it goes along with the workspace |

* **A workspace the user moves to another display** has that as its new home.
* **What the returning display shows** is the workspace it showed when it went, or, if the user has gone to another of its workspaces since, that one.
* **The focus stays with its window,** and so the display in use may change. The pointer never jumps when a display comes.
* **A monitor nobody knows** gets an empty workspace. Nothing goes there by itself.
* Homes are written with the windows' places, by the monitor's identity, so they survive a login (4E).

**With layouts.** A workspace the user gave a layout keeps it. Else it takes that of the display it is on, and the one it had is kept, as [tiling.md](tiling.md#between-workspaces-and-displays) says. In dwindle and scrolling a home is the arrangement, whose shares know no pixels.
While a display is held it counts as there, so no layout changes for a link that drops.

### What is in progress

| | On the display that goes | On one that stays |
| --- | --- | --- |
| Fullscreen game or video | goes on drawing while it is held. Then it is fullscreen on the display its workspace goes to, with one new size. It is never made a window. A game keeps its GPU | untouched, scanout included |
| Focus | stays with its window | stays |
| Pointer | goes to the display that takes the workspaces, at the same relative place, at the end of the wait | stays |
| Popup or menu | an app's gets `popup_done` when its window moves, the shell's closes with the reason `desktop` | stays open |
| Drag of a window or of an object | goes on at the pointer's new place. The other windows move after it has ended | goes on. What is to move waits until the button is up |
| Swipe, or a border being pulled | ends as if the fingers were lifted | goes on, and the change waits for its end |
| Overview | stays open, and the previews move in it by its own motion. A new display opens in it as well | stays open |
| Switcher, dialog, picker | opens again on the display in use, with its content | stays |

A hand holds up the change of the model only. Preparing and lighting a display goes on meanwhile.

## When displays are not steady

**The rule:** what the kernel reports is noted at once. What the user sees follows from comparing the set that is lit with the set that should be, at a moment when it matters.

| Case | What happens |
| --- | --- |
| A dock announces two monitors one after the other | Both are prepared at the same time. Two that are ready together are lit in one commit. Each takes its own workspaces when it is lit, straight from where they are, so none moves twice, however far apart the two come |
| The dock is unplugged and they vanish one after the other | A second loss while the first is held starts the 1.5 s anew for both. Then all go in one step, and nothing passes through the second monitor on its way |
| A monitor comes, goes and comes while it is being prepared | Nothing was lit and nothing had moved. The preparation goes on with the last state |
| A monitor drops the link when it wakes or changes its input | Held for 1.5 s. If it takes longer, its windows come over and go back when it returns: one movement each way |
| It drops the link **because we switched it off** | Not a change at all. While the screens are off, locked with the screens off, or the machine sleeps, the set is only noted. It is compared 5 s after the screens are on, or as soon as every monitor from before is back |
| It returns under another connector | [The same monitor](#which-monitor-it-is), so the same windows |
| The link fails later (`link-status` is `BAD`) | Its mode is set again on that display alone. Windows and apps hear nothing |

The 500 ms, 1.5 s and 5 s are starting values without a measurement behind them, in one place in the code and in no settings. 2A logs how long each link takes and how long each loss lasts, and the owner's monitor and dock decide.

## Which monitor it is

By **maker, model and serial** from the EDID. The connector only decides when those do not.

1. One known monitor fits: that is it, whatever socket it is in.
2. Two that are alike, without a serial or with the same one, as cheap monitors have: the connector they were on last, with the path through the dock (`PATH`, for monitors behind one cable).
3. Neither was on that connector: the one that left last. If both are new here, in the order of their connectors. Swapping them by hand in Settings is remembered with their connectors.
4. No EDID at all: the connector. A laptop's own panel is always the panel.

The model's `OutputId` follows from this: **the same monitor has the same number for as long as the session lasts.** Pins and homes need nothing more. It is a pure function from what is known and what was found, and `[[display]]` in the settings is matched by it as well.

**Places.** Each display's place is kept as it was set. When one is missing, the others close up so that they touch. The desktop begins at 0, 0, as X11 needs, so a display that comes on the left shifts the numbers of all others. That is a change of place only, which no Wayland app hears.

## The displays that stay

**Rules that hold for every commit** (2A):

1. **A staying display is never named in another's commit.** Only displays that are lit together share one.
2. Commits that set a mode are sent with `NONBLOCK`, from the `display` thread, which lives as long as the change does. If a driver refuses that flag for a modeset, the same commit goes out blocking, from that thread. The main thread waits for neither.
3. Frames of a lit display name its CRTC and planes and no connector. A probe holds the kernel's lock on the connectors while it reads the EDID (`drm_helper_probe_single_connector_modes`), and a frame that needs that lock would wait for the monitor's answer. Smithay's `page_flip` is right in this. A change of HDR metadata waits until the probe is done.
4. Nothing a staying display draws with is freed or made again: buffers, textures, blur, wallpaper.

Smithay does it differently today: `initialize_output` and the first commit of an output run on the caller's thread and block, `clear` too, and a refusal makes it send new frames to all displays and then give all of them other buffers (`backend/drm/output.rs`, `surface/atomic.rs`). Its comment says that `amdgpu` can fail with `NONBLOCK` there, so
the other way stays. The scanner of `smithay-drm-extras` probes every connector. So 2A drives this part itself, with patches in the fork's queue.

**When the driver refuses** (not enough bandwidth, no free pipe), in this order, each tried with `TEST_ONLY`:

1. The staying displays give up their overlay planes, by an ordinary frame each. Tested **without** `ALLOW_MODESET`: if that passes, the kernel guarantees that nothing is seen of it, as far as the driver knows (`drm_mode.h`).
2. The new display gets its next lower rate, then its next smaller mode.
3. It stays dark, and a notification says so and opens the display settings.

A staying display never gets another mode, rate or buffer format for the sake of a new one. That is the user's to choose.

**When a driver touches them anyway.** With `ALLOW_MODESET` a driver may add other displays to a commit. The kernel knows which and does not tell: "Should add affected_crtc mask to the ATOMIC IOCTL as an output so compositors know what's going on" is a `FIXME` in `drm_atomic_check_only`. **So a test commit says whether it is possible, never whether it is seen.** From the drivers' sources (Linux master, 2026-12-24):

| | When | What it is |
| --- | --- | --- |
| Intel | the core display clock has to change and the chip cannot do that in steps, `intel_cdclk.c` | all pipes off and on |
| Intel | two monitors on one DisplayPort link, and compression has to go on, `intel_dp_mst.c` | the displays behind that dock, not the panel |
| AMD | nearly every modeset, `amdgpu_dm.c`, `do_aquire_global_lock` | the check waits for the frames under way on all displays. A wait, not black, and on the `display` thread |
| Apple, NVIDIA | not known | the first run on hardware says |

It is found out by its effect: the staying display's flip comes more than one refresh late, or its next commit is refused with `EBUSY`. The report then names the driver, the connector and the length of the gap. Meanwhile **the last frame stays, if the hardware shows anything,** and motions go on by the clock, so the first frame afterwards is where the motion would be. Nothing is dimmed or faded to cover it.
Two monitors lit in one commit are the one thing that makes it rarer.

## Lid, sleep, and no display at all

* **Lid closed with a monitor:** the panel goes at once, without the wait. Its workspaces move first and then it is switched off. **Opened:** it is known, with its mode and wallpaper, so nothing is probed and it is lit in one step.
* **Lid closed without one:** `power.lid`, which suspends. No set changes and nothing moves.
* **Lid closed and cable pulled, in any order:** either way the end is "no display". The machine suspends, and the windows are still at home.
* **Sleep:** the lock is on every display first (2K). On waking, the panel is lit with the lock. The set is compared when every monitor from before is back, or after 5 s. A new monitor at the office and none from home is one step, not two. The lock is on each display from its first frame.
* **The last display goes:** the windows stay on an output nobody sees, which 1A has, with their sizes. Clients keep the last `wl_output` until there is another: some toolkits cannot live with none (Qt makes one up). Nothing is drawn, callbacks come once a second. The next display takes everything over, and homes still hold.
* **The compositor starts without a display** and waits. No shell, no apps from autostart, until there is one.

## Apps

**The order for a new display:** the shell gets its `wl_output` in step 3, all others when it is lit (`create_global_with_filter`). **For a window that changes display:** first `enter` of the new, then the new scale, then `configure` with size and bounds, then `leave` of the old. So a surface is never on none, and no toolkit falls back to scale 1 in between.
**For a display that goes:** `leave` everywhere, then the global is disabled, and removed 10 s later. A client that binds it in that moment would otherwise be ended for a mistake it did not make.

* **One change, one `configure`** for a window, and none for one whose size and state are the same.
* **An app that answers late or with the wrong size** is drawn as in [tiling.md](tiling.md#what-is-drawn-while-windows-change-size): stretched for 1 s, then cut off.
* **X11.** Xwayland hears of the outputs like any client and tells RandR. Windows get their new place after that, so no program places a menu by an old screen. The primary output is the one in the settings and never a new one.
* **The scale for X11 stays while an X11 window is open,** also when the display with the largest scale goes. It is chosen anew when the last one has closed. X11 programs read it once, and a change makes them half or twice as large.
* **A display lease** (a headset) is not a display: `non-desktop` connectors are left out from step 1.

**Mirroring** is in scope, since Super+P has it. A mirror is a second picture of the primary display, scaled to fit with black at the sides. It is no output in the model and to no app, so switching it on or off moves nothing. It draws at its own rate from the same scene. A projector is remembered like any monitor, with `use` in its [`[[display]]`](settings.md#displays): `"extend"`, `"mirror"` or `"off"`. The only display there is is always on.

## Two graphics cards

* **The displays of the other card cannot be disturbed by the kernel:** another device, other locks, other commits. What they share is our main thread, so rule 2 matters there as well.
* **A display on a card that sleeps** opens it in step 3, on the `display` thread: context, shaders, the test pattern for copies ([Two GPUs](../ARCHITECTURE.md#two-gpus)). Here the limit of 500 ms does not hold, since without a context there is no frame. The display is dark for longer and nothing else waits.
* **The windows it will get are copied there before it is lit,** or the first frame with them would wait for all copies at once.
* **When its last display goes** the card stays open for 10 s, which is longer than the wait, and is then closed.
* **A card that goes itself** (an external one, a driver that fails): its displays go without a wait. Pictures that were only there come again from the clients' buffers.

## The model

What `dwerg-layout` gets, and who adds it:

* **`Command::SetOutputs(Vec<Output>)`**, all displays there are, in place of `SetOutput` for a new one and `RemoveOutput` (1A). One command, one row of changes, each window in it at most once. The first of them is the primary one while the rules' own is not there, so a new primary needs no second command.
* **`OutputId` means a monitor** and not a connection (1A).
* **Homes** (2T): a field of a window and a function in `homes.rs`, with no new command and no new change.

The compositor's side is one small machine for each connector (`dark`, `preparing`, `lighting`, `lit`, `held`) without a clock or a device in it: it gets events with their time and says what to do and when to ask again. The tests run it by the thousand.

## Budgets and tests

`budgets/2T.toml`:

| | Budget |
| --- | --- |
| Frames a staying display misses because of a change, and commits that set a mode and name it | 0, 0 |
| Time the main thread is held in one piece by a change | 1 ms |
| Sizes sent to a window for one change of the set, and for a change that leaves its size as it was | 1, 0 |
| Movements of a window from one set to the next, however many events led there | 1 |
| Movements and sizes when a display is back within the wait | 0, 0 |
| Frames of a new display without wallpaper or panel, when both were ready in time | 0 |
| From the probe's answer to the commit that lights the display | 500 ms at most |
| From its flip to the frame with its windows | the next frame |
| Windows lost, or drawn on no display or on two | 0 |
| Framebuffers and buffers more after 1,000 changes than before | 0 |

**The model and the machine,** by random with a virtual clock, 10,000 rows of events in CI: displays that come, go, change size and scale, in any order and at any distance in time, with windows opened, moved, closed and tiled in between, in the three ways of `workspaces.displays` and with each layout.

* No window is lost, each is on a display that is there, and none is outside its reach.
* After any row that ends with the first set, every window the user left alone has its first rectangle, state, workspace and place in the order.
* No window moves twice in one change, and none while a hand is down.
* Any mix of alike monitors gives each number to one monitor.

**The desktop,** `tests/desk/displays.rs`, with the headless backend, which gets a time for a probe and for a link:

* A film of both displays from one run: connect, disconnect, and a loss of 0.2, 1.4 and 1.6 s, with a client that animates on the staying one, whose pictures are the same as without the change.
* A row for each line of the two tables [in progress](#what-is-in-progress) and [not steady](#when-displays-are-not-steady).
* A shell that answers after 0, 400 and 600 ms and never.
* A client that logs what it hears: the order above, one `configure`, never on no output. An X11 client, with the largest scale going away.
* The last display goes and comes, with ten clients.
* A backend that refuses modes: the steps of [a refusal](#the-displays-that-stay), and the staying display's frames count on.

**In the VM,** on the real path through the kernel, `dev/vm/displays`. `vkms` has had connectors that can be connected and disconnected through configfs since Linux 6.19 (`connectors/*/status`). Three connectors, real clients, the overview opened and swiped by `uinput`, and 2,000 random changes at distances of 0 to 0.3 s, with the waits shortened to a tenth, which is about five minutes.
The staying display's flips are counted by their sequence numbers, against a run without changes on the same machine. Beside it a real suspend with the connector changed while it sleeps.
**What `vkms` cannot say:** its connectors have no EDID, so identity is given by the test, through the backend. It trains no link and never touches a staying display. That is seen on hardware only.

**By hand, on the MacBook with the owner's monitor and dock,** a list in the report of 2T, with an animation and once a game on the panel, filmed by a phone at 240 frames:

1. Cable in and out, ten times. Dock in and out. The monitor's own power button and its input switch.
2. Lid closed and opened with the monitor, then lid and cable in both orders.
3. Sleep with the monitor and wake without, and the reverse.
4. The screen left to switch off by itself for ten minutes.

`dwerg-session report` lists for each change: the probe, the preparation, the link, gaps on staying displays, and movements. On the g815, 2R does the same with the display of the second card.

### Against GNOME

A scenario `displays` in [the lab](../LAB.md), in a VM of its own with a `vkms` card as above, the same for both desktops: two windows on the display that goes, one of them maximised, one on the staying display that animates. Out, 5 s, in, 5 s, then out and in within 1 s, then two displays 300 ms apart.

| Measured | How |
| --- | --- |
| From the connector's change to the first good frame of the new display | the first flip whose picture has wallpaper, bar and both windows at their places and does not change for a second |
| Gaps and black frames on the staying display | the flip tracepoint, and the pictures `labd` reads |
| How often each window moved, and how often it was resized | a client that logs `enter`, `leave` and `configure` |
| Whether each window is back at its rectangle | the picture before against the one after |

No link is trained there, so both look faster than on a desk. The comparison is what counts. On hardware GNOME's own figures come from the g815, where the lab may run it.

## Who builds it

**2T, a package of its own,** after 1C and 1F: `crates/dwerg-comp/src/output`, `crates/dwerg-layout/src/homes.rs`, and the tests above. It was a word in 2A, half a line in 2C and nobody's as a whole, which is how it becomes what GNOME has. The owner's first login waits for it, since he docks every day.

* **2A** gives the kernel's side: probing one connector, lighting displays without touching others, the refusals, what a driver did, in the report.
* **1F** makes the nodes of an output and loads a wallpaper before the output is in the model. **1D**'s shell makes a panel for an output that has no workspaces yet.
* **2C** keeps Super+P and output management for other programs, which go through the same machine. **2K** tells it of lid, sleep and screens that are off. **2O** has X11's order and scale, **2R** the second card, **4E** the homes after a login.

What 1A, 1C and 2A must have for this, so that nothing is written twice:

| | |
| --- | --- |
| 1A | `SetOutputs` with the whole set, the first being the primary one if the rules' is not there. `OutputId` is a monitor's for the session. `SetOutput` only changes one that is there |
| 1C | `State::set_outputs` with the whole set in place of `add_output` and `remove_output`. Maker, model and serial in `OutputInfo`, and the matching as a function. A global is disabled first and removed later, and the last one stays. `enter` before `leave` |
| 2A | No modeset and no probe on the main thread, none that names a staying display, from its first commit on |
