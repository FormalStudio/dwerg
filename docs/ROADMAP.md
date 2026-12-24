# Roadmap

Every milestone ends in something that runs and has a test that says so. Inside a milestone the work
packages run at the same time, because each owns its files and talks to the others through the interfaces
WP 0 lands first. `docs/ARCHITECTURE.md` explains the crates and the budgets named here, and
[`COVERAGE.md`](COVERAGE.md) says which package has each feature of GNOME and each part of the owner's setup.

## Rules for a work package

* Edit only the files you own. A change to someone else's interface is a commit of its own, made by the owner
  of that crate, and the package that needed it says so in its report.
* **The core owner** is the agent of WP 0, and stays until M2 has ended. It alone edits `crates/dwerg-comp/src/state.rs` and
  `frame.rs`, `protocol/`, `docs/PROTOCOL.md`, the role patch in NativeDesktop's queue and the Smithay fork's queue. A package that needs a message, a
  field or a patch asks for it with a test that fails without it.
* **Each module of the compositor has its own state**, handlers and tests in its own directory. `State` holds one field per
  module. So 2B, 2C, 2D, 2I and 2K work in `dwerg-comp` side by side.
* **Starts on** is what must exist before the work begins, **finishes after** is what its last check needs.
* A package is done when its check runs in `just ci` inside the container, not when its author has seen it work.
* A new surface ships with three things: its geometry checked against `docs/research/gnome/` or its own spec, a golden image in
  dark and light at scale 1 and 2, and its entry in `budgets.toml`.
* Look and motion are design work. Packages marked **design** go to whoever does design in this project.
* Every milestone ends with the side by side run in one VM (`docs/LAB.md`): GNOME and Dwerg, the same scripted input, and
  pictures, latency and memory compared.
* Nothing starts on the owner's machines. Hardware runs happen when the owner picks the Dwerg session on the
  login screen himself (M2 onwards), and `dwerg-session report` writes what he saw to a file.

## M0: the ground everything stands on

One package, one agent, because everything after it compiles against it.

| WP | Owns | Work | Done when |
| --- | --- | --- | --- |
| 0 core | `Cargo.toml`, `justfile`, `budgets.toml`, `.github/`, `dev/Dockerfile`, `crates/*/Cargo.toml`, `crates/*/src/lib.rs`, `crates/dwerg`, `protocol/`, `docs/PROTOCOL.md`, and as core owner the files above | The workspace and its crates with interfaces: public types and functions with documentation and no behaviour. The role protocol and its table per role. The Smithay fork rebased on upstream and pinned, with patches that make the caret rectangle and content type readable and that offer something else than the clipboard to one client. The role patch moved into NativeDesktop's GPUI patch queue, and `nd-gpui` pinned. A stub compositor that accepts every role, places it by simple rules and draws it. The image pinned by digest and package snapshot | The stub starts headless, a GPUI client commits a `panel` and a `popup` for two outputs at scales 1 and 2 to it, and `just ci` is green on x86-64 and aarch64 |

The interfaces to settle here, since they are the seams the rest is cut along:

* `dwerg-anim`: `Motion` (a curve or a spring, giving value and speed at a time), `Tracker` (a finger's progress), `Clock` (virtual or real).
* `dwerg-layout`: `Desktop`, `Output`, `Workspace`, `Window`, `Command`, and `Desktop::apply(Command) -> Changes`.
* `dwerg-scene`: `Scene`, `Node`, `Transform`, `Material`, and `Scene::sample(output, time) -> Frame`.
* `dwerg-render`: `Frame` to a list of Smithay `RenderElement`s, front to back, with counters. The headless backend draws that list;
  on a display `DrmCompositor` takes it.
* `dwerg-comp`: `trait Backend`, implemented by `headless` and `nested` there and by `dwerg-tty`. The binary is the crate `dwerg`.
* `dwerg-test`: `Desk` (a compositor with a virtual clock), `Client` (a scripted Wayland client), `golden!`, `budget!`.

## M1: a desktop without a display

Windows, a panel, a dash and the overview, driven by a test. No hardware, no services.

| WP | Owns | Work | Starts on | Finishes after | Done when |
| --- | --- | --- | --- | --- | --- |
| 1A motion and layout | `crates/dwerg-anim`, `crates/dwerg-layout` | GNOME's curves, springs that take over value and speed on interruption, finger trackers with projection and rubber band. The window model: workspaces per output with soft pins, fixed or dynamic, stacking, focus history, tile groups, safe area. The overview's window placement and the workspace strip | 0 | | Unit and property tests: no jump in value or speed at any interruption, no window lost by any command sequence, placement equal to GNOME's within 2 px for the reference shots |
| 1B picture | `crates/dwerg-scene`, `crates/dwerg-render` | Nodes with float transforms, parts moving between two declared states, rounded clip, shadow, opacity, material blur, mipmapped previews, damage per output, frame counters | 0 | 1A for motion | Golden images with synthetic buffers; a part at 0, 25, 50 and 100% without stretched corners; damage tests that compare a partial redraw with a full one, pixel for pixel; passes and shaded pixels within budget |
| 1C protocols | `crates/dwerg-comp` (`shell`, `xdg`, `seat`, `sync`, `access`, `backend/headless`, `backend/nested`) | xdg-shell, seat, shm and dmabuf, subsurfaces, popups with grabs, fractional scale, decoration, layer-shell, text-input with the compositor as input method. Explicit sync (`linux-drm-syncobj`) and blockers for buffers that are not ready. `security-context-v1` and the filter of privileged globals by client. The role protocol's server side: focus, dismissal and children per role, drags with a picture, content serials, borrowed keys and commit. The last picture of a dead shell. The test control interface behind a feature | 0 | 1B for pictures | wlcs's xdg-shell, subsurface and seat suites. A hostile client: bad arguments end that client only. A client whose fence signals late keeps its old picture and delays nobody. A sandboxed and a plain client see none of the privileged globals. The switcher and OSD show content of the right serial; the panel stays in the picture after the shell is killed; a popup opens sharp on a scale 1 and a scale 2 output. A text field reports its caret before any popup asks, and gets a committed string without losing focus |
| 1D shell, **design** | `crates/dwerg-ui`, `crates/dwerg-shell` (`panel`, `dash`, `search`, `labels`, `apps`, `main`) | Tokens and controls for GNOME's look in dark and light, text scale and reduced motion, the top bar, the dash with pins, the search entry, workspace dots, the window labels in the overview, matching windows to desktop files (id, `StartupWMClass`, executable, generic icon) | the stub compositor of 0 | 1B for golden images, 1C for the dash's drag | Geometry against `geometry.json`; golden images; the workspace bar halfway at half a swipe with one commit; the shell idles with no wakeups |
| 1E test bench | `crates/dwerg-test`, `tests/`, `dev/ci` | Virtual clock, scripted clients, image comparison with a diff picture and a set per architecture, memory, wakeup, commit and latency probes, the comparison with GNOME's shots | 0 | | The bench catches a planted regression of each kind: a pixel, 1 MB, one wakeup, one commit, one extra pass, one late frame, a stale picture in a popup |

**M1 ends** with `just desk overview`: three windows open on two outputs of different scale, Super is pressed, a finger reverses the overview
halfway, a workspace switch follows, the shell is killed and comes back, and every step is checked by picture,
budget and frame log.

## M2: it runs on a machine

The owner can choose Dwerg on the login screen, use it with his apps on both displays, close the lid without leaving the desktop open to
anyone, and go back to GNOME.

| WP | Owns | Work | Starts on | Finishes after | Done when |
| --- | --- | --- | --- | --- | --- |
| 2A display | `crates/dwerg-tty` | DRM atomic, one redraw loop per output with latches planned together, late latching, VRR on the built-in panel with the latch defined for it, the external monitor at its highest rate, the cursor on the overlay plane with an atomic test, direct scanout, hotplug, modifiers and formats, HDR metadata, the safe area from the kernel. Lifts ShojiWM's flip clock, scanout feedback and VRR modules | 1B, 1C's `Backend` | | In the VM, two `vkms` outputs, one with a mode of its own at 144 Hz: each output keeps its rate; without a usable overlay plane the cursor is composited within budget; a client that covers an output is composited or scanned out and leaves within a frame; no leaked framebuffer after 1,000 hotplugs. **On hardware, from the report:** VRR on, cursor plane taken or refused and why, scanout, missed frames |
| 2B input | `crates/dwerg-comp/src/input`, `crates/dwerg-settings/src/keys.rs` | libinput devices and their settings, key bindings with GNOME's defaults and his changes, matched by key symbol with a Latin fallback, the Super tap, three-finger gestures, layouts and switching between them, shortcut inhibition, scroll factor per app, pointer constraints, tablet, touch, `input-method-v2` for ibus and fcitx5 | 1A, 1C's `seat` | 2A for `uinput` runs | Every row of the key table sends its action; recorded libinput traces replayed through `uinput` give the same progress values each run |
| 2C window management | `crates/dwerg-comp/src/wm`, `crates/dwerg-shell/src/switcher`, `crates/dwerg-shell/src/window_menu` | Move, resize, snap, tile groups, Alt+Tab, Super+Tab and same-app windows, minimise, fullscreen, window menu, attached dialogs, "not responding", placement and window rules, picture-in-picture on top, monitor switcher, windows returning after a hotplug, dragging in the overview and between workspaces | 1A, 1C's `xdg` | 1D | The window rows of `docs/research/gnome/features.md` and his tiling and rules from `owner-setup.md` |
| 2D app compatibility | `crates/dwerg-comp/src/protocols`, `crates/dwerg-comp/src/x11` | Dmabuf feedback, presentation time, clipboard, primary selection, drag and drop, activation, foreign toplevel, screen capture, cursor shape, xwayland-satellite started by the first X11 client, XSETTINGS | 1C | | All of wlcs; a matrix of GTK 4, Qt 6, Chromium, Electron, Firefox, Steam, Ghostty and NativeDesktop apps that open, type, copy, drag and close in the container |
| 2E session | `crates/dwerg-session` (`units`, `report`), `packaging/` | systemd units, environment, the entry on the login screen and its registration, autostart, the keyring and ssh agent kept, crash policy, `dwerg-session report`, the Arch package for both architectures | 0 | 2A, 2K | A VM boots to GDM, starts Dwerg, survives a killed shell, ends cleanly, and GNOME still starts afterwards |
| 2F status, **design** | `crates/dwerg-services` except what others name, `crates/dwerg-shell` (`quick`, `calendar`, `notifications`, `osd`) | Audio with volume per app, network, VPN, Bluetooth with battery levels, power profiles, airplane mode, caffeine with timers and brightness keys through FormalShell's crates; quick settings with every submenu, calendar with world clocks, message list, banners, both notification interfaces, OSDs | 1D | 1C | A mocked bus drives every tile through every state; golden images; the OSD never shows an old level; the bus sends nothing while idle |
| 2G settings store | `crates/dwerg-settings` except `keys.rs` | The typed file, its defaults, live reload, the import of the owner's settings and theme (Flexoki through the tokens), the bridge to `org.gnome.desktop.interface` for GTK apps | 0 | | Round trip of every key; an invalid file keeps the last good one and says which line is wrong |
| 2H Now Playing | `crates/dwerg-shell/src/now_playing`, `crates/dwerg-services/src/media` | The owner's GNOME extension, 1:1: look, settings, states and timing as in `docs/design/now-playing`. Logic from FormalShell's `fs-media`, `fs-kopuz` and `fs-mpris` where it does the same | 1D | 2M for the notch | The port matches `docs/design/now-playing`: geometry within 1 px, the reference pictures side by side, and a test for every setting, state and timing of the extension. A stream with a known tone gives the extension's bars. Its budget holds, and where the extension holds still there is no wakeup and no capture |
| 2I emoji picker, **design** | `crates/dwerg-shell/src/emoji`, `crates/dwerg-ui/src/caret_popup.rs`, `crates/dwerg-comp/src/paste` | `docs/design/emoji-picker/spec.md`: the picker at the caret, search in three languages at once, tones, most used, several in a row, take back, and the paste fallback that never replaces the clipboard | 1C, 1D | | Opens on the frame after the key at the caret of a GTK 4, a Chromium and a NativeDesktop field; letters typed right after the shortcut land in the search and none in the app; search under 1 ms; commit and fallback both checked by reading the field back; a clipboard owned by a client is still offered by it afterwards |
| 2J headphones panel, **design** | `crates/dwerg-shell/src/headphones`, `crates/dwerg-services/src/headphones` | Battery, noise control and device settings for AirPods and for Nothing and CMF headphones, opened from quick settings and shown once on connect | 1D | 2F's Bluetooth service | A recorded conversation with each device family replayed over a socket pair drives every control; an unknown device shows battery only |
| 2K lock, idle and sleep | `crates/dwerg-comp/src/lock`, `crates/dwerg-comp/src/idle`, `crates/dwerg-shell/src/lock` | A plain lock: clock, password and fingerprint as two PAM conversations, each started once. On key, on idle and before suspend, with a logind delay that is released when every output shows the lock. Screen off and suspend after his times. One inhibitor list fed by `idle-inhibit`, `org.gnome.SessionManager`, `org.freedesktop.ScreenSaver`, fullscreen windows and caffeine | 1C, 1D | 2A | No frame of the session after a wake, in the VM with a real suspend; the lock process killed in any state never shows a window; a client's inhibitor on each of the names stops idle and leaves with the client; only the inherited socket can unlock |
| 2L settings portal and authentication | `crates/dwerg-portal` (`main`, `settings`), `crates/dwerg-services/src/agents/polkit.rs`, `crates/dwerg-shell/src/dialogs/auth` | `xdg-desktop-portal-dwerg` with the Settings interface (dark, accent, contrast) and the portal configuration that routes the rest: files to Trove, print and e-mail to the GTK backend. The polkit agent and its dialog | 1D, 2G's types | | Flatpak, Chromium and libadwaita apps come up dark; `pkexec` with a right, a wrong and a cancelled password |
| 2M the bar on his panel, **design** | `crates/dwerg-shell/src/panel` (from 1D) | The bar as tall as the notch and laid out around it, inset for the rounded corners, clock on the right, on the primary output; other outputs keep their safe area without a bar. Tray with overflow, input source, Caps and Num Lock, battery percentage, camera, microphone and location, and none where the kernel draws the light itself | 1D | 2B for layouts | Golden images on the built-in panel's geometry (3024x1964, notch 368x63) and without a notch; no item under the notch with 0 to 12 tray icons; the indicator within a frame of the stream and gone after it |

**M2 ends** with the owner's first session on hardware, a lid closed and opened in it, and `dwerg-session report` within the budgets.

## M3: he can stay

What a day of work needs. The GNOME session stays installed.

| WP | Owns | Work | Done when |
| --- | --- | --- | --- |
| 3A lock screen and greeter, **design** | `crates/dwerg-shell` (`lock` from 2K, `greeter`) | GNOME's lock screen: the motion from clock to prompt, blurred wallpaper, notifications by their setting. The greeter for greetd with its PAM service | The shot `lock`; a VM logs in through the greeter with a right and a wrong password, a fingerprint mock and another session |
| 3B portal | `crates/dwerg-portal` except `settings` | Screen cast, screenshot, remote desktop, global shortcuts (1Password), notifications, access, app chooser, background with its tile, inhibit, input capture. While something is shared: the indicator, no banners, and the bar's private content hidden until hovered | A browser call shares a window and an output in the container; a shortcut registered by an app fires while another app has the focus |
| 3C app grid and search, **design** | `crates/dwerg-shell` (`grid`, `folders`, `results`), `crates/dwerg-services/src/search.rs` | Pages, folders, drag to reorder, search over apps with full names, files, settings, system actions and a calculator, and GNOME's search providers over D-Bus | First result within one frame of the key; a provider that is slow or dies delays nobody |
| 3D agents and dialogs | `crates/dwerg-shell/src/dialogs` except `auth`, `crates/dwerg-services/src/agents` except `polkit.rs` | Keyring prompter, network and Bluetooth secrets, end session whose buttons never move while the list of blockers changes, run dialog, mount passwords and busy drives, removable drives | Each prompt answered and cancelled against a mock |
| 3E power and colour | `crates/dwerg-comp/src/color`, `crates/dwerg-services/src/{power,brightness}.rs` (from 2F), `location.rs` there | Dimming, low battery, brightness per output with the backlight in perceived steps and DDC/CI with read-back, the light sensor's curve, night light and white point through the colour matrix, HDR gain for sunlight, ICC, time zone by location | Virtual clock tests for every timer; matrices against computed values; a mock monitor that drops writes still ends at the last value |
| 3F capture, **design** | `crates/dwerg-shell/src/capture`, `crates/dwerg-comp/src/capture` | The screenshot and recording surface, area, window and screen, drawing on a screenshot, recording with the V4L2 encoder | A saved picture equals the frame it was taken from |
| 3G Settings app, **design** | `apps/dwerg-settings` | Display, keyboard, touchpad, network, Bluetooth, sound, power, notifications, appearance. A NativeDesktop app; the only missing app that blocks leaving GNOME (`docs/research/reuse.md`) | Every control changes the running desktop in a test |
| 3H dock, **design** | `crates/dwerg-shell/src/dock`, `crates/dwerg-services/src/drives.rs` | The dock at the edge he uses, hiding from windows, opened by pressure, window previews, trash and drives, with the times in `owner-setup.md` | A trace of each of those times; no wakeup while hidden |

**M3 ends** when the owner has worked a week in Dwerg without going back, and the memory after a day is within budget.

## M4: the rest of his setup, and plugins

| WP | Owns | Work | Done when |
| --- | --- | --- | --- |
| 4A plugin host | `crates/dwerg-plugin-api`, `crates/dwerg-plugin-host`, `crates/dwerg-shell/src/plugins` | JavaScript in QuickJS, a sandboxed process per plugin, as `docs/research/plugins.md` has it: manifest and permissions, the interface tree, the shell as broker for network and D-Bus in one small module, limits, reload, settings pages. An extension point for actions on a picture, which the document does not have yet | The hostile plugins of `spikes/plugins` as tests, on x86-64 and on aarch64 with 16 KB pages; the broker's own tests (redirects, private addresses, forbidden names); no plugin costs the shell a frame |
| 4B first plugins | `plugins/` | Weather beside the clock, then calendar reminders with events from ICS and CalDAV, then text recognition on a screenshot | Each starts headless in CI and has its first tree; what the interface lacked is written down and added by 4A |
| 4C clipboard history, **design** | `crates/dwerg-shell/src/clipboard`, `crates/dwerg-comp/src/clipboard` | History in memory with pins on disk, search with borrowed keys, commit or paste into the app. In the picker's popup at the caret. Skips what a password manager marks | A marked copy never reaches the history; nothing but pins on disk |
| 4D accessibility and input methods | `crates/dwerg-shell/src/a11y`, `crates/dwerg-comp/src/a11y` | AccessKit tree of the shell with positions on the screen, Orca's key grabs, magnifier, on-screen keyboard, candidates of an input method at the caret, high contrast, sticky, slow and bounce keys, keyboard access to the bar | Every control of the shell has a name, a role and a place in the tree |
| 4E session restore | `crates/dwerg-session/src/restore.rs`, `crates/dwerg-comp/src/restore` | Apps and windows back on their workspace, output and size after login | Log out and in with ten windows on two outputs: all back, none twice |
| 4F housekeeping | `crates/dwerg-session` (`scopes.rs`, `housekeeping.rs`) | A systemd scope per app, with apps that show nothing and play nothing on the efficiency cores; the disk-full warning; old thumbnails and temporary files | An app moves to the efficiency cores when hidden and back within a frame of being shown |

**M4 ends** when each row of `docs/COVERAGE.md` is a passing test, a plugin or a written "no".

## M5: other people's machines

Installer packages beyond Arch, Intel, AMD and NVIDIA hardware, translation, right-to-left layout, the
settings import for any GNOME user, touch screens, documentation for plugin authors and their index, a first public release.

## What can go wrong, and when we would know

| Risk | Shows up in | If it happens |
| --- | --- | --- |
| Upstream Smithay moves under the fork | M0, then each month | Send the patches upstream one at a time; the queue is small enough to rebase by hand |
| The GPUI role patch conflicts with a GPUI update | each NativeDesktop update | It is one file and a few match arms. The compositor also speaks layer-shell, so the shell can run without it, with its own animations |
| The Apple GPU driver does not take a plane or a modifier we count on | 2A, first hardware session | Compose instead. The budget assumes composing, the cursor included; planes are a saving, not a requirement |
| One thread misses deadlines with two outputs | the two-output spike, then 2A | Decision 5 in `ARCHITECTURE.md` is provisional for that reason. The scene is sampled into a list that owns what it needs, so drawing can move to a thread |
| Software rendering hides a GPU cost | M1 to M2 | Budgets count passes and shaded pixels, which are the same on any driver; times come from the hardware report |
| The core owner becomes the queue everyone waits in | M1 | Requests come with a failing test, and additions to the protocol never change what is there |
| Two agents need one file | any milestone | The tables above. If it still happens, the owner of the file makes the change |
