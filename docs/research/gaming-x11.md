# Games, overlays and X11

What Discord's overlay, Steam, Proton and old X11 apps need from the compositor, checked on 2026-12-24. "Run" means it was
run in the container described under [What was run](#what-was-run). "Read" means source, protocol text or an issue. The two are never
mixed in one claim without saying so.

## Recommendation

**Replace xwayland-satellite with Smithay's `X11Wm` inside the compositor.** The test that decided it is a client that does what
Steam's notification does: map a small window, then move it a little each frame until it rests in a corner.

| Stack (run) | Corners right to 2 px | Toast took the keyboard |
| --- | --- | --- |
| Smithay's `X11Wm`, in its example compositor with a few lines changed so that it grants the place a client asks for | 4 of 4 (one output) | never |
| The same design in wlroots (labwc), two outputs at scales 1 and 2 | 8 of 8 | never |
| xwayland-satellite 0.8.3, same outputs | 0 of 8 | 8 of 8 |

Three toasts were stacked in each corner. Over a fullscreen Wayland window, which is what a game is on the MacBook, the satellite again got 0 of 8 and labwc 8 of 8.
The owner's fork of the satellite does no better.

The satellite turns the window into an `xdg_toplevel`, and that has no position. Its maintainer says of
Steam's notifications that they "end up appearing as a popup of whatever the last x11 window you had open was" and that this is
["not easily supportable"](https://github.com/Supreeeme/xwayland-satellite/issues/206).

Three more things follow from this report:

* Discord's overlay finds layer-shell in Dwerg, but asks for two things the plan does not give it: `wp_fifo_manager_v1`, and a
  view of the game's window through `zwlr_foreign_toplevel_manager_v1`, which the plan hides from ordinary programs.
* Push to talk outside Discord's window needs a global key. It is in M2, before the first login, which has Discord in it. The portal's shortcuts are in M3.
* Seventeen of the owner's fixes had no place in the plan. [The table](#games) says where each is now.

And from the g815's real screens:

* The stutter came from the [kernel's idle governor](#why-games-stuttered-on-linux-and-not-in-windows), not from a compositor. With that fixed FormalWM costs Cyberpunk no frame against gamescope alone.
* Each screen appears in X11 [at its own pixel size](#sharpness-on-mixed-scales) for games. One X11 scale for all makes a game on the 1440p screen draw 1.6 times the pixels it needs.
* The compositor's thread keeps [realtime priority](#processor-time): the game loses nothing and its worst frames go from 21 to 24 ms down to 15 to 18.
* A scanned out game is drawn late at a fixed refresh and [at once with VRR or tearing](#on-the-real-screens).
* A window drawn on the Intel can show [a dash of old pixels](#what-the-two-can-share) on a screen of the NVIDIA. No cure is proven yet.

## Overlays

### Discord

The new client (Phoenix, early access for Nitro) has been public
[since December 2026](https://support.discord.com/hc/en-us/articles/45653406599575). Discord's CTO
[announced overlay support for Linux](https://x.com/svishnevskiy/status/2121671429402005624) with it. Discord's own
[overlay page](https://support.discord.com/hc/en-us/articles/217659737) still says Windows only. The facts below come from the strings in
the client the owner has installed (`discord-phoenix`, aarch64). It was not run, so the order of events and the exact layer are not known.

| Question | What the client holds | What Dwerg has to do |
| --- | --- | --- |
| Is there an overlay? | It looks for `zwlr_layer_shell_v1` and `wp_fifo_manager_v1`. Without the first it says "Your compositor does not support wlr-layer-shell, which is required for the Discord Game Overlay." | Offer both, to every app that is not sandboxed |
| Clicks | Sets an input region, with "click zones" and a lock setting that can leave some of them open | Honour the region. A click outside it belongs to the game and changes no focus |
| Keyboard | `set_keyboard_interactivity`, changed while it runs. On KWin it hands the focus back to the game itself | Give the keyboard on request, take it back at once when it is given up, and return it to the same game |
| Which window is the game? | On KWin a script it loads reports position, size, output, scale, fullscreen and minimised. Elsewhere it starts a tracker on `zwlr_foreign_toplevel_manager_v1`. No string of `ext_foreign_toplevel_list_v1` | Let it see that the game is active, fullscreen, and on which output |
| Game on another output | "the game moved to another output; reopening there" | Send the output enter and leave for the game's handle |
| Hotkey, push to talk | `xx_hotkey_manager_v1`, KDE's shortcut service, the GlobalShortcuts portal, and an XInput2 listener on Xwayland | `xx-hotkey-v1` in M2, the portal in M3 |
| In gamescope | `GAMESCOPE_EXTERNAL_OVERLAY` | Nothing |

**Why it does not work on GNOME.** A maintainer closed the request for layer-shell in 2019: "we don't intend to support third party panels, lock
screens, notification UI's". In November 2026 another wrote in the same issue that Discord "is abusing an API that it should not have access to",
and later named a possible `xdg-overlay` protocol ([gnome-shell 1141](https://gitlab.gnome.org/GNOME/gnome-shell/-/work_items/1141)). Nothing of that
protocol exists.

**The hotkey protocol.** [`xx-hotkey-v1`](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/raw/main/experimental/xx-hotkey/xx-hotkey-v1.xml)
is in wayland-protocols as experimental. It sends `triggered` and `released`, which is what push to talk needs. The
compositor may deny a trigger. The policy it suggests fits us: combinations, side buttons of the mouse, function and media keys yes, plain
letters no. [niri](https://github.com/niri-wm/niri/pull/4145) and [Hyprland](https://github.com/hyprwm/Hyprland/pull/16407) merged it.

### The others

| Overlay | How it draws | What it needs from us |
| --- | --- | --- |
| Steam | Inside the game: it hooks GLX and Vulkan on X11 surfaces. [Nothing for a Wayland game](https://github.com/ValveSoftware/steam-for-linux/issues/8020), open since 2021 | X11 games that work well, so Proton's default is good enough to stay on |
| MangoHud | [Inside the game](https://github.com/flightlessmango/MangoHud), as a Vulkan or OpenGL layer | Nothing. It does not end scanout |
| OBS | Captures through the portal, or from inside the game with [obs-vkcapture](https://github.com/nowrep/obs-vkcapture). Its hotkeys: a [pull request](https://github.com/obsproject/obs-studio/pull/13661) for `xx-hotkey`, still open | The portal, and a capture that keeps scanout where it can |
| Discover | [gtk-layer-shell](https://github.com/trigg/Discover) with an empty input region; on X11 an override-redirect window | Layer-shell; X11 windows above a Wayland game |
| X11 overlays in general | Override-redirect, placed by absolute position | The new X11 base, see [the results](#overlays-of-x11-programs) |

### Rules for the compositor

1. Order from below: fullscreen game, `top`, `overlay`, banners and OSD of the shell, authentication dialog, lock.
2. An overlay that appears or goes never changes the game's size, activated state or pointer lock. A game loses the lock only when
   another surface takes the keyboard.
3. When a layer surface gives up the keyboard, the window that had it before gets it back in the same step.
4. An overlay with no output chosen opens on the output of the focused window.
5. A surface with nothing in it (no buffer, or fully transparent and known to be so through a single-pixel buffer) does not count when deciding on scanout.

### What an overlay costs

Direct scanout ends as soon as anything lies over the game. Then the compositor draws every frame, and tearing stops:
[Hyprland's page](https://github.com/hyprwm/hyprland-wiki/blob/main/content/configuring/extra/tearing.md) says it works only with the game as "the only
thing visible on the screen". Two ways out, in this order:

* **Scanout again when the overlay goes away.** Rule 5, plus leaving and entering on whole frames as planned.
* **The overlay on a plane.** The MacBook has one overlay plane per display and the plan gives it to the cursor. In a game that has locked the
  pointer the cursor is hidden, so the plane is free: offer it to a small layer surface with a dmabuf, by atomic test.
  KWin does this for surfaces that update often ([how](https://zamundaaa.github.io/wayland/2025/10/23/more-kms-offloading.html)) and draws them itself when the
  test fails.

On the MacBook neither has been measured. On the NVIDIA of the g815 it depends on how the game hands over its work: see [Beside a game on the NVIDIA](#beside-a-game-on-the-nvidia).

### Who may use it

`ARCHITECTURE.md` already opens layer-shell to every app, and to a sandboxed one after asking once. That is right. KWin leaves it open to
sandboxed apps ([source](https://invent.kde.org/plasma/kwin/-/raw/master/src/wayland_server.cpp)); Sway closes it to them
([source](https://raw.githubusercontent.com/swaywm/sway/master/sway/server.c)). Flatpak's Discord gets the
[Wayland and the X11 socket](https://github.com/flathub/com.discordapp.Discord), so it reaches this question.

**What has to change is the fifth privileged global.** Foreign toplevels are hidden from everybody but the shell, the portal and allowed programs, so
Discord's tracker finds nothing. Opening the whole window list to every program is not needed for it. Instead:

* A program without the privilege is offered `zwlr_foreign_toplevel_manager_v1` with a short list: its own windows, and windows the compositor takes
  for a game. Title, app id, output and state are sent. Requests on them (activate, close, minimise) are ignored.
* A sandboxed app gets that short list with the same one question that gives it layer-shell.
* An allowed program, the shell and the portal see all windows, as now.

**The plan took less of it:** games only, and of them the app id, whether they are in use and fullscreen, and the output, without a title ([ARCHITECTURE.md](../ARCHITECTURE.md#who-may-use-it)).

This rests on the client's strings. Discord's overlay starts after a login, so what was run in the nested compositor (`dwerg --backend nested`) is a scripted overlay that does the same. With an account, `WAYLAND_DEBUG=1` there shows which events its tracker uses.

## Steam's notifications

The aim: the toast stands in the corner set in Steam, on the output Steam means, at its size, stacked and sliding as Steam does it. There is no
rule with Steam's name in it. Steam uses ordinary X11 means, and the same support serves every program that places its own windows.

### What Steam does

Read in the client's own interface code (`steamui`, on the MacBook, build of December 2026):

* Each toast is a window of its own, 283 by 70 units (90 for two of the kinds), titled `notificationtoasts_<n>_desktop`. Class `steamwebhelper`, `steam`.
* It is created hidden with these flags: always on top, no taskbar icon, **not focusable**, no window shadow, no rounded corners,
  composited, and override-redirect.
* Its place is computed from the *usable* area of the default monitor: the chosen corner, minus Steam's insets, minus the height of the toasts
  below it. While it slides (300 ms in, 300 ms out) Steam calls `MoveTo` and `ResizeTo` for each toast on every frame where its place changed.
* All numbers are multiplied by the monitor's scale as Steam knows it.
* The process creates its windows with SDL 3 on X11 (strings of `steamwebhelper` and its `libSDL3`).

**One thing is not settled.** The flag says override-redirect, but a compositor author who looked at the real window found it
[managed, without `_NET_WM_WINDOW_TYPE_NOTIFICATION`](https://github.com/noctalia-dev/umbriel/issues/1293). A user of the satellite
[believes the opposite](https://github.com/Supreeeme/xwayland-satellite/issues/206). No toast was seen here: it takes an account that is signed in. So Dwerg has
to be right for both, and the test has both.

**Inside a game** the toast is drawn by Steam's overlay in the game's own picture (`notificationtoasts_uid<appid>`), not in a window. A Wayland
game has no such overlay, so there the desktop window is the one that has to work, over a fullscreen game. In Big Picture it is part of the one big
window. The client has no Wayland mode of its own; the
[request for one](https://github.com/ValveSoftware/steam-for-linux/issues/4924) has been open for years.

### What goes wrong elsewhere

| Symptom | Cause | Where |
| --- | --- | --- |
| In the middle of the screen | The compositor centres it and ignores the move | [Steam 11159](https://github.com/ValveSoftware/steam-for-linux/issues/11159), Hyprland and niri |
| Grows out of the bottom edge | The resize is applied and the move is not | [Umbriel 1293](https://github.com/noctalia-dev/umbriel/issues/1293) |
| Right corner, hundreds of pixels too high | `_NET_WORKAREA` is one rectangle for all monitors. KWin subtracts the panel of the smaller monitor, and Steam cuts the main monitor with it | [Steam 12468](https://github.com/ValveSoftware/steam-for-linux/issues/12468), measured there; KDE closed [517915](https://bugs.kde.org/show_bug.cgi?id=517915) as won't fix |
| On the wrong monitor | Steam uses the default monitor, so the RandR primary has to be the right one | [Steam 11802](https://github.com/ValveSoftware/steam-for-linux/issues/11802) |
| Sticks to another X11 window, or is not seen | The satellite makes it a popup of the last X11 window | [satellite 206](https://github.com/Supreeeme/xwayland-satellite/issues/206) |
| Over the lock screen | On X11 anything can be on top | [Steam 3986](https://github.com/ValveSoftware/steam-for-linux/issues/3986) |

Users of niri and Hyprland write a rule on the title that floats the window at a fixed corner
([niri's page](https://github.com/niri-wm/niri/blob/main/docs/wiki/Application-Issues.md)). It breaks the stack: every toast gets the same place. The owner's FormalShell has
such a rule too (`e81ff6e0`). It is not to be carried over.

### What Dwerg supports, for every X11 window

| What the window says | What Dwerg does |
| --- | --- |
| Position in `WM_NORMAL_HINTS`, or a configure request with x and y, on a window that is not tiled, maximised or fullscreen | The window goes there, to the pixel. For a normal window the title bar stays reachable. A move while the window is up is applied without animation |
| `_NET_WM_WINDOW_TYPE` notification, tooltip, menu, DND, splash, utility, dock | Notification, tooltip, menu and DND never take the keyboard, are in no list, and get no frame and no animation |
| Override-redirect | Exactly where it is, no frame, no focus from us, in no list |
| `_NET_WM_STATE_ABOVE` | Above normal windows. Above a fullscreen one only when the window also cannot take the focus, or its type is notification |
| `_NET_WM_STATE_SKIP_TASKBAR`, `SKIP_PAGER` | Not in the dash, Alt+Tab or the overview |
| `WM_HINTS` input off, or `_NET_WM_USER_TIME` 0 | No keyboard when it opens |
| Motif hints without decoration | No bar, no rounding, no shadow, no hairline |
| Under lock and authentication | Always |

And what Dwerg tells the client:

* **`_NET_WORKAREA`** is chosen so that its intersection with the *primary* output is exactly that output's usable area. One rectangle cannot
  be right for all outputs, and the primary is the one that toolkits cut with it. The bar is at the top of the primary only, so with two outputs whose tops line
  up the result is right for both. `_GTK_WORKAREAS_D0` carries the exact list per output. Smithay's window manager sets neither today, and in the run the property was missing.
* **The RandR primary** is the output chosen in the settings. It never follows the focus (the owner's `18dfc785`).
* A synthetic `ConfigureNotify` with the real place after every request.

## X11

### The result

Same clients on each stack, Xwayland 26.1.0, two outputs: 1920x1080 at scale 1 and 3024x1964 at scale 2.

| What | Satellite 0.8.3 | Owner's fork (`b3f73166`) | Window manager in the compositor |
| --- | --- | --- | --- |
| Client asks for a place or moves itself (run) | ignored; **X believes 0,0** while the window is elsewhere | same | labwc: honoured. Sway ignores it by policy, but X is told the real place |
| Steam-like toasts on the desktop, managed / override-redirect (run) | 0 of 8 / 0 of 8 | not run | labwc 8 / 8 of 8, Smithay 4 / 4 of 4 |
| The same over a fullscreen X11 game (run) | 0 of 8 / 2 of 8 | not run | labwc 8 / 8 of 8 |
| The same over a fullscreen Wayland game (run) | 0 of 8 / 0 of 8 | 0 of 8 / 0 of 8 | labwc 8 / 8 of 8 |
| Programs that place themselves: splash, tool palette, moving desktop pet, conky as a dock (run) | none in its place, moves ignored, each took the keyboard | not run | Smithay: all in place, palette and pet moved to the pixel, none took the keyboard |
| Overlay over a fullscreen X11 game (run) | right | right | right |
| <a id="overlays-of-x11-programs"></a>Overlay of an X11 program over a Wayland game (run) | **not on screen** | **not on screen** | right |
| Same overlay when another X11 window takes the focus (run) | **gone** | **gone** | stays |
| Menu at its owner (run) | right, also at scale 2 | right | right |
| Iconify answered with `IconicState` (run) | no, stays normal: Wine takes the focus back | **yes** | Sway: no, by policy. Ours to answer |
| `_NET_CLIENT_LIST` for `wmctrl` (run) | missing | there | there |
| Global key grab while a Wayland app has the focus (run) | not delivered | not delivered | not delivered, until we forward keys (below) |
| `xdotool` pointer position, key, active window (run) | works among X11 windows | same | same. A click arrived on no nested stack, whose seat had no pointer |
| Clipboard X11 to Wayland and back (run) | works | works | works |
| XEmbed tray icon in a tray of its own, `stalonetray` (run) | works | works | works |
| Sharp at scale 2 beside scale 1 (run, read) | sharp, but an app that does not scale itself is half the size | same | Sway: right size, soft. The way for Dwerg is [below](#sharpness-on-mixed-scales) |
| Drag and drop with Wayland apps (read) | [not working](https://github.com/Supreeeme/xwayland-satellite/issues/133) | not working | Smithay has the bridge (`xwm/dnd.rs`) |
| Tearing, explicit sync (read) | explicit sync passed on, tearing hint not | same | Xwayland is our client and [uses both](https://gitlab.freedesktop.org/xorg/xserver/-/blob/main/hw/xwayland/xwayland-present.c) |
| Input methods, XIM (read) | [open](https://github.com/Supreeeme/xwayland-satellite/issues/92) | open | ibus's own XIM server talks to X11 directly on both |
| Compositor's keyboard grab for remote desktops and VMs (read) | not passed on | not passed on | Smithay has it (`xwayland_keyboard_grab`) |

A rootful Xwayland with openbox was run as a third choice. Positions, menus and mode changes are right inside its one big window, and nothing
goes in or out: the clipboard did not cross in either direction. It is a good last resort for one old program and no base.

### Why the arguments for the satellite no longer hold

* **"An X11 window manager in the process that must not fail."** That stays true, and is the price. Xwayland itself remains a process of its own and may die without
  taking anything along. Smithay's window manager is about 8,300 lines with 187 lines that hold an `unwrap`, `expect` or `panic`, and it got 35 commits since June 2026.
  The answer is the hostile X11 client in the test plan, and a fix upstream for each panic it finds.
* **"The overview and tiling know one kind of window."** They still do, if the X11 module offers its windows to the scene through the same interface as
  xdg ones. That interface needs a place asked by the client, a layer (normal, above, over fullscreen) and "in no list".
* **"No X11, no memory."** This has to be built. Smithay's `XWayland::spawn` starts the server at once, so Dwerg goes on holding the X11 socket itself and calls it on the
  first connection. A patch upstream that lets it take over an existing socket fits beside the open one on [reserving a display](https://github.com/Smithay/smithay/pull/2269).
* **"The fix would go into the satellite."** It would need positions both ways, types, stacking, override-redirect windows without a parent, drag and drop and
  the work area, over a private protocol. That is most of a window manager in another process, on a fork that is 28 commits
  behind an upstream whose [rewrite](https://github.com/Supreeeme/xwayland-satellite/issues/373) is under way.

The owner's old compositor did not leave `X11Wm` over a fault: its upstream made the satellite the default (`ceb655a1`), and no commit names a reason.

### Sharpness on mixed scales

X11 programs share one coordinate space. This report first proposed one X11 scale, the largest of the outputs, as COSMIC does
([source](https://github.com/pop-os/cosmic-comp/blob/master/src/xwayland.rs)). **A game pays for that, so it is withdrawn.** The same Godot scene, HDMI 2560x1440 at scale 1 and the panel 2560x1600 at 1.25, all run on the g815:

| Way | HDMI in X11 | A fullscreen game on HDMI draws | GPU time a picture |
| --- | --- | --- | --- |
| **Every output in its own pixels** (FormalWM through the satellite) | 2560x1440 | 2560x1440 | 6.5 ms |
| X11 in logical pixels (anvil, X11 scale 1) | 2560x1440, but the panel is 2048x1280 | right on HDMI, a third too few pixels on the panel | 6.5 ms |
| One scale, the largest (anvil, X11 scale 1.25) | 3200x1800 | 3200x1800, then shrunk | 8.6 ms |
| GNOME, HDMI itself at 1.25, X11 scaling "native" | 4096x2304 | 4096x2304, then shrunk | 11.9 ms, and 23 instead of 11 with D3D12 through Proton |

So Dwerg shows **each output in X11 at its real pixel size** and keeps the mapping per output:

* RandR and `xdg_output` tell Xwayland the size in pixels, and places without overlap. A window belongs to the output its centre is on, and its points map through that output's origin.
* A fullscreen window maps one to one. That is also what lets it reach scanout.
* `Xft.dpi`, `Gdk/WindowScalingFactor` and the cursor size exist once, so they follow the smallest scale, as in the satellite. With one screen, or equal scales, everything is sharp.
  On a screen with a larger scale an ordinary window is enlarged by the ratio, which is soft but the right size, and an app can be set to stay at one to one. The enlarging was not run.
* Smithay's `client_scale` is one number for a whole client (`src/wayland/output/xdg.rs`), so the fork needs a size and place per output for Xwayland's client. The windows are Dwerg's own to map.

**The plan decided otherwise for ordinary windows:** the largest scale, shrunk on the others, because this way Steam is soft on a scale 2 panel beside a scale 1 monitor. A game keeps the real pixels, through a second output for the same screen ([ARCHITECTURE.md](../ARCHITECTURE.md#sizes-in-x11)). That needs nothing from the fork.

### Global keys of X11 programs

The old Discord client and TeamSpeak look for push to talk in X11, where a Wayland window's keys never arrive. COSMIC forwards chosen keys to
Xwayland when no X11 window has the focus, with four levels: none, modifiers, combinations, all. Dwerg takes "combinations"
as the default and "none" in the lock and password fields.

### Old toolkits, one by one

| Kind | How it was checked | Result |
| --- | --- | --- |
| Tk | Run: a window that asks for 300,200 | Smithay: opens there. Satellite: opens, X believes 1920,0 |
| Xaw and Xlib (`xterm`, `xcalc`) | Run: opened | They open on both. The satellite tells X 1920,0 |
| Wine (`winemine`) | Run: opened | Opens on both. The satellite tells X 0,0 |
| Motif (`nedit`), GTK 2 (`gtk-demo`), `xfig` | Run, without a result: the script that opens their menus recorded no window on either stack | Goes to the pass by hand |
| Java Swing | Not run: the image has no compiler for the test program | |
| Menus of Motif, GTK 2, Xaw | A menu is an override-redirect window at a root position; the same thing as a synthetic client | right on every stack |
| Qt 4 | not run; same mechanism | |
| Tray icons (XEmbed) | Run: a tray program embeds an icon. The plan has no XEmbed tray | Steam, Discord and Electron use StatusNotifier. For Wine, run a small bridge as [KDE's xembed-sni-proxy](https://invent.kde.org/plasma/plasma-workspace/-/tree/master/xembed-sni-proxy); not in M2 |
| JetBrains, Electron, Steam's client | read | JetBrains and Electron have Wayland modes, [not always by default](https://github.com/niri-wm/niri/blob/main/docs/wiki/Application-Issues.md). Steam is X11 only |

## Games

**Plan** says how `ARCHITECTURE.md` and `ROADMAP.md` cover it. Seventeen of these had no place there when this was first written, and all have one since. "With a check" means one under "Done when" of the package named. Commits are ShojiWM's unless marked: F is FormalShell, S the satellite fork, Y the Smithay fork.

### From the owner's repos

| Problem | Fix | Plan | Package |
| --- | --- | --- | --- |
| Wine sized a game to the neighbour monitor, because a window entered every output it touched for a moment | `9744415f`, `d78fd9eb` | yes: a window enters only its own output, with a check | 2C |
| Game went fullscreen on the focused output and not on its own | `5612b0f7`, S `b3f73166`, F `dd4e1007` | yes, with a check for Wayland and one for X11 | 2C, 2O |
| Game picked its monitor from a RandR primary that followed the focus | `18dfc785`, S `7d1bd290` | yes: the primary is the one in the settings, with a check | 2O |
| Game that sets a smaller mode drew small in a corner | `0e61f3a0`, S `979fbec`: the mode emulated for that client, the picture scaled | yes, with a check. The way is open, since the test here had no result | 2O |
| Game that minimises on focus loss stole the focus back | `b2c3e461`, S `aa1ddb1` | yes: `IconicState`, with a check | 2O |
| Wine sent no more state changes after one request without an answer | S `3c3f69b`; Smithay sends the same synthetic event | with `X11Wm` | 2D |
| Game shrank or left fullscreen when it lost the focus | F `bd27f4a1`, `7d27128f` | yes, with a check | 2C |
| Fullscreen refused because of the client's own size limits | F `d07b3071` | yes, with a check | 2C |
| A window that opens during a game covered it | F `ae49378e`: it opens behind and asks for attention | yes, with a check | 2C |
| A click on a notification took the keyboard from the game | F `181a4fe9`, `bc66aa1c` | partly | 2F |
| Pointer lock stayed with a surface without the keyboard | `a978879f` | partly | 2B |
| Deadlock between pointer constraint and popup grab | `1d6e099f` | partly | 2B |
| Pointer left a game that does not lock it | `e270cb86`, F `96110fdd`, `0fa49d27` | yes: held on the game's screen, with a setting and a check | 2B |
| Shortcuts inhibitor for games, VMs and remote desktops | `e6cd69dc` | yes | 2B |
| Tearing for a game that asks | `33434c99`, Y `tearing` | lifted, not named | 2A, 1C |
| A refused async flip left the output stuck | `d7d23307`, Y `ace96d66` | partly | 2A |
| VRR refused by the driver, or only possible with a mode set | `efcd1266`, Y `b535bcf6` | partly | 2A |
| VRR on for video too; cursor moves broke the game's rate | F `e0ed6bfa`, Y `vrr-cursor-only-commits` | partly: always on for the panel, off outside | 2A |
| Scanout feedback changed all the time, so the game rebuilt its swapchain | `f3789e4c` | partly | 2D |
| A game drew on the weak GPU | `96c37e51`: a second dmabuf global for games, told by `SteamAppId`, `WINEPREFIX` and parents such as `reaper` | yes: by feedback, and for X11 the GPU Xwayland is offered, with a check in each | 2D, 2O |
| Slow or wrong copies between two GPUs | `11777662`, `91b0a76f`, `b5c0ab05` plus five | partly: 1B names the device. See [Two GPUs](#two-gpus) | 1B, 2A |
| Stalls on NVIDIA from reads and new GL objects in each frame | `69d60c27`, `29c7f377` plus two | partly | 1B, 2A |
| Video memory full ended the session | `673eb480`, `75b8adb2`, `d02cb6c0`: free caches, drop the frame, try again | yes, in this order, with a check by an allocator that refuses | 2R |
| Buffer larger than the GPU takes ended the session | `68ad16b8` | built: it ends its client only | 1C |
| Panic inside `wayland-backend` | `657d695d` | in the owner's wayland-rs fork, which Dwerg pins: it ends the client | 1C |
| HDR game tone mapped twice | `6b0f6905`, `e6eb7f3f` | yes | 3E |
| Late frames in games; pacing by the slower monitor | F `e81ff6e0`, `82c3c49a` | yes: late latch, faster output leads | 2A |
| Discord's screen share took every frame of the game | `47e7d0cd`: 60 per second by default | yes: 60 a second, with a check on the game's flips | 3B |
| Banners and cards over a game | F `b75bea91`, `a66b6d7e` | partly: "full screen rules" | 2F |
| Screen went off while playing with a gamepad | F `b75bea91` | yes: fullscreen windows hold the session awake | 2K |
| Games started outside Steam not known as games | F `149a8545`, `96110fdd`: app id `.exe`, `steam_app_<id>`, `steam_proton` | built in 1H, by app id and by the file that runs. The environment is not asked, since others inherit it | 1H |
| Bar or toast column kept an X11 game off scanout | F `81e5aaeb` | yes, with rule 5 above | 2A |
| Two servers claimed one X display; stale lock files | `11ef0052`, `f0116724`, `6cbca78f` | yes, with a check; still [open in Smithay](https://github.com/Smithay/smithay/issues/2286) | 2O |
| Dead X window at odd places after an output left | S `fbd456b` | with `X11Wm` | 2D |
| Edge of a fullscreen picture not black, scanout refused | `21b9f515` | yes | 1B |
| Steam and Heroic games in the launcher, right icons | F `d1036e6e`, `6256a595` | yes, with a check | 3C |

### What others do that the owner did not need yet

| What | Who | For Dwerg |
| --- | --- | --- |
| [`fifo-v1`](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/raw/main/staging/fifo/fifo-v1.xml) and [`commit-timing-v1`](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/raw/main/staging/commit-timing/commit-timing-v1.xml) | Smithay has both modules | 1C. Discord's overlay asks for fifo. The barrier of a hidden window is cleared, so a game behind another never blocks |
| Frame callbacks for hidden games | A game that waits for one [freezes or loses its connection](https://github.com/niri-wm/niri/issues/1959) | 1C: a hidden window gets a callback once a second, a window classed as game at the output's rate for 30 s and then 10 per second |
| Pointer warp (`wp_pointer_warp_v1`) | [Wine's Wayland driver binds it](https://gitlab.winehq.org/wine/wine/-/raw/master/dlls/winewayland.drv/wayland.c) | 2B; Smithay has it |
| Alpha modifier, viewporter, fractional scale, toplevel icon, colour manager, data control | same file | 1C and 3E. Wine loses its clipboard manager without data control and falls back to the ordinary one; leave data control privileged |
| Tearing only for a fullscreen window that asks | KWin, Hyprland | 2A, with a switch per app |
| Cursor stays confined after a mode or output change | [COSMIC 1908](https://github.com/pop-os/cosmic-comp/issues/1908), [2896](https://github.com/pop-os/cosmic-comp/issues/2896) are open on it | A test in 2B |
| Window size kept when Alt+Tab leaves a game | [niri 4275](https://github.com/niri-wm/niri/issues/4275) | A test in 2C |
| gamescope inside the session | Its Wayland backend [does not hold the pointer in niri](https://github.com/niri-wm/niri/blob/main/docs/wiki/Application-Issues.md) without `--backend sdl` | In the manual pass, and the lock test with gamescope in the container |

### The rest of the list

* **Proton.** Valve's builds [never contain Wine's Wayland driver](https://github.com/CachyOS/proton-cachyos#readme); it is an option in CachyOS's and
  [GE's](https://github.com/GloriousEggroll/proton-ge-custom#readme) builds. So on x86 a game is an X11 window by default, and the X11 base is the
  base for games. With the Wayland driver the game picks no absolute place, HDR comes from our colour manager, and Steam's overlay is gone.
* **Raw input** is relative motion without acceleration, which `relative-pointer` carries (`dx_unaccel`). Nothing more to do.
* **Gamepads** go straight to the game through evdev and hidraw. The compositor never reads them, so they count for nothing in the idle
  timer: the fullscreen inhibitor in 2K covers it. The shell does not take gamepad input in M2.
* **GameMode** changes the CPU governor and [holds the screensaver](https://github.com/FeralInteractive/gamemode) over D-Bus. It asks nothing of us but the
  `org.freedesktop.ScreenSaver` name, which 2K has.
* **Launchers.** Steam's menus and dialogs are X11 windows with parents and positions; Heroic is Electron; Lutris is GTK. Their tray icons are StatusNotifier.
  Launchers inside Proton with the Wayland driver may show [a white window](https://github.com/CachyOS/proton-cachyos#proton-wayland-quirks), which is Proton's to fix.
* **Big Picture** is one fullscreen X11 window that must hand the focus to the game and back. On KDE
  [Resume fails](https://github.com/ValveSoftware/steam-for-linux/issues/13368): an X11 client's request to activate another X11 window has to be granted while it has the focus itself.
* **Anti-cheat.** Nothing was found that looks at the compositor or the session. Whether a game runs depends on its Proton support, and for Easy Anti-Cheat's second Linux version on the system: signed kernel, Secure Boot,
  TPM and lockdown (the owner's `2026-12-02-gaming.md`). The g815 is set up for that, and Dwerg must not need a kernel argument that breaks it.
* **Notifications while playing.** Held back while a game is fullscreen and focused, kept in the list, shown as a count afterwards. Critical ones and calls come through.
  Steam's own toasts are windows and are not touched.

### Why games stuttered on Linux and not in Windows

**The kernel put the processor to sleep too deeply in the middle of a frame.** On the g815 the idle governor `menu` picked C2, which takes 127 µs to wake from, again and again while a game's threads
handed work to each other. The compositor, Proton and the NVIDIA driver had no part in it. Another governor of the same kernel, `teo`, brings Cyberpunk 2077 to the level of Windows.
It is the game's own benchmark in D3D12 on the HDMI screen, with the owner's settings and environment under FormalWM, the governors taking turns:

| | fps | 99% | Neighbouring frames differ by | Hitches in 65 s | GPU busy |
| --- | --- | --- | --- | --- | --- |
| `menu`, three runs | 89, 89, 89 | 21.0 to 21.3 ms | 1.25 to 1.35 ms | 52, 39, 29 | 79% |
| **`teo`, three runs** | **111, 114, 113** | **10.7 to 11.0 ms** | **0.08 to 0.09 ms** | **0, 1, 1** | 97 to 98% |
| Windows, five runs | 113 to 115 | 12.0 to 12.7 ms | 1.24 ms | 0 or 1 over 25 ms | |

With `menu` the first 45 seconds run at 80 fps and the rest at 110; with `teo` the game is fast from the first second. What proves the cause is one run in which only one thing changed every few seconds.
The share is of a fast run's rate at the same place in the benchmark:

| Changed within the run | Rate |
| --- | --- |
| Nothing | 69 to 70% |
| All sleep but the lightest forbidden | 104% |
| C1 only (1 µs) | 105% |
| C2 allowed as well (127 µs) | **67%** |
| `teo`, every state allowed | **102%** |
| Processor clock held at 80% | 65% |
| Uncore clock at its highest | 73% |

* With `teo` nothing else that was tried matters any more: another Proton build (115 to 116 fps), no `scx_lavd` (115 to 116), gamescope alone (108) and GNOME (110). FormalWM costs this game nothing.
* At rest both take the same power (5.4 W with `teo`, 5.5 W with `menu`, four turns of 45 seconds each), and the same Rust crates build in 17.3 and 17.4 s (five builds each). The g815 is always on its charger, so battery was
  not measured.
* BeamNG hardly waits for the processor and gains less. Two runs each, 99% of its frame times with `teo` / `menu`: Vulkan 18.1, 18.5 / 25.7, 18.1 ms; D3D12 under Proton 26.9, 26.3 / 29.1, 30.9 ms; DX11 under Proton 29.3, 30.2 / 156.6, 30.4 ms.
* **What stays is Proton's D3D12**, and it has [two separate causes](#where-the-gpu-time-goes-in-d3d12-under-proton): one for BeamNG (50 to 56 fps against 62 to 74 in Windows), one for a Godot scene (4 ms more of GPU time per picture). No compositor is involved.
  Native Vulkan (73 to 90 fps) and DX11 (25 to 46) are at the level of Windows (59 to 80, 29 to 40). Cyberpunk does not show the loss.
* Higher power limits, `thermald` and a frame cap were tried and dropped: the processor hit its limit because of the stutter's cause and not the other way round.
* **For Dwerg:** the hardware report names the idle governor when the machine has a sleep state that takes over 100 µs to leave, since a compositor's thread waits for the same wakeups. Dwerg changes no system
  setting by itself; this one is in the owner's spec for the g815 since 2026-12-24.
* `dev/lab/feel/knobs.py` switches one setting within a run, `guard.sh` holds one for a whole run and puts it back.

### Where the GPU time goes in D3D12 under Proton

Measured on the g815 with gamescope alone, GE-Proton 11-16 and driver 620.85.02, everything in alternating order. Native Vulkan and Vulkan under Proton give the same frame times (6.8 ms of GPU time) at the same clocks and power,
so the driver, Wine and the clocks are not the cause. Which Proton build and which descriptor model make no difference either.

**Godot: tables of constants.** Godot makes its D3D12 shaders with Mesa's `spirv_to_dxil`, which writes a constant table as a local array with one store per element. NVIDIA's D3D12 compiler folds that. Its SPIR-V compiler does not, and
runs every store for every pixel. Two passes carry the whole loss: SSAO takes 2.2 ms and SSIL 3.1 ms, against 0.16 and 0.42 ms in D3D12 on Windows.

* Without Proton (`spikes/shader-tables`): one compute shader at 2560x1440 takes 5.0 ms with 128 stores and 0.30 ms with the same table as a constant. On Windows NVIDIA's Vulkan driver (621.40) is as slow: 5.2 and 0.29 ms.
* Neither vkd3d-proton nor dxil-spirv has a switch for it, and dxil-spirv's newest version (`5544e408`) does not fold it. With a pass of our own in dxil-spirv the unmodified scene is level with Vulkan, three rounds each:

| Scene, 2560x1440 | fps | Median | 99% | GPU time |
| --- | --- | --- | --- | --- |
| D3D12, Proton as shipped | 86 to 89 | 10.8 to 11.1 ms | 11.6 to 12.5 ms | 10.6 to 10.9 ms |
| D3D12, dxil-spirv with the pass | 138 | 6.9 ms | 7.4 to 7.5 ms | 6.75 ms |
| Vulkan, same Proton | 141 to 143 | 6.9 ms | 8.4 to 9.0 ms | 6.7 ms |

* 61 of the scene's 232 shaders have such a table, and none of BeamNG's 1303. The pass changes nothing for BeamNG (50.0 fps) or Cyberpunk 2077 (108 and 111 fps without, 110 and 110 with), so it helps games whose shaders come through Mesa: Godot's.

**BeamNG: drawing that the GPU drives itself.** The game's D3D12 renderer draws with `ExecuteIndirect` and changes root constants per draw. vkd3d-proton puts that on `VK_EXT_device_generated_commands`, and there the card waits: 90% busy
at 75 W, against 94 to 107 W in Windows. The game's own switch `-nogfxgpudriven` turns that way of drawing off. Three alternating pairs:

| BeamNG, D3D12 under Proton | fps | Median | 99% | Over 25 ms | GPU |
| --- | --- | --- | --- | --- | --- |
| As it is | 49.7, 50.1, 50.0 | 19.9 to 20.0 ms | 28.7 to 31.4 ms | 215, 42, 46 | 74 to 76 W |
| `-nogfxgpudriven` | 67.6, 65.2, 67.9 | 14.6 to 15.2 ms | 17.7 to 19.9 ms | 1, 2, 0 | 97 to 102 W |

* Constants in video memory (`VKD3D_CONFIG=small_vram_rebar`; vkd3d-proton leaves them in system memory on cards of 8 GB) make no difference: 50.0 fps.
* Whether the time is lost in NVIDIA's driver or in how vkd3d-proton uses the extension is not separated. vkd3d-proton hands the game's command buffer to the driver as it is, without a rewriting pass of its own (it would warn, and does not). The game was not measured in Windows with the switch.
* The age of input was not measured in these runs.

**For Dwerg:** nothing to do in the compositor.

### How a game run is measured

2A and 2O use these scripts, so that their numbers can be laid beside the ones here.

1. **Same state.** `guard.sh` holds the power limits, governor and scheduler, stops the run above 95 °C, and puts everything back. The run's folder keeps the environment the game really had.
2. **Turns.** At least three runs of each arrangement, alternating (A B B A A B), with the spread stated. One run decides nothing: BeamNG moved by 15% between equal runs.
3. **Flips, not the game's counter.** `feel.py record` takes each flip from the kernel. The game's own frame times stand beside it (`game.csv`).
4. **`feel.py report`** draws the frames over time and their distribution. Read the picture and the worst moments first, then the 99%, then how much neighbouring frames differ (what the hand feels as rough), then the hitches with what the desktop did at that moment, and the average last.
5. **Is the GPU busy?** Under 95% in a scene without a cap something else holds the game back. That one number would have found the idle governor at once.
6. **Click to screen.** `click.py` with `window.c`, 80 clicks a run, for the path alone: composited, scanned out, VRR, tearing.
7. **What was on the screen.** `planes.sh` reads the planes from the kernel, so scanout is seen and not assumed. It takes the display's locks, so never during a run whose times count.

`spikes/two-gpus/game-on-screens.sh <name>-<n> <bare|sway|formalwm|gnome|anvil>` does 1, 3 and 4 for a real game; `on-screens.sh` does 6.

## The MacBook

Read over ssh on 2026-12-24, nothing started. Kernel 7.3.0, 16 KB pages, `mesa-aurora` 27.0, Steam's native ARM64 client through
[aurora-steam-native](https://github.com/aurora-silicon/aurora-steam-native), `aurora-proton` 11.9, FEX, gamemode. `muvm` is installed too. gamescope, MangoHud, Heroic and Lutris are not.

* **No virtual machine is involved.** Steam and what it starts run with 4 KB pages on the 16 KB kernel (`userpages 4k`). Only the
  x86 code of a game goes through FEX. The driver is the host's own Vulkan.
* **Games are Wayland windows.** Aurora's Proton turns Wine's Wayland driver on by default. Its [change](https://github.com/aurora-silicon/aurora-steam-native/pull/10)
  gives two reasons: with Xwayland the time between frames varied by tens of seconds against 4.3 ms, and games opened on the external monitor.
* So here the overlay of Discord matters more than elsewhere: Steam's own does not exist in these games. Neither do Steam's toasts inside the game, which makes the
  desktop toast over a fullscreen Wayland window the case to get right.
* **Steam itself is X11** and needs Xwayland at scale 2, with the external monitor at scale 1 beside it.
* In a `muvm` machine an app would show up as an ordinary client whose Wayland or X11 connection is carried out of the guest. Nothing of the owner's uses it for games.

## Two GPUs

The owner's g815 is the reference for games (`VISION.md`). Measured on it on 2026-12-24 as a test user, with the programs in
[`spikes/two-gpus`](../../spikes/two-gpus), while his session was locked and idle. Unless a section names a real game or the real screens, the runs were offscreen, one run of 4 to 9 seconds a row, so
differences of a few percent mean nothing.

**In short:** each screen is composited by the GPU it hangs on, apps and shell draw on the Intel, and games draw on the NVIDIA. One thread for both outputs still
holds. Explicit sync has to work from the first login, for Wayland and for Xwayland: without it NVIDIA's driver loses about 4 ms at every present, which is
a third of the frame rate ([measured](#explicit-sync)). Beside a real game a small redraw on its GPU is ready in 0.9 ms. A program that hands the GPU one long pass makes the compositor's own frame wait for that whole pass, whatever the priority of the context, so a fullscreen game should reach scanout.

### The machine

| | MUX 0, as it runs now | Hybrid (recorded 2026-08-19) |
| --- | --- | --- |
| NVIDIA RTX 5070 Laptop, 8151 MiB, PCI `0000:02:00.0` | `HDMI-A-1` (QD-OLED, 2560x1440, up to 240 Hz), panel as `eDP-2` (2560x1600), `DP-1` | `HDMI-A-1`, `DP-3`, `eDP-2` unconnected |
| Intel Arrow Lake, PCI `0000:00:02.0`, `boot_vga` | `DP-2` (2560x2880, 60 Hz), `DP-3` | panel as `eDP-1`, `DP-1`, `DP-2` |

* HDMI is always on the NVIDIA. The panel moves with the MUX, which takes a reboot. Card numbers and connector names change too, so settings of a
  GPU go by PCI path.
* The desk has one monitor on each GPU, so copies between them are the everyday case.
* The spec keeps `nvidia-powerd` running (50 W to 115 W for the GPU) and gives the kernel thread that stamps page flips `SCHED_FIFO` 2, above the compositor's
  `SCHED_RR` 1. As an ordinary thread it waited behind builds and the flip times were wrong.
* The spec turns off NVIDIA's pool of freed buffers (`GLVidHeapReuseRatio` 0) by process name, for `formalwm`, browsers, Discord and others. Dwerg's processes have to join that list.

### What the two can share

XRGB8888, a position pattern drawn on one and compared on the other:

| Buffer | Result |
| --- | --- |
| Modifiers | Intel offers 6 and NVIDIA 13. **`LINEAR` is the only one both list.** All others were refused by the other side |
| Intel's `LINEAR`, read by NVIDIA through EGL | Right at 2560x1440, 2560x1600 and 2560x2880, only as an external texture. **Wrong pixels at widths 300, 37 and 1201**: the pitch problem of ShojiWM's `b5c0ab05` |
| The same buffers through Vulkan, as a `VkBuffer` with its row length | Right at every one of those widths |
| NVIDIA's `LINEAR` through GBM | Cannot be allocated for drawing, and NVIDIA cannot draw into Intel's through EGL. So GLES has only reading back in this direction |
| NVIDIA into Intel's `LINEAR`, copied by Vulkan | Right |
| Fences | A native fence of either driver is taken by the other as a GPU wait: 0 stale frames, and the thread is busy for 0.1 to 0.2 ms. Without the wait 60 of 60 were stale |

**NVIDIA can read old pixels from Intel's buffers, through EGL as well as Vulkan.** They come as runs of 16 pixels, which is 64 bytes, one line of the processor's cache. An earlier version of this report called EGL safe after 700 frames. That was too short a
test. Each row below is 2560x2880, 25 frames a buffer:

| Way | Wrong frames | Buffers with a wrong frame |
| --- | --- | --- |
| EGL, long run | **91 of 30,000** | not counted |
| EGL, again | 35 of 10,000 | 9 of 400 |
| EGL, buffer asked for with `GBM_BO_USE_SCANOUT` | 11 of 10,000 | 6 of 400 |
| EGL, `DMA_BUF_IOCTL_SYNC` before each read | 22 of 10,000 | 4 of 400 |
| Vulkan, Intel's buffer | 37, 9 and 1, in runs of 350, 250 and 350 | |
| Vulkan, buffer lent by NVIDIA from CPU-cached memory | 201 of 350 | |
| Vulkan, buffer lent by NVIDIA from uncached memory (`HOST_VISIBLE`, `HOST_COHERENT`, not `HOST_CACHED`) | 1 of 1,250 | |
| NVIDIA writes, Intel reads, any of these | 0 | |

In every EGL run whose buffers were listed the fault was there **at the first use of a new buffer**, then shrank and went away, after one frame or after twenty. So the likely cause is what the processor's cache still held of that memory from when the buffer was made: Intel draws past the cache and NVIDIA's read looks into it.
The kernel's sync call took 0.00 ms and did not help, so `i915` probably takes the buffer for coherent and flushes nothing.

What a person sees is a dash of 16 pixels for a frame or more, in about 2 of 100 new buffers, after a window opens or changes size on the HDMI screen. FormalWM reads Intel's buffers the same way.

**The way out to test next:** map each new buffer once, after its first frame, and drop it from the cache with `clflushopt`, off the main thread. It is written (`FLUSH=1 ./probe ... soak`) and **was not run to the end**, so no cure is proven yet. Until then EGL stays the way to copy, since it is the best of these for a program that Dwerg does not control.

### What a copy costs

Milliseconds, median / 99%, at 120 copies a second with both GPUs otherwise idle. "Thread" is the time the calling thread is busy.

| Copy | 2560x1440 | 2560x1600 | 2560x2880 | Thread |
| --- | --- | --- | --- | --- |
| Intel to NVIDIA, EGL, both halves | 6.8 / 8.7 | 3.8 / 4.9 | 10.0 / 11.9 | 0.1 to 0.3 |
| of which NVIDIA's half by Vulkan | 0.65 / 1.0 | 0.70 / 1.0 | 1.2 / 1.9 | 0.02 |
| Intel to NVIDIA, read back and uploaded | 5.9 / 13.9 | 7.6 / 8.6 | 9.7 / 15.8 | **5.2 to 8.8** |
| NVIDIA to Intel, Vulkan, both halves | 1.5 / 6.5 | 1.9 / 7.2 | 2.7 / 7.0 | 0.06 |
| NVIDIA to Intel, read back and uploaded | 4.4 / 9.3 | 4.5 / 13.2 | 6.7 / 14.9 | 2.8 to 3.7 |

The Intel's part varies because its clock falls between frames. 2560x1440 ran first and looks dearer than the larger 2560x1600 for that reason. Reading back costs about as much
in total, but it holds the compositor's thread, which is what ShojiWM's `11777662` found as well.

### Which GPU composites

A stand-in compositor redraws the whole of both outputs, 8 windows and a full blur, at 240 and 60 Hz. That is far more than a real frame. The game stand-in draws 2560x1440 as
fast as it can and holds 2.9 GiB. Time is from the start of a frame to the end of its fence.

| Arrangement | HDMI output ready after (median / 99%) | NVIDIA memory of the compositor | Game |
| --- | --- | --- | --- |
| No compositor | | | 118 fps, 8.4 / 9.7 ms |
| Game scanned out, compositor on `DP-2` only | nothing to draw | 0 | 119 fps, 8.4 / 9.6 ms |
| Each output on its own GPU | 2.6 / 6.1 ms without the game, **14.4 / 37 ms with it** | 99 MiB | 121 fps, 8.1 / 9.5 ms, worst 27 |
| Both on the Intel, copied to HDMI | 8.0 / 14.0 ms without, **14.1 / 16.2 ms with it** | 34 MiB | 125 fps, 8.0 / 9.0 ms |

* `DP-2` on the Intel stayed on time in every row (0 dropped of 301 frames).
* The game's rate did not move by more than the spread between runs. What suffers is the desktop on the game's GPU.
* The NVIDIA drew 79 to 83 W in all four, with the GPU at 100%.

**Why FormalWM has `SHOJI_RENDER_DEVICE=integrated`.** The name misleads: it does not choose the GPU that composites. Since `5fde2c0d` (2026-12-05) every output is drawn by the GPU that
drives it, and the variable names the GPU that *clients* are offered. The spec commit of the same day (`4508626e`) says it: "apps on the intel one and games on the rtx". Before it, the whole
session ran on the NVIDIA. The commits around it are about memory: an idle compositor held 758 MiB of the 8 GB, and a game ran the card dry (`673eb480`). So the owner did not end on Intel
compositing with a copy; he left it.

| | Per screen (recommended) | All on the NVIDIA | All on the Intel |
| --- | --- | --- | --- |
| HDMI screen at 240 Hz | drawn where it is shown | the same | a whole frame of copying; a full redraw misses 4.17 ms |
| `DP-2` | untouched by a game | waits for the game and is copied | the same as per screen |
| Video memory | one screen's buffers | both screens and every app | the copy only |
| NVIDIA asleep when no screen of its own is on | possible | never | possible |
| Price | app buffers from the Intel are read by the NVIDIA, as `LINEAR` | | |

Rules that follow:

1. An output is composited by the GPU that drives it. A GPU that cannot do that (no GLES, no rendering offscreen) gets a copy.
2. Clients and the shell are offered one render device, the integrated one, so they share buffers. A window's surface feedback names the modifiers of the GPU of the output it is on, which leaves
   `LINEAR` for a window on the other GPU's screen.
3. A game is offered the discrete GPU, as in `96c37e51`. Told apart as under [From the owner's repos](#from-the-owners-repos).
4. A buffer from the other GPU is copied once into a texture of the GPU that shows it, damage only, on a GPU fence. A new buffer is dropped from the processor's cache before its first copy, if the [test](#what-the-two-can-share) proves that right. If the import fails or the pitch is one NVIDIA reads wrongly, that surface alone falls back
   to reading back on the upload thread.
5. A window on both screens has its texture on both GPUs. The same goes for wallpaper, blur and previews: a texture belongs to a device, as `1B` already says.
6. An output that appears on a GPU not in use opens that GPU then. When its last output leaves, its textures and context go within a few seconds.
7. The mapping can be overridden per GPU by PCI path, for a machine where the guess is wrong.

KWin arrived at the same: it now [composites each output on the GPU it is connected to](https://zamundaaa.github.io/wayland/2026/12/18/fixing-multi-gpu-2.html). Its author also describes how `linux-dmabuf` version 6 lets
an app [learn about more than one GPU](https://zamundaaa.github.io/wayland/2026/07/31/fixing-multi-gpu.html), which Xwayland does not support, so for X11 games rule 3 stays necessary.

### One thread, two devices

The question was whether latches planned together on one thread hold when the outputs hang on two GPUs. **They do.** `pair.c` plans as the architecture does: over the thread for both, over the GPU only when both share it.
240 Hz and 60 Hz, 4 seconds:

| Outputs | Redraw | Missed at 240 Hz | Missed at 60 Hz | Thread per frame |
| --- | --- | --- | --- | --- |
| Both on the Intel | 900x700 | 0 of 600 | 0 of 149 | 0.16 / 0.09 ms |
| Both on the Intel | almost all, with blur | 17 of 599 | 0 of 150 | 0.06 / 0.04 ms |
| Both on the NVIDIA | either | 0 of 600 | 1 of 150 | 0.04 to 0.10 ms |
| **HDMI on NVIDIA, `DP-2` on Intel** | 900x700 | 1 of 600 | 3 of 151 | 0.05 / 0.27 ms |
| **HDMI on NVIDIA, `DP-2` on Intel** | almost all, with blur | 1 of 600 | 0 of 149 | 0.09 / 0.28 ms |

* **For ten minutes it holds as well,** as an ordinary process: 156 of 143,636 frames missed at 240 Hz (0.1%) and 188 of 35,909 at 60 Hz (0.5%), 900x700 redrawn, no game beside it. The slowest frame took 36 ms. The same with `SCHED_RR` was not run.
* Switching between the two drivers costs 0.004 to 0.03 ms a frame.
* The misses at 60 Hz are the Intel waking up: alone at 60 Hz a frame of 1.4 ms sometimes took 9 to 11. Its cost has to be learned per GPU, and the margin after a rest has to be larger.
* **The plan needs one more rule.** In the first version an output whose last frame was still on its GPU stayed first in the queue, and the Intel's screen missed 236 frames although
  each took 1.3 ms. An output with a frame pending must leave the plan until its fence signals. With that, 3 were missed beside the same game.
* The slowest of the last 32 frames is a useless cost once a load of long passes shares the GPU: it says 9 ms, more than two periods. A GPU in that state has to be planned as "one frame at a time, as soon as the last is done".
* A copy between the GPUs puts one frame in both queues, with the second half after the first.

### On the real screens

Run on the AOC on HDMI (2560x1440 at 240 Hz) and the panel (2560x1600 at 240 Hz), both on the NVIDIA, through the lab's session. DP-2 went dark in the afternoon and stayed so, so **no
compositor was seen driving a real screen on the Intel**. anvil is the example compositor of our Smithay branch (`777bc415`) with
[changes for measuring](../../spikes/two-gpus/anvil-probe.patch).

**Which GPU an X11 game gets, and whether it is scanned out:**

| Compositor | OpenGL picks | Vulkan and D3D pick | Native game, fullscreen | The same scene through Proton |
| --- | --- | --- | --- | --- |
| FormalWM | NVIDIA | NVIDIA | scanned out | not fullscreen: tiled at 1192x1422 |
| anvil, main device NVIDIA | NVIDIA | NVIDIA | **scanned out** | right size, composited |
| anvil, main device Intel | **Intel**, 27 ms a picture instead of 5 | NVIDIA | composited; the picture is copied through a linear buffer, 7.3 ms instead of 6.5 | composited |
| GNOME | NVIDIA | NVIDIA | composited | composited |

What follows for Dwerg:

* **Xwayland is offered the NVIDIA while an output on it is lit.** An X11 program cannot be told apart before it opens the GPU, and OpenGL takes what Xwayland offers. On the Intel that is five times slower. In the hybrid position with
  nothing on HDMI Xwayland gets the Intel, and games get `__NV_PRIME_RENDER_OFFLOAD` at launch.
* **A window that covers its output is fullscreen, whatever it says.** Godot's Windows build under Proton makes its window one row too high (2560x1441) and does not ask for the fullscreen state, so FormalWM tiles it. This hits every Godot game under Proton,
  the owner's No Claims among them. The rule: an undecorated X11 window at the origin of an output that covers it, up to one row or column over, counts as fullscreen, and scanout crops it. FormalWM has this defect today.
* An 8 bit game on a 10 bit desktop needs `ALLOW_PRIMARY_PLANE_SCANOUT_ANY` beside Smithay's default flags. With it anvil put the game's `XR24` on the plane in place of its own `AB30`.
* **The buffer carries the GPU it came from.** Smithay only scans out a buffer labelled with the display's own GPU, and anvil labels all of them with its main one. Dwerg has to label by the GPU that made the buffer (read in the code, not run).
* Nothing may lie on top. anvil drew its title bar over a fullscreen Wayland window, and that alone ended scanout.

**From a click to the frame that answers it.** A mouse made through uinput clicks 80 times at uneven moments; the window answers with a white frame and notes when that was shown, by the display's own clock. The
window costs the GPU almost nothing, so this is the delay of the path and not of a game. HDMI, three rounds in mixed order, the median of the three:

| | Click to screen, median / 99% | Time between frames, median / 99% |
| --- | --- | --- |
| VSync in the game (FIFO), composited | 16.5 / 19.5 ms | 4.17 / 7.4 ms |
| VSync in the game (FIFO), scanned out | 14.2 / 16.4 ms | 4.17 / 8.6 ms |
| Uncapped, composited | 4.1 / 6.2 ms | 4.17 / 6.3 ms |
| Uncapped, scanned out | 4.0 / 6.2 ms | 4.17 / 5.9 ms |
| Capped at 200, fixed refresh | 4.3 / 8.0 ms | 4.7 / 7.7 ms |
| **Capped at 200, VRR** | **3.5 / 5.8 ms** | **5.00 / 5.4 ms** |
| Capped at 100, fixed refresh | 6.4 / 11.6 ms | 9.6 / 12.5 ms |
| Capped at 100, VRR | 5.4 / 10.6 ms | 10.00 / 10.4 ms |
| Uncapped, tearing | **0.8 / 1.2 ms** | 0.21 / 0.38 ms |

What a person feels in it: VSync inside the game costs 10 ms, which is easily noticed in a shooter. VRR takes away the unevenness: at 200 fps every step is 5.0 ms, where the fixed screen alternates between 4.2 and 8.3. Scanout itself saves no delay here; what it saves is the
GPU's work and the [wait behind the game](#beside-a-game-on-the-nvidia).

Three rules for the frame loop:

1. **At a fixed refresh draw late,** about 0.6 of the period after the flip, as anvil does. Drawing as soon as the game commits put a queue of two frames in front of the screen: 14.4 ms from the click instead of 4.0.
2. **With VRR or tearing draw when the game commits,** if no frame is in flight. anvil's repaint timer turned VRR into steps of 8.3 and 12.5 ms at 100 fps, and its guard against a screen that is "too fast" held tearing back altogether. Drawing on commit gave the numbers above.
3. **Tearing is the compositor's choice, not the present mode's.** NVIDIA's driver runs `VK_PRESENT_MODE_IMMEDIATE` on Wayland as a queue: 14.1 / 23.2 ms even with tearing flips. `MAILBOX` with the same flips gives 0.8 ms. Dwerg cannot repair that from outside; the hint in the settings is "VSync off, and a cap".

**The Smithay branch.** No defect was found. Tearing flips were taken every time on HDMI (82,000 in 18 s, none refused), and on the panel in one run. VRR switched on without a failed commit, and the cursor plane was moved a thousand times a second beside a game with VRR on:
`update_cursor_position` answered `Busy`, `MergedIntoQueued` or `Committed` in under 0.6 ms, mostly in 0.005. A client's framebuffer is reused on the NVIDIA: 3 made and 9,869 taken from the cache in one run. A game with VSync fell from 239 to between 60 and 216 fps while the pointer was moved that way, and lost its presentation feedback. It fell to 60 as well
when the pointer moved without any call to `update_cursor_position`, so this comes from anvil or the test and not from that function; which of the two is open. **Not provoked:** a flip or a VRR frame that the driver refuses, so the two fallbacks and the retry are unproven
on hardware. The cursor on the Intel was not run either.
X11 windows under anvil with a 60 Hz and a 240 Hz screen each got their own screen's rate (59.9 and 240.0 fps, both ways round), so the dropped patch `3e794be0`, a refresh rate per client, is not needed.

### Beside a game on the NVIDIA

**A real game leaves room.** Beside Cyberpunk 2077 at 108 fps, with the GPU 96% busy and explicit sync on, two rounds in one run:

| What asks for the GPU meanwhile | Ready after (median / 99%) |
| --- | --- |
| Small redraw of 900x700 on the NVIDIA | 0.9 / 1.6 ms |
| The same on the Intel | 2.0 / 2.5 ms |
| Copy of 2560x1440, Intel to NVIDIA, NVIDIA's half, graphics queue | 1.2 / 1.9 ms |
| The same on the copy queue | 0.6 / 1.4 ms |
| Copy of 2560x1440, NVIDIA to Intel, both halves | 3.5 / 4.1 ms |
| Copy of 2560x2880, NVIDIA to Intel, both halves | 5.1 / 6.9 ms |

No redraw was late, so a desktop on the game's GPU keeps its rate. All of this together, far more than a desktop asks for, took the game from 113 to 108 fps.

**One load does not:** a synthetic one that hands the GPU its whole frame in a single pass. That is the bad case:

| What asks for the NVIDIA while that load runs | Ready after (median / 99%) |
| --- | --- |
| Small redraw of 900x700 in GLES (0.12 ms on an idle GPU) | 7.4 / 8.7 ms |
| The same with a high priority context, which the driver grants | 7.3 / 7.6 ms |
| Vulkan copy of 2560x1440 from the Intel, graphics queue | 8.0 / 8.2 ms |
| **The same copy on the copy queue** | **0.71 / 0.99 ms** (0.70 / 0.91 when idle) |

The load's own frame took 7.5 ms, so the first three wait for one frame of it, and a 240 Hz desktop on that GPU runs at about 130 Hz. Dwerg has to survive this case without planning every game as if it were one:

* **A fullscreen game goes to scanout,** and then nothing of ours needs the GPU. An overlay or toast ends that, and each composited frame then waits for at most a frame of the game. Rule 5 of the overlays and the overlay plane keep that worst case short.
* A game in a window on HDMI: never two composited frames in the queue. If the fence of the last one is late, wait for it instead of adding another.
* A desktop on HDMI beside a game on the other screen is drawn on the NVIDIA like any other. Drawing it on the Intel and copying it over stays unneeded.
* A realtime context ([`EGL_NV_context_priority_realtime`](https://registry.khronos.org/EGL/extensions/NV/EGL_NV_context_priority_realtime.txt)) is not offered by this driver on this machine.

### Explicit sync

NVIDIA's driver puts no fence on the buffers it hands over. If it cannot give the compositor one through `linux-drm-syncobj-v1` or, for X11, through Xwayland's
Present, it waits for the GPU inside every present, and the game cannot prepare its next frame meanwhile. The same Godot scene (native Vulkan, 2560x1440, heavy on the GPU,
[`spikes/proton-share`](../../spikes/proton-share)) under FormalWM, one after the other. The runs without sync have the driver's `__NV_DISABLE_EXPLICIT_SYNC=1`:

| Client | Explicit sync | fps | Median / 99% | GPU busy | GPU time per picture |
| --- | --- | --- | --- | --- | --- |
| Wayland | yes | 149 | 6.7 / 7.4 ms | 98% | 6.5 ms |
| Wayland | no | 98 | 10.1 / 10.7 ms | 64% | 6.5 ms |
| X11 through Xwayland | yes | 151 | 6.6 / 7.9 ms | 100% | 6.5 ms |
| X11 through Xwayland | no | 93 | 10.8 / 11.9 ms | 60% | 6.5 ms |

In Windows the scene runs at 133 fps. Every frame is late by the same amount, so nothing stutters and nothing looks wrong. The one sign is a GPU that is a third idle while
the processor is not busy either. What follows for Dwerg:

* **2D:** [`linux-drm-syncobj-v1`](https://wayland.app/protocols/linux-drm-syncobj-v1) is on from the first login on the g815, on every device whose kernel driver passes `drmSyncobjEventfd`. The compositor never waits for a point on
  its main thread: a commit is applied when its acquire point has signalled. The release point is signalled when the last screen that shows the buffer has moved on, and a slower
  second screen must not hold it (FormalWM's `a9ea8c8a` and `f0cf2883`).
* **2O:** Xwayland gets the same global as any other client. X11 programs hand their points over with [Present 1.4](https://gitlab.freedesktop.org/xorg/proto/xorgproto/-/raw/master/presentproto.txt) and
  [DRI3 1.4](https://gitlab.freedesktop.org/xorg/proto/xorgproto/-/raw/master/dri3proto.txt).
* **In the log:** once per client that commits a dmabuf of an NVIDIA device without an acquire point: its name, its process and "no explicit sync, about 4 ms a frame lost". The
  same line when the global is not offered on a device, with the reason. The hardware report carries both.
* **The test measures, it does not look for the global.** `spikes/proton-share/sync.sh` starts the scene as a Wayland and as an X11 client, each with and without sync. It passes when
  the frame with sync takes at most 1.15 times the GPU time of its picture, for both kinds of client. This needs the g815, since the virtual machine has no NVIDIA driver. The VM checks the
  order: a client whose acquire point signals 50 ms late is not shown early, holds up no other window, and gets its release.

### Video memory

| Who | On the NVIDIA |
| --- | --- |
| `formalwm`, HDMI lit, at rest / after the screens had been off | 19 MiB / 109 MiB |
| Xwayland | 2 MiB |
| Shell and apps | 0, since they draw on the Intel |
| The stand-in, 8 windows and blur at 2560x1440 | 99 MiB |

**Budget: 120 MiB for Dwerg on the discrete GPU with one 2560x1440 screen, and 60 MiB while a game is scanned out there.** Three buffers of that screen are 42 MiB, the
wallpaper and its blurred copy about 15, and the rest is for copies of windows. The shell and the portal take none.

With a game that asks for 7,900 MiB the card gave it 7,424 and the compositor its 99. The game kept its rate (121 fps), and HDMI was no slower than before (14.2 / 17.4 ms). Neither side failed. Allocation that starts to fail
later, in the middle of a frame, was not provoked. There the order is: blur caches, previews and window copies of what is not visible, swapchains of screens that are off or
scanned out; then drop the frame and try again after 250 ms, as `75b8adb2` does. A client's buffer is never taken.

### Sleep

* **The NVIDIA did not sleep.** Its runtime state was active from boot on, also with both monitors off for more than six minutes, at 10 W. It holds `formalwm`, Xwayland and eight headless test compositors open,
  with 252 MiB in use. NVIDIA's own conditions are that [no application uses the driver, or little memory is in use](https://download.nvidia.com/XFree86/Linux-x86_64/595.71.05/README/dynamicpowermanagement.html), 200 MB by
  default. So with HDMI or the MUX on the NVIDIA there is nothing to win, and what wakes it could not be measured.
* **In the hybrid position with nothing on HDMI** it can sleep, and this is where Dwerg has to be careful: open the device only for an output or a game; answer dmabuf feedback for games from a table made once and
  kept, not by opening the GPU; start the shell with a Vulkan driver list that names the Intel only, because enumerating devices opens both; give Xwayland the integrated GPU.
  KWin's author warns that [importing a sync timeline](https://zamundaaa.github.io/wayland/2026/12/18/fixing-multi-gpu-2.html) can wake a GPU as well.

### Processor time

A game with 54 busy threads on 18 cores, capped at 100 fps, beside the stand-in at 60 Hz on each GPU. `sched_ext` with `lavd` was running, as the spec has it.

| Compositor runs as | Late or dropped, HDMI / `DP-2` | Game |
| --- | --- | --- |
| Ordinary process | 4 / 67 of about 300 | 100 fps, 99% at 14.6 ms |
| `nice -10` | 98 / 223 | 94 fps, 99% at 23.0 ms |
| **`SCHED_RR` 1** | **0 / 0** | 88 fps, 99% at 23.0 ms |

`SCHED_RR` 1 is what keeps it on time, and it is what `2c744745` does. `nice` does not help under this scheduler.

**With a real game it costs nothing and takes hitches away.** Cyberpunk's benchmark, five runs of each in mixed order, `teo`, 65 seconds:

| Cyberpunk under | fps | 99% | 99.9% | Worst frame | Hitches |
| --- | --- | --- | --- | --- | --- |
| gamescope alone on the screen | 105.8 to 108.5 | 11.4 to 12.0 ms | 15.6 to 20.7 ms | 21.6 to 24.0 ms | 1 to 7 |
| FormalWM, ordinary process | 112.3 to 112.7 | 11.2 to 11.3 ms | 15.5 to 18.8 ms | 21.1 to 24.0 ms | 2 to 4 |
| **FormalWM, `SCHED_RR` 1** | **113.4 to 114.2** | **10.7 to 11.0 ms** | **11.6 to 13.1 ms** | **15.1 to 17.6 ms** | **0 or 1** |

The groups do not overlap at 99.9% and at the worst frame. A person notices the average in neither; the two or three single jerks a minute are what goes away. The loss in the table with 54 threads comes from a load that leaves no core free.

Rules: only the
compositor's main thread, reset on fork so that no child inherits it, below the NVIDIA flip thread and PipeWire, and a limit on realtime processor time so that a loop cannot freeze the machine. The shell stays an ordinary process.

### OLED

* A [test of a QD-OLED monitor](https://www.techspot.com/news/114134-oled-burn-test-30-month-update.html) with desktop work, no screensaver and a bar that is always there shows after 30 months: a line where two windows meet side by side, "clearly visible", and the bar "somewhat faint". The bar is dark and
  the windows are light, so the rest of the screen wore and the bar did not. [After 24 months](https://www.pcgamer.com/hardware/gaming-monitors/after-two-years-and-over-6-000-hours-monitors-unboxeds-long-term-oled-gaming-monitor-test-shows-increasing-burn-in) the icons in the bar began to show.
* So the screensaver and powering the output off come first. The owner's times are 10 and 15 minutes, both held by a fullscreen game or video.
* **Do not shift the bar in M2.** No test was found that measures what a shift gains. A few pixels would soften the icons at best and do nothing for the bar's edge or the line between tiled windows, which is the worse mark. Hiding the bar on an OLED while a window is maximised would do more; offer it as a setting.

### Testing it

| Part | What | Where |
| --- | --- | --- |
| 1, done | Sharing, copies, fences, one thread over two devices, a load beside each arrangement, full memory, scheduling | `spikes/two-gpus/run-as-slot.sh`, on the render nodes, as a test user |
| 1, on each driver update | `probe share`, `SOAK=1200 probe soak` (700 frames are too few), `vkshare <pci of the Intel> 1 20 nvidia`. A new modifier in common or a wrong pixel changes rule 4 | the same |
| 2 | A VM with two virtual GPUs, one output on each: a window over both, moving across, output hotplug on the second GPU, a second GPU that goes away, a refused import that falls back. Rules and life cycle only; its times mean nothing | the lab, `dev/lab/scenarios/two-gpus.toml` |
| 3, in part | [Done](#on-the-real-screens) for screens on the NVIDIA. Open: a screen on the Intel. On the real screens: a compositor on the Intel, on the NVIDIA and per screen, a game fullscreen on each monitor with ordinary apps open. Scanout or copy, VRR, tearing, frame times, memory, power. NVIDIA's plane with an Intel `LINEAR` buffer. The hybrid position with HDMI empty, for sleep | a session for a test user on the g815 |

## Test plan

**In the container, on every change** (headless, software rendering):

| Client | Checks |
| --- | --- |
| Toast | As Steam does it, managed and override-redirect: four corners, both outputs, scales 1 and 2, three stacked, sliding, on the desktop, over an X11 and over a Wayland fullscreen window. To the pixel; never the keyboard; in no list; same with a bar at the top through `_NET_WORKAREA` |
| Self-placing apps | Splash screen, tool palette (`UTILITY`), desktop pet (shaped, moves itself), conky (`DOCK` and `DESKTOP`), a Wine tray popup |
| Wine-like game | Fullscreen by state and by size, sets a RandR mode, asks for the wrong output, minimises on focus loss, sends a request and waits for the answer |
| Overlay | Layer-shell with an empty input region over a fullscreen window: click reaches the game, pointer lock survives, the keyboard goes and comes back, reopens on the other output, under the lock and the authentication dialog |
| Toplevel tracker | A plain client sees the game and its own windows, no others, and its requests do nothing |
| Hotkey | `xx-hotkey-v1`: press and release while another app has the focus; a plain letter is denied |
| Fifo | A hidden client with a barrier keeps going |
| Hostile X11 client | Bad properties, huge sizes, loops of `transient-for`, dies in the middle of a drag. The compositor lives |
| Real apps | xterm, a Motif editor, a Tk app, Java Swing, Wine's notepad: open, first menu, type, copy, close; picture of each |

**In the lab VM:** two outputs at 60 and 144 Hz with a tearing client, scanout ended and resumed by an overlay that empties itself, explicit sync with a
late fence ([what it checks](#explicit-sync)), and memory pressure through a client that allocates until it fails.

**On g815:** Proton on Valve's build, NVIDIA scanout and tearing, VRR, HDR, and part 3 of [Two GPUs](#testing-it).
**On the MacBook:** the overlay plane with a game that hides the cursor, Aurora's Proton, Steam at scale 2 beside scale 1, Discord's overlay and push to talk.

**By hand, before M2 ends:** Counter-Strike 2 (native, raw input), a Unity and an Unreal game under Proton, one old game that changes the mode, Minecraft (Java),
Steam's window with menus, chat and Big Picture, a real Steam toast in each corner, Heroic, Discord's overlay with voice, MangoHud, OBS, gamescope around one game,
IntelliJ under X11, GIMP 2, one Wine program with a tray icon.

## Proposed changes

Taken into both documents on 2026-12-24. Where they differ from these tables, they count.

### `ARCHITECTURE.md`

| Where | Change |
| --- | --- |
| Decision 6 | "X11 through Smithay's `X11Wm` in the compositor, Xwayland started by the first X11 client." Loses: xwayland-satellite, because it cannot carry position, type and stacking |
| "Who may use it" | Foreign toplevels: a program without the privilege gets the list of its own windows and of games, read only. Add `xx-hotkey-v1`: open to all, with the policy for triggers, and shown in the settings |
| Process table | Remove `xwayland-satellite`; `Xwayland` stays |
| "Window frames" | An X11 window says what it is through its type and Motif hints; no frame, shadow or animation for notification, tooltip, menu, DND, splash, dock and override-redirect |
| "Direct scanout" | Rule 5 on empty surfaces; the overlay plane goes to a layer surface while the pointer is hidden; tearing for a fullscreen window that asks |
| "X11" | Replace with: the table [What Dwerg supports](#what-dwerg-supports-for-every-x11-window), outputs in X11 at their pixel size with a mapping per output, work area and primary, forwarded keys |
| "From a finger to the screen" | An output with a frame still on its GPU leaves the plan until its fence signals. A GPU busy with a game is planned one frame at a time. Costs are learned per GPU |
| "From a finger to the screen" | Two ways to draw a scanned out game: late at a fixed refresh, on its commit with VRR or tearing ([numbers](#on-the-real-screens)) |
| New: "Two GPUs" | The seven rules under [Which GPU composites](#which-gpu-composites), the memory budget of 120 and 60 MiB, what may open the discrete GPU, and that Xwayland gets the discrete one while a screen on it is lit |
| New: "Games" | How a window is taken for a game (content type, app id, environment, parents) and what follows: focus, notifications, callbacks, GPU |

### `ROADMAP.md`

| Package | Add | Check |
| --- | --- | --- |
| 1C | `fifo-v1`, `commit-timing-v1`, tearing hint, callbacks for hidden windows, the short toplevel list, oversize buffers, the `wayland-backend` panic guard. In the scene: a place asked by the client, a layer above fullscreen, "in no list" | Fifo, tracker and overlay clients |
| 1B, 2A | Memory exhaustion drops a frame and not the session; empty overlays do not end scanout; a refused async flip or VRR request falls back | Memory client; overlay that empties itself |
| 1B, 2A | Copies between GPUs: `LINEAR` through EGL on a fence, a new buffer flushed from the processor's cache first, damage only, reading back per surface as the fallback. The latch plan with two devices | `spikes/two-gpus` on the g815, the VM with two GPUs |
| 2A | Opening and closing a GPU with its outputs; compositor thread at `SCHED_RR` 1 with reset on fork and a time limit | Hotplug on the second GPU; no missed frame with every core busy |
| 2A | Label a client's buffer with the GPU that made it; `ALLOW_PRIMARY_PLANE_SCANOUT_ANY`; draw on commit with VRR and tearing | `on-screens.sh`: 200 fps with VRR in steps of 5.0 ms, 99% under 5.5 |
| 2E | Dwerg's names in NVIDIA's list without a buffer pool; the shell's Vulkan drivers limited to the integrated GPU | Memory in the hardware report |
| 2B | `xx-hotkey-v1`, pointer warp, lock and confinement that survive overlays, toasts and output changes, confinement by rule for games | Hotkey and overlay clients |
| 2C | Game class; fullscreen on the output asked for and without size limits; an undecorated X11 window that covers its output, one row over included, is fullscreen; a fullscreen game keeps its size when it loses the focus; new windows open behind it | Wine-like game |
| 2D, 2O | `linux-drm-syncobj-v1` for Wayland and Xwayland from the first login; a log line for a client without it | `sync.sh` on the g815: a frame takes at most 1.15 times its GPU time |
| 2D | `X11Wm` in place of the satellite: placement, types, stacking, override-redirect, work area, stable primary, RandR mode emulation, `IconicState`, outputs at their pixel size with a mapping per output, DPI, drag and drop, forwarded keys, display lock. Dmabuf feedback that names the strong GPU for games | Toast client, self-placing apps, hostile X11 client, real apps |
| 2F | A focused fullscreen game holds banners back; activating one gives the keyboard only on a click | Mocked bus with a game on top |
| 2M | Nothing for M2; the XEmbed bridge goes to M3 | |
| 3B | GlobalShortcuts on top of 2B's hotkeys; screen cast at 60 per second by default | |

2D grows the most. Split it: **2D** keeps the protocols, and a new **2O X11** (`crates/dwerg-comp/src/x11`) has everything in its row above. 2O needs 1C and runs beside
2C, which gives it placement and focus.

## What was run

Containers from Arch with `--rm`, no GPU, on a host under heavy load. The compositors were Sway 1.12 and labwc on wlroots' headless backend with the pixman renderer.
Xwayland 26.1.0 ran without glamor. Clients were small python-xlib programs that set each property by hand and compared pictures from `grim` with what they
had asked for, plus the real apps in the table above.

Smithay's `X11Wm` ran in `anvil` (upstream `907cdaa7`), nested in Sway on one output. The copy was changed to place a window where it asked and to apply x and y of a
configure request. COSMIC, on the same library, applies only the size after a window is mapped, so the toast would fail there as well: the library makes it
possible and the compositor has to do it.

A first round without a keyboard on the seat was thrown away: the satellite needs a focused window to attach an overlay to, and had none.

On the real screens of the g815 ran: Cyberpunk 2077, BeamNG and a Godot scene, each under FormalWM, some also under GNOME, Sway, gamescope and anvil, and the click window.

**Missing, because the g815 was switched off or a screen was dark:**

* The flush of a new buffer from the processor's cache, and the latches for ten minutes with `SCHED_RR`.
* Any compositor on a real screen of the Intel, a game on that screen, and the cursor plane there.
* The hybrid position with nothing on HDMI, for sleep. Battery.
* A refused flip or VRR frame, which the driver never gave.
* Why a game loses its presentation feedback in anvil when the test moves the pointer.

SuperTuxKart, set to a mode of its own through RandR, ended with `BadMatch` under FormalWM. That is one run and was not followed up.

The part on [two GPUs](#two-gpus) ran on the g815 itself (NVIDIA driver 620.85.02, Mesa 26.3.2, kernel 7.3.8), offscreen, on 18 of 24 cores.

* **Not run in the containers:** Discord, Steam, Proton and any game; X11 on a GPU; drag and drop, IBus and XIM; Qt 4, Java Swing (the image has no compiler for the test
  program), JetBrains, Electron; `X11Wm` with two outputs or with a client scale.
* **A test without a result:** the RandR mode change. The clients set a mode without an error, but on no stack did Xwayland mark the window as emulated, and the window
  filled the output in its full size. The rows about mode emulation rest on the owner's commits.
* The strings of Discord's client and the code of Steam's are of the day they were read. Both change with every update.
