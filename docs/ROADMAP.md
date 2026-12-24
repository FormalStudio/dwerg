# Roadmap

Every milestone ends in something that runs and has a test that says so. Inside a milestone the work
packages run at the same time, because each owns its files and talks to the others through the interfaces
WP 0 lands first. `docs/ARCHITECTURE.md` explains the crates and the budgets named here.

## Rules for a work package

* Edit only the files you own. A change to someone else's interface is a commit of its own, made by the owner
  of that crate, and the package that needed it says so in its report.
* `interfaces` in the tables means public types and functions with documentation and no behaviour. They land in
  WP 0 and are what the others compile against.
* A package is done when its check runs in `just ci` inside `dwerg-dev`, not when its author has seen it work.
* A new surface ships with three things: its geometry checked against `docs/research/gnome/`, a golden image in
  dark and light at scale 1 and 2, and its entry in `budgets.toml`.
* Look and motion are design work. Packages marked **design** go to whoever does design in this project; the
  others need no taste, only care.
* Every milestone ends with the side by side run in one VM (`dev/lab`): GNOME and Dwerg, the same scripted input, and
  pictures, latency and memory compared.
* Nothing starts on the owner's machines. Hardware runs happen when the owner picks the Dwerg session on the
  login screen himself (M2 onwards), and `dwerg-session report` writes what he saw to a file.

## M0: the ground everything stands on

One package, one agent, because everything after it compiles against it.

| WP | Owns | Work | Done when |
| --- | --- | --- | --- |
| 0 | `Cargo.toml`, `justfile`, `budgets.toml`, `.github/`, `crates/*/Cargo.toml`, `crates/*/src/lib.rs`, `protocol/dwerg-shell-v1.xml` | The workspace and its crates with interfaces. The protocol XML. The Smithay fork rebased on upstream and pinned, with a patch that makes the caret rectangle and content type readable. The role patch from `spikes/foundation` moved into NativeDesktop's GPUI patch queue, and `nd-gpui` pinned. `just ci` (format, clippy, tests, budgets) in the container | An empty headless compositor starts, a GPUI client commits a `panel` surface to it, and `just ci` is green on x86-64 and aarch64 |

The interfaces to settle here, since they are the seams the rest is cut along:

* `dwerg-anim`: `Motion` (a curve or a spring, giving value and speed at a time), `Tracker` (a finger's progress), `Clock` (virtual or real).
* `dwerg-layout`: `Desktop`, `Output`, `Workspace`, `Window`, `Command`, and `Desktop::apply(Command) -> Changes`.
* `dwerg-scene`: `Scene`, `Node`, `Transform`, `Material`, and `Scene::sample(output, time) -> Frame`.
* `dwerg-render`: `Renderer::draw(&Frame, target) -> Drawn` with damage and counters.
* `dwerg-test`: `Desk` (a compositor with a virtual clock), `Client` (a scripted Wayland client), `golden!`, `budget!`.

## M1: a desktop without a display

Windows, a panel, a dash and the overview, driven by a test. No hardware, no services.

| WP | Owns | Work | Needs | Done when |
| --- | --- | --- | --- | --- |
| 1A motion and layout | `crates/dwerg-anim`, `crates/dwerg-layout` | GNOME's curves, springs that take over value and speed on interruption, finger trackers with projection and rubber band. The window model: workspaces per output with soft pins, stacking, focus history, tile groups, safe area. The overview's window placement and the workspace strip | 0 | Unit and property tests: no jump in value or speed at any interruption, no window lost by any command sequence, placement equal to GNOME's within 2 px for the reference shots |
| 1B picture | `crates/dwerg-scene`, `crates/dwerg-render` | Nodes with float transforms, rounded clip, shadow, opacity, material blur, mipmapped previews, damage per output, frame counters | 0 | Golden images with synthetic buffers; damage tests that compare a partial redraw with a full one, pixel for pixel; passes and shaded pixels within budget |
| 1C protocols | `crates/dwerg-comp` (`state`, `shell`, `xdg`, `seat`, `backend/headless`, `backend/nested`) | xdg-shell, seat, shm and dmabuf, subsurfaces, popups with grabs, fractional scale, decoration, layer-shell, text-input with the compositor as input method, the role protocol's server side with borrowed keys and commit, the test control interface | 0 | wlcs's xdg-shell, subsurface and seat suites; a hostile client test (each request with bad arguments ends that client only); a scripted text field reports its caret before any popup asks, and receives a committed string without losing focus |
| 1D shell, **design** | `crates/dwerg-ui`, `crates/dwerg-shell` (`panel`, `dash`, `search`, `main`) | Tokens and controls for GNOME's look in dark and light, the top bar, the dash, the search entry, workspace dots, the window labels in the overview | 0 | Geometry against `geometry.json`; golden images; the shell idles with no wakeups |
| 1E test bench | `crates/dwerg-test`, `tests/`, `dev/ci` | Virtual clock, scripted clients, image comparison with a diff picture, memory, wakeup and latency probes, the comparison with GNOME's shots | 0 | The bench catches a planted regression of each kind: a pixel, 1 MB, one wakeup, one extra pass, one late frame |

**M1 ends** with `just desk overview`: three windows open, Super is pressed, a finger reverses the overview
halfway, a workspace switch follows, the shell is killed and comes back, and every step is checked by picture,
budget and frame log.

Order of merging: 1A and 1E have no picture and land first. 1B and 1C meet in `dwerg-comp/src/frame.rs`, owned
by 1C. 1D develops against 1C's nested backend in the container.

## M2: it runs on a machine

The owner can choose Dwerg on the login screen, use it with his apps, and go back to GNOME.

| WP | Owns | Work | Needs | Done when |
| --- | --- | --- | --- | --- |
| 2A display | `crates/dwerg-tty` | DRM atomic, one redraw loop per output, late latching, VRR, cursor plane, direct scanout, hotplug, suspend, modifiers and formats, HDR metadata. Lifts ShojiWM's flip clock, scanout feedback and VRR modules | 1B, 1C | A VM with two virtual outputs (`vkms`) at 60 and 144 Hz: each output keeps its own rate; scanout chosen for a fullscreen client and left within a frame; no leaked framebuffer after 1,000 hotplugs |
| 2B input | `crates/dwerg-comp/src/input`, `crates/dwerg-settings/src/keys.rs` | libinput devices and their settings, key bindings with GNOME's defaults, three-finger gestures, pointer constraints, tablet, touch, xkb layouts, `input-method-v2` for ibus and fcitx5 | 1A, 1C | Recorded libinput traces replayed through `uinput` in the VM give the same progress values each run |
| 2C window management | `crates/dwerg-comp/src/wm`, `crates/dwerg-shell/src/switcher.rs` | Move, resize, snap, tile groups, Alt+Tab and Super+Tab, minimise, fullscreen, window menu, dragging in the overview and between workspaces | 1A, 1C | The window rows of `docs/research/gnome/features.md` |
| 2D app compatibility | `crates/dwerg-comp/src/protocols`, `crates/dwerg-comp/src/x11.rs` | Dmabuf feedback, presentation time, clipboard, primary selection, drag and drop, activation, idle inhibit, foreign toplevel, screencopy, cursor shape, xwayland-satellite started by the first X11 client | 1C | All of wlcs; a matrix of GTK 4, Qt 6, Chromium, Electron, Firefox, Steam, Ghostty and NativeDesktop apps that open, type, copy, drag and close in the container |
| 2E session | `crates/dwerg-session`, `packaging/` | systemd units, environment, the entry on the login screen, logind, crash policy, `dwerg-session report`, the Arch package for both architectures | 0 | A VM boots to GDM, starts Dwerg, survives a killed shell, ends cleanly, and GNOME still starts afterwards |
| 2F status, **design** | `crates/dwerg-services` except `media` and `headphones`, `crates/dwerg-shell` (`quick`, `calendar`, `notifications`, `osd`) | Audio, network, Bluetooth, power, brightness and tray through FormalShell's crates; quick settings with every submenu, calendar, banners, OSDs | 1D | A mocked bus drives every tile through every state; golden images; the bus sends nothing while idle |
| 2G settings store | `crates/dwerg-settings` except `keys.rs` | The typed file, its defaults, live reload, the import of the owner's settings, the bridge to `org.gnome.desktop.interface` for GTK apps | 0 | Round trip of every key; an invalid file keeps the last good one and says which line is wrong |
| 2H Now Playing | `crates/dwerg-shell/src/now_playing`, `crates/dwerg-services/src/media` | The owner's GNOME extension carried over, look and behaviour unchanged. The `bar-item` slot around the notch, cover, title, spectrum, the popup with controls and players. MPRIS and Kopuz sources and the spectrum from FormalShell's `fs-media`, `fs-kopuz` and `fs-mpris`; animated covers as a strip of pictures | 1D | Golden images with and without a notch; a test sink with a known tone gives known bars; the idle and playing budgets hold, and each reason to stop (pause, fullscreen, lock, output off, power saver, reduced motion) brings wakeups to zero and closes the capture |
| 2I emoji picker, **design** | `crates/dwerg-shell/src/emoji`, `crates/dwerg-comp/src/paste.rs` | The picker at the caret, search with the names from FormalShell's emoji data, skin tones, recent ones, commit, and the paste fallback | 1C, 1D | Opens on the frame after the key at the caret of a GTK 4, a Chromium and a NativeDesktop field; letters typed right after the shortcut land in the search and none in the app; commit and fallback both checked by reading the field back; the old clipboard is back afterwards |
| 2J headphones panel, **design** | `crates/dwerg-shell/src/headphones`, `crates/dwerg-services/src/headphones` | Battery, noise control and device settings for AirPods and for Nothing and CMF headphones, opened from quick settings and shown once on connect | 1D, 2F's Bluetooth service | A recorded conversation with each device family replayed over a socket pair drives every control; an unknown device shows battery only |

**M2 ends** with the owner's first session on hardware and `dwerg-session report` within the budgets.

## M3: he can stay

What a day of work needs. The GNOME session stays installed.

| WP | Owns | Work | Done when |
| --- | --- | --- | --- |
| 3A lock and greeter | `crates/dwerg-shell` (`lock`, `greeter`), `crates/dwerg-comp/src/lock.rs` | The lock with password and fingerprint at once, the greeter for greetd, the clock-to-prompt motion | Killing the lock process in any state never shows a window; suspend locks before the display goes dark |
| 3B portal | `crates/dwerg-portal` | Screen cast, screenshot, remote desktop, global shortcuts, settings, notifications, access, app chooser, background, inhibit | A browser call shares a window and an output in the container; Flatpak and libadwaita apps come up dark |
| 3C app grid and search, **design** | `crates/dwerg-shell` (`grid`, `folders`, `results`) | Pages, folders, drag to reorder, search over apps, files, settings and a calculator | First result within one frame of the key |
| 3D agents and dialogs | `crates/dwerg-shell/src/dialogs`, `crates/dwerg-services/src/agents` | polkit, keyring prompter, network and Bluetooth secrets, end session, run dialog, mount passwords | Each prompt answered and cancelled against a mock |
| 3E power and colour | `crates/dwerg-comp` (`idle.rs`, `color.rs`), `crates/dwerg-services/src/power.rs` | Idle, dim, sleep, low battery, night light, ICC, white point, brightness per output with DDC/CI, HDR gain | Virtual clock tests for every timer; colour ramps against computed values |
| 3F capture, **design** | `crates/dwerg-shell/src/capture`, `crates/dwerg-comp/src/capture.rs` | The screenshot and recording surface, area, window and screen, the indicator in the bar | A saved picture equals the frame it was taken from |
| 3G Settings app, **design** | `apps/dwerg-settings` | Display, keyboard, touchpad, network, Bluetooth, sound, power, notifications, appearance. A NativeDesktop app; the only missing app that blocks leaving GNOME (`docs/research/reuse.md`) | Every control changes the running desktop in a test |

**M3 ends** when the owner has worked a week in Dwerg without going back, and the memory after a day is within budget.

## M4: his extensions, and everyone's

| WP | Owns | Work |
| --- | --- | --- |
| 4A plugin host | `crates/dwerg-plugin-host`, `crates/dwerg-plugin-api` | The host as `docs/research/plugins.md` settles it. Its process, its memory limit, and slots in the bar, quick settings, calendar and search |
| 4B a first plugin | `plugins/weather` | A real plugin against the interface, to find what is missing in it: a bar item, a popup, a timer, the network |
| 4C clipboard history, **design** | `crates/dwerg-shell/src/clipboard`, `crates/dwerg-comp/src/clipboard.rs` | History in memory with pins on disk, search with borrowed keys, commit or paste into the app. Skips what a password manager marks |
| 4D the owner's bar, **design** | `crates/dwerg-shell/src/panel` | Layout around the notch, the pieces of his bar extensions that are not in M1 to M3 |
| 4E accessibility | `crates/dwerg-shell/src/a11y`, `crates/dwerg-comp/src/a11y` | AccessKit tree of the shell, Orca's key grabs, magnifier, on-screen keyboard, reduced motion, high contrast |
| 4F session restore | `crates/dwerg-session/src/restore.rs`, `crates/dwerg-comp/src/restore.rs` | Windows back on their workspace, output and size after login |

**M4 ends** when each row of `docs/research/owner-setup.md` is covered by a feature, a plugin or a written "no".

## M5: other people's machines

Installer packages beyond Arch, Intel, AMD and NVIDIA hardware, translation, right-to-left layout, the
settings import for any GNOME user, documentation for plugin authors, a first public release.

## What can go wrong, and when we would know

| Risk | Shows up in | If it happens |
| --- | --- | --- |
| Upstream Smithay moves under the fork | M0, then each month | Send the patches upstream one at a time; the queue is small enough to rebase by hand |
| The GPUI role patch conflicts with a GPUI update | each NativeDesktop update | It is one file and a few match arms. The compositor also speaks layer-shell, so the shell can run without it, with its own animations |
| The Apple GPU driver does not take a plane or a modifier we count on | 2A, first hardware session | Compose instead. The budget assumes composing; scanout is a saving, not a requirement |
| Software rendering hides a GPU cost | M1 to M2 | Budgets count passes and shaded pixels, which are the same on any driver; times come from the hardware report |
| Two agents need one file | any milestone | The tables above. If it still happens, the owner of the file makes the change |
