# Displays that come and go

Requirement 12 of [`VISION.md`](../VISION.md): connecting and disconnecting a monitor is smooth. This says what happens from the kernel's event to the last window in its place,
and which package builds what. Drawing, scanout and the plan of frames are in [`ARCHITECTURE.md`](../ARCHITECTURE.md#from-a-finger-to-the-screen).

## In short

* **A display that stays is not touched.** No commit for another display names it, nothing it draws with is made anew, and the main thread waits for no probe and no modeset.
  Where the kernel makes the staying display wait, only its picture stands still: apps, input and the time of motions go on.
* **A new display is prepared in the dark** and lights up with its wallpaper and panel. Its windows are there on the next frame.
* **All displays change in one step.** The model gets the whole set at once, so a window has one old place and one new one.
* **Every window has a home.** It is remembered when its display goes and used when that display returns, unless the user has said something else since.
* **A display that vanishes is held for 1.5 s** before anything moves, or until somebody presses a key for it. One that comes needs no wait, because it takes only what is its own.
* **Nothing moves under a hand** that drags or swipes, and what is lost while the screens are off or the machine sleeps is only looked at afterwards.
* **Fixed workspaces keep their count and their numbers,** whichever display goes.
* **No display is ever lit with a window in its first picture,** and none with a picture from before the lock.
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
| 5 | The first frame is drawn, wallpaper and panel and [never a window](#the-lock), and goes out **in the commit that sets the mode.** No display lights up black, and one that is [turned](settings.md) is so in this picture | main draws, `display` thread commits |
| 6 | The flip event: the display is lit. Now the model gets [the new set](#the-model), its workspaces go there, and each window hears of its new scale and size, once | main |
| 7 | The next frame shows the windows, those of another size or scale stretched until they answer, as [with every command](tiling.md#what-is-drawn-while-windows-change-size), 1 s at most | main |

* **Why the windows wait for the flip:** setting up a link takes from a tenth of a second to a few. Until the light is on, a window that has left would be nowhere. So it stays where it is, usable, and changes display in one frame.
* **The limit is 500 ms** for step 3. After it the display is lit with what there is. Without a wallpaper it shows the background colour of the theme and the wallpaper fades in. Without a panel its room is already kept, so no window moves when it comes, and it fades in. The display is in use either way.
* **What the staying displays see:** a workspace that is shown there and belongs to the new one leaves by the normal switch, sideways, to the one shown there last. One that is not shown leaves unseen.
* **The first display of a session** goes the same way with a limit of 5 s, since the shell is only being started then and there is nothing else to look at. There is one, so that a shell that does not come leaves no dark screen. **At login the first display waits 500 ms like every other one**, unless the session begins locked: its first picture has no bar, which comes in the light, and a wallpaper that takes longer fades in over its colour. Every other display waits 500 ms also then, and none waits for a shell whose process has ended.
* **The displays that a session begins with** are in the backend's order, whichever is lit first: the built-in one is the primary one unless the settings name another. That order stands once each of them is lit or stays away, and one that comes later is behind them.
* **While the session is locked** the new display shows [the lock](#the-lock) and nothing else.

### Who says what

The backend knows the kernel, and the compositor knows what a picture is. For a display that comes they say this to each other, on the main thread, and neither waits for the other in a call:

| | Who | What |
| --- | --- | --- |
| 1 | backend | `State::output_comes(info)`: a mode has passed the test, the buffers are there, here are its size, scale and device. It is in no list of outputs yet |
| 2 | compositor | makes its nodes, tells **the shell alone** of the output, and draws once the wallpaper and the panel are there, at the latest 500 ms after it heard of the display first |
| 3 | compositor | `Backend::light(output, Some(frame))`, "ready with this one", or `None`, "go without", which lights it black. The second is for a frame that cannot be made: one without wallpaper or panel is still a frame |
| 4 | backend | hands it to the `display` thread with the mode |
| 5 | backend | `State::set_outputs` with the display in it, when the kernel says that it is lit. Now the model has it, and apps see its `wl_output` |

* **The mode is refused when it is set:** the next one is tested, and 1 comes again with another size. What was drawn for the last one is void, and what does not depend on the size, as the panel, stays. The 500 ms still count from the first time, but the kernel can take most of them to refuse a mode, so each new one has 150 ms at least.
* **It takes no mode, the cable is pulled, or another session gets the card:** `State::output_stays_away(output)`. The compositor takes the output from the shell and gives back nodes, buffers and the timer. It says `light` for it no more, and one that is under way does nothing.
* **The lock comes in between.** The compositor locks, tells the backend with `Backend::lock`, and says `light` again for each display that was ready, with the lock's picture or a black one until that has drawn. The backend drops the first picture. One that its thread has already is compared by its number right before the commit, as every frame is, and the mode is set with black in place of an old one.
  Only a commit the kernel already has shows the old one, and there is no window in it.
* **A display that is held** comes with the same number and in the same way. Its windows are still in the model, and 3 leaves them out. If the wait for it ends while it is on its way, the model gives it up, and it goes on as one that is new. When it comes in another mode, neither the model nor any client hears of that before it is lit, for it may still stay away. Its first picture then has the wallpaper stretched to the new size and no panel, which fades in as one that is late.
* **The driver does not take the picture** though it takes the mode: it is asked once more with a black one, and only then is the mode refused.
* **Staying displays** take no part. Drawing the first picture is one frame more on the main thread. When a staying display has a frame planned, it is drawn right after that one, where there is the most room, or after 50 ms if none comes, and the rest is on the `display` thread. The GPU's part of it is in the plan like a frame, and for 500 ms the new display's frames take only what the others [leave](../ARCHITECTURE.md#from-a-finger-to-the-screen). How much room its next frame needs is known from the first picture, which was as large.
* **No first picture** is asked for a display that comes while the screens are off, nor for one that is lit again in its place. They are lit by the other rules.

## A display goes

1. **For 1.5 s nothing moves.** The windows stay in the model where they are, on a display that is not lit. Their apps go on getting frame callbacks by the clock at the old rate, so a video or a game does not notice a link that drops for a second. Nobody is told of a new size.
2. If it is back by then, it is lit like any other, wallpaper and panel first, with its windows on the next frame. Nothing has moved and no app has heard anything.
3. If not, the model gets the new set, and [the table below](#where-workspaces-go) says where everything goes: to the primary display, or if that is the one that went, to the one beside it.

**The wait ends early** as soon as somebody uses what is on the dark display, since they cannot see what they do:

* a key pressed while a window there has the focus, a movement or a click of the pointer while it is there, a new window that would open there,
* the overview, Alt+Tab, a click in the dash on a window there, or the number of a workspace there.

Text goes to the window it was meant for. A shortcut that acts on the window, such as Super+Q, only ends the wait and does nothing else: the window comes into view, and the next press is for it. A [game](../ARCHITECTURE.md#games) that has locked the pointer goes on getting its keys and movements without ending the wait,
because that is where a move costs the most and no click can land elsewhere. The desktop's shortcuts end it there too.

**All waits together last 3 s at most,** counted from the first loss, however often displays come and go meanwhile. There is no wait when the reason is known: the lid, "off" in Settings, Super+P, or a graphics card that is gone.

### Where workspaces go

"The other display" is the one that takes over. The *numbers* are the workspaces that Super and a number reach.

| `workspaces.displays` | The primary display goes | A secondary one goes | The count |
| --- | --- | --- | --- |
| `"primary"`, the default: numbers on the primary display, one workspace without a number on each other | All numbers go over whole, in their order, and the other display is the primary one meanwhile. It shows the number that was shown. Its own single workspace ends, and its windows join that number, where they already are on the screen | Its single workspace ends, and its windows join the number that is shown | the same, fixed or dynamic. Super+1 to 9 mean what they meant |
| `"together"`: each number is on all displays at once | Windows join the same number on the other display | the same | the same, fixed or dynamic |
| `"separate"`, a fixed count: each number is on one display, by its pin or else the primary one | All its numbers go over whole and take their place by number among those that are there | the same | the same. Super+1 to 9 mean what they meant |
| `"separate"`, dynamic: each display counts its own | Its workspaces go over whole, behind those of the other display, so that those keep their numbers and a swipe under way its count. The empty one at the end stays the only one | the same | each display's own, longer meanwhile |

* **What the other display shows** stays as it was, unless the focus was on the one that went or the table says so: then it switches to that workspace, sideways, because the user was working there.
* **A window that joins** a tiled workspace enters it as a new one would.
* **Another display becomes the primary one,** by the settings: with `"primary"` the numbers go over to it, and its own workspace goes to the one that was it. Nothing moves in the other two modes.
* **With nine fixed workspaces** there are nine before, during and after, in all three modes, empty ones included.

### Where they go when it returns

| `workspaces.displays` | Goes back | Opened meanwhile |
| --- | --- | --- |
| `"primary"`, the primary one was gone | all numbers, whole. The windows of the other display's own workspace leave them again and are on it as before | goes along with the number it was opened on |
| `"primary"`, a secondary one was gone | the windows with a [home](#what-returns-and-what-the-user-changed-meanwhile) there, to its single workspace | stays: it was opened on a workspace of the display that stayed |
| `"together"` | the windows with a home there, on the same number | stays on the display it was opened on |
| `"separate"`, fixed | the numbers whose pin names it, whole, also empty ones, and those without a pin if it is the primary one | goes along with the number it was opened on |
| `"separate"`, dynamic | the workspaces that came from it, whole. If the user has emptied them all, it gets a new one | goes along with the workspace it was opened on |

One rule is behind all of it: a workspace that was moved whole takes everything in it back, and one that was dissolved takes back what it had.

## What returns, and what the user changed meanwhile

When a display goes, each window on it gets a **home**: display, workspace, place in the order, rectangle, the rectangle behind maximised or fullscreen, and state. So does each window of a workspace that ends because the primary display went, though it stays where it is. A window that has one already keeps it, so two displays that go one after the other lose nothing. A workspace that moves has a home too, the display. When the display returns:

| Meanwhile the window was | Then |
| --- | --- |
| left alone | back as it was, to the pixel, whatever it was cut down to on the smaller screen |
| moved or resized on its visiting workspace | it goes back with the workspace, keeps the size the user gave it, and the same relative place in the free area |
| maximised, tiled, made fullscreen or minimised, or the reverse | it goes back in its new state. The old rectangle is the one it restores to |
| moved by the user to another workspace | it belongs to that one from then on, and its home is forgotten |
| closed | nothing. In a tiled workspace the others have closed up |
| opened meanwhile | [the table above](#where-they-go-when-it-returns) |

* **A workspace the user moves to another display** has that as its new home.
* **What the returning display shows** is the workspace it showed when it went, or, if the user has gone to another of its workspaces since, that one.
* **The focus stays with its window,** and so the display in use may change. The pointer never jumps when a display comes.
* **A number that leads to another display takes the pointer along,** to the same relative place, unless a hand holds something. That is with `"separate"` and a fixed count alone, and it is so that the next app opens where the user went. In the other modes the pointer stays, as in GNOME.
* **A monitor nobody knows** gets an empty workspace. Nothing goes there by itself.
* Homes are written with the windows' places, by the monitor's identity, so they survive a login (4E).

**With layouts.** A workspace the user gave a layout keeps it. Else it takes that of the display it is on, and the one it had is kept, as [tiling.md](tiling.md#between-workspaces-and-displays) says. In dwindle and scrolling a home is the arrangement, whose shares know no pixels.
While a display is held it counts as there, so no layout changes for a link that drops.

### What is in progress

| | On the display that goes | On one that stays |
| --- | --- | --- |
| Fullscreen game or video | goes on drawing while it is held. Then it is fullscreen on the display its workspace goes to, with one new size. It is never made a window. A game keeps its GPU | untouched, scanout included |
| Focus | stays with its window, and the first key pressed for it ends the wait | stays |
| Pointer | stays while the display is held. Then it goes to the display that takes the workspaces, at the same relative place | stays |
| Popup or menu | an app's gets `popup_done` when its window moves, the shell's closes with the reason `desktop` | stays open |
| Drag of a window or of an object | goes on at the pointer's new place, in one step with the other windows there, which nobody sees until then | goes on. What is to move waits until the button is up |
| Border being pulled | goes on at the window's new place | goes on, and the change waits for its end |
| Swipe | ends as if the fingers were lifted | goes on, and the change waits for its end |
| Overview | stays open, and the previews move in it by its own motion. A new display opens in it as well | stays open |
| Switcher, dialog, picker | opens again on the display in use, with its content | stays |

**A hand** is one of the compositor's own grabs: a window that is moved or resized, a border that is pulled, a drag of an object, a swipe, a preview dragged in the overview. A button that an app or a game has does not count, or one held in a game would block every change for as long as it is held. An app's popup does not either.
It holds up the change of the model only. Preparing and lighting a display goes on meanwhile: it has its wallpaper and its panel, and apps, windows and the pointer have it once the hand has let go. A lock takes the hand off everything.

## When displays are not steady

**The rule:** what the kernel reports is noted at once. What the user sees follows from comparing the set that is lit with the set that should be, at a moment when it matters.

| Case | What happens |
| --- | --- |
| A dock announces two monitors one after the other | Both are prepared at the same time. Two that are ready together are lit in one commit. Each takes its own workspaces when it is lit, straight from where they are, so none moves twice, however far apart the two come |
| The dock is unplugged and they vanish one after the other | A second loss while the first is held starts the 1.5 s anew for both, within the 3 s for all waits together. Then all go in one step, and nothing passes through the second monitor on its way |
| A monitor comes, goes and comes while it is being prepared | Nothing was lit and nothing had moved. The preparation goes on with the last state |
| A monitor drops the link when it wakes or changes its input | Held for 1.5 s. If it takes longer, its windows come over and go back when it returns: one movement each way |
| It drops the link **because we switched it off** | Not a change at all. While the screens are off, locked with the screens off, or the machine sleeps, a loss is only noted. **Losses** are looked at when every monitor from before is back, 5 s after the screens are on, when the session is unlocked, or at the first thing done on a dark display, whichever is first. A display that is **there** is lit at once, known or new |
| It returns under another connector | [The same monitor](#which-monitor-it-is), so the same windows |
| The link fails later (`link-status` is `BAD`) | Its mode is set again on that display alone, up to three times, and then its next one. The commit that does it also sets `link-status` back to `GOOD`, which the kernel leaves to the compositor. Windows and apps hear nothing |
| The connector says `non-desktop`, as a headset's does | It is kept as what it is and never lit |
| The session is not on the seat, or it goes in the middle of a step | What has not begun is thrown away. What the driver says while the card is another session's is no refusal. The displays that are there stay outputs, and are lit again when the session is back |
| The graphics card goes | The displays go with it. If it is the only one and does not come back within 10 s, that is logged and the session ends cleanly |

The 500 ms, 1.5 s, 3 s and 5 s are starting values without a measurement behind them, in no settings (`output/coming.rs` and `output/held.rs` in `dwerg-comp`). 2A logs how long each link takes and how long each loss lasts, and the owner's monitor and dock decide.

## Which monitor it is

By **maker, model and serial** from the EDID. The connector only decides when those do not.

1. One known monitor fits: that is it, whatever socket it is in.
2. Two that are alike, without a serial or with the same one, as cheap monitors have: the connector they were on last, with the path through the dock (`PATH`, for monitors behind one cable).
3. Neither was on that connector: the one that left last. If both are new here, in the order of their connectors. Swapping them by hand in Settings is remembered with their connectors.
4. No EDID at all: the connector. A laptop's own panel is always the panel.

The model's `OutputId` follows from this: **the same monitor has the same number for as long as the session lasts.** Pins and homes need nothing more. It is a pure function from what is known and what was found, and `[[display]]` in the settings is matched by it as well.

**Places.** Each display's place is kept as it was set. When one is missing, or has another size than when it was set, the others close up so that they touch, each moving no further than it has to. One without a place is to the right of all others. The desktop begins at 0, 0, as X11 needs, so a display that comes on the left shifts the numbers of all others. That is a change of place only, which no Wayland app hears.

## The displays that stay

**Rules that hold for every commit** (2A):

1. **A staying display is never named in another's commit.** Only displays that are lit together share one.
2. **While a mode is being set, nothing that takes the kernel's modeset locks runs on the main thread.** That is from the first test that allows a modeset until the kernel is done. The mode is set by the `display` thread, and the commits of the staying displays on that card are made by a second one, `flip`. Both live only that long.
   `NONBLOCK` alone does not help. A blocking commit keeps its locks until the light is on, and with the flag the check still holds them, on `amdgpu` all of them, while it waits up to 10 s for the frames under way on every display (`drm_atomic_uapi.c`, `drm_mode_atomic_ioctl`; `amdgpu_dm.c`, `do_aquire_global_lock`). A staying display's flip that asks for one of them waits inside the call, whatever flag it has itself.
   So the picture on the glass can stand still for that time. **That gap is accepted, measured and reported.** Clients, input and the time of motions go on:
   * Each staying display has one frame with that thread at most, and the next is drawn when that one is in. So the first picture after a gap is the one drawn at its beginning, and the second is where the motion is by then.
   * Frame callbacks come by the clock at the display's rate meanwhile, as on a display that is held.
   * No `TEST_ONLY` for planes either, since it takes the same locks. The last assignment the driver has taken stays, and what does not fit it is composited.
   * Framebuffers are let go with `DRM_IOCTL_MODE_CLOSEFB`. `RMFB` takes every lock when the buffer is still on a plane (`drm_framebuffer.c`, `atomic_remove_fb`).

   The mode itself still goes out with `NONBLOCK`, which on other drivers frees the locks early. If a driver refuses the flag for a modeset, the same commit goes out blocking.
3. Frames of a lit display name its CRTC and planes and no connector. A probe holds the kernel's lock on the connectors while it reads the EDID (`drm_helper_probe_single_connector_modes`), and a frame that needs that lock would wait for the monitor's answer. Smithay's `page_flip` is right in this. **What needs that lock waits until the probe is done:** HDR metadata on every driver,
   and on `amdgpu` also a switch of VRR and a change of the colour pipeline of the CRTC, for which the driver adds the connector by itself (`amdgpu_dm.c`, `amdgpu_dm_atomic_check`, `drm_atomic_add_affected_connectors`). The frame goes out without the change.
4. Nothing a staying display draws with is freed or made again: buffers, textures, blur, wallpaper.
5. **Before a commit is handed to the kernel, the thread that does it looks at the lock once more** ([The lock](#the-lock)).

Smithay does it differently today: `initialize_output` and the first commit of an output run on the caller's thread and block, `clear` too, and a refusal makes it send new frames to all displays and then give all of them other buffers (`backend/drm/output.rs`, `surface/atomic.rs`). Its comment says that `amdgpu` can fail with `NONBLOCK` there, so
the other way stays. The scanner of `smithay-drm-extras` probes every connector. So 2A drives this part itself, with patches in the fork's queue.

**When the driver refuses** (not enough bandwidth, no free pipe), in this order, each tried with `TEST_ONLY`:

1. The staying displays give up their overlay planes, by an ordinary frame each. Tested **without** `ALLOW_MODESET`: if that passes, the kernel guarantees that nothing is seen of it, as far as the driver knows (`drm_mode.h`).
2. The new display gets its next lower rate, then its next smaller mode. The same when a mode passes the test and fails when it is set: none is tried twice, and the report says which failed.
3. It stays dark, and a notification says so and opens the display settings. It is tried again when it is plugged in anew, when its settings change, or when another display goes and leaves it room.

A display for which there is no pipe waits, and is prepared as soon as one is free.

A staying display never gets another mode, rate or buffer format for the sake of a new one. That is the user's to choose.

**A mode from the settings** is tried before all others. The size counts first, then the rate to half a hertz, and without a rate it is the highest of that size. If the monitor does not have it or the driver refuses it, the best mode is next, as if nothing was said, and it is tried again only when the settings change. The display goes and comes for it as one whose link dropped, so its windows stay. When the settings change, only the displays whose own mode or rate is said to be another one are set again. A new twin never takes what is said of the one that is there.

**One that the settings put out** goes when another one is lit, without the wait. If all are put out, or the others go, the first of them is lit all the same.

**A set that somebody tries** (`State::try_displays`, `output/tried.rs`) is all or nothing: a program that arranges displays, or a new mode with its question. It counts before the settings until those say something else of a display that is there, or the session ends. Only the layout of windows stays the settings'.

1. What no monitor lists is refused at once, and so is a set that uses no display.
2. The driver is asked for all displays together, in one commit with `TEST_ONLY` on the `display` thread, since that takes the kernel's modeset locks. If it says no, it is asked once more with the staying displays without their overlay planes. Nothing is lit or dark for it. With displays on two GPUs it is one commit for each.
3. Then each display changes in its own turn, as for the settings. If one refuses its mode or gets no pipe, all go back to what was there before.

So most refusals come before anything is dark. **These can still go black, and come back:** a driver that says yes in the test and no when the mode is set, a link that does not hold the mode, and a second GPU that refuses after the displays of the first have changed. A display with no mode said is only asked for its best one, though a lower one would be tried when it is lit.

**When a driver touches them anyway.** With `ALLOW_MODESET` a driver may add other displays to a commit. The kernel knows which and does not tell: "Should add affected_crtc mask to the ATOMIC IOCTL as an output so compositors know what's going on" is a `FIXME` in `drm_atomic_check_only`. **So a test commit says whether it is possible, never whether it is seen.** From the drivers' sources (Linux master, 2026-12-24):

| | When | What it is |
| --- | --- | --- |
| Intel | the core display clock has to change and the chip cannot do that in steps, `intel_cdclk.c` | all pipes off and on |
| Intel | any modeset of a monitor that shares a DisplayPort link with others, as behind a dock or in a chain, `intel_dp_mst.c`, `mst_connector_atomic_topology_check` | the other monitors on that link are set anew as well, not the panel |
| AMD | a modeset of a monitor that shares a DisplayPort link with others whose picture can be compressed (DSC), `amdgpu_dm.c`, `add_affected_mst_dsc_crtcs` | those others are set anew as well |
| AMD | nearly every modeset, `amdgpu_dm.c`, `do_aquire_global_lock` | every lock is taken and the frames under way on all displays are waited for. Flips of staying displays wait with it: a picture that stands still, not black |
| Apple, NVIDIA | not known | the first run with two displays on hardware says. The one of 2026-12-25 lit only the panel of an M4 laptop |

It is found out by its effect: the staying display's flip comes more than one refresh late, or its next commit is refused with `EBUSY`. The report then names the driver, the connector and the length of the gap, and whether the picture stood still in the call or the display was set anew. **The last frame stays, if the hardware shows anything,** and motions go on by the clock. Nothing is dimmed or faded to cover it.
Two monitors lit in one commit are the one thing that makes it rarer, above all behind a dock.

## The lock

An unlocked desktop must not be seen on a locked machine, and a display that changes is where it can slip through: a frame drawn before the lock and committed after it, a picture that is still on a pipe, a display that lights up when the machine wakes. Four rules, for 2A, 2K and 2T:

1. **A commit that sets a mode never carries a window.** Its picture is wallpaper and panel, or the lock. The windows come with the next frame, also on a display that was held. So a commit the kernel already has when the lock comes cannot show one.
2. **Locking throws away every picture of the session that is waiting:** the prepared frame of a new display and the copies of windows made for it, frames that wait for the `flip` thread, and what a held display had last. It also raises a number that each frame carries from the moment it is drawn. The thread that hands a commit to the kernel compares it as the last thing before the call and drops the frame if it is older.
3. **A held display's pipe is switched off by the lock.** In the kernel it goes on with its last picture, and a driver may light it again by itself: Intel's trains a link anew that comes back and sets the mode with what is on the pipe (`intel_dp_link_training.c`, `intel_dp_retrain_link`).
4. **The session counts as locked for logind and for suspend when every pipe that is on shows the lock.** Dark, prepared and held displays are not waited for, only the commit that switches a held one off, and a display whose mode is being set counts as on. After a sleep the kernel restores each pipe with the picture it had (`drm_atomic_helper_resume`), so one that was forgotten would light up with it.
   logind waits 5 s by default (`InhibitDelayMaxSec`) and then goes on; what can be seen then is a wallpaper and a panel, by the first rule.

| A lock while the connector is | What happens |
| --- | --- |
| `dark` | nothing. Its first picture will be the lock's |
| `preparing` | the prepared frame is thrown away, and the preparation goes on for the lock, or its plain screen until the lock has drawn |
| `lighting`, and the commit is not in the kernel yet | the same, by the number |
| `lighting`, and the kernel has it | wallpaper and panel for one refresh, then the lock, whose frame is ready by then |
| `lit` | the lock on the next frame. One that waits behind another display's modeset is dropped, and the lock's takes its place |
| `held` | its pipe goes off. If it returns, it goes through `preparing` like a new one, with the lock. The windows stay in the model, and the loss counts from [the unlocking](#when-displays-are-not-steady) |

Unlocking does not need this: a lock that is shown for a frame too long tells nobody anything.

## Lid, sleep, and no display at all

* **Lid closed with a monitor:** the panel goes at once, without the wait. Its workspaces move first and then it is switched off. **Opened:** it is known, with its mode and wallpaper, so nothing is probed and it is lit in one step.
* **The monitor's link drops while the lid is closed:** it is held like any other and the panel stays dark, so nothing moves for a moment without a link. When the wait is over the panel is the display, and 3 s after the loss the lid counts as [alone](../ARCHITECTURE.md#when-something-crashes). While all displays are off nobody looks, so it stays as it is. A lock leaves the wait without an end, so with one the panel is there at once, or when the displays go on again. A panel that was held when the lid closed is waited for no more.
* **A monitor on its way** counts as one that is there for what the lid does. If it stays away, the 3 s begin then.
* **Lid closed without one:** `power.lid`, which suspends, and again 30 s after a wake while it is still closed. No set changes and nothing moves.
* **Lid closed and cable pulled, in any order:** either way the end is "no display". The machine suspends, and the windows are still at home.
* **Sleep:** [the lock](#the-lock) is first on every display that is on (2K). On waking, each display that is there is lit at once with the lock, a new one at the office too, and takes what is its own. What is missing is [looked at later](#when-displays-are-not-steady), at the latest when the session is unlocked, so the user never sees windows move.
* **The last display goes:** the windows stay on an output nobody sees, which 1A has, with their sizes. Clients keep the last `wl_output` until there is another: some toolkits cannot live with none (Qt makes one up). Nothing is drawn, callbacks come once a second. The next display takes everything over, and homes still hold.
* **The compositor starts without a display** and waits. No shell, no apps from autostart, until there is one.

## Apps

**The order for a new display:** the shell gets its `wl_output` in step 3, all others when it is lit (`create_global_with_filter`). **For a window that changes display:** first `enter` of the new, then the new scale, then `configure` with size and bounds, then `leave` of the old. So a surface is never on none, and no toolkit falls back to scale 1 in between.
**For a display that goes:** `leave` everywhere, then the global is disabled, and removed 10 s later. A client that binds it in that moment would otherwise be ended for a mistake it did not make.

* **One change, one `configure`** for a window, and none for one whose size and state are the same.
* **An app that answers late or with the wrong size** is drawn as in [tiling.md](tiling.md#what-is-drawn-while-windows-change-size): stretched for 1 s, then cut off.
* **X11.** Xwayland hears of the outputs like any client and tells RandR. Windows get their new place after that, so no program places a menu by an old screen. A screen is there at the size its windows need, and [once more at its real pixels](../ARCHITECTURE.md#sizes-in-x11) when its scale is not the largest. Both come and go together, and no other window changes its size. The primary output is the one in the settings and never a new one.
* **The size of text for X11 stays while an X11 window is open,** also when the display with the largest scale comes or goes. It is chosen anew when the last one has closed. X11 programs read it once, and a change makes them half or twice as large.
* **A display lease** (a headset) is not a display: `non-desktop` connectors are left out from step 1.

**Mirroring** is in scope, since Super+P has it. A mirror is a second picture of the primary display, scaled to fit with black at the sides. It is no output in the model and to no app, so switching it on or off moves nothing. It draws at its own rate from the same scene (`output/mirror.rs`), and an app's pace is that of the primary display. A projector is remembered like any monitor, with `use` in its [`[[display]]`](settings.md#displays): `"extend"`, `"mirror"` or `"off"`. The only display there is is always on.

* **It comes** as any other, but waits for no wallpaper and no panel, since the primary display has them. Its first picture has no window in it either. When it goes, nobody waits for it.
* **From a mirror to a display of its own** it goes on as a mirror until its wallpaper and its panel are there, 500 ms at most. The other way round its windows go to the primary display at once, and are at home again afterwards.
* **It is locked, dark and lit** with the primary display. Without one to mirror, as with the lid closed, it is that itself. If all are to mirror, one of them does not.

## Two graphics cards

* **The displays of the other card cannot be disturbed by the kernel:** another device, other locks, other commits. What they share is our main thread, and that waits for neither card. Their frames stay on it, also while a mode is set on the other card.
* **A display on a card that sleeps** opens it in step 3, on the `display` thread: context, shaders, the test pattern for copies ([Two GPUs](../ARCHITECTURE.md#two-gpus)). Here the limit of 500 ms does not hold, since without a context there is no frame. The display is dark for longer and nothing else waits.
* **The windows it will get are copied there before it is lit,** or the first frame with them would wait for all copies at once.
* **When its last display goes** the card stays open for 10 s, which is longer than the wait, and is then closed.
* **A card that goes itself** (an external one, a driver that fails): its displays go without a wait. Pictures that were only there come again from the clients' buffers. **When it is back it is opened again** like one nobody has seen, as often as that happens, and its displays are the same monitors with the same homes. If something still has a file of the old one, the kernel gives it another number in `/dev/dri`, and it is opened under that.
* **A card that another program shows something on,** such as the splash of the boot, is asked for every 250 ms until that program lets go. logind gives the right to show something with the file or when the session gets the seat, does not try again, and does not say that it was refused.
  So a card that is not ours five times in a row while the session is on the seat goes back to logind and is taken anew. The first card keeps its context, since the apps draw with it: only what shows something is made again.
  Any frame or mode that the kernel refuses for that reason starts the count, since libseat can miss that the terminal was away and back.
* **A monitor that another session has just switched off can be asked too early.** It gives its EDID and not yet what its link carries, and i915 then lists only the modes of the slowest link: 1024x768 on the g815's 2560x2880. No event says when that is over. So a monitor whose list lacks the size that its EDID gives as its own is asked again for up to 2 s before it is lit.
* **Before another terminal is seen, the displays of a card without the text console go dark,** since nothing else takes the last picture off them. That works when the switch comes from our own keys, and at the end of the session. A switch from outside (`chvt`) has taken the card from us before we hear of it, so the last picture stays there until the session is back.

## The model

What `dwerg-layout` gets, and who adds it:

* **`Command::SetOutputs(Vec<Output>)`**, all displays there are, in place of `SetOutput` for a new one and `RemoveOutput` (1A). One command, one row of changes, each window in it at most once. The first of them is the primary one while the rules' own is not there, so a new primary needs no second command.
* **`OutputId` means a monitor** and not a connection (1A).
* **Homes** (2T): a field of a window and one of a workspace, and a function in `homes.rs` that runs inside `SetOutputs`, with no new command and no new change. 1A already gives workspaces away as [the first table](#where-workspaces-go) says.

The compositor's side is one small machine for each connector (`dark`, `preparing`, `lighting`, `lit`, `held`) without a clock or a device in it: it gets events with their time, the lock among them, and says what to do and when to ask again. The tests run it by the thousand.

## Budgets and tests

`budgets/2T.toml`:

| | Budget |
| --- | --- |
| Commits that set a mode and name a staying display | 0 |
| Frames a staying display misses because of a change, headless and with `vkms` | 0 |
| The same on hardware | the driver's gap, reported with its length. No budget: it is not ours |
| Calls that take a modeset lock on the main thread while a mode is set | 0 |
| Time the main thread is held in one piece by a change, also when the kernel holds its locks for 3 s | 1 ms |
| Sizes sent to a window for one change of the set, and for a change that leaves its size as it was | 1, 0 |
| Movements of a window from one set to the next, however many events led there | 1 |
| Movements and sizes when a display is back within the wait | 0, 0 |
| Frames of a new display without wallpaper or panel, when both were ready in time | 0 |
| From the probe's answer to the commit that lights the display | 500 ms at most |
| From its flip to the frame with its windows | the next frame |
| Windows lost, or drawn on no display or on two | 0 |
| Frames with a window in a commit that sets a mode, and frames from before a lock handed to the kernel after it | 0, 0 |
| Framebuffers and buffers more after 1,000 changes than before | 0 |

**The model and the machine,** by random with a virtual clock, 10,000 rows of events in CI: displays that come, go, change size and scale, in any order and at any distance in time, with windows opened, moved, closed and tiled in between, in the three ways of `workspaces.displays`, with dynamic workspaces and nine fixed ones. The layout is the free one here; 2S runs the same rows with its two.

* No window is lost, each is on a display that is there, and none is outside its reach.
* After any row that ends with the first set, every window the user left alone has its first rectangle, state, workspace and place in the order.
* No window moves twice in one change, and none while a hand is down.
* With nine fixed workspaces there are nine after every step, and Super with a number reaches the same one, whatever went.
* No wait is longer than 3 s, however the events lie, and none goes on after an input aimed at the dark display.
* A lock at any step: no frame from before it is handed over after it, and no windows in any commit that sets a mode.
* Any mix of alike monitors gives each number to one monitor.

The 10,000 rows are run by each part for itself: the waits (`output/held.rs`), the pipes (`dwerg-tty/src/displays/tests.rs`) and the model (`crates/dwerg-layout/tests`). All of it together, with hands, keys and locks, is run for 40 rows of 12 events in `tests/desk/displays/random.rs`.

**The desktop,** `tests/desk/displays.rs`, with the headless backend, which gets a time for a probe and for a link:

* A film of both displays from one run: connect, disconnect, and a loss of 0.2, 1.4 and 1.6 s, with a client that animates on the staying one, whose pictures are the same as without the change.
* A row for each line of the two tables [in progress](#what-is-in-progress) and [not steady](#when-displays-are-not-steady).
* A shell that answers after 0, 400 and 600 ms and never.
* A client that logs what it hears: the order above, one `configure`, never on no output. An X11 client, with the largest scale coming and going.
* The last display goes and comes, with ten clients.
* **A lock in each state of a connector,** by the six rows of [the table](#the-lock), and for each a suspend right after it. In no picture after the lock is a pixel of the session, except the one refresh the table allows, which has no window in it. With a backend that lights a held display again by itself.
* A backend that holds the commits of all displays for 0.1, 1 and 3 s while it sets a mode: a client on the staying display gets its callbacks and its keys in time, the pointer's place is right, and the second picture after the gap is where the motion should be.
* Super+Q, a letter, a pointer movement and a new window, each aimed at a display that is held; the same in a game that has locked the pointer.
* Both tables of [where workspaces go](#where-workspaces-go), a row at a time, with a window opened, moved and closed meanwhile.
* A backend that refuses modes: the steps of [a refusal](#the-displays-that-stay), and the staying display's frames count on.

**In the VM,** on the real path through the kernel, `crates/dwerg-tty/tests/vm`. `vkms` has had connectors that can be connected and disconnected through configfs since Linux 6.19 (`connectors/*/status`). Three connectors, real clients, the overview opened and swiped by `uinput`, and 2,000 random changes at distances of 0 to 0.3 s, with the waits shortened to a tenth, which is about five minutes.
The staying display's flips are counted by their sequence numbers, against a run without changes on the same machine. Beside it a real suspend with the connector changed while it sleeps.
**What `vkms` cannot say:** its connectors have no EDID, so identity is given by the test, through the backend. It trains no link, holds no lock for long and never touches a staying display. That is seen on hardware only.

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

* **2A** gives the kernel's side: probing one connector, lighting displays without touching others, the `flip` thread for the staying ones, the last look at the lock before each commit, the refusals, and what a driver did, in the report.
* **1F** makes the nodes of an output and loads a wallpaper before the output is in the model. **1D**'s shell makes a panel for an output that has no workspaces yet.
* **2C** keeps Super+P and output management for other programs, which go through the same machine. **2K** tells it of the lock, lid, sleep and screens that are off, and answers logind by [the fourth rule](#the-lock). **2O** has X11's order and scale, **2R** the second card, **2S** the same tests with its layouts, **4E** the homes after a login.

What 1A, 1C and 2A must have for this, so that nothing is written twice:

| | |
| --- | --- |
| 1A | `SetOutputs` with the whole set, the first being the primary one if the rules' is not there. `OutputId` is a monitor's for the session. `SetOutput` only changes one that is there |
| 1C | `State::set_outputs` with the whole set in place of `add_output` and `remove_output`. Maker, model and serial in `OutputInfo`, and the matching as a function. A global is disabled first and removed later, and the last one stays. `enter` before `leave` |
| 2A | No modeset and no probe on the main thread, none that names a staying display, from its first commit on. Commits that can come from another thread than the main one, and a number for the lock in each frame |
