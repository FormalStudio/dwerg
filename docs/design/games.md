# Game panel

A key over a running game opens a panel: how even the frames are, what this game is set to, and what was held back meanwhile. Package 3M.
What Dwerg does for a game by itself is in [`ARCHITECTURE.md`](../ARCHITECTURE.md#games), and what belongs to the machine in [`GAMES.md`](../GAMES.md). This page adds the panel and what it needs, and repeats neither.

## In short

* **Super+G** opens it over the game, and closes it. Closed, it costs nothing and leaves the game on the screen's plane as it was.
* **The graph shows what reached the screen:** the time between two pictures of the game, for the last 30 s. The compositor counts that all the time, so one can press the key after a stutter and look at it.
* **A profile for each game** is a handful of settings under `apps."<id>"`, most of which are planned already. A change counts at once.
* **Notifications wait** while a game is played, as planned, and come afterwards as one.
* **Nothing goes into the game.** No library, no layer, no variable. Everything is measured and set from outside, so a protection against cheating has nothing to find.
* **Dwerg changes no setting of the kernel,** and the panel offers none.

## What was read

| Fact | Where |
| --- | --- |
| PresentMon, on Windows, separates the time a game computes, the time its GPU works and the time to the screen. Its "click to photon" starts at the click the game took in | [its columns](https://github.com/GameTechDev/PresentMon/blob/main/README-ConsoleApplication.md) |
| MangoHud draws inside the game, as a Vulkan or OpenGL layer, and can limit its rate from there | [MangoHud](https://github.com/flightlessmango/MangoHud) |
| gamescope limits by being the game's compositor | [gamescope](https://github.com/ValveSoftware/gamescope) |
| Frame callbacks are a hint for when to draw. `fifo-v1` holds a commit until the one before was shown | [`wl_surface.frame`](https://wayland.app/protocols/wayland#wl_surface:request:frame), [fifo](https://wayland.app/protocols/fifo-v1) |
| Vulkan's `FIFO` waits for the screen. `MAILBOX` and `IMMEDIATE` do not | [present modes](https://docs.vulkan.org/refpages/latest/refpages/source/VkPresentModeKHR.html) |
| `HoldProfile` of power-profiles-daemon keeps a power profile until it is released, the caller leaves the bus, or the user chooses another | [interface](https://gitlab.freedesktop.org/upower/power-profiles-daemon/-/blob/main/src/org.freedesktop.UPower.PowerProfiles.xml.in), [daemon](https://gitlab.freedesktop.org/upower/power-profiles-daemon/-/blob/main/src/power-profiles-daemon.c) |
| A click took 14 to 16 ms to the picture with VSync in the game, 3.5 to 4 with a limit or without one, and 0.8 with tearing | [gaming-x11.md](../research/gaming-x11.md#on-the-real-screens), measured |

## The panel

```
 Cyberpunk 2077                                   notifications waiting: 4
 ┌──────────────────────────────────────────────────────────────────────┐
 │  the last 30 s: a line at the usual time, the hitches stand out      │
 └──────────────────────────────────────────────────────────────────────┘
 114 a second     slowest 1%: 11 ms     worst: 31 ms     hitches: 2
 Click to picture: 4 ms or more         Straight to the screen

 Variable refresh   Tearing   Screen   Power   Overlays
```

| Action | |
| --- | --- |
| Super+G | opens it over the game in front, on its screen. Again, or Escape, closes it |
| Without a game in front | it opens for the app in front if that has `apps."<id>".game` on. Else nothing happens |
| A click beside it | closes it, and does not reach the game |
| Tab, arrows, Enter | all of it works from the keyboard |
| The game ends, or another window comes to the front | it closes |

**The game must not notice.** Many a game pauses, minimises or lets go of the pointer when it loses the focus. So:

* The panel **borrows the keyboard,** as the emoji picker does ([PROTOCOL.md](../PROTOCOL.md#typing-into-an-app)): the game keeps the focus and hears no `leave`. Keys that were held are released for it, or the character would go on walking.
* **A locked pointer stays locked for the game** and stands still there. The panel has a pointer of its own that starts in its middle. When it closes, the game goes on where it was, with no jump.
* **A gamepad goes to the game all the time,** since it does not come through the compositor. The panel cannot be used with one.
* **The key works while a game has the shortcuts.** A program can ask for all key combinations. Super+G is not given to a window taken for a game, and neither is what always works. If the user gives the key another meaning, it is that one's.

### What it costs

| | Closed | Open |
| --- | --- | --- |
| Direct scanout | untouched | goes on if the overlay plane takes the panel. If not, the compositor draws both, as for every row "only if the plane is refused" in the [closed list](../ARCHITECTURE.md#what-ends-scanout-of-a-game) |
| Frames of Dwerg | none | 10 a second for the graph. With variable refresh they go out with the game's next picture and never push the screen |
| Video memory | none | the panel's own buffers, 8 MB at most |
| Messages to the shell | none | 10 a second |

It is opaque and without blur, because blur reads the game's picture.

**It says so itself.** The line under the graph reads "Straight to the screen", or "Drawn by Dwerg" with the reason in plain words: "an overlay is open", "the graphics card did not take the picture". In the graph, the time during which the panel was open has a mark at its foot, since those frames may be slower because of it.

## The numbers

| Number | What it is | What it is not |
| --- | --- | --- |
| Time between pictures | from one flip that showed a new picture of the game to the next | the rate the game says it computes. A picture that never reached the screen does not count |
| Frames a second | how many of those in the last second | |
| Slowest 1% | the time that 99 of 100 stay under, over 30 s | |
| Worst | the longest | |
| Hitch | longer than one and a half times what is usual around it, and by more than 3 ms. Usual is the third longest of the eight before it and the eight after it, or of the 16 nearest at the start and the end | a low rate, or one that changes. Nor the frames that stay one whole refresh longer at even distances, at least four of them, since the display shows more frames than the game makes: every fifth one at 50 a second on a display of 60. A frame that tears ends none of those. Nor one refresh that a tearing game waits after a picture of the panel, whose plane cannot change in a flip that tears. Each picture of the panel excuses one frame |
| Click to picture | median time from a key or button to the first new picture of the game after it was sent | the whole delay. A game may need a second picture to answer, and that cannot be seen from outside. So it says "or more" |

* A rate within about 0.1 frames a second of the display's has fewer than four long frames in 30 s, too few to tell them from hitches, and those count: 59.9 on a display of 60 has three.
* `dev/lab/feel` counts by the same rule as `breaks`, beside its older numbers. It knows nothing of the panel's pictures.
* The graph's height is 50 ms. A longer time is cut there, with its number beside it.
* With tearing, a flip in the middle of a picture counts at the time it happened. Whether it tore is kept with each frame, so the 30 s before the game or the display goes on otherwise keep their hitches.
* Gamepads are missing from "Click to picture". With no key and no click in 30 s the number is not there.
* **No advice.** The panel shows and does not say why.

## A profile for each game

Five rows on a display with variable refresh and four elsewhere. Each shows the value that counts now. "As usual" means that nothing is written for this game. All of them are in Settings, on the app's page, as well.

| Row | Key | Values | Default | |
| --- | --- | --- | --- | --- |
| Variable refresh | `apps."<id>".vrr` **new** | `"display"`, `"on"`, `"off"` | `"display"`: what `[[display]].vrr` says | not there if the screen cannot |
| Tearing | `apps."<id>".tearing` | `"asked"`, `"always"`, `"never"` | `"asked"` | planned |
| Screen | `[[windows.rule]]` with `output` | a connected one | the game's own choice | planned. Counts at the next start |
| Power | `apps."<id>".power-profile` **new** | `"unchanged"`, `"performance"`, `"power-saver"` | `"unchanged"` | held only while the game is in front |
| Overlays | `apps."<id>".overlay-plane` **new** | `"auto"`, `"off"` | `"auto"` | off: the compositor draws them. For a driver that shows them wrongly |

* **For an X11 game** the screen is one of [its two outputs](../ARCHITECTURE.md#sizes-in-x11): always the one for games. The user sees one name.
* **Power** goes through `HoldProfile`, so the user's own choice is back when the game leaves the front, also after a crash of the shell. If the user picks a profile meanwhile, it stays in effect even after a switch away and back. A new game window or a change to its saved power mode can request a hold again.
* The switch of variable refresh can be seen for a moment on many monitors. It happens at once all the same, since the user asked for it.
* "Reset" at the end of the row takes all of this game's lines out of the file.

Not in the panel, because nobody changes them while playing: `game`, `hold-pointer`, `x11-scale`. They are on the app's page.

### The frame limit

GAMES.md says why one wants it: a limit below the screen's rate, with variable refresh, made every frame take the same time, and answered a click in 3.5 ms. The game's own limit is the best one, since it waits before it reads the input.

From outside a compositor can only do one thing: tell the game later that it may draw. A game that waits for that keeps the limit. One that does not wait (`MAILBOX`, `IMMEDIATE`, which is what VSync off means) goes on as fast as it can.
Holding back its buffers would slow down that one too, but only after its queue is full, and a full queue is what costs VSync its 10 ms.

**3M leaves the limit out.** On a 100 Hz headless display the [callback experiment](../../spikes/frame-limit/README.md) aimed for 50 fps over 500 ms. A Wayland client waiting for callbacks showed 25 pictures, the same as with its own limit. Both measured 9 ms median and 20 ms worst from input to the next picture. The added delay of 0 ms meets the original 2 ms test for a waiting game.

The control also has to hold the chosen rate on Xwayland and in games that keep submitting pictures. The free-running Wayland client showed 50 pictures and the X11 client showed 27 instead of 25. Delaying callbacks alone cannot promise that rate across both paths. There is no profile key or panel row.

The X11 client used window damage. The remaining hardware comparison is a native game and Cyberpunk under Proton with VSync on and off, measuring flip intervals and visible input response against each game's own limit.

## Notifications while playing

What is held back, and what comes through, is settled ([Games](../ARCHITECTURE.md#games)): banners wait while a game is fullscreen and in front; calls, critical ones and, with 3K, a timer that rings come through. This adds the end:

* **Afterwards means:** the game has ended, or has not been in front for 10 s. A short look at another window does not count.
* **One banner for all:** "4 notifications while you played", with the names of the apps. A press opens the message list. If it was one, it comes as itself. None is played again one after another. What comes behind the lock is told the same way after it, as "4 notifications while you were away", and a critical one comes as itself.
* **The user who looks at the message list meanwhile has seen them,** and there is no banner for those.
* What was withdrawn or answered elsewhere meanwhile is not counted.
* The panel shows how many wait. A press on that opens the message list over the game.
* Sounds are held back with their banners.

No setting turns this off that is not there already: `apps."<id>".game = false` makes the app no game, and `apps."<id>".notifications` lets one app through.

## The last seconds of frames

The compositor keeps the last frames of every output, with the times it takes for its own planning anyway. The panel reads them for the graph, and `dwerg-session report` writes them out. It is not a feature of its own and has no surface.

* **A ring of 8,192 records of 64 bytes for each output,** laid out when the output starts. That is 34 s at 240 Hz and 512 KB. One record per frame, nothing for a screen that stands still.
* **A record:** when the first change for it came in, when its drawing began, when the GPU was done, when it was handed over, when it was on the screen, the planned time, whether it was scanned out or which row of the closed list was the reason, whether it had a new picture of the game, and the time since the last input.
* **The report** has for each output the spread of each stage, and the twenty longest gaps with their stages, as seconds before the report. It names no cause. A gap is the time for which an old picture was seen although there was something newer, so a screen that rests makes none. What came in while the frame before was still on its way counts from that one's end, or one stall would be two gaps.
* **Never written:** titles, ids and names of apps, names of files, which key or button, and when one was pressed. Of input there is only the spread of the delays, since the rhythm of typing can give away what was typed. In the ring there is no key either.

Budget: 0 allocations and under 1 µs a frame, 0 wakeups at rest. A frame writes one record into memory that is there from the start, which a test holds; the time of that was not measured.

**The test,** `tests/desk/frame_ring.rs`: on a virtual clock a fence that comes 30 ms late makes one gap. It is in the ring and in the report, at the GPU's stage and at no other. A window's title, its app id and the keys typed into it are marked words, and none of them is anywhere in the report.

## The parts

| Part | Where | Owner |
| --- | --- | --- |
| The ring | `crates/dwerg-comp/src/ring.rs`, filled by `frame.rs` with what `dwerg-tty` says of each frame. The log with names and places in it stays, and only tests have it | 2A, core owner |
| Its part of the report | `crates/dwerg-session/src/report` | 2E |
| The panel | `crates/dwerg-shell/src/game_panel` | 3M |
| What it is fed with | `crates/dwerg-comp/src/game_panel` | 3M |
| A message of the role protocol | `watch_frames(output)` and an event with the new gaps, ten times a second, while it is wanted | asked of the core owner by 3M |
| VRR, tearing, overlay plane per app | `dwerg-tty`, where 2A and 2R read `[[display]].vrr` and `tearing` | 2A, 2R; 3M adds the keys |
| Power profile | `crates/dwerg-services`, with 2F's client | 3M |
| Held back and given afterwards | `crates/dwerg-shell/src/notifications` | 2F |

The panel is a `popup` with the name `game`, made when asked and gone after it. The graph is a subsurface of its own, so ten new columns a second do not draw the panel again.

On a machine with two GPUs the shell draws on the integrated one, and the game's screen may hang on the other. The panel is then copied as every small surface is there, and offered to the plane as that GPU's buffer.

## Settings

The three new keys in the table above are `vrr`, `power-profile` and `overlay-plane`, all under `apps."<id>"`, level advanced, plugin never. And:

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `keys.game-panel` | shortcut | `Super+G`, which GNOME does not use | s | O | never |

## Budgets and tests

In `budgets/3M.toml`:

| | Budget |
| --- | --- |
| Closed: memory, commits, messages, wakeups | 0 |
| Frames of the game that are scanned out after it was opened and closed | as before, from the second frame on |
| Open: commits of the shell | 10 a second, only the graph's |
| Open: video memory on the game's GPU | 8 MB |
| Key to panel | 50 ms. It is made when asked |
| Pictures of the game the opening takes away | 0 on the virtual clock |

**The desktop,** `tests/desk/game_panel.rs`, with the scripted game of 2C:

* Opened and closed 100 times: the game hears no `leave`, no configure and no change of its state; a key that was held is released once and not pressed again; relative motion stops and goes on; the lock of the pointer is the same object.
* Compare frames of known duration against numbers worked out by hand. Check that the 60 ms and 200 ms hitches each have their own number in both themes.
* With an overlay plane, and with one that refuses: the closed list's log has the right row, and scanout is back in the frame after it closed.
* Each row of the profile: written, in force, and gone after "Reset". The power hold ends when the game loses the front, ends, or the shell is killed, against a mocked daemon.
* Notifications: 0, 1 and 4 of them, a look away of 5 s and of 15 s, a call in the middle.

**On the g815:** the real game's benchmark with the panel never opened, opened and closed before it, and open: time between frames, median, 99% and worst. The first two may not differ by more than the runs do. What the third costs is written into this page.

## Who builds it

3M, after 2A, 2R, 2C and 2F. The spike on the limit first. The ring comes with 2A, where the counters are, and does not wait for the panel.

**For the design owner:** the panel's size and place, the graph (line or bars, how a hitch stands out, its colours in light and dark), the rows of the profile.

## Left out

| Idea | Why not |
| --- | --- |
| A graph that stays in the corner while playing | the last 30 s are there when one looks. MangoHud does it for those who want it all the time |
| Temperatures, load of processor and GPU | a sensors plugin (4B), and MangoHud |
| Setting the idle governor, clocks or fans | the machine's, [GAMES.md](../GAMES.md) |
| Putting a variable or a layer into the game's start | Steam starts the game. And it is in the game then |
| Recording the last minutes of play | 3F records. Always recording costs the game something |
| Making the game smaller and scaling it up | its own settings do that better, before it draws |
| Opening it with the gamepad's button | that is Steam's |
| Profiles from other people | nobody asked, and each machine differs |
| Advice about causes | the numbers cannot tell a slow game from a busy machine |

## Not proven

* How the [frame limit experiment](#the-frame-limit) compares with real games on a GPU.
* That the overlay plane takes the panel beside a game on NVIDIA. 2R finds out which planes there are.
* That no game notices released keys while it keeps the focus. The list to try is in [gaming-x11.md](../research/gaming-x11.md).
