# Architecture

How Dwerg is built, and why. Numbers name the command or file they come from. The spike behind most of them is
`spikes/foundation/run.sh`; its results are in [Measurements](#measurements).

## Decisions

| | Decision | Lost to it |
| --- | --- | --- |
| 1 | A new compositor on the owner's Smithay fork, with about 10,000 lines of ShojiWM's modules lifted in | Depending on `shojiwm_lib`; forking cosmic-comp or anvil |
| 2 | Two processes. The shell supplies pictures as Wayland surfaces with a role; the compositor owns where they are, how large, how opaque, what is blurred behind them, and every animation between those | GPUI inside the compositor; plain layer-shell |
| 3 | The shell is raw GPUI from NativeDesktop's pinned fork, with `nd-theme` for colours. Apps, Settings included, use `nd` | The shell on `nd`; a toolkit of our own |
| 4 | Shell popups stay mapped while closed, one surface each, so the compositor opens them on the frame after the key | Making a window when it is asked for |
| 5 | One compositor thread for protocol, layout and drawing; one redraw loop per output, latched together. Large uploads of shm buffers go to a worker with a GL context of its own | A render thread per output |
| 6 | X11 through Smithay's `X11Wm` inside the compositor. Xwayland is a process of its own, started by the first X11 client | xwayland-satellite, which cannot carry a window's place, type and stacking |
| 7 | A shell crash costs nothing but a moment of a still panel. A compositor crash ends the session at the login screen | Restarting the compositor under running apps |
| 8 | Now Playing and the emoji picker are part of the shell, on from the first login (owner, 2026-12-24). The compositor is an input method for the shell from the first version | Both as plugins |
| 9 | FormalShell's service crates as a pinned dependency, inside the shell process | A daemon per service |
| 10 | With two GPUs each output is composited by the one it hangs on; apps are offered the integrated one, games the discrete one | One GPU that composites everything and copies to the other's screens |

## A. What the compositor stands on

**Decision: a compositor of our own on `FormalSnake/smithay`.**

| | Frame path | What fights a GNOME-shaped scene | Upkeep |
| --- | --- | --- | --- |
| **`shojiwm_lib`** | Mature: scanout, VRR, colour, NVIDIA. But `render_surface_frame` is one function of 2,442 lines | Windows are decorated by a tree a config runtime produces; that runtime is named 188 times in the 19,746-line `backend/tty.rs` and 227 times in `input.rs`, and the state type cannot be built without it. An overview would be written against that tree | 128,800 lines we do not control, or a hard fork of them |
| **Smithay fork, own compositor** | Ours, about 1,000 lines for the first version | Nothing | The fork's branch `dwerg`: upstream of 2026-12-24 and 12 patches, kept as a small queue ([smithay.md](research/smithay.md)) |
| **cosmic-comp** | Good | Tiling and COSMIC's own shell protocols | **GPL-3.0.** Dwerg is MIT, so it is out before the technical question |
| **anvil** | Smithay's demo | A demo's structure: every feature in one state type | The same dependency as our own compositor, plus code we would replace |

niri is GPL as well: its behaviour may be studied, its code may not be used.

**Lifted from ShojiWM** (MIT, notice kept in each file), chosen because they name its state type rarely or never:
screencopy (821 lines), colour management (1,038), presentation (1,697),
VRR (363, which wraps Smithay's `DrmCompositor`), foreign buffers (1,151), scanout feedback (331), DRM colour metadata (1,115) and ICC (403), tearing (262),
output power (243), GPU memory accounting (618), thread priority (262), and the flip clock from `tty.rs`.
Not lifted: its gamma module, which needs a `GAMMA_LUT` the owner's display driver does not have, its renderer, input, window decoration, effects, config and portal (which brings a second toolkit, iced).

**Lessons taken without code**, all from ShojiWM's and FormalShell's notes:

* A frame without damage still has to wait for the estimated vblank before the next callback, and a surface gets one
  callback per refresh. Otherwise a client that redraws on callbacks spins a core.
* The cursor keeps its buffer identity between frames, or its plane is reprogrammed each time.
* The clear colour is black behind a fullscreen window, or scanout is refused at the edges.

## B. How the shell draws

**Decision: two processes and a private protocol of roles.** The spike attacked it; it held.

| | Role protocol (chosen) | GPUI in the compositor | Layer-shell |
| --- | --- | --- | --- |
| Animation while the shell is busy | Unaffected | Stops: layout and drawing share the thread | Stops: the client moves its own surface |
| Shell crash | Panel stands still, comes back (needs [care](#when-something-crashes)) | The session is gone | Panel disappears, comes back |
| Key to first frame of a popup | Next frame, the picture is already there | Next frame, if layout fits in it | A round trip, and layout, and a buffer |
| Overview: windows and shell in one motion | One progress value moves both | Same | Two clocks that drift |
| Memory | A second process, a buffer per surface | Saves the second GPU context | As the role protocol |
| Work | 103 lines in GPUI | A GPUI platform for a foreign event loop, and Vulkan pictures shared with a GLES renderer | None |

**What GPUI allows**, read in `gpui-pre` 0.3.11 as NativeDesktop vendors it, and tried in the spike:

* Many surfaces from one process, transparent, at fractional scale. Layer-shell and anchored popups exist already.
* A role of our own is one more `WindowKind` and one more surface state. `spikes/foundation/gpui-shell-role.patch` is
  all of it.
* Its frame loop runs on `wl_surface.frame`. With nothing dirty it stops. After one draw it waits for the callback, so a hidden surface that is
  given none stays on its old picture however often it is asked to redraw. The compositor therefore gives hidden surfaces of the shell their callbacks
  too, ten a second at most and at once when an `update` waits, and a content serial says which picture is there (below).
* It has no drag with a picture (only file paths), no popup with a role surface as its parent, and does not report where a
  control is on the screen, since Wayland does not tell it. The role protocol supplies all three.
* Every window has an atlas of its own (1024x1024, 1 MB for text and 4 MB for colour), its own pipelines, and a path
  texture with four times multisampling: 20 bytes per pixel on top of the swapchain. A surface as large as the
  built-in panel (3024x1964) allocates about 190 MB. That is the one real cost of the design, so:
  1. No shell surface covers a screen. The overview's background, scrims, dimming and wallpaper are the compositor's.
  2. Three patches in NativeDesktop's GPUI queue (`ac288516`), which its apps gain from too: one atlas and one set of pipelines
     per process, path textures on first use, and no swapchain for a hidden window. Ten windows with nine of them hidden take 72 MB of PSS,
     against 274 MB before with all ten visible (drawn in software, single runs). Package 1G adds the popup that is kept ready and keeps its swapchain, the same
     figures on a real GPU, and the gate.

**Raw GPUI, not `nd`.** `nd` keeps a retained copy of every window's tree for its element updates and has no place for
a role in its window kinds. The shell needs neither its native controls nor its cross-platform layer. It does take
`nd-gpui` (the pinned GPUI, so there is one fork and one patch queue) and `nd-theme`, which
brings only `nd-core` with it.

### The role protocol

The rules per role (focus, modality, what a click outside does, input region, children, content rule) are in
[`PROTOCOL.md`](PROTOCOL.md), the messages in `protocol/dwerg-shell-v1.xml`. Both belong to the core owner
(`docs/ROADMAP.md`). The principles behind them:

* **A role, never a position.** The role settles the layer, the material and the motion. Drags, menus of the dash and the tray, and
  tooltips are surfaces of the protocol too, with a parent, so nothing in the shell needs layer-shell or xdg-shell.
* **What is dragged is the compositor's too,** in the shell, between apps and across both ([drag-and-drop.md](design/drag-and-drop.md), package 2Q). An app says what the picture is, where it lay and where it
  goes, over one small public protocol; one that says nothing has its icon surface carried in the same way.
* **Two declared states, one motion.** A surface can be cut into parts. The shell declares how a part looks at the start and at the end
  (rectangle, corners, opacity, colour), and the compositor draws every step between them from the progress of the motion or the
  finger. That is how the workspace dots are halfway at half a swipe, how a submenu pushes the rows below it down, and how
  the OSD's bar moves, with one commit by the shell and none on the way. What cannot be said that way is animated by the shell and
  has a commit budget: a slider under the finger, a toggle's colour, a spinner.
* **A surface is drawn at the scale of the output it is on.** The owner's normal setup is scale 2 beside scale 1. What shows on
  several outputs at once (the OSD) has a surface for each. A popup has one, see [below](#memory-of-closed-popups).
* **A picture has a content serial.** The compositor numbers what it has told the shell, and a commit says what it answers. Quick
  settings, calendar and the emoji picker open at once with the picture that is there. The switcher and the OSD wait for the
  commit with the serial of the key, because a wrong list or an old volume is worse than a short wait.
* **The wait has an end, and nothing depends on it but the picture.** Alt+Tab switches in the compositor, from its own focus
  history, whether or not a list is shown. GNOME shows the list 150 ms after the key (`docs/research/gnome/windows.md`), so that is the
  time the shell has: the list appears then, or on the first frame after its commit if that is later, and never when Alt was let go before.
  The OSD of the volume and the brightness is not waited for at all: the key is told to the shell as an `action`, and the shell opens it with the
  commit that has the new value. It knows that before PipeWire or logind has answered, so the OSD never shows an old one. A device that does not
  do what it was told is shown as it is with the next key.
  These keys work behind the lock too. An OSD that opens there is drawn over the lock and says no device's name. One from
  before the lock is gone with the session.
* **State goes one way each.** The compositor sends the model (windows, workspaces, outputs, focus) and rest points of motions. The shell
  sends commands.
* **Authentication stands alone.** The role of the authentication dialog closes every popup and takes the whole picture, the bar and every plugin's part
  included, so nothing can sit beside it and pretend to belong to it.
* **A plugin's part has no role of its own.** The shell draws it, in the role of the part it replaces, and the compositor cannot tell the difference.
* **Typing without focus.** One popup at a time may borrow the keyboard: it gets keys while the app keeps its focus, and
  it can commit text into that app. See [the emoji picker](#the-emoji-picker).
* **Shown or not.** The compositor says when a surface cannot be seen: covered, output off, locked, or closed. Fewer frame
  callbacks slow its drawing down, but do not end the work behind it, such as listening to audio.

### Who may use it

A private path in the runtime directory keeps out sandboxed apps only: any other program of the user can open it, read the window
list, borrow keys and type. So:

* **What the compositor starts gets an inherited socket:** the shell, the lock and the greeter. The role protocol exists on those
  connections only, and unlocking on the lock's only.
* **Five globals are privileged:** screen capture, `input-method-v2`, virtual keyboard, data control and foreign toplevels. Each has a filter by
  client. The shell sees them, and so do programs the user has allowed in the settings. Nobody else is told they exist, with one exception.
* **The portal gets pictures only of what the user has chosen.** It speaks for every app that asks, so it does not see the globals for screen capture. It has
  [`dwerg-share-v1`](../protocol/dwerg-share-v1.xml) instead, which nobody else sees: it names the app, the shell asks the user, and the compositor gives out sources for what was chosen.
  The compositor keeps the list and ends a share itself, before the portal is told ([the rules](PROTOCOL.md#sharing-the-screen)).
  * The portal takes questions about casts and pictures only from the owner of `org.freedesktop.portal.Desktop`, since the question says which app it is for and what that was allowed before.
  * It is told that the session is about to end by the shell, and that it ends or stays by the compositor. It knows them by the owner of `org.dwerg.Shell` and `org.gnome.SessionManager`, and since the bus gives a name to whoever asks first, by the process as well: the compositor's listens on the Wayland socket, and the shell's is a child of that. While somebody else has such a name nobody is let in by it: apps are not told then, and the session ends all the same.
  * It takes an answer only from who it asked (`dwerg-calls`), and so does the shell where it asks who the portal is. `dbus-daemon` hands on a reply that nobody asked for, and zbus takes that for the answer: a program could have been the frontend, the compositor or the user's yes by it.
  * It draws nothing. What it asks for an app, such as which app opens a file or which keys it may have, goes to the shell as `org.dwerg.Asks`, which takes it only from the owner of the portal backend's name, and each dialog names the app. A share is never asked that way: the compositor asks for those itself.
  * Global shortcuts are the compositor's `xx-hotkey-v1`, and what holds off idle or sleep is in the same list as for apps without a sandbox, so neither has rules of its own.
  * *What that does not stop:* a program outside of a sandbox can write into the store where the frontend keeps what was allowed, or take the frontend's name at any time, since that lets go of it for whoever asks. It can write the user's settings too, which allow a program all pictures. The wall is for sandboxed apps, which reach neither.
* **The exception: a view of the game.** Discord's overlay finds the game through `zwlr_foreign_toplevel_manager_v1`. A program without the privilege is offered that global
  with the windows taken for [a game](#games) in it and no others. Of each it hears four things: the app id, whether it is in use, whether it is fullscreen, and which output it is on. That is all the overlay needs, by the strings in its client. Where a title belongs the app id is sent again, for a client that waits for one. Its requests do nothing.
  * *What it gives away:* any program of the user can tell that a game is in front, on which screen, and when that changes. That one runs at all, and which, the list of processes tells it already. The game's title is kept back, since a server's or a player's name can be in it, and so are its size and place, whether it is minimised, and every other window.
  * *To a sandboxed app* the global does not exist until the user has said yes to the one question that also gives it layer-shell. The question comes with the app's first hotkey, since an app that talks over others may want to be seen there too, and never over a fullscreen window. After a yes both globals are announced to the app while it runs.
  * If the real overlay turns out to look for the title, it gets the one of games. The first login shows that, with `WAYLAND_DEBUG=1`.
* **What a program types** (`crates/dwerg-comp/src/seat/typed.rs`), with a virtual keyboard or as an input method, goes to the app that has the keyboard and is no press of the user's: no key of the desktop, no hotkey, no use of an app and no typing for [the focus](#which-window-gets-the-focus), and nothing that a token can be had for.
  * **It never answers for the user what the desktop asks.** Of the shell's surfaces only the search entry of the overview can be typed into, and what a program can do there is start an app, which it can without. In all others keys press buttons and choose: a dialog, the one about an app that does not answer, the popups with the window menu among them, a banner, the dash and the panel. There a program's keys and text are dropped, an input method hears nothing, and the user's keys go to the surface. So does the lock. `State::asks_for_desktop` is that question, in one place, and a new role is closed until it is named there. The switchers and the choice of a layout have no keyboard: the compositor reads the user's keys for them, and a program's are nobody's.
    * That a surface says it has a text field in use opens nothing, since GPUI says that of all that get the keyboard. A menu that the search entry opens is a surface of its own and closed.
    * A popup with a search field, as the emoji picker and the clipboard history will have, gets a role of its own that is named in `State::asks_for_desktop`. `Popup` stays closed, since the window menu is one.
    * A field for a password in the search entry would be closed too, by the purpose or the hint of `text-input-v3`.
  * **An input method hears nothing of a password,** in any app: not that there is a field, not the text around the caret, no key and no modifier. A field is one for a password with the purpose `Password` or `Pin`, or the hint `HiddenText`. `SensitiveData` alone asks only that nothing is stored, as an app can of a private window, so its field works like any other and the input method is told of the hint; in a field of the shell's it means a password too. A password manager can still type into it.
  * **An input method that does not answer loses the keyboard** (`seat/silent.rs`), since it has the user's keys before the app does. Two signs count: something lies unread in its socket for 1 s after a key, or five letters over at least 3 s brought no request of any kind. A key alone that brings none is no sign, as it can be used without a word. The app gets the keys that were kept, in order and with their modifiers: 64 at most, for that app only, and in no log. One notification says so. The input method has the keyboard again half a second after its last request, once it has read everything.
  * **What an input method shows is at the caret** (`protocols/input_method.rs`), under it or over it, above everything but the lock. A press on it changes no focus and closes no menu.
* **A screen reader hears of keys over D-Bus** (`a11y/keys.rs`, `org.freedesktop.a11y.Manager`), and any program of the user can say that it is one. So where a password is typed, at the lock and in a dialog of the desktop it hears of its own commands alone: Insert, Caps Lock, what is pressed with one of them, and keys that type nothing.
* **Sticky, slow and bounce keys come before everything that hears of a key** (`input/access.rs`), so bindings, the shell and apps all get the same.
* **Zoom is done to the frame once it is sampled** (`a11y/zoom.rs`). Places on the desktop stay what they are, so a click needs no conversion and only a touch is mapped. What programs capture is not larger.
  * An app is given the program's layout before its keys, and that of the user back before a real key. The real keyboard's own state is never touched, so a program that ends with Ctrl held leaves nothing stuck.
* **Programs that arrange the displays** (`crates/dwerg-comp/src/protocols/displays.rs`), as `wlr-randr` and `kanshi` do, get `wlr-output-management-v1` without being asked about.
  Any program outside a sandbox can write the same into the user's settings, so a question would protect nothing. A sandboxed app does not see it.
  * What one sets is in force until the settings say something else of displays or the session ends, and is written nowhere. Which display is the primary one, the layout of its windows and what else the protocol has no word for stays as the settings have it.
  * Two displays in one place show the same: the one that is not the primary one mirrors it. A set that the monitors or the driver refuse changes nothing.
* **`fifo-v1` and `commit-timing-v1` are open to everybody,** sandboxed or not. They say nothing of anyone else, Discord's overlay asks for the first, and drivers pace a game with it.
* **Hotkeys are open, within a rule.** `xx-hotkey-v1` lets a program hear a key while another has the focus, pressed and released, which push to talk
  needs. Who else gets the key depends on what it is:
  * *Taken from everybody else:* F1 to F24, the media keys, Pause and Scroll Lock, the side buttons of a mouse, and any key with Alt or Super.
  * *Shared with the focused app:* Ctrl or Shift, or both, with any other key. The focused app gets it as if there were no hotkey, so Ctrl+C copies and Shift+Insert pastes whoever asked for it, and the overlay of Discord opens on Shift and the key above Tab.
  * *Refused:* those other keys without a modifier, since the app would read what is written elsewhere, and what the desktop has itself. A key that writes in one of the user's layouts is never a function key, whatever another layout has on it. That is looked at again when the layouts change. A modifier alone, as for push to talk on the right Ctrl, is refused too: the protocol has it as a tap that is told when the key comes up, which can not be held. A program gets 64 hotkeys and four shared ones, counted for the program and not for the connection, or it could read along with Shift and every letter. Each counts for ten minutes at least, also when it is given back, so changing them all the time does not help. The limit is a wall for an app in a sandbox, whose name the sandbox gives and which can not make another one. A program outside of one can start itself under many units, and can read what the user can anyway.
  * Nothing fires in the lock and under a dialog of the shell, such as the one for a password. While the keys go to the shell otherwise, to its search or a popup, the shared ones are silent and the others fire: who holds push to talk can look for an app. While an app has all keys a hotkey still fires, for push to talk in a remote desktop.
* **The portal and allowed programs are recognised once, when they connect.** They come from D-Bus or a terminal and inherit nothing. The
  compositor takes a pidfd of the peer (`SO_PEERPIDFD`), so a reused process number cannot stand in for it, and reads two
  things: the systemd unit from its cgroup and the path behind `/proc/<pid>/exe`. That path is what the process sees, so it counts only when our
  own file of that name is the same one, and only in our user namespace, since in one of its own a process can set what the link says. The portal is
  `/usr/lib/xdg-desktop-portal-dwerg` in `xdg-desktop-portal-dwerg.service`: the unit alone proves nothing, since any program of the user can start one. An allowed program is a full path, and by default the file and every folder above it have to be writable by
  root only. A name counts nowhere, so renaming a program gains nothing. If anything cannot be read, the answer is no.
  A file is looked at only when its path is an allowed one, since a program can run from a file system that it answers for itself, and keep whoever asks waiting.
  It protects from a copy under the same name, a link, a program that is handed a connection of another one, one whose process ended before it was looked
  at, and one in a mount or user namespace of its own (`tests/desk/access.rs`).
  A path in the settings may be a link, which is followed anew at each check, so a program keeps its rights when an update puts another file behind it.
  Only one that root alone can change is followed: the link, what it leads to and every folder on the way. The file at the end is what is compared.
* **While the session is locked nobody is given a picture of it.** Who asks waits for the unlock. The one exception is for a desktop that is used from
  another machine, which could not be unlocked from there: a program that is allowed and is also in `privacy.allowed-at-lock` is given what a display
  shows of the lock. That list is empty by default, and `allowed-programs` alone never gives it.
  * It gets whole displays only, through `ext-image-copy-capture-v1`, and only once every display shows the lock. A frame in which the desktop still
    leaves, the gap after a crash of the lock, a window, the pointer's picture, a display that is off and what the portal shares are not given, to it
    or to anybody.
  * The lock shows the sign of a shared screen for as long as such a program follows a display.
  * Off the list, its pictures end at once, locked or not.
  * What was copied stays in the session. Whoever follows the clipboard reads nothing of it until the unlock, on this list or not.
  * It is no way to type. A virtual keyboard and an input method are dropped at the lock as before, so such a program needs a device of the kernel's
    (`/dev/uinput`), which the system gives or not. What that types reaches the lock alone, like any keyboard.
* **A program in the home folder can be allowed too,** by its full path in the settings. What that costs, and what the settings say beside it:
  any program of the user can replace that file and so gets the same access.
* **A sandboxed app** is marked by `security-context-v1`, with an app id that its sandbox vouches for. It gets none of the five and goes through the
  portal, which asks.
* **Layer-shell is not privileged.** Overlays in games, Discord's for one, and small tools use it. Any app may put surfaces on its `top` and
  `overlay` layers. They are always below the lock and the authentication dialogs, and cannot take the keyboard from either. A
  sandboxed app may do so after the user has allowed it once.
  A surface that names no output is on that of the focused window, and closes when that output goes. One that asks for the keyboard always has it
  before any window does, one that takes it on demand when it appears on `top` or `overlay`, unless the lock, the
  shell or a menu has it, and from a press on it, until one beside it or until a window is picked, and none that a fullscreen window covers. What bars keep
  free begins below the panel and is at most half of the output each way, or one program could leave no room for windows.
* The test control interface, which can inject input, is behind a cargo feature that release builds do not have.

This is a fence against curious and careless programs, not against one that attacks. It does not protect against a process of the same
user that

* loads its own code into an allowed program (`LD_PRELOAD`, a debugger where the kernel allows one, a plugin) or reads its memory,
* connects and hands the open connection to a child, then becomes an allowed program before the compositor has looked,
* is an allowed program and gives its connection to another one,
* is a script, once the user has allowed its interpreter: then every script of that interpreter is allowed. The settings say so when
  the path is one.

### Memory of closed popups

Keeping a popup mapped buys the first frame and costs its buffers, 10 to 14 MB of the shell's memory each in the spike
([Measurements](#measurements)) and one buffer now. The rule:

* **Only the picture is kept.** The shell gives a window's buffers back when it has drawn nothing for ten seconds, and the compositor holds the last one.
* **One kept surface per popup,** at the scale of the output in use. When another output with another scale comes into use, the
  shell draws it again in the background.
* **If the key comes before that is done,** the popup still opens on the next frame, with the picture there is, scaled. The sharp one replaces it
  when it arrives. The size on the screen is the same, so nothing moves.
* **Kept:** quick settings, calendar, emoji picker, switcher, the panel of Now Playing, the clipboard, and the OSD once per output, since
  it shows on all of them at once. With his two displays that is eight surfaces, budgeted together [below](#budgets).
* **Opened once there is a display.** The compositor sends `finished` to a surface that follows the output in use while there is none, and on a
  real card the shell starts before the first display is lit. A popup that was made then never shows.
* **Made when asked:** the headphones panel, dialogs, window menus and tray menus, which are a click away and may take the
  33 ms a new window took in the spike. App grid pages and search results are made when the overview starts to open, which leaves the
  length of its motion to draw them, and are dropped 10 s after it closes.

## Processes and threads

| Process | Threads | Lives |
| --- | --- | --- |
| `dwerg-comp` | **main**: Wayland, input, layout, scene, GL, DRM (`SCHED_RR` 1). **upload**: shm buffers from 1 MB on and reading back for another GPU, with a GL context for each GPU in use that shares its textures. **work**: decoding the wallpaper, drawing the titles of title bars, encoding screenshots, writing files. **display**: only while a display changes, probing its connector and setting its mode. **flip**: only while a mode is set, one for that GPU, the commits of its displays that stay. **watcher**: asks rtkit for the priority and takes it away when main does not come to rest (`SCHED_RR` 2), asleep otherwise. **bus**: D-Bus, with the DRM backend only. It hands over facts through a queue of 16 and is never waited for | the session |
| `dwerg-shell` | GPUI's main thread, its pool, one for D-Bus, one for PipeWire volume | restarted when it fails |
| `dwerg-shell --lock` | the same binary, only the lock | while locked |
| `dwerg-shell --authenticate` | one, a process for each of the lock's two PAM conversations | the reader's while locked, the password's from the first key |
| `dwerg --greeter`, `dwerg-shell --greeter` | the same two binaries as the login screen, under a user of its own | until somebody is let in |
| `dwerg-shell --login` | one, a process for each try at greetd | from the first key |
| `dwerg-portal` | main, D-Bus, one that sleeps until `settings.toml` changes, one for each cast with PipeWire and a Wayland connection of its own, one for each session with shortcuts or captured input, and one for each app that uses `libei`. The compositor writes a cast's pictures straight into PipeWire's buffers, so nothing of PipeWire is in the compositor | from the first app that asks to the end of the session, since apps ask once and are told of changes after that |
| `Xwayland` | its own | from the first X11 client to a while after the last |
| `dwerg-plugin-host` | one, a process per plugin in a sandbox without network, files or bus | while evaluating a panel label, what a plugin asks the shell to fetch, its view or its reminders |

**Why one compositor thread.** The spike's frame takes 0.27 ms of processor time on that thread, and `formalwm`'s
takes 0.75 ms of GPU time idle and 1.46 ms while a window is dragged under quick settings, on the integrated Intel chip of the
owner's g815 (`FormalShell/wm/VERIFIED.md`). The deadlines are 8.3 and 6.9 ms apart, and 24 times a second the two nearly coincide, so
both frames then have to fit before the earlier one. A thread for each output does not help there, because both wait for the same GPU. What helps is planning the latches
together: in the [two-output spike](#two-outputs) that took the missed frames from up to 13 in 10,000 to none and let drawing start 0.5 ms later, with one thread and with two.
**One thread is chosen because it is simpler,** with no locks and no copies of the scene. The spike does not show that it is better, or that it is enough: with the slowest 1% of samples kept, the arrangements
miss 4 to 31 frames in 10,000 with windows alone, in no clear order, and the [budget](#budgets) is 10. The upload thread's cost to the main thread was set to nothing there, and two threads with an upload thread beside them were not tried. 2A counts missed frames on hardware
with one thread and with one per output, and that decides. The scene is sampled into a list that owns what it needs, so the drawing can move.

With an output on each of two GPUs the plan was run on real drivers, offscreen and without a game beside it. In ten minutes 156 of 143,636 frames were missed at 240 Hz (0.1%) and 188 of 35,909 at 60 Hz (0.5%), as an ordinary process
([gaming-x11.md](research/gaming-x11.md#one-thread-two-devices)). Going from one driver to the other costs 0.03 ms at most. So one thread serves both. The misses at 60 Hz are the Intel waking up from a rest, and they are over the [budget](#budgets) of 1 in 1,000: 2R runs the same ten minutes with `SCHED_RR` and with
the larger margin after a rest.

**Its priority.** With 54 busy threads beside it, an ordinary compositor process was late 71 times in 600 frames, one at `nice -10` 321 times, and one at `SCHED_RR` 1 never
([gaming-x11.md](research/gaming-x11.md#processor-time)). So the main thread runs at `SCHED_RR` 1: below PipeWire and below the kernel thread that stamps NVIDIA's flips, and reset on fork, so that nothing it starts inherits it.
A limit on realtime processor time (`RLIMIT_RTTIME`) keeps a loop from freezing the machine. rtkit demands one of 200 ms at most, at which the kernel ends the process. Its warning for that, `SIGXCPU` at a soft limit, does not help: the kernel looks at both limits only when the thread returns from it, so one long call, for memory or in a driver, ends the process at once. So **a thread of its own watches the time**, at `SCHED_RR` 2. Main sets a timer of 120 ms when it wakes up and turns it off before it sleeps, so nothing wakes at rest. When it runs out the watcher looks at the processor time that main has used since it slept last. From 100 ms on it makes main an ordinary thread, from outside, and asks rtkit again after 10 s. Each further time doubles that, up to ten minutes, and an hour without one makes it 10 s again. An error from rtkit counts as such a time too, and the watcher always asks for itself first, since nobody else could take main's priority away. **What was used before the pause still counts after it:** the kernel begins anew only when a thread wakes up that is realtime already. So the watcher asks for main's priority while main rests and wakes it, and until main has slept with it, it may use only what is left of 150 ms. It looks from the moment main has it, since rtkit's answer can be late on a busy machine. There is no last time, since a session lives for weeks. With less than that main has waited for its turn, and has the rest too. Without that thread there is no `SCHED_RR`.

**The priority can be lent, and then the limit holds for the one that has it.** The locks inside NVIDIA's EGL driver inherit priority. While main waits for one, the thread that holds it runs as a realtime one, and on a busy machine the upload thread once went on for 232 ms that way, in the driver, right after a display was turned off: the kernel ended the session with `SIGKILL` and wrote no line about it. Main uses no processor time meanwhile, if the other thread was off the processor when main came to the lock; otherwise it may spin, and then counts as busy itself. So when the timer runs out, the watcher also looks in `/proc/self/task` for a thread that is realtime and not by its own policy, and then takes main's priority away in the same way, which takes it from the other one too. The kernel counts a loan by itself and forgets it when it ends (`rt_mutex_setprio`), so many short ones add up to nothing. The Mesa and DRM libraries of Arch Linux ARM never ask for such a lock.
The limit is one of the whole process, and an ordinary user cannot raise it again. So it stays when rtkit refuses after it was set, and each program that the compositor starts has it. It counts for realtime threads only, of which rtkit asks the same. For casting: PipeWire's `module-rt` sets these limits for the whole process as well, in a compositor that has loaded it. The other threads and the
shell are ordinary from the start. Without rtkit the compositor runs as an ordinary process, and the report says so.
**A nice level does not do it.** Refreshes without a new frame, of one 60 Hz display on `vkms` in a virtual machine, counted like those of `dev/vm/run busy` but in every run (2E):

| Load | `SCHED_RR` 1 | nice -15, from rtkit | neither |
| --- | --- | --- | --- |
| 12 programs for each processor that never rest | 3 of 1790 | 20 of 3586 | 13 of 3219 |
| 3 of these, and 4 that start others all the time | 0 of 1612 | 7 of 3224 | 8 of 3222 |
| both | **0.09%** | **0.40%** | **0.33%** |

**It costs a game nothing and takes its worst moments away.** Cyberpunk 2077's benchmark, five runs of each in mixed order: the worst frame took 15 to 18 ms with `SCHED_RR` and 21 to 24 as an ordinary process, 0 or 1 hitches against 2 to 4, and the average was a little higher
([measured](research/gaming-x11.md#processor-time)). That was `formalwm`, which draws on the same Smithay. So the thread keeps its priority always, also while a game runs. Only a load that leaves no core free lost by it: a stand-in with 54 busy threads went from 100 to 88 frames a second.

What blocks the thread, and where it goes:

* Reading a file, decoding a picture: the worker.
* Compiling a shader: at start, checked by a test that counts compilations after the first frame.
* Uploading a large shm buffer: the upload thread. Damage keeps uploads small for most clients, but one that redraws a whole 2560x1440 buffer costs 1.4 ms
  of processor time a frame, and with that on an output's thread every arrangement of threads missed deadlines as soon as the GPU was slow too. The commit counts from the
  moment the upload is done, and until then the previous picture stays.
* A client's buffer that is not ready: its commit is held back by a blocker (the fence of a dmabuf, or a point on a
  `linux-drm-syncobj` timeline) and the previous picture stays. Nothing on this thread waits for a GPU.
* A monitor's answer to a probe, and the kernel while it sets a mode: the `display` thread ([Displays that come and go](#displays-that-come-and-go)).
* The kernel's modeset locks, which a mode being set can hold for seconds and which the flip of another display may need: the `flip` thread. Its picture waits there, the main thread does not.
* Xwayland: what Dwerg asks it is taken once an event says that the answer is there (`x11/asks.rs`), so nothing waits for an answer. A write can still wait while the socket is full, and x11rb asks for more numbers once two million of them are used up. Smithay's window manager waits for its own questions on this thread. These are the exceptions, and [X11](#x11) says what ends such a wait.

## Crates

```
crates/
  dwerg-anim       curves, springs, finger trackers, clocks               no dependencies
  dwerg-layout     outputs, workspaces, windows, focus, layouts           anim
  dwerg-scene      nodes, materials, sampling at a time, damage           anim, layout
  dwerg-render     a sampled scene as Smithay render elements, counters   scene, smithay's renderer
  dwerg-protocol   the XML and both generated sides                       wayland-scanner
  dwerg-comp       state, protocols, input, frames, headless and nested   all above, settings, smithay, wayland-client, chrono, clap, ttfx, cosmic-text, libc, moxcms (ICC), image, input, theme, nd-icons, resvg, tempfile, xcursor
  dwerg-tty        the DRM backend: planes, VRR, flip clock               comp, render, settings, smithay, drm-ffi, libc, libdisplay-info, zbus (rtkit)
  dwerg-bus        logind for the compositor, on a thread of its own      comp, async-io, rustix, zbus
  dwerg-calls      calls whose answer comes from who was asked            futures-lite, serde, zbus
  dwerg            the binary, which picks a backend and starts the bus   comp, settings, tty, bus
  dwerg-ui         controls only a shell has: panel items, dots, tiles    layout (how high the dash is), nd-gpui, nd-adwaita, nd-gesture, unicode-bidi, unicode-segmentation
  dwerg-shell      panel, dash, popups, lock, greeter                     anim, ui, protocol, services, settings, setup, theme, nd-icons, image, resvg, serde, serde_json
  dwerg-setup-ui   region and keyboard pickers for Settings and setup     setup, nd, nd-adwaita, nd-backend-gpui, async-channel, rustix, tracing
  dwerg-services   audio, players, network, power, tray, notifications,   calls, setup, settings (the proxy), dwerg-store (the backend of the app store, by rev from FormalStudio/store), ipp (CUPS), FormalShell's fs-* crates, zbus, aes, cbc, hkdf, num-bigint and sha2 (gcr's exchange), async-io, async-channel, base64, blocking, calcard, chrono, futures-lite, getrandom, image, openh264, pipewire, pure-rust-locales, re_mp4, roxmltree, serde_json, sha1_smol, shlex, ureq, url, zeroize
  dwerg-settings   records, layers, the files, watched by both processes  theme, serde, shlex, toml, tempfile, rustix,
                                                                   libc
  dwerg-theme      palettes from a picture or a theme, files for toolkits image, jxl-oxide, material-colors, serde_json, tempfile
  dwerg-headphones the protocols of AirPods, Nothing and CMF              made by 2J
  dwerg-session    the systemd session, its end, restore, report, housekeeping   settings (which programs start with it), theme (what Qt has), async-channel, futures-lite, rustix, zbus, libc (terminal signals for live)
  dwerg-curtain    what outlives the change between login and session      libc, rustix, serde, serde_json, tempfile
  dwerg-portal     the portal backend                                     calls, protocol, settings, theme, async-channel, async-lock, futures-lite, gbm, image, pipewire, reis, rustix, serde, serde_json, wayland-client, wayland-protocols, xkbcommon, zbus
  dwerg-plugin-api local installation and manifests                     rustix, serde, toml
  dwerg-plugin-host  QuickJS and its sandbox, one process per evaluation   landlock, libc, rquickjs, seccompiler
  dwerg-test       virtual clock, scripted clients, golden images, gates  bus, comp, render
  dwerg-wlcs       the compositor as Mir's conformance suite loads it     comp, layout, settings, wlcs
apps/
  dwerg-settings   the Settings app, package `dwerg-settings-app`         plugin-api, protocol, services, settings, setup, setup-ui, ui, dwerg-store (from FormalStudio/store), nd, nd-backend-gpui, nd-ui, async-channel, async-executor, async-lock (one authorization at a time on Users), chrono, roxmltree, rustix, toml, url, xkbcommon, zeroize
```

The first three know no Wayland and no GPU. `dwerg-layout` takes a command and returns what changed; the compositor and
the tests are two callers of the same function. `dwerg-render` hands out Smithay `RenderElement`s: the
headless backend draws them with it, while on a display Smithay's `DrmCompositor` takes the list and decides itself what goes to a
plane. `dwerg-comp` is a library with the trait for backends. `dwerg-tty` implements it, so the binary sits above both in a crate of
its own.

**One state type, many owners.** `State` in `dwerg-comp` holds one field per module, and each module keeps its own state, its handlers
and its tests in its own directory. A new module costs one line in `state.rs`, which the core owner adds.

**GNOME's tokens and controls are in NativeDesktop's `nd-adwaita`,** which apps use as well, so a button is the same in both. `dwerg-ui` depends on it and adds what no app has.

One async stack: async-io, with GPUI's executor in the shell and zbus' own on the compositor's `bus` thread. No tokio. The compositor itself knows no D-Bus: `dwerg-comp` has the trait and the end of the queue, and `dwerg-bus` the rest.
It locks, unlocks and draws without a bus, with one that goes away, and with one that never answers.

**Signals are taken off a connection as they come,** by `signals::hear` in `dwerg-calls`. zbus reads a connection with one task, which waits while the queue of one stream is full, and answers to calls come by that same task. Whoever asks something while its own stream is full waits for ever. So one task per reader takes the signals into an inbox and never waits.

* A reader that has to know who a signal is from uses `hear_from`. It follows who has the name between the signals, and lets in only what that connection and the bus say. The sender in a rule is not enough: any program can send a signal to one connection alone.
* A notification is known by the connection that shows it and its number (`notices::Shown`), since numbers begin again after a restart. What is said of it before the answer with its number is kept under the question.
* All rules of a reader go into one `hear`, which joins them by the position in which they came. Two of them have no order between each other, and a departure could overtake what its sender said.
* An inbox has a limit in number and in size, and merges or drops only what is superseded for the same subject: the last value of one property, an update of one launcher, a row that was hidden before anybody saw it. What one sender or one notification says never decides what is kept of another, with one exception: of launchers that came and left before anybody looked, the last 64 are shown.
* Who has nothing here is not heard to leave. Whatever is registered for a connection asks after that whether it is still there, so a departure that came first is not missed.
* What cannot be merged is asked for again, and only that: the objects of BlueZ, the players there are, the state of one transfer, a notification that could have ended unheard.
* A limit that can still turn something away is one for each sender (a launcher's ninth app, an app's 65th notification through the portal), or beyond what a person does (256 different buttons pressed before the first is read), and is a line in the log.
* Signals that come before `hear` returns can be missing, so a reader asks what is there after it.
* A reader that asks nothing on the same connection between two signals can have its stream without an inbox.

**Settings** come in three layers: the default in code, then what plugins have set (`~/.local/state/dwerg/plugin-settings.toml`, written by
the shell), then the user's own file (`~/.config/dwerg/settings.toml`). Both processes read both files on a worker and swap the merged
value whole. A file that is not TOML leaves the last good version in place. In one that is, each key stands on its own: an unknown one is a line in the log, and a wrong value leaves that key as it was, in the user's file as in a plugin's layer. Who writes one key changes nothing else in the file, also no comment, and refuses when the file is not TOML or something that is no table is in the way. A plugin that
is turned off takes its layer with it. **One record per setting** in `dwerg-settings` (key, type, range, default, label, search words, what a plugin may do) is
the source of the file's checks, the controls and search of the Settings app, and the permission dialog. The keys are in
[`design/settings.md`](design/settings.md). Settings of an output (scale, rate, brightness, white point, HDR gain, safe area, workspace pins) are one
record, because the owner's four extensions for them are one subject.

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
  is lag. On release the speed comes from the events of the last 150 ms, the target from where that speed would end, and
  the spring starts with it. **A rest before the release is no speed:** with no event in those 150 ms the nearest step wins. GNOME keeps the
  speed from before the rest there, so a finger that has stopped still flings (`docs/research/gnome/gestures.md`).
* **A swipe catches everything,** also a workspace switch started by a key, which GNOME does not allow. The workspace becomes the active one
  on release and not when the motion ends, so what is typed next goes to the right window.
* **Speed and curves are data.** `motion.speed` divides times and stiffens springs alike, and a curve is a checked table, never a function
  that somebody else's code answers per frame. Neither touches a gesture under the finger, and reduced motion wins over both.
* **One progress for the overview.** Windows, workspaces, dash, search, panel corners and blur all read the same value. A
  finger, a key and a click on the hot corner drive the same thing and can take it from each other.
* **Moving pictures are not snapped to pixels.** Smithay's rescale element rounds its rectangle, which makes slow zooms
  tremble; `dwerg-render` draws quads with float corners. At rest every rectangle is on whole pixels.
* **Tiles are the exception, twice.** Windows that a layout arranges always follow the spring `move`, also from rest, because two neighbours stay together only when both follow the same linear law. And their edges are on
  whole pixels while they move, rounded alike on both sides, since a line of wallpaper would shimmer between them otherwise.
* **Small previews use mipmaps**, made when the overview opens and again when the window commits. Without them text in a
  preview at a quarter of its size flickers while it moves.

## Layouts

[`design/tiling.md`](design/tiling.md) has how they behave. What the rest of the design needs to know:

* **An arrangement is a small tree:** windows and splits with shares, and at the top either free windows, one tree that fills the work area, or a strip of columns. A layout is a function from the last arrangement and what happened to the next.
  Free, dwindle and scrolling are three of them and a plugin's is a fourth. What turns a tree into rectangles, with smallest sizes, gaps, borders and resting places, exists once, in `dwerg-layout`. A window that is minimised, dragged or without room keeps its leaf and is skipped.
* **Each workspace has a layout,** its own or its display's.
* **A window's rectangle may lie outside its output.** Its output is that of its workspace, and nobody finds it from the rectangle. A tile is drawn on that output only.
* **A strip is one node with one offset.** Moving it under the finger computes no layout, sends no app a size and needs no commit of the shell.
* **Sizes are sent, never waited for,** with one exception: the windows at a border under the hand show the last size that all of them have answered, for 100 ms at most.
* **A plugin's layout is asked with a serial and never waited for.** After 100 ms the question is withdrawn. When the plugin stops, or the shell with it, the core's layout goes on from the arrangement that is there, and no window moves.

## Which window gets the focus

A window that opens is asked when the user asked for it, and it is in front unless something else was used since. The rule
is in `crates/dwerg-comp/src/wm/asked.rs`.

1. The time is that of its activation token. An app that knows nothing of tokens has the one that it was started with in its
   environment all the same: the dash, the search and the keys give one to all they start. Without a token, the first window
   of a new process was asked for when that process began. That says nothing for a service, which begins when another
   program needs it, as a portal does: one in a unit of systemd's that is neither a scope nor called `app-`, or one that the
   bus has started.
2. With a known time it opens in front, unless a key or a button went down in another app since. Then it opens behind and
   says that it is ready. Motion and scrolling do not count. Of two apps that the user started, the older one does not cover
   the newer once that has a window.
3. When the time is not known (a portal's dialog, a service that has run for long), or only that the process began since, it
   opens in front, unless the user is in the middle of typing: the last thing they did was text, three keys of it in a row,
   each within two seconds of the one before. Enter, a shortcut or a click ends that, and the count begins anew. So `code .`
   in a terminal brings the editor that runs to the front. A button or a finger that is held down keeps it back as well. A
   window that is held back for this waits, and says nothing: two seconds after the last key, be it text or one that corrects
   it, and with nothing held down, it comes in front, so that `wl-paste` in tmux gets the clipboard and lets its editor go
   on. When the user has gone to another app by then, or to a fullscreen window, it stays behind and says that it is ready.
   A press in its own app ends the wait without that. For a time that is known only from the process, text is no use of
   another app in the sense of the second point: it has the window wait, and that is all. Otherwise a letter between the
   start of `wl-paste` and its window would hold that back for good.
4. Over a fullscreen window of another app only what the user started opens in front, by a token or from the shell, or what
   they called in that app: a new process that descends from it or is another one of the same app, or that began within a
   second after Enter there, since what runs in tmux does not descend from the terminal. A launcher that shows its menu with
   one process and starts the game with another is one app. The second point still holds.
5. The right belongs to the app and not to its first window, until another app is used: a splash screen and the main window
   after it are one start. The app used last has it too, so Ctrl+N works while somebody types. So has an app whose hotkey was
   pressed, also over a fullscreen window. That press is no use of an app, so it holds back nothing that was started before.
6. A dialog of the window in use is in front of it. One of another window is in front of that one and nothing more, unless
   the user started it. When no part of that window can be seen it says that it is ready.
7. A rule can have a window on a workspace that nobody sees. It brings that workspace into view if it would open in front by
   the points above and somebody asked for it: the user started it, or the app used last opens it or called it. Without a
   press in that app it called nothing: what starts at login can have the focus and more than one process. A game does
   so whoever started it, and also after a press in another app while it loaded: it is heard at once, and nothing on the
   display would say where it is. When the user is typing it waits as in the third point, and it comes only if they are still
   on the workspace that they were on and the window's display still shows what it did. One that was minimized or moved
   meanwhile stays where it is and says that it is ready. What a window asks for itself while it waits decides nothing. Any
   other window stays there and says that it is ready, so what starts at login does not take the display from one workspace
   to the next. One that the last session had open goes back to its place without a word, unless it is what the user
   started, or a game called by the app that they pressed a key or a button in last.

An app is one connection to the compositor. Those of X11 share Xwayland's, so there it is the process that Xwayland names for
the window. What an app called can be another process of the same one: both are in one unit of systemd's whose name begins with
`app-`, or in scopes of one Flatpak. Where apps have no units of their own, as without systemd, both come from one process that
is neither the compositor nor one that the compositor comes from.

A token is good for a minute, and a process is new for as long.

## Window frames

Every window is a rounded shape with a shadow and a hairline, whoever drew it. Package 2N owns this.

### Corners of apps that draw themselves

Chromium with its own title bar (Helium) is plain square and looks out of place beside GTK windows. The compositor finishes the picture, and
**the app never notices**: size, input region, configure and its buffers stay as they are.

**Decided per corner, by what the app drew, never by its name.** Two sources:

1. The buffer has no alpha channel, or the opaque region covers the corner: it is square. An opaque region that leaves the corner out settles
   nothing, since many apps set none.
2. Otherwise up to sixteen pixels decide. In each corner of the window geometry, the outermost pixel is compared with one on the diagonal just inside the
   radius. At a fractional scale it is one 1.25 points further in, since the edge can lie between pixels and the outermost one is the app's shadow then. About as opaque means square, clearly less means that the app rounds it. A fixed limit would be wrong on both sides: a
   terminal at 80% opacity has square corners without one opaque pixel, and in the notch of a GTK corner lies the
   app's own shadow. The middle of each edge is read too, for the shadow below and for a translucent border, which a browser can include in its geometry.
   If the app draws its own shadow and the adjacent edge is faint, check one point further in for a square corner behind the border.

**A pixel in the app's blur region counts as the window's,** opaque or not (`ext-background-effect-v1`, its region as committed, also while the effect is off). Without that, a see-through sidebar has edges that look like a shadow. It holds for
a region that is all inside the window geometry, so one laid carelessly over an app's own shadow gives nothing: a surface larger than its geometry never gets a shadow from us. An app that rounds itself and leaves the notch out of
its region, as it must for a clean blur anywhere, is read as before. One that forgets the notch has a corner of blur there on every compositor, and ours clips it.

| | |
| --- | --- |
| A square corner | clipped to the radius of GNOME's own windows: the inner pixel is a quarter covered or more, and the outer one at least three quarters of that |
| A corner the app rounds or cuts | left alone if the app did so with every corner. Of a window with its own shadow that has a square corner too, every corner is cut, since a piece of the app's shadow lies in the notch: a square one with our radius, a round one with the least radius that is estimated to leave at most 4% of that shadow in any notch pixel that was measured, and never less than ours. Only what is connected to the corner from outside counts as the notch. Where the inner point is fainter than the window further in, it says nothing, and the notch is measured against the window further in. Of a picture that is stretched, the pixels beside a straight edge have some of the shadow beyond it mixed in. Such a strip is no part of the corner, as long as its far end is faint. The corner is measured in the outermost 40 points, and 160 pixels at most, and a radius of up to 112.5% of the side that is read is accepted. The radius found can be an eighth more than the app's, and more than that where its picture is stretched, by up to about three and a half of the picture's pixels. An arc for which that is too wide, or a cut that is no arc, gives the window a shape of its own, and it keeps the app's shadow. An arc so wide that both points and all that is read lie in the shadow cannot be told from a square corner |
| A corner with nothing in it | the window has a shape of its own, and gets no shadow and no hairline |
| What is clipped | the window geometry with the whole surface tree, so also the subsurface with Chromium's video. The clip is part of the shader that draws the window, so it costs no pass. Of an app with its own shadow only the notch goes, since the shadow lies outside the geometry, and ours shows in the notch, or there would be a light speck. At a fractional scale an edge can lie between pixels, and any of the outermost ones can hold that shadow. This concerns only a window that has its own shadow and whose corners we cut, and only the edges that lie between pixels. Such an edge is read from one end to the other, without the pixel at each end, and stays only if every pixel read is at least 99% opaque. An evenly translucent window therefore loses that row. While a window that was read before is resized by hand nothing is read, and these edges are left out. Previews leave out the same edges |
| Shadow and hairline | the hairline only where all four corners are ours; an app that rounds itself has its own. Both are given to a window whose edges are opaque and whose geometry is its whole surface. The geometry alone does not tell it: an X11 app with a shadow of its own says so only through `_GTK_FRAME_EXTENTS`, which few set. Without it the middle of the edge is transparent, and that settles it |
| Tiled | a window with a side at an edge or a neighbour because of tiling (with a gap between tiles there is none) has four square corners, no shadow and one line around it, as GNOME's own have |
| Never | fullscreen, maximised, popups and menus, windows under 100 px, a window taken for [a game](#games), and X11 windows that are override-redirect or of the type notification, tooltip, menu, DND, splash or dock |
| Direct scanout | not touched: it is for fullscreen windows |
| Sharing one window | sends the app's picture, unclipped |

**The border to resize by** is 10 px around every window whose shadow Dwerg draws, not only around those with its title bar. An app that draws no margin has nothing outside its window to grab. It lies at the height of its window, so a window in front keeps
its own pixels, and it is only on the sides that can move: none for a window with one size (smallest and largest the same, or no resizing in its Motif hints), at a maximised edge or a tiled one that touches the edge of the work area, or for a fullscreen window. A border between two tiles moves both, and goes only 4 px into the other one, which can have its scrollbar there. What the app grabs inside its edge goes on working.

**Reading does not wait.** An shm buffer is read in memory. For a dmabuf the pixels are drawn into one texture, 16x1, or 256 wide and
higher for the edges and corners of a window with its own shadow, and copied out. The result is fetched once its fence has been reached;
Smithay's `map_texture` alone would stall. A single point is the same pixel of the app's buffer both ways, at its middle where the crop
has it: anywhere else the GPU mixes in the pixel beside it, and outside a corner that is the app's own shadow. Edges and corners are read
as the display has them, and there the two are not equal: the GPU mixes the pixels of the buffer, and in memory the least opaque of those
that it can mix counts. So in memory an edge is left out sooner, and the radius of a stretched picture can be some points wider. Where a
pixel is in a buffer that is turned or flipped is worked out in the same way for the reading in memory, the damage and the GPU.

One reading covers a combination of state, format, scale, geometry insets and frame mode, and is kept for the window. The state is the one
that the app had been told when it drew, not the one it is asked for. It is made again when that changes and when a resize **ends**, not on
each new size, which would be a reading per frame while a window is dragged. At a fractional scale it is also made again for a size whose
edges are at another part of a pixel. And it is made again when the app draws over a pixel that was read, or when one of its surfaces
comes, goes, moves or shows another part of its picture there. This is what has a limit: such a reading starts at most once a second for
one window, the last change always included. The limit is on when one starts, not on when the GPU has answered. An edge that was kept is
left out from that commit on. It is shown again after a reading that finds it filled and before which the app did not draw at the edge for
half a second. For a reading that starts on a single redraw that is the half second before it, without that redraw. What changes the
combination above starts a reading at once, whenever the last one was, and its answer counts without that half second. So do another
geometry or density of the picture, another number of surfaces at a point, and the end of a resize. An app that shows an empty picture
first is read again at its next commits, up to 30 times, without the limit. At rest there is none.

What this does not get right:

- On a stretched picture the outermost pixels of a straight edge have the filter's share of the app's shadow, about a quarter of it at 200%.
- By calculation, a 36-point arc of a 1x picture at 400%, read in memory, is taken for a shape of its own, and that window keeps the
  app's shadow. At up to 300% it is found.
- So does a 1x window at 200% with its own shadow and unequal corners, when an opaque subsurface lies over pixel 79 near its top edge.
- An edge that stays filled but is redrawn all the time is left out for as long as that lasts.
- A picture more than twice as dense as the display is drawn from smaller copies, which mix in more pixels than are read.
- An arc of about 60 points or more can have both of its points look square with nothing opaque in the part that is read.

**No visible change of shape.** The opening motion starts at opacity 0 (`docs/research/gnome/windows.md`), so an answer one frame late is not seen.
With animations off the window appears with the answer. After 50 ms without one it appears anyway, taken as square. A later change keeps the old
decision until the new one is there.

**What lies under a clipped window is still culled.** Its opaque region is kept less a square at each clipped corner and the smoothed edge, as
ShojiWM does it (`clipped_surface.rs`, commits ba4a2695, 5a5f33fd, b799a876; MIT, lifted with its tests).

### The title bar Dwerg draws

For windows that ask for one: over `xdg-decoration`, over KDE's `org_kde_kwin_server_decoration`, and X11 windows, which get one unless their type or
their Motif hints refuse it.

* **The app decides.** Server side asked: Dwerg draws it. Client side asked, or no preference: it does not. The KDE protocol announces client side as
  its default. A window that asks for no bar gets none, and its corners are finished as above. With a bar, the bar has the top corners and the app's
  bottom corners are clipped. It has its shadow, and with that the border to resize it by, also when windows get no round corners.
* **The compositor draws it, not the shell.** A window has to stay movable and closable while the shell is gone. The bar has to change its width in the
  same frame as the window. And a GPUI surface has a swapchain of its own, for each window. So nothing changes when the
  shell dies. The price is a text library in the compositor: `cosmic-text`, which GPUI uses on Linux too, so both shape text alike.
  The worker lays the title out into a small texture when the title, scale, style or focus changes. Colours, sizes and the button icons are
  the shell's tokens, read from `dwerg-settings`.
* **It looks and behaves like GNOME's header bar:** centred title, buttons by the user's layout (his: close, on the right), dark and light, focused and
  not, one shape with the window. Double click, right click for the window menu, drag, the resize border as above, tiled and maximised as
  in `docs/research/gnome/windows.md`. Without the shell there is no window menu; everything else works.
* **Switching while open is one step.** The outer rectangle stays, and the app's part shrinks or grows by the height of the bar. The bar belongs to the
  configure that announced it, so it comes and goes with the app's commit that acknowledges that configure. Apps
  do not wait for it: Kopuz changes its own drawing as soon as it has asked (`request_decorations` in its `gpui-pre-linux`), so
  its next picture could have two bars or none. Commits between the request and the acknowledgement are therefore held, for 100 ms at most.

**The standard way is being written:** a mode of `xdg-decoration` for shadow, outline and corners without a title bar ([wayland-protocols 537](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/537)). 2N offers it once it is merged. Until then an app that
wants Dwerg's frame leaves its own off and needs to say nothing.

**Settings:** rounding on or off, the radius, an exception per app (also in the window menu), and the button layout.

## Colours

The desktop has GNOME's own colours with an accent (the default), a fixed theme such as Flexoki, or colours made from the wallpaper. In each case
the shell, NativeDesktop apps, GTK, Qt and the terminals get the same palette at once. Package 2P owns this.

### Where a palette comes from

**`dwerg-theme` makes it itself:** a function from a picture of 128 px, a scheme and a contrast level to one palette, dark and light. It links
`material-colors` 0.5 (MIT or Apache-2.0), a port of Google's Material colour library.

| Considered | Why not |
| --- | --- |
| Linking `matugen` | GPL-2.0-or-later, and Dwerg is MIT |
| Running `matugen` | A process and a config file written for each change. The ranking of the picture's colours is only in its debug output, which FormalShell parses (`fs-theme/src/matugen.rs`). It renders templates before anybody has checked the contrast |

Of the two copies that exist, **FormalShell's `matugen.rs` is not taken**: it writes config files for the external program. Its Flexoki roles
(`flexoki.rs`) are, with the notice. **nd-theme's `matugen.rs` stays** where it is. It only reads a finished `theme.json`, and that is
the file Dwerg writes for NativeDesktop apps.

**The user's own templates keep working.** If `matugen` is installed and `~/.config/matugen/config.toml` exists, the shell runs it afterwards
with the colour that was picked (`matugen color hex`). Its result is matugen's own palette, without the correction below, and nothing waits for it.

**Contrast is checked, not assumed.** Material promises 4.5:1 for a tone difference of 50; by its own formula the least is 4.48 (tones 100 and 50). So `dwerg-theme`
has the list of all pairs of text and surface that the tokens allow, computes each ratio from the final 8-bit colours, and moves the text's
tone away from the surface until it is 4.5:1, or 3:1 for icons and outlines that carry meaning. Fixed themes go through the same step: Flexoki's second text
`#878580` is 4.0:1 on its popup colour `#282726`. This holds for what is drawn with our tokens. An app's own style sheet can still pair them badly.

### How it reaches a running app

Tested on 2026-12-24 in a container with GTK 4.24.2, GTK 3.24.52, libadwaita 1.10.0, Qt 6.12.1 and Qt 5.15.19, by changing the files under an open window. For GTK the setting was changed inside the
app, to the value the portal's signal gives it; Qt got the signal itself. The whole way through the portal is the test of 2P.

| | Gets | What makes it read again | Seen |
| --- | --- | --- | --- |
| Shell, title bars | the palette as tokens | the shell swaps it and tells the compositor | not built |
| NativeDesktop | `~/.local/state/dwerg/theme.json`, [below](#the-file-apps-read) | `nd-theme` watches its folder | its own live test does this for an app's file |
| **GTK 4, libadwaita** | `~/.config/gtk-4.0/dwerg.css`, imported by `gtk.css` | GTK reads `gtk.css` once, but parses it again, imports included, when a media feature changes. The portal's `contrast` therefore goes from 0 to 2 and back at once. GTK takes 2 as "less", which no style sheet asks for, and libadwaita turns high contrast on for 1 only. 2 is not a value the portal defines, so it does not stay | new colours within 12 ms of the change; high contrast stays off |
| **GTK 3** | a theme of ours, on top of `adw-gtk3` if that is installed | GTK 3 reads a theme when its **name** changes, so there are two, `dwerg-a` and `dwerg-b`, used in turn | yes |
| **Qt 6**, KDE's apps | our keys in the user's `kdeglobals`, since that one goes before any in `XDG_CONFIG_DIRS` | Qt's own KDE theme, built into it, reads it again after the portal's signal for `org.kde.kdeglobals.General`, `ColorScheme`, which `dwerg-portal` sends once the file is written. The session sets `QT_QPA_PLATFORMTHEME=kde` and `KDE_SESSION_VERSION=6`, unless the user has named a theme | new colours after 99 ms. No package is needed |
| **qt5ct, qt6ct** | a colour scheme and our keys in their file, where they are installed | they watch their folder, and wait 3 s after a change (`qt6ctplatformtheme.cpp`). The session names them only when each Qt that is there has its own and Plasma's is not installed, since a Qt without the theme that is named has no colours | new colours and fonts, with Qt 6.8.2 and 5.15.15 on Debian 13 |
| Ghostty, kitty, Alacritty | a colour file that their config imports | `SIGUSR2`, `SIGUSR1`, and Alacritty watches its files | read in their documents and source, not run |
| Everything else | dark or light, and the accent, through the Settings portal | its signal | libadwaita takes the nearest of its nine accents from it |

#### The file apps read

`theme.json` has the palette, dark and light, and a table `desktop` with what else an app draws with: style, contrast, reduced motion and speed, fonts, text size, hinting, title bar buttons. A NativeDesktop app reads it before its first window, so
the first frame is right, and starts no `gsettings` and waits for no portal. Any program may read it: names and types are in [nativedesktop-apps.md](design/nativedesktop-apps.md#the-look-from-one-file).

* **It is a result and never a source.** `settings.toml` is the source. The file and the portal's signals are made from the same values in the same step, file first, so an app that hears both hears one thing. The
  portal's backend follows `settings.toml` by itself until 2P writes `theme.json`, and that file from then on, which is that order.
* **It is always there.** With GNOME's colours it holds GNOME's palette. The shell writes it at its start if anything differs, and that is before the session's first app is started: `settings.toml` can have changed while nobody was logged in.
* **Each name is in each palette.** An app that misses one draws GNOME's value on somebody else's background.
* **Only an app that can see it and is in a Dwerg session uses it.** One in a sandbox asks the portal, as everywhere. In a GNOME session the file is old, and `XDG_CURRENT_DESKTOP` keeps apps from it.
* What the compositor can say better is not in it: the window's radius, which is no app's business here, and whether there is blur, which is a capability of the protocol.

**What cannot follow while it runs,** and gets the colours when it is started again:

* An app with GTK 4 older than 4.20, whose style sheets have no media features, and one that was started before `gtk.css` had the import.
* Qt 5 without qt5ct. It reads the file at its start and has no listener.
* Kvantum. Its colours are in its themes, so where it is the user's style it only gets the dark or the light one of the user's theme.
* Terminals not named above, and programs inside a terminal with colours of their own.

**What gets dark, light and at most the accent:** Flatpak apps, which cannot see these files unless the user opens the folders to them, Firefox, Chromium and Electron.

**The user's files stay the user's.** Everything Dwerg writes is in files of its own, and the only change to a file of the user is one line: the import at the
top of `gtk.css` or of a terminal's config. What follows that line in the file wins over ours. When the file cannot be written, or
defines the same colours itself as the owner's `gtk.css` does today, Settings says so and shows the line. Going back to GNOME's
colours removes the files for GTK and terminals, the line and the theme's name, and puts back the theme that was set before. A running GTK 4 app then shows its
defaults (tested). Qt is the exception: without the file its KDE theme would be light on a dark desktop, so its files hold GNOME's colours until the end of the session. They are also the
exception to the one line: KConfig, qt5ct and qt6ct have no import, so our keys go among the user's. What the file was is in `~/.local/state/dwerg/qt` before that, and
`dwerg-give-back` puts it back byte for byte, or key by key where somebody has changed the file since.

### One change on the screen

Each toolkit needs its own time, so without help the windows would change one after the other. The compositor hides that, as GNOME does for its dark
style (`js/ui/layout.js`, `ScreenTransition`: the old picture for 250 ms, then 500 ms of fading):

1. The compositor's worker decodes the wallpaper and sends the shell a copy of 128 px. The desktop still shows the old one.
2. The shell's worker makes the palette and says `recolour`. The compositor keeps the last picture of each output and draws it on top, under the pointer. Input
   goes on.
3. The shell writes the files, each by renaming a finished one into place, and then has the portal send its signals. The compositor changes wallpaper and title bars beneath.
4. When every visible window has committed, or after 250 ms, the old picture fades out over 500 ms and is dropped.

An output with a fullscreen window is not held. An app that is later than 250 ms changes during the fade or after it, which is the one case where a
change can be seen on its own. With no answer from the shell for 500 ms the wallpaper changes alone. The toolkits' files are written again only if
the palette differs, `theme.json` if anything in it does. A change of font or speed alone holds no picture.

## Apps

[nativedesktop-apps.md](design/nativedesktop-apps.md) says what makes an app feel like a part of the desktop. What that asks of Dwerg:

**No app is recognised as ours.** Nothing in the compositor or the shell looks for NativeDesktop. The rules for frames and blur read what a window does, the bus names are the common ones, the file with the look and the form of a settings page are documented and open to
any app. What our own apps have ahead of others is that they use all of it. Two limits: an app in a sandbox sees no file of the desktop, whoever made it, and GTK and Qt draw a shadow of their own, so their windows keep it.

**An app is known by its id:** the name of its desktop file is the `app_id` of its windows. A program on the bus is matched to it by its process and not by what it says: the bus gives the process, and its cgroup is the unit the shell started the app in. So an app
need not own a bus name with its id.

**The shell starts each app as a transient service,** `app-dwerg-<id>@<random>.service`, not as a scope. A service keeps how its main process ended, so a crash can be told. `ExitType=cgroup` is part of it, since a program that only launches another and ends would otherwise take
that one along. How the main process ended can be read while others of the unit still run, after a crash as soon as its core dump is written (tried with `systemd-run`). The shell passes an activation token.

**Blur behind an app's window** (`ext-background-effect-v1`) is the blur of the popups, over one blurred picture for each window however many rectangles its region has. The capability follows `appearance.blur` and is taken back in power saver. The app then draws opaque
colours, and until it has committed them, for 250 ms at most, the compositor goes on blurring: text never lies on a sharp picture of what is behind.

**A page in Settings** comes from a schema file that an app installs. It names keys, titles and ranges, and no path: Settings writes the app's own `config.toml` in the config folder under its id and nothing else, so installing a file gives nobody a way to have another one written.

## Two built-in features that set requirements

Now Playing looks and works like the owner's GNOME extension (`docs/design/now-playing`); the emoji picker's look is
in `docs/design/emoji-picker`. What follows is what they need from the core.

### Now Playing

A 1:1 remake of the owner's GNOME extension: cover, title and a live spectrum in the bar around the notch, and a panel with the large
cover, seek bar and players. **What it shows and when it moves is the extension's, and the budget is set by that.** Where saving
something would change what he sees, it is not saved. Read from the extension's source (`gnome-now-playing` at `59b7a94`):

| What moves | Rate in the extension | When |
| --- | --- | --- |
| Spectrum, six bars | a step every 33 ms, drawn only if a bar moved | playing; after a pause the bars fall and then it stops |
| Moving cover in the bar, 96 px | the video's rate, at most 15 a second | playing |
| Moving cover in the panel, 640 px | the video's rate, at most 30 a second | playing, while the panel is open |
| A title too long for the bar | every display frame, 30 px a second after resting 2 s | playing, where the title is in the bar |
| Position in the panel | every 250 ms | playing, while the panel is open |

It holds everything still when the bar item cannot be seen, while a window is fullscreen on that output, and with animations off or
reduced motion. It does **not** change anything on the power-saver profile, and Dwerg does not either.

**What Dwerg saves is what nobody sees:**

* **Surfaces of their own.** The spectrum and the cover are each a surface the size of what moves, inside the bar item. The panel behind
  them is not laid out, drawn or committed. In the spike the bars in their own surface cost the shell 36 ms of processor time a
  second and damage 1,056 pixels a step; the same bars inside the panel cost 76 ms and damage 61,440. Both figures include software drawing.
* **The long title is moved by the compositor.** The shell draws it once and the part scrolls, so it costs the shell nothing.
  The compositor still draws a frame per refresh while it moves, as GNOME does.
* **Steps share a wakeup.** What is due less often than the spectrum (the bar's cover, the position) is done on the step of the spectrum
  nearest to its time, at most 17 ms off. Its next time is counted from when it was due, not from when it was done, so 15
  and 4 a second stay 15 and 4.
* **No child processes.** The extension runs `pw-dump`, `pw-record` and `ffmpeg`. Here one PipeWire capture listens to the
  player's own stream, as the extension does (not to the output, which would show other apps' sound too), and the analysis runs on
  PipeWire's thread. The bar's small copy of the cover video is made once and decoded in the process. While the panel is open
  the large one is decoded instead, and bar and panel show that same picture, as in the extension.
* **It stops completely.** In each case above where the extension holds still, there is no timer and no capture left.

**The slot.** The bar leaves room for the item and draws none of it. What moves is a surface of its own at that place: the title, the
cover and the bars, so a frame of the bars costs their few pixels. On an output with a notch the cover comes before it and the bars after
it, and the title is a hint that is attached to `notch_bottom` and slides out from behind the bar while the pointer is on the item.

### The emoji picker

Opens at the text caret on the frame after the key, is searched by typing, and puts the emoji into the app.

**The compositor is an input method from the start of the session.** A text field only tells where its caret is after the
compositor has sent it `text-input` `enter`. If that waited for the picker, the first frame would have no place to open
at. So `enter` is always sent, and the caret rectangle, the content type and whether a field is active are always known.
`FormalSnake/smithay` already has this mode (`TextInputHandle::set_compositor_input_method`). It keeps the caret without
offering it, and drops the content type when no other input method runs: a patch to its queue, in WP 0.

**Borrowed keys and commit** are `dwerg_input_method_v1` in the role protocol, given to one popup at a time. Besides keys and commit it
can take back the last insert (`delete_surrounding_text`), which the picker's Backspace needs.

1. The key, or a button in an app [that asks for it](#asking-for-the-picker), opens the mapped `popup` at the caret, above or below it by the room there is, in the compositor. Without a
   caret it opens in the middle of the focused window, and without a window in the middle of the output. Its place is fixed while it is open.
2. The keyboard is borrowed in the same step, so no letter typed fast after the shortcut reaches the app. The app gets
   neither `wl_keyboard.leave` nor `text-input` `leave`: its caret stays, and so does its selection.
3. `commit` becomes `commit_string` and `done` on the app's text input.
4. **Fallback** for a Wayland field that never enabled text-input: the focused client alone is offered the emoji as the
   clipboard and gets the paste shortcut (Ctrl+Shift+V in terminals, by app id). There is no timer: it is offered the real clipboard
   again at a new selection, at the user's next key press or button, or when the focused surface changes. The real clipboard is never
   replaced. That matters, because setting it in Smithay cancels the client that owns it, after which there is nothing to put back.
   The history sees neither step. An app that owns the clipboard ignores such an offer, so it gets the text typed instead. Why typing
   is not the rule for all: [smithay.md](research/smithay.md#a-paste-that-leaves-the-clipboard-alone).
5. **X11 apps** get the text typed: a spare keycode is bound to the character through the window manager's X connection and pressed. The
   clipboard is not involved. How, and in what order against real keys: [smithay.md](research/smithay.md#typing-into-x11-apps).

A user's own input method (ibus, fcitx5) keeps working: it holds `input-method-v2`, and the picker borrows the keyboard in
front of it. In a password field the picker does not remember what was used.

GPUI needs `key` delivered as its ordinary key events, which joins the role patch. The same path serves the clipboard
history, and later the on-screen keyboard. One case differs: an entry of the history chosen for an X11 app is not typed, since it can be a page long. It becomes the clipboard, which choosing it asks for anyway, and is pasted.

#### Asking for the picker

A chat has a button for emoji, and the picker of the desktop should open from it. **No protocol of our own is needed.** `text-input-v3` has `show_input_panel`, but by its own text that asks for an input panel such as an on-screen keyboard, which 4D will have to answer with one. What exists does it in two steps:

1. The app gets a token from `xdg_activation_v1` with the serial of the press, and calls the action `emoji-picker` or `clipboard-history` of the shell with it: `ActivateAction` of `org.freedesktop.Application` at `org.dwerg.Shell`, `/org/dwerg/Shell`, with the token as `activation-token`. An action that this Dwerg does not have is an error, after which an app opens a picker of its own.
2. The shell activates the popup's own surface with that token. The compositor opens it at the caret if the token's serial is the last press or key on the surface that has the focus. Each press opens one popup. Any other token does nothing.

So an app can only answer its user, as with a private protocol, and nothing comes back: the text arrives as if typed. A sandbox keeps apps from the shell's bus name, so those draw a picker of their own. The key works for them all the same.

## From a finger to the screen

```
input event -> main thread, stamped with its kernel time
            -> layout or tracker changes, output marked dirty
            -> wait until the output's latch (below)
            -> sample the scene for that vblank, damage against the buffer's age
            -> scanout, or draw
            -> atomic commit -> page flip -> presentation feedback, frame callbacks
```

* **Late latch.** Drawing starts as late as is safe, so the newest input is in the frame. The margin is the slowest of the last
  frames and 1 ms, grows at once after a miss and shrinks slowly.
* **Two outputs, two clocks, one plan.** Each output has its own state (idle, queued, waiting for the flip, waiting for an estimated
  vblank), its own damage and its own sample time. On one thread their work can collide, so latches are planned together: when two
  deadlines are closer than the later frame needs, the earlier latch moves forward by that frame's cost. The plan goes backwards from the next three
  deadlines of each output, first over the GPU and then over the thread, with the slowest of the last 32 frames as the cost (`crates/dwerg-comp/src/latch.rs`, first tried in the spike). Outputs on
  two GPUs share the thread and not the GPU, so there each GPU has a queue of its own in the plan. A window
  that spans both gets callbacks from the faster one that is awake, and the scale of the one that shows most of it.
* **A display that was just lit gives way** for 500 ms: its frames are planned into what the others leave (`Job::gives_way`), so no frame of a display that stays begins earlier for it and shows older input. Its first picture keeps the GPU as a frame does, and that time is not learned as the cost of the next one. Measured in the virtual machine on the display that stays, six runs each in turns with another one coming and going: 0.12 % of its refreshes missed and input 7.7 ms old at the median, where it was 0.62 % and 8.1 ms before both rules. The oldest 5 % of the input is not measurably different (17.3 and 16.2 ms, single runs from 14 to 20).
* **An output with a frame pending is not in the plan** until the fence of that frame signals. The fence is a source of the event loop, so nothing waits for it. Without this rule an output whose GPU
  was held up stayed first in the queue, and the other GPU's screen missed 236 frames of 1.3 ms each. With it, 3.
* **The cost is learned for each GPU,** and the first frame after a rest has a record of its own. The Intel chip took 9 to 11 ms for a frame of 1.4 ms when it had to wake up, so a screen that
  was still gets the larger margin for that frame, and the learned cost of the others is not spoiled by it.
* **A GPU that is held up is planned as one frame at a time,** drawn as soon as the last one is done. What counts is not that a game is there but that a fence of ours came more than a period late: beside Cyberpunk a small redraw was ready after 0.9 ms, and beside a program that hands the GPU its whole frame in one pass after 7.4.
  There the slowest of 32 frames says 9 ms, more than two periods of a 240 Hz screen, and starting that early would show old input. The GPU is planned as usual again after 32 fences in time. There are never two of our frames in its queue.
* **A copy between GPUs** puts the frame in both queues, the second half after the first.
* **Direct scanout.** A fullscreen opaque window whose buffer the plane takes goes to the primary plane, and the compositor draws nothing.
  Entering and leaving happens on whole frames, tried with an atomic test commit first. **For a fullscreen game this is a requirement and not a saving.** It leaves the GPU to the game, and no frame of ours waits behind one of the game's: 7.4 ms in the worst case above, where a context of high priority changes nothing. It does not make the answer to a click
  faster by itself, 4.0 ms against 4.1. What may end it is a [closed list](#what-ends-scanout-of-a-game).
* **When a game's frame goes out** ([clicks measured on the real screens](research/gaming-x11.md#on-the-real-screens)):
  * *At a fixed refresh, late:* at the latch, like every frame, scanned out or drawn, and never at the game's commit. Going out with the commit put a queue of two frames before the screen: 14.4 ms from the click instead of 4.0.
  * *With VRR or tearing, with the game's commit,* if none is on its way and the shortest frame time has passed. No timer of ours is between them. At 200 frames a second every step is then 5.0 ms, where a fixed 240 Hz alternates between 4.2 and 8.3.
* **An overlay over a game** is offered the overlay plane, by the same test. On the MacBook that works only while the game hides the pointer, since the plane is the cursor's otherwise. When the test fails the compositor draws both.
* **Tearing** only for a fullscreen window that is scanned out and asks for it, or that the user has set to (`apps."<id>".tearing`). The setting is needed because the game's own switch does not decide: NVIDIA's driver runs the mode that asks for tearing as a queue, 14.1 ms from the click even with tearing flips, and `MAILBOX`, which does not ask, answers in 0.8 with them.
  A flip the driver refuses is repeated as a normal one.
* **The cursor on the overlay plane.** The owner's MacBook has one primary and one overlay plane per display and **no cursor
  plane** (`modetest -p`, 2026-12-24). So the cursor is a small dmabuf of our own that is offered to the overlay plane, with a test
  commit. The fork has the patch for it, a
  dmabuf as an element's `UnderlyingStorage` ([smithay.md](research/smithay.md#a-cursor-on-an-overlay-plane)). An Apple display controller can accept a second plane but then blend the primary's X byte as alpha.
  With Dwerg's shader on the M4, the blue of the Messages icon (2, 82, 216) read back with 2 in that byte in XR24 and
  255 in AR24. Both linear and tiled buffers gave the same result. So on Apple the desktop prefers explicit alpha for
  eight-bit colour. An XR24 or XB24 client under an overlay is drawn into the desktop, while a fullscreen client alone
  can still go straight to the display. If the desktop itself only gets XR24 or XB24, the cursor is drawn into it too.
  On the panel it works (2026-12-25): moving the pointer draws nothing, 2 in 1,000 of those frames came late, and a fullscreen window stays scanned out under it. The planes take 10-bit colour only with red first in the word (`AR30`, `XR30`). A client that picks `AB30`, as mpv does with Vulkan, is drawn. Intel, AMD and NVIDIA have a cursor plane. There the
  pointer moves without a render, also on a GPU a game keeps busy. Over a scanned-out game with VRR on, it moves with the game's next flip, because a commit of its own would refresh the panel. Below the panel's lowest rate it moves with the repeats as well (see below). Over a game that is drawn with the desktop it has commits of its own.
* **VRR is on for the built-in panel all the time,** as Aurora runs it today. A still screen lets the panel fall to its lowest rate, because nothing is committed. An external monitor stays at its highest rate, and has VRR
  **while a fullscreen game plays there**, scanned out or drawn with the desktop (below), if it can, and for 3 s after the game has left, since Apple's controller sets its mode anew for each switch (270 to 330 ms with an old picture, measured on DP-2 of the MacBook) and a game can leave for a moment. `[[display]].vrr` says it for each output: `"always"`, `"games"` or `"off"`.
* **The latch under VRR.** There is no next vblank to aim at. The panel takes a frame at any moment from its shortest frame time after the last flip
  (8.3 ms) on. So the target is the later of "last flip + 8.3 ms" and "now + margin", and the scene is sampled for that time. While
  one of our motions runs, that is a steady 120 Hz. After a rest, the first frame goes out as soon as it is drawn, with no wait
  at all. A client's video at 24 or 60 frames sets the rate by itself.
  **Except in a browser,** which counts its own refreshes from the moments its last frames were seen at. A frame between two refreshes moves that clock, and then the next ones come too early or too late. On the M4 laptop half of the frames of a video at 60 came 16.7 ms after the one before, the others 8 to 37 (2026-12-26, Helium), and 98 in 100 at a fixed rate. So on a display that takes frames at steps (see below), while the last eight frames came every so many whole refreshes, two or more (sixteen for a film, or 25 a second would look like 24), the next is shown a whole number of refreshes after the last. It is done 3.3 ms before that and not 5, or that panel would take it half a refresh too early. A frame that a hand waits for, a motion of ours, a game and a window that tears are not held back, and 50 ms of rest end it. A game that is not known for one and fills the display is held when it draws 60 a second and no hand but one on a gamepad does anything. Who draws the frames is not asked, only when they come: 25, 48, 50, 72 and 90 a second are not held. A client that draws after its last frame was seen would hide that it can be faster, so of every 251 frames 8 are held to nothing, and one that is faster then is left alone for the next thousand.
  A video can get stuck between two refreshes: a frame that just misses its refresh comes one later and the next one early, for as long as the program itself is a millisecond uneven. The laptop's panel does it by itself at 60, since after two frames a single refresh apart it does not take the next one two refreshes later. So after a late frame none is shown early for 8 frames, which costs the video a refresh of delay. What draws faster by itself looks the same meanwhile, so an early one is let through again, after 16 frames the next time and 32 at most: half a second at 60, one at 30. A refresh that the panel does not take is made up for with the half one behind it, or the frame would be two refreshes late.
  **Some panels take a frame only at steps.** That of an M4 laptop, 120 Hz, has 240 of them in a second: 8.3, 12.5, 16.7 ms after the last flip and nothing between, to the microsecond. No driver says so. The backend learns it from the frames it saw, and then the target is the first step that the frame can meet, and it is begun as late as that allows.
  Three more things were measured there with a program that does nothing but flip, and no document says them:
  * *The panel shows its picture again by itself,* after a frame that stays longer than the one before it, then a step later each time, and at every tenth step. It refuses the step after each of those. A frame that is seen together with that repeat has the next ones count on from it. `Steps` in `dwerg-tty` knows them (10,105 of 10,112 frames of a browser and mpv as it says), and a frame is not planned for one.
  * *Its driver needs 1.6 to 2 ms before the step,* so 2.2 are kept.
  * *5.8 ms before is too early.* The panel shows its last picture again first.

  These three are facts of that panel and count only where the driver and the display say that it is this one (`crates/dwerg-tty/src/steps.rs`). On any other panel with steps a refused step is learned like the steps themselves: after four refusals in a row, for the frame before it as long as it was, and tried again 256 frames later. A refusal is not a frame of ours that was late, so the margin does not grow with it.
  A panel without steps can be taken for one with them, when four frames in a row happen to fall on one. The first frame beside a step ends that.
* **Fewer late frames are never bought with older input or with fewer frames.** So a number of late frames always stands beside the frames per second and the age of the input, and a frame is begun early only while no hand waits for it.
* **When a hand waits:** as long as a key, a button or a finger is down, and for 500 ms after the last input that went to a client or moved something (`crates/dwerg-comp/src/input/waiting.rs`). Always, when the output shows a fullscreen window, a game or a window that tears: nothing is known here of a gamepad. The key that starts a motion of ours does not count, it is done with its press. Then every frame is begun as late as it can be.
* **When none does,** a frame on a variable display is handed over early, 5 ms before its step at 120 Hz. The kernel leaves a woken thread behind another program's for 2 to 3 ms, also while other cores have nothing to do. That happens to our thread, where `SCHED_RR` cures it, and to the kernel's own threads that drive the panel, which no program can move. With thirty busy processes the program that only flips
  lost 33 of 2,392 frames 2.2 ms before the step, and 1 of 2,400 with 5 ms. What moves by the clock alone, like the overview, is begun as soon as the last frame is seen, since it shows the same then. Any other frame is done 5 ms before the first step that it can still meet, also when that leaves it less, and one of a video that is held to whole refreshes 3.3 ms before.
  Fixed displays do none of this. There a client that draws after its callback would come a refresh later.
* **The first frame of a motion** can cost ten times what the one before it did: an overview paints the whole screen where a video changed a window. So there are four records of what frames cost: the overview's first frame, the first of any other motion, the first after a rest, and all others. Before there is one for a motion, the plan leaves the GPU half a refresh for it.
* **The slowest frame says when to begin, the usual one says which refresh to try for.** On a fixed display a popup whose picture comes just after the key would otherwise be given up on a refresh that it meets nearly always, because one motion before it was slow.
* **A variable panel beside a fixed monitor,** which is the MacBook's normal desk, on one thread and one GPU (`crates/dwerg-comp/src/latch.rs`):
  1. The fixed output is planned first. A frame that is late there is seen a whole refresh later. The slots for its next three deadlines are kept free, on the thread and on the GPU.
  2. The panel's frame gets the latest slot that is left before its target. If the fixed output has that slot, the panel is drawn earlier and still shown at its target.
  3. If there is no room before either, it is drawn after the fixed frame and shown later, sampled for that later time. That is what a variable rate is for: a frame that is 1 ms later is shown 1 ms later and not one refresh.
  4. A frame of the panel that would have to wait more than 8 ms for that is planned with what one usually costs and not with the slowest. If that has no room either, it goes first, and the monitor may lose a refresh. Without this the panel stands still for as long as the monitor moves and there is no slot between its frames. No other frame of the panel moves one of the monitor's.

  The plan is a function of numbers, so the test needs no display: 5,000 phases of 120 Hz beside 144 Hz, with 3 ms of work a frame, in which the monitor misses nothing and no frame of the panel is more than 4 ms later than it could have been.
  Since a new frame on one output can change the other's slot, a backend can plan again at any moment, and the timers of frames that have not begun are set anew.
* **VRR and a game.** It goes on with the first frame scanned out and off when the game leaves the screen, not for each menu or overlay, since the switch itself can be seen. A game that no plane takes has it as well, once it has drawn for a second with no more than 100 ms between two pictures. A picture that stands still while the game loads, or a moment in fullscreen, switches nothing; a loading screen that moves all the time cannot be told from play and does. The game's flips set the rate within the range the display names. An OLED changes its brightness a little with its rate, so a frame time that swings can be seen as flicker in dark scenes: 2R looks at that on the
  240 Hz OLED, with frames of 8 and 16 ms in turn, and if it shows, the range used there starts higher. `"off"` is the way out for a display it does not suit.
  **A game below the display's lowest rate** is shown again at even parts of its own frame time (`crates/dwerg-tty/src/repeat.rs`). No repeat has run on a real display yet: what is said of them here comes from tests and a model of one. Left alone, the display or its driver begins a refresh itself once the longest frame time has passed, 20.8 ms at 48 Hz, and a frame that comes during it waits for its end. In a trace of BeamNG at about 25 frames a second on a panel of 48 to 144 Hz, between 0 and 55 in 100 frames came late, by up to one refresh of 6.9 ms, depending on where they fell. So when the median of the last 16 frame times is above the longest one, the picture on the primary plane is committed again, at even parts of that median: two repeats at 13.3 and 26.7 ms for a frame time of 40. The number of parts is the one that comes nearest the middle of the range. All 16 frames have to leave room for it: none may have come before the last repeat is over, with a fifth of a refresh to spare, or so late that the display had begun a refresh itself. Otherwise nothing is repeated, since a repeat that is missing costs what is there without any, and one in the way makes a new frame late. So a stutter ends the repeats for 16 frames, and a game that wavers around 48 or is uneven by more than about a tenth gets few. Frame times are taken, and repeats and the next frame are placed, from the moments the frames were handed over, which neither a late flip nor the display's own refreshes shift. How long a repeat took to be seen is added to the time that the next one needs; that is forgotten slowly. A frame that is still to be drawn goes before a repeat, which follows if that frame shows nothing new and there is still time. A repeat that could not be over before the next frame is left out. After the last one before the next frame nothing wakes up, so a game that has stopped is repeated no more.
  Nothing is repeated for a game that is drawn with the desktop or tears, for a video, which is held to even times in another way (above), on Apple's own panel and with amdgpu where the highest rate, as the mode limits it, is at least twice the lowest, which do it themselves (60 to 119 Hz is not enough for amdgpu, `freesync.c`), without a lowest rate in the EDID, after the driver has refused it once, and where the range is too narrow to hold a whole part of the frame time. i915 and NVIDIA's open modules only set the longest frame time, as far as their source says. The lowest and the highest rate are those in AMD's block of the EDID, or else those of the monitor's range. `dwerg-session report` counts the repeats and the frames that had to wait.
  The switch, on or off, is tried while no overlay plane is on: the frame before it leaves them alone. Smithay tries it with an XRGB picture and the other planes as they are, and Apple's driver takes no such picture under an overlay plane, with VRR or without (asked on DP-2 of the MacBook, 2027-01-01). A switch that is refused is tried again after 1 s, then 2 s, 4 s and so on, and after 1 s again once it has held for longer than the last wait or the game has been gone for 3 s. `dwerg-session report` says why the last one failed.
* **Night light and white point go through the colour matrix** (`CTM`) of the output. This driver has no gamma table on any output.
* **Damage** is per output and per buffer age. The union of node rectangles before and after, clipped by what opaque
  windows cover. Full redraws happen on a mode change and in the frames of an overview motion, where everything does move.
* **Blur** is a dual Kawase at the owner's radius of 30. A material reads the picture behind it at a quarter size and
  halves it again. Its result is kept, and made again only when damage behind it, grown by the radius, touches it. The
  wallpaper behind the overview is blurred once per wallpaper and size. While the overview moves, the blurred picture is
  faded in and the radius is not animated: animating the radius is a full blur each frame for a difference nobody sees.
  Measured in `formalwm`: 0.243 ms of GPU per frame for a toast, 0.575 ms for a window dragged under quick settings, at
  240 Hz on an Intel chip. It is off in the power-saver profile, as the owner has it now.
* **Rendering is GLES** through Smithay, GL 3.2 features at most, since that is what every target driver has in common. Vulkan is loaded for one thing: copying from an NVIDIA GPU to a screen of another one.

## Displays that come and go

[`design/displays.md`](design/displays.md) has the whole of it, with what GNOME does and why it feels broken. What the rest of the design needs to know:

* **A display that stays is not touched** when another comes or goes: no commit that sets a mode names it, nothing it draws with is made again, and the main thread waits for no probe and no modeset.
  **Its picture may stand still** while the kernel sets another display's mode, on `amdgpu` nearly always, because a flip waits for the same locks. Clients, input and the time of motions go on, and the gap is measured and reported.
* **A display is prepared in the dark,** 500 ms at most, and the commit that sets its mode carries its first picture: wallpaper and panel, never a window. The model hears of it when it is lit, and its windows are there on the next frame.
* **The model gets the whole set of displays in one command,** so a window moves once and hears of one size. An `OutputId` is a monitor's for the session, whatever socket it is in.
* **Each window has a home** on the display it was taken from and goes back to it. What the user did meanwhile counts more.
* **A lost display is held for 1.5 s,** all waits together 3 s at most, and any input aimed at it ends the wait. While the screens are off or the machine sleeps a loss is only noted.
* **Fixed workspaces keep their count and numbers** whichever display goes.
* **Locking throws away every frame that waits,** and each frame carries a number that is compared with the lock's right before its commit ([The lock](design/displays.md#the-lock)).
* **With no display at all** compositor and apps go on, and clients keep the last `wl_output`.
* **A display that is switched off** (`State::power`) has no pipe, not a black picture. It stays an output, so no window moves, and its clients draw no more often than hidden ones. The last wish counts.
  `State::powered` hears of it when it has really happened, and `Backend::shows` says until then that an old picture may be seen. When it is lit again its mode is set with black, and the next frame is drawn whole.
  A pipe that belongs to no output any more, since its monitor is gone or gets another mode, can show the last picture for a moment too, or for as long as the driver refuses to switch it off. `Backend::shows_gone` says so, and whoever has to know that nothing is seen asks both. While another session has the displays both say nothing: the last picture stays until that one shows its own, and nobody can tell when.
  Capturing an output that is off fails. A window that is captured goes on, at up to 60 pictures a second, so that a call does not freeze when the screens go off.
  While the screens are off, `State::power_new(false)` keeps a display dark that comes, which a monitor on DisplayPort does whenever it sleeps. It is an output without having been lit. If its mode is refused later, it goes and comes back with another one.
* **A driver may still switch a staying display off,** and no test commit tells. It is seen by its late flip and is in the report.

## Two GPUs

The owner's g815 has one screen on its NVIDIA GPU and one on the Intel, so a window on the wrong GPU is the everyday case there and not the exception. The numbers in this
section were measured on it ([gaming-x11.md](research/gaming-x11.md#two-gpus)), offscreen unless a real game or the real screens are named.

1. **An output is composited by the GPU it hangs on,** all of them on the [one thread](#processes-and-threads). A GPU that cannot (no GLES, no drawing offscreen) gets a copy from the other.
2. **Apps and the shell are offered one device, the integrated one,** so they share buffers and leave the video memory alone. Xwayland is a case of its own, see [X11 games](#x11-games). The feedback of a window's surface names the modifiers of
   the GPU of the output it is on. What a plane takes is in a tranche that names the GPU that draws, also where the display is a device of its own, as on a Mac: Xwayland passes over each tranche that names another device than the main one. For a window drawn on the Intel for the NVIDIA's screen that leaves `LINEAR`, the only modifier both drivers list.
   A window drawn on the NVIDIA is told the NVIDIA's own layouts as well, in a tranche before `LINEAR`, and the picture is copied from those: it lists `LINEAR` and draws into no such buffer. `LINEAR` stays for a client that fills its buffers in another way than by EGL. Offered only that one, Xwayland takes a buffer in a layout that it does not name, and the driver's Vulkan one in blocks that it names `LINEAR`. Both arrive scrambled, and neither can be told from a right one.
   When the last GPU goes, who was told of it keeps what it heard last, since the protocol has no feedback without a device and a layout, and hears of the change when a GPU is back. Who comes then is offered none, and all hear of the next GPU. Each global takes the kinds of pixels that the first one took, also those of a GPU that is gone, since a client is ended for any other.
3. **A game is offered the discrete one.** What a game is: [Games](#games).
4. **A texture belongs to a device,** and one renderer draws to it. A window on both screens has a texture on each, and so have the wallpaper, blur and previews.
5. **A GPU is opened for an output or a game** and for nothing else. When the last output leaves it, its textures and its context go within a few seconds. **One that goes and comes back is opened again,** an external card or one whose driver was reset, as often as it does: with a new context, the test of the ways to copy, and its displays
   [lit like new ones](design/displays.md#two-graphics-cards). Nothing made on the old one is used again.
   Which one is integrated is read from its place on the PCI bus. The graphics of an AMD processor are not on bus 0 and count as discrete, so there the one that the firmware chose comes first.
6. The guess can be corrected per GPU, by PCI path, because card numbers and connector names change with the switch that moves the built-in panel (`[[gpu]]` in `settings.md`).

**A buffer from the other GPU is copied once,** into a texture of the GPU that shows it: the damage only, and the copy waits on the fence of the GPU that drew it. Both drivers take each other's
fences. Without the wait, 60 of 60 frames showed old content.

| From, to | First way | Cost at 2560x1440 | When it fails |
| --- | --- | --- | --- |
| Intel to NVIDIA, `LINEAR` with a pitch NVIDIA reads right | imported through EGL as an external texture, and copied from there | not measured alone | the next row |
| Intel to NVIDIA, any other buffer | the Intel copies the damage into a `LINEAR` buffer of ours with a good pitch, then as above | 6.8 ms in all, 0.1 to 0.3 of it on the thread | read back |
| NVIDIA to Intel, a game above all | Vulkan, into a `LINEAR` buffer of the Intel. GLES cannot do it. A layout that the NVIDIA's Vulkan does not list, as the compressed one of its windows, is first drawn by GLES into a buffer of ours in one that it does. On the copy queue, which a game was seen to leave free in the other direction | 1.5 ms, 0.06 on the thread | read back |
| Either, read back | on the upload thread, for that surface alone | 4.4 to 5.9 ms, most of it on that thread | the surface keeps its last picture |

* **Where it stands:** all four rows are built (`surface/ways.rs` and `surface/vulkan.rs` of `dwerg-comp`), all on the upload thread, and each copy takes the first way that works. On the g815 a game on the Intel's 60 Hz screen that the NVIDIA draws goes by Vulkan at the rate of that screen, fullscreen and in a window. How to run it is in [LAB.md](LAB.md#copies-between-the-two-gpus).
* **By Vulkan:** `libvulkan` is loaded and the GPUs are listed when the first two ways fail for a buffer, and at no other time, since listing them opens them all. Without the library or a driver that takes such memory it is read back. It copies by a queue that does nothing else where there is one.
  A layout is tried with a pattern as a pitch is, by the modifier, both pitches and the format. Only a pattern that was compared says whether a layout is right. A try that ended before that, as when the GPU is lost, is made again.
* **A copy is over before the next one begins,** also when the GPU that gets it fails in the middle: the thread waits until the first GPU has done with the client's buffer and with ours, which takes no time when the other one has the picture. So nobody draws into what is still read, and nothing is held by a copy that is over. Only that wait tells whether the copy was made, since a GPU that is lost ends its fences as well. When it fails, the picture is read back.
* **A way that failed is tried again** with the next picture, and after a second failure in a row ever later, up to once in 64 s. That a GPU has no memory for one of our buffers is such a failure, and says nothing of the layout that was tried.
* **Our buffers between two GPUs are shared by all windows** that go that way, one for each pair and, where GLES draws first, one for each kind of pixels. Each goes when the last buffer of a client that went through it is gone, or 10 s after the last one left the other GPU's screen.
* **What is always read back:** the first picture whole and on the main thread, so that no frame waits for a thread that has nothing of this window yet. Then only the damage goes over, and the commit is held until it is there.
* **A buffer of another GPU is never drawn from as it is,** also when its import reports no error, for it may be read wrongly.
* **An Intel GPU is asked whether it can reach a buffer before it draws from it.** Its driver takes any buffer of the NVIDIA and looks for the memory at the first draw. That is video memory which the Intel cannot reach, so every draw after it fails with `ENOMEM`, and Mesa ends the
  process after 15 s. The kernel says it at once when it is asked to map the buffer (`surface/mapped.rs`), so such a buffer is read back by the GPU that made it. Measured on the g815 with kernel 7.4, Mesa 26.3 and NVIDIA 620.85, for buffers with and without tiles.
* **A buffer that a GPU only draws from is drawn into a texture of ours before it is read back.** The NVIDIA takes `LINEAR` buffers as external textures alone, its own ones too, and nothing can be read from those. With `XR30`, which Mesa's apps choose first, the Intel's does not
  let GL read from the picture, though EGL lists it as one to draw into. So GL itself is asked. A GPU draws from another one's buffer as it is only if no other can read that: the NVIDIA read the Intel's rows wrongly here and said nothing.
* **A picture that goes over in no way is not shown,** and the window keeps the last one that did. The session goes on.
* **A GPU that hangs in a copy, or goes in the middle of one,** is waited for 1 s. Then that commit counts, another thread goes on with the orders that waited, and the hung GPU gets no more of them. A window can wait longer for a buffer that is still read, or for a synchronized commit. Its display keeps the last picture until the thread is back
  or the GPU is closed. Windows on the other displays go on.
  * *The client's buffer* that the thread may still read goes back to the client when that thread has ended, and no sooner. A synchronized subsurface that gets a second picture before its parent commits would give the first one back unseen, so that window waits for the thread as well. A surface that is destroyed in the middle of a copy gives its buffer back at once: what is read then is never shown.
  * *How many threads:* one is left behind for each GPU at most, since nothing goes to a GPU that has one, and one more for all the files of clients that do not answer. A GPU that hangs again and again has its one thread each time, never two. One that was closed and opened again is a new one.
  * *Who frees the pictures:* the thread that hangs has only the copy it is at: one texture, one pixel buffer and the client's buffer. It frees them when it is back, or they go with the process. All others are freed by the main thread, as the contexts of a GPU share one list of what is to be freed.
* **A buffer is labelled with the GPU that made it,** by the feedback its client was given and the device it names. Smithay scans out only what carries the display's own GPU, and a label of the main one on everything keeps a game off the plane.
* **Which pitches are right is tried, not assumed.** NVIDIA read Intel buffers of 300, 37 and 1201 pixels wide wrongly and reported no error. So the first buffer with a pitch has a test pattern go over with the same one, and the result alone decides for that pitch, never the name of a driver. `dwerg-session report` says what was found.
* **A fullscreen game on the Intel's screen** is composited there from the copy, and misses about 1 of 100 refreshes, as a small window of the Intel's own does. A copy made in a buffer that the Intel's plane takes could be scanned out. That is not built.
* **A display is drawn only for the windows it shows.** A commit that leaves every surface of a window where it was draws the displays that show it and no others. All are drawn when it can be in a picture that the displays do not tell of: with the overview open or in a live preview. A display that is magnified or about to be recorded is drawn for every window that lies on it, also where its own picture leaves that out. Drawing one takes the main thread into the driver of its GPU, and NVIDIA's has one lock for all programs: while another program
  allocated 256 MiB there, a fence of ours waited 373 to 416 ms for it. With a game on the Intel's screen that stopped both displays, because the NVIDIA's was drawn for each of its commits. What is left: when a display of the NVIDIA has to be drawn in such a moment the main thread waits, and the upload thread waits with the copy of a game.
* **Another GPU's buffer goes on a plane** only where a run on the real screens has shown that it works.

**Not solved, owner 2R: old pixels between the Intel and the NVIDIA.** When a window that the Intel drew is on the NVIDIA's screen, a dash of 16 pixels from before can stand in it for a frame or for twenty, in about 2 of 100 new buffers: after a window opens or changes its size. Every way shows it. EGL had 91 wrong frames of 30,000
and 35 of 10,000, Vulkan more with most kinds of memory. The other direction had none. It is there at the first use of a buffer and then goes away, so the likely cause is what the processor's cache still holds of that memory. The kernel's own sync call does not help.

* **EGL stays the way** until there is a cure. Reading back in its place would hold a thread for 5 to 9 ms in each frame, for a fault in the first frames of a new buffer.
* **The test of the cure:** each new buffer is mapped once after its first frame and dropped from the cache with `clflushopt`, off the main thread. It is written (`FLUSH=1 ./probe ... soak`) and has not run to its end. It is a cure when 30,000 frames over 1,200 new buffers have none wrong, and it runs again after each driver update.
* **If it fails,** the buffer of a new size is read back until it has been drawn twenty times, which is as long as the fault was seen to last, and that has to pass the same test.

**A desktop on the game's GPU keeps its rate beside a real game.** Beside Cyberpunk, with the GPU 96% busy, no redraw was late. Beside a program that hands over its frame in one long pass each of ours waits for one of its own, and that output runs at that program's rate, about 130 of 240 Hz with the stand-in.

### Explicit sync

`linux-drm-syncobj-v1` is on from the first login, for Wayland clients and for Xwayland, on every device whose driver passes `drmSyncobjEventfd`. Without it NVIDIA's driver
waits for the GPU inside every present: the same scene ran at 98 fps instead of 149, with the GPU a third idle and nothing that looks wrong
([measured](research/gaming-x11.md#explicit-sync)).

* The main thread never waits for a point. A commit is applied when its acquire point has signalled, and until then the window keeps its last picture.
* The release point is signalled when the last screen that shows the buffer has moved on. A second screen that does not show it holds nothing.
* A client that commits a buffer of an NVIDIA GPU without an acquire point is logged once, by name and process. So is a device the global is not offered on, with the reason. The hardware report has both.

### What ends scanout of a game

Only what is in this list. Every frame of an output is logged as scanned out or drawn, with the row that caused it, and the tests read that log.

| Over a fullscreen game | Rule | Ends scanout |
| --- | --- | --- |
| Nothing, or a surface with nothing in it (no buffer, or one transparent pixel) | an overlay that hides itself gives scanout back | no |
| The cursor | its own plane. Where there is none, the overlay plane | only without either |
| An overlay (Discord, MangoHud), a toast of Steam's, the volume OSD, a call, a critical banner, the [game panel](design/games.md#what-it-costs) | drawn into a small buffer of the screen's GPU and offered to the overlay plane. That drawing may wait for the game, the game's flips do not wait for it. No blur, since that reads the game's picture | only if the plane is refused or taken. Then until the frame after it has gone |
| Other banners | held back by [Games](#games) and given [afterwards as one](design/games.md#notifications-while-playing) | no |
| Bar, dash, dock, plugins' desktop layer | under a fullscreen window, and not drawn | no |
| Round corners, shadow, hairline | a fullscreen window has none, whatever it has in a window, and nothing is drawn over it for a corner | no |
| Night light, white point | through the output's matrix. Without one, that output goes without them while a game is scanned out | no |
| A screenshot or a screen cast | copies the game's buffer | no |
| A game that draws smaller than the screen | scaled by the plane | only if the plane cannot |
| A display that is turned (`[[display]].transform`) | the plane turns the game, and the pointer goes on its plane as it is seen. A game that draws turned as `wl_output` and `preferred_buffer_transform` say needs no such plane | only if the plane cannot turn it that way |
| The switcher | small enough for the overlay plane, it goes there as an overlay does | only if the plane is refused or taken |
| Overview, authentication dialog, lock | the user asked for them, or they must be seen | yes |

### Video memory, and sleep

**The budget** is 120 MiB for Dwerg on the discrete GPU with one 2560x1440 screen, and 60 MiB while a game is scanned out there. When an allocation fails, things go in this order: blur caches, then previews and
copies of windows that cannot be seen, then the buffers of screens that are off or scanned out. After that the frame is dropped and tried again after 250 ms. A client's buffer is never taken. NVIDIA's pool of freed
buffers is turned off for Dwerg's processes by an application profile, as the owner's spec does for `formalwm`.

**What counts it:** `Renderer::memory` has the compositor's own pictures and caches for each GPU, and the desk tests read it. A client's buffer in a GPU's memory is not in it, nor are the buffers of the displays and the second picture that the upload thread keeps for a window.
What a program has in all, by the kernel's word, is in `dwerg-session report`.

**Sleep.** With a screen on the NVIDIA it does not sleep, and there is nothing to win. With none, the ways to wake it by accident are closed: the feedback for games comes from a table made once and kept, the shell
starts with a Vulkan driver list that names the integrated GPU only, since listing devices opens them all, and a client's sync timeline is imported on the GPU that client was offered. Whether it then does sleep is a pass or a fail in 2R, with the laptop's switch in the
hybrid position: asleep 30 s after its last user has gone, and still asleep after 10 minutes of ordinary use, by its `runtime_status`.

## Budgets

One file per package in `budgets/`, checked by `just ci`. Three groups, because they can be trusted differently.

**Counts.** Equal on every machine, so CI fails on any excess.

| | Budget | Spike |
| --- | --- | --- |
| Wakeups in 20 s at rest, compositor | 0 | 0, also after 200 animations |
| Wakeups in 20 s at rest, shell | 0, and for the clock once a minute, then once more ten seconds later to give the bar's buffers back | 0, also after 200 animations |
| Key to the frame that shows it, with the picture that is there (quick settings, calendar, emoji) | the next frame | the next frame |
| Commit with the serial of the key to the frame that shows it (switcher after its 150 ms) | the next frame | not tested: the spike's popup never changes |
| A key for the volume or the brightness to the frame that begins to show the OSD, whose picture is drawn in between | the second one | not in the spike |
| Frames that show a switcher or an OSD with content of another serial, before the time limit | 0 | not tested |
| Commits by the shell from the start to the end of a motion of two declared states | 1 | not counted |
| Commits by the shell for a slider under the finger, a toggle or a spinner | 1 a frame, of that surface only | not counted |
| Pointer motion over a still desktop | 1 composited frame an event at most, two cursor rectangles of damage | no cursor in the spike |
| Shader compilations after the first frame | 0 | not counted |
| A change of colours | 1 full-screen quad a frame more until the fade ends, then none, and the held pictures are freed | not in the spike |
| Frames a staying display misses because another comes or goes, headless and with `vkms`, and modeset commits that name it. On hardware the driver's gap is reported | 0, 0 | not in the spike |
| Movements of a window, and sizes sent to it, for one change of the displays | 1, 1 at most | not in the spike |
| Sizes sent to apps, calls of a layout and commits by the shell while a strip moves under the finger | 0 | not in the spike |
| Sizes sent to a window for one command or one change of the layout | 1 at most | not in the spike |
| Readings of window corners | 1 per window, state and format; 0 while it is resized or at rest | not in the spike |

**Memory in CI.** Anonymous memory only, on x86-64 and aarch64 with 4 KB pages, with 5% of slack. PSS is reported and not judged there: it
splits the pages of shared libraries among the processes that happen to run, and it contains the software renderer.

| | Budget | Spike |
| --- | --- | --- |
| Compositor alone | 45 MB | 34.7 MB |
| Shell with bar, dash and one popup | 70 MB in M1 | 58.4 MB |
| Shell with bar, dash and the seven kept popups of M2 | 100 MB in M2; the figure for M3 is set at its end | 43.5 MB on x86-64 and 44.9 MB on aarch64 in CI, with simple contents in the popups. Their buffers and those of the bar and dash come beside it: 61 MB of 70, on a GPU in its own memory |
| Growth over 200 animations, compositor | 3 MB | 2.3 MB |
| Growth over 200 animations, shell | 1 MB | 0 |

**Huge pages.** Every process of Dwerg's own turns them off for itself (`PR_SET_THP_DISABLE`), and one that starts an app turns them
back on for the app only. The switch covers each size the kernel has, also 2 MB on a kernel with pages of 16 KB. Without it the shell
of M1 takes 159 MB on aarch64 instead of 45: from version 2.43 on glibc asks for huge pages there, and on x86-64 it does not. With
pages of 16 KB the same binaries take 8 to 11 MB more, 65 to 67 MB where 4 KB pages take 56 to 57, drawn in software on four processors,
since each mapping, thread stack and arena ends in a page that is partly empty.

**What is freed goes back.** In the shell a piece of 1 MB or more has pages of its own (`memory.rs`). glibc raises that limit by itself up
to 32 MB each time that such a one is freed, and then keeps them in the arenas of whichever threads had them: 18 notifications with a
picture of 2 MB each left 51 MB behind, of which nobody had anything any more.

The compositor sets glibc's mmap threshold to 8 MiB and its trim threshold to 16 MiB unless the process started with
`MALLOC_MMAP_THRESHOLD_`. Left to itself, glibc raised the threshold enough to keep a freed 26 MiB picture in a worker's arena on
the MacBook. The shell's 1 MiB threshold made a whole-display cast exceed its budget in 7 of 12 runs on x86_64.
In `cast::a_cast_of_a_whole_display_costs_little_beside_drawing_it`, Smithay's `copy_framebuffer` asks Mesa for a readback buffer
on each frame. Tracing `posix_memalign` on both architectures showed the same 4,096,048-byte allocation at the same address for
the first picture and all 40 updates with the 8 MiB threshold. The 1280 by 800 pixels take 4,096,000 of those bytes.
A readback of more than 8 MiB, which a display of 1920x1200 or more needs when it is drawn in software, is mapped and faulted in for every
frame. A freed piece of 1 to 8 MiB can stay in an arena, a client's picture included.

**On an M4 laptop with 16 KB pages,** single runs of 25 December 2026, with the shell of the release profile on its own panel, 3024x1964 at
120 Hz. The surfaces are those of `crates/dwerg-shell/examples/kept.rs`, and GPU memory is what the driver says in `fdinfo`:

| The shell with bar and dash and | Anonymous | PSS | GPU | Anonymous, huge pages left on |
| --- | --- | --- | --- | --- |
| nothing else | 43 MB | 71 MB | 81 MB | 73 MB |
| one kept popup | 43 MB | 70 MB | 90 MB | 70 MB |
| seven kept popups | 44 MB | 72 MB | 152 MB | 84 MB |

* **50 MB of each figure under GPU are the compositor's,** counted by mistake: the shell inherits its open file of the GPU, and the driver counts by file.
  The shell's own were 29 to 31, 39 and 101 MB.
* **A kept popup costs GPU memory and nothing else.** All seven take 70 MB there and 1 MB of the process's own.
* **Its first frame** was drawn 0.2 to 0.4 ms after the command and planned for the next refresh, 6 to 9 ms after it, in all 30 openings. The displays'
  report counted 5 missed refreshes among 456 while four of the seven were opened and closed three times each, and does not say which ones.
* **The switch for huge pages is needed there too.** That kernel gives everybody pages of 2 MB, whether a program asks or not.
* **GPUI draws with OpenGL there.** `wgpu` hides the Vulkan driver, which names no conformance version. With that check taken out and two displays
  without a screen, the seven popups took 214 MB on the GPU with Vulkan and 108 with OpenGL, and as much of the process's own.

**What the GPU's memory is for,** on the same laptop with the log of every buffer that Mesa allocates (`DRM_IOCTL_GEM_CREATE` with its caller),
the shell with bar, dash, previews and search on the panel, before and after the three changes below:

| | Before | After, at rest |
| --- | --- | --- |
| A buffer of 2 MB in each window for what it draws, now 64 KB | 8.1 MB | 0.3 MB |
| Swapchains, two or three buffers a window | 5.8 MB | 0 |
| `wgpu`'s own buffer a window, which it copies to the swapchain in OpenGL | 2.4 MB | 0 |
| Atlas: 1 MB for text, 4 MB for colour, now 1 | 5.1 MB | 2.1 MB |
| The driver's own: command buffers, heaps, shaders | 6 MB | 6 MB |

* **A window that has drawn nothing for ten seconds has no buffers.** The compositor holds the last one and goes on showing it, so a kept popup still opens
  with its picture at once, and only the first thing it draws after that makes new ones. A popup that is open for longer without a change is no exception.
* **At rest,** with displays that have no screen: the shell alone went from 26 to 14 MB, with seven kept popups from 107 to 36, of which about 24 are the popups' last pictures, which
  the compositor holds. On the panel the seven took 33 MB. The whole machine's shared memory, where that GPU's buffers are, fell by 71 MB (169 to 98, two runs of each).
* **What it costs:** the first highlight in the bar after a rest was drawn 4.7 ms after the pointer instead of 3.8 (medians of 5), and 2.2 while the bar is in use. The refresh is 8.3 ms.
  On the panel three such first frames missed no refresh, and one of four popups opened after a rest missed one. Each window that drew also wakes the shell
  once or twice in the ten seconds after, and the compositor with it.
* **CI holds the swapchains only,** `kept-popups-buffers-at-rest` in `budgets/memory.toml`: drawn in software they are 61 MB in use and 2 at rest. What the driver takes it cannot see.
  The clipboard, kept since it opens from a key, adds 18 MB while in use (77.7 MB measured with it on 2026-12-29, 59.6 without), so
  `kept-popups-buffers` allows 88; at rest nothing changes, as its buffers go after ten seconds like the others'.

**The same changes with the software renderer,** Dwerg at `f144d7cc` and `effe4ba3`, by `dev/lab/shell-memory --times 3` on GitHub's machines. No GPU driver was
measured: the figures from the laptop above are from an earlier build of the patches. Medians in MB of the unoptimized programs, before and after, on x86-64 and aarch64:

| At rest | The shell alone, x86-64 | aarch64 | With seven kept popups, x86-64 | aarch64 |
| --- | --- | --- | --- | --- |
| Buffers and textures GPUI asks `wgpu` for, swapchains not counted | 15.0, 1.4 | 15.0, 1.4 | 29.0, 1.9 | 29.0, 1.9 |
| Swapchains, which software shares with the compositor | 14.1, 1.7 | 12.2, 1.7 | 78.7, 1.8 | 78.6, 1.8 |
| PSS | 140, 135 | 133, 128 | 170, 130 | 163, 126 |
| Private | 53.4, 53.1 | 56.0, 57.0 | 53.5, 53.6 | 56.9, 57.0 |

* **In use** the first row is the same as at rest, and the other three are within 2 MB of what they were.
* **Private memory does not fall,** since most of a buffer of 2 MB was never written and had no pages. A GPU's driver gives it all of them.
* **No scene has a picture in colour,** so the smaller texture for those is not in the first row.
* **On a GPU** `dev/lab/shell-memory --gpu <ssh>` measures the same scenes and lights no display. That way has not run yet.

**Now Playing.** Set by what the extension shows, see [above](#now-playing). "Holds still" is each case where the extension does.

| | Holds still | Playing | Playing, panel open |
| --- | --- | --- | --- |
| Wakeups for steps a second | 0 | 30, the cover on 15 of them | 30, the cover on each, the position on 4 |
| Compositor frames a second | 0 | 30, or the display's rate while a long title moves | 30 |
| Damage a step, scale 1 | 0 | the bars, the cover and the title's part | the same, and the panel's cover and position |
| Commits of the panel surface | 0 | 0 | 0 |
| Audio captures | 0 | 1 | 1 |
| Video decoders | 0 | 1 at 96 px | 1 at 640 px, shown in the panel and in the bar |

Processor time and wakeups for it are set from the first hardware report, since the spike's are mostly the software
renderer's ([Measurements](#measurements)).

**On hardware**, from `dwerg-session report` on the owner's MacBook with both displays on, beside what GNOME used there on
2026-12-24 (read from `smaps_rollup` and DRM `fdinfo`):

| | Budget | GNOME |
| --- | --- | --- |
| Compositor and shell, PSS and swap, after a day | 250 MB | 642 MB |
| Compositor and shell, GPU memory | 350 MB | 982 MB |
| Session helpers, without Xwayland | 80 MB | 338 MB |
| Missed frames in 200 overview motions, at 120 and 144 Hz | 1 in 1,000 | to be measured in the VM |
| Compositor processor time a frame | 0.5 ms | to be measured in the VM |
| The shell's answer to a key, until its commit (OSD, switcher), median and 95% | 8 ms, 16 ms. The spike's panel took 5.0 and 10.5 on a busy host | to be measured in the VM |

**Dwerg's first run there,** 2026-12-25, a release build on its own terminal with only the panel lit, 3024x1964 at 120 Hz with HDR:

| | Measured |
| --- | --- |
| Compositor and shell at rest, PSS | 58 and 77 MB. The compositor has 82 after the overview, windows and a video |
| Compositor, GPU memory | 53 MB at rest, 62 after use |
| Frames and processor time at rest | none |
| Compositor, GPU memory with the display switched off | 31 MB, from 57. The second time 30, from 31. One picture stays, not explained |
| A fullscreen OpenGL or 8-bit Vulkan client | scanned out, none missed in 605 frames |

**Missed frames there,** later that day, with the main thread on `SCHED_RR`. Each row is three runs of 40 overview motions over a video, or of 20 videos of 60 frames a second in a window. Late means more than half a step of the panel, and the age is the time from the start of a frame, when it takes the input, until it is seen: median, then 95%, each from the lowest run to the highest:

| | Late | Refused by the panel | Frames a second | Age, ms |
| --- | --- | --- | --- | --- |
| Overview, at rest | 4 of 7,049, or 0.6 in 1,000 | 2 | 83 to 84 | 8.0, 8.1 to 8.5 |
| Overview, thirty busy processes | 57 of 7,071, or 8.1 | 37 | 83 to 84 | 8.2, 8.2 |
| Overview, a hand on the pointer | 29 of 7,858, or 3.7 | 4 | 92 to 93 | 6.2 to 6.4, 7.4 |
| Overview, both | 151 of 7,864, or 19 | 37 | 92 to 93 | 5.4, 7.3 to 7.8 |
| Video, at rest | 397 of 12,976, or 31 | 371 | 60 | 4.4 to 5.1, 5.8 to 8.1 |
| Video, thirty busy processes | 839 of 13,031, or 64 | 782 | 60 | 4.6 to 5.2, 5.5 to 8.0 |
| Video, a hand on the pointer | 185 of 16,428, or 11 | 90 | 75 to 76 | 2.8 to 2.9, 3.6 to 5.2 |
| Video, both | 806 of 16,329, or 49 | 407 | 75 | 3.0 to 3.4, 5.4 to 7.0 |

**Only the overview at rest without a hand is within the budget,** with 0, 1 and 3 late frames in the three runs and 1 in 2,355, or 0.4 in 1,000, in one before them. The same run under load had 47 of 2,364, or 20. Everything else is over it. The program that only flips lost 3 of 5,999 frames on the idle machine, so the panel and its driver are near half the budget by themselves.

**The videos that miss, miss in a row.** The panel shows its picture again a step before the video's next frame, refuses that one for a step, and can go on with that for seconds. It begins after a frame that was late, or while a video finds its pace. At rest 350 of the 397 are in 5 of 60 videos, all in one run, and the other two runs lost 5 and 15. So one run says little about a change. `latch::Steps` does not foresee it, and the program that only flips does it only after some rows of gaps.
What was tried on the panel, and is not in the code:

* A lead of 2.2, 3, 3.5, 4 and 5 ms. Each had such rows.
* Making up for the lag at once, which kept them going, with up to 33% late.
* Any lag, where nothing is late and the video falls to 30 or 20 frames a second.
* Making up for it one frame later, so that one frame comes 4.2 ms later than it could. It was run in turns with the code as it is, three runs of each. The rows of the table above against these:

| | Late | Refused by the panel | Frames a second | Age, ms |
| --- | --- | --- | --- | --- |
| Overview, at rest | 12 of 7,051, or 1.7 in 1,000 | 2 | 84 | 8.0, 8.1 to 8.6 |
| Overview, thirty busy processes | 43 of 7,064, or 6.1 | 24 | 84 | 8.2, 8.2 |
| Overview, a hand on the pointer | 22 of 7,799, or 2.8 | 3 | 91 to 93 | 6.3 to 6.4, 7.3 to 7.4 |
| Overview, both | 159 of 7,836, or 20 | 38 | 92 | 5.4 to 5.5, 7.5 to 7.8 |
| Video, at rest | 31 of 12,979, or 2.4 | 28 | 60 | 4.4 to 5.0, 5.5 to 6.3 |
| Video, thirty busy processes | 993 of 13,038, or 76 | 918 | 60 | 4.5 to 4.9, 7.2 to 9.4 |
| Video, a hand on the pointer | 527 of 16,462, or 32 | 381 | 75 to 76 | 3.0, 4.3 to 5.7 |
| Video, both | 630 of 16,373, or 38 | 329 | 75 to 76 | 2.7 to 3.4, 3.3 to 6.7 |

The video at rest looks cured, 31 late frames and not 397, and is not: 377 of the 397 are from one bad run of the three, and the other two lost 5 and 15, against 5, 18 and 8. With a hand the panel refused four times as many, under load more too, and the 95% of the age rose in five of those six turns, by up to 3.5 ms.

The GPU figure adds up: three buffers for each display (115 MB), wallpaper and its blurred copy (50 MB), mipmaps for
about ten large windows (80 MB), and 100 MB for the shell's surfaces.

**On a machine with two GPUs,** from the same report on the g815 (`formalwm` holds 19 MiB there at rest, and 109 after the screens had been off):

| | Budget |
| --- | --- |
| Dwerg on the discrete GPU, with one 2560x1440 screen on it | 120 MiB |
| the same, while a game is scanned out there | 60 MiB |
| Shell and portal on the discrete GPU | 0 |
| Frames of a fullscreen game that are scanned out, while nothing from the [list](#what-ends-scanout-of-a-game) is over it | all |
| Missed frames of the Intel's screen while a game fills the NVIDIA | 1 in 1,000 |
| A fullscreen game with the ordinary set of apps open: time between its frames on the screen (median, 99%, worst) | none worse than the same game alone, with no other app in the session, beyond the spread between runs |
| the same, and its delay from input to picture | none worse than under GNOME either, in the same series of runs |

The game is a real one: Cyberpunk 2077 under Proton, an X11 window, with its own benchmark (`spikes/two-gpus`), beside the stand-in `game.c`. The first row is requirement 10 of [`VISION.md`](VISION.md), and where it and the missed frames of the other screen
cannot both be kept, the game's row wins.

Three buffers of that screen are 42 MiB, the wallpaper and its blurred copy about 15, and the rest is for copies of windows.

## X11

**Smithay's `X11Wm`, in the compositor.** A client that does what Steam's notifications do decided it ([gaming-x11.md](research/gaming-x11.md)): map a small window, then move it into a corner frame by frame. A window manager in the compositor had 8 of 8 corners right to 2 px on two outputs with different scales
and never gave a toast the keyboard. xwayland-satellite had 0 of 8 and gave it to each, because it makes every window an `xdg_toplevel`, which has no place. That client is 2O's exit check.

**The price** is an X11 window manager in the process that must not fail: about 8,300 lines, in which some 190 can panic. 154 of those are a `lock().unwrap()`. **What is promised is less than "the session cannot be lost":**

* Xwayland remains a process, and its end takes the X11 windows along and nothing else.
* **A panic in the X11 module is caught where its events come in.** If it came while a lock was held, that lock is poisoned, and the next call that takes it panics as well, from wherever it is made. So nothing outside the module
  keeps a handle to an X11 window: the scene and the layout know a window by its number. At the first panic the module counts as lost, nothing in it is used any more, and Xwayland is killed. Its handles are dropped at the end of the turn. What Xwayland had sent by then still comes, and until
  its client is gone these requests are known as its own and caught in the same way. The next X11 client starts both anew.
* **A hang is not a panic.** For a new window the module asks Xwayland for its attributes and place and waits for the reply on the main thread (`xwm/mod.rs`). An Xwayland that stands still would stop the desktop. A thread of its own watches: when the main thread has been in
  the X11 module for 250 ms and Xwayland is stopped, or has had no answer for 2 s, or has waited for 5 s in all, it kills Xwayland, the wait ends with an error, and the rest is as after a panic. With 500 ms for all a loaded computer lost its X11 apps: over 630 desk tests at a load of 65 the longest wait for an Xwayland in order was 0.9 s. Dwerg's own questions wait for nothing. When Xwayland leaves one of them without an answer for 10 s it is ended too, so a paste or a typed text that waits for it has an end. Those that are left are Smithay's, while it starts and while it handles an event of Xwayland, and are work for the fork. The 5 s are for one event: calloop hands on up to 1,024 of them before the loop goes on, so a frame can wait longer than that.
* The hostile X11 client of 2O runs in CI, with a panic planted under a held lock and with Xwayland stopped by `SIGSTOP`. Every panic it finds is fixed upstream.
* **What is left:** a panic in a place outside these entrances, or memory damaged by `unsafe` code, ends the session like any other fault of the compositor.

The compositor holds the X11 display from its start and starts Xwayland on the first connection, so a day without X11 does not pay its 49 MB. Xwayland ends ten seconds after its last client, and the next one finds the same display. When it does not take a client that connects within a second and a half, it is ended and started anew.
It ends only when every connection that is left has said that it does not count (XFixes 6, the terminate mode), which the window manager's does.
**The shell and the lock have no `DISPLAY`.** Mesa's Vulkan layer for choosing a device connects to the one it finds, which would start Xwayland at the login and keep it. The shell has the name in `DWERG_X11_DISPLAY` and gives it to the apps that it launches.

**Old tray icons** (Wine, GTK 2, Qt 4) are windows that their programs dock in the owner of `_NET_SYSTEM_TRAY_S0`. That is a thread of the shell, there while Xwayland runs and the bar has a tray. It makes a StatusNotifier item of each, so the bar has one kind of icon. It marks the icon and the frame around it in `_NET_STARTUP_ID`, of which the window manager keeps a copy, with the number of the frame. The compositor shows none whose mark names a frame of the tray. So it asks Xwayland nothing about them, and one that gives no answers stops no frame. It asks X11 to end without regard to its
connection, so Xwayland still ends after its last app. A click goes to the icon as X11 events. The menu that a program of the same app opens is placed by the compositor, and a press beside it, which X11 does not see, is told to the tray, which clicks beside the menu within X11. Escape does the same, unless the menu's program has the keyboard and hears of it.
The scene, the overview and tiling still know one kind of window, since the X11 module offers its own through the
interface xdg windows use, with three things more: a place the client asked for, a layer (normal, above, over fullscreen), and what the user can do with it: find it in the lists, only use it where it is, or only see it.

**The rules hold for every X11 window, and none has a program's name in it:**

| The window says | Dwerg does |
| --- | --- |
| A place, in its hints or by a configure request, while it is not a tile, maximised or fullscreen | puts it there to the pixel, moves without animation, and answers with the real place. The title bar of a normal window stays reachable |
| Notification, tooltip, menu, DND | never the keyboard, in no list, no frame and no animation |
| Override-redirect | exactly where it is, no focus from us, in no list |
| Always above | above normal windows. Above a fullscreen one only if it cannot take the focus or is a notification |
| Skip taskbar or pager | not in the dash, Alt+Tab or the overview, and used by a click if it takes the keyboard. The user cannot minimise it, since nothing would bring it back. A dialog of a window that is in them goes with that one |
| Input off, or user time 0 | no keyboard when it opens |
| Anything | below the authentication dialog and the lock |

* **Work area and primary output.** `_NET_WORKAREA` is one rectangle for all outputs, and it is chosen so that its part on the primary output is that output's free area. The primary is the
  one in the settings and never follows the focus, because games choose their monitor by it.
* **Text by the largest scale, games at the screen's own pixels.** The two need different sizes for one screen, so X11 is told two: [below](#sizes-in-x11).
* **Global keys of old programs: none, until the user says so.** Forwarding key combinations to Xwayland would give them to every X11 program at once, while Wayland programs are granted them one by one. `apps."<id>".x11-global-keys` turns them on for one app: while it runs and no X11 window has the
  focus, combinations go to Xwayland, never plain letters, and nothing in the lock or in a password field. X11 cannot keep them from the other X11 programs, and Settings says that beside the switch. It offers the switch when an app known to use such keys runs, Discord or OBS for example.
* **A smaller display mode** a game asks for is emulated for that client, and its picture is scaled. That rests on the owner's ShojiWM commits, since the test of it gave no result.

### Sizes in X11

`Xft.dpi`, `Gdk/WindowScalingFactor` and the cursor size exist once for all screens. They follow **the largest scale among the outputs, S.** An ordinary window is drawn one to one on a screen with that scale, and shrunk by S / s on one with a smaller scale s: the right size and sharp on both.

**One size for each screen in RandR is not enough.** RandR gives every client the same answer. GTK 2 and Qt 5 keep a menu inside the size it says, and SDL and Wine, so most games, take their resolution from the same number. Beside a screen at scale 2, a maximised window on a 2560x1440 screen at scale 1 is
5120x2880 in X11. Told 2560x1440, its menus would jump to the middle of the screen. Told 5120x2880, a game draws four times the pixels. So **a screen whose scale is not S is in RandR twice:**

| | The output for windows | The output for games |
| --- | --- | --- |
| Which screens | every one | those with a scale other than S |
| Size | the screen's place on the desktop times S: 5120x2880 | the mode: 2560x1440 |
| Place | the desktop's own arrangement times S, so neighbours touch | a row of their own above the others, or below when the primary screen has none |
| Name | the connector's with `-windows`, or the connector's alone when it is the only one | the connector's |
| Holds | ordinary windows, and their menus | fullscreen windows, apps set to `"own-pixels"`, and what places itself there |

**It needs no change in Smithay.** `create_global_with_filter` shows an output to chosen clients, so Xwayland gets outputs made for it, at scale 1 and with the sizes above, and does not see the others. Its `client_scale` stays 1, since Smithay rounds the place of an X11 window to whole logical points and would lose the odd pixels.

* **Menus** are kept inside the output their point is on, which is as large as the screen in the window's own units. So they are right at all four edges, within the pixel that shrinking rounds.
* **The pointer** is at S times its place on the desktop, in one piece over all screens, so a drag and a grab go on across a border. On a smaller scale it moves in steps of S / s: at 2, a program sees every second point. In the output for games one pixel is one point.
* **A window across two screens** has one place in X11. Each screen draws its part, one to one or shrunk, and the size is the same on both.
* **Fullscreen moves a window to the output for games.** It is told that place and the size of the mode, and is back in the output for windows when it leaves. This holds for a window that covers either of the two without asking. Wine follows a fullscreen window that is moved to another monitor (`winex11.drv/window.c`).
  One that goes on drawing the larger size is shrunk into the screen: the right picture, for more pixels.
* **The primary is the output for games** when the primary screen has one, because games choose by it. A program that puts an ordinary window there, one that is in the dash and Alt+Tab, gets it at the same spot of the output for windows, and is told so.
* **What is in no list stays in X11 where it put itself:** a toast, a pet, conky. In the output for games it is drawn shrunk, and its distance to the nearest edges shrinks with it, up to two fifths of the screen. Between them the way is stretched, so nothing jumps. So a toast has the size and the corner it has on a desktop with one scale.
  A window of the same X11 connection as the fullscreen or `"own-pixels"` one there is its menu, and is drawn as that one is.
* **The work area.** `_NET_WORKAREA` starts below the bar in the primary's output, the one for games when it has one, and goes to the end of the root window, so the outputs for windows below are in it whole. If the primary reserves its lower edge too, the rectangle ends there. Qt 5 does not use it with more than one output. `_GTK_WORKAREAS_D0` has the exact list, both kinds included. A program that reads only the first may open a menu below the bar's edge, never away from its window.
* **S stays while an X11 window is open,** since most programs read it once, and is chosen anew after the last has closed. It is lowered when the root window would pass 32,767 points, the end of X11's coordinates. A display with a larger scale that comes meanwhile enlarges windows until then, and has an output for games.

**What it costs.** An ordinary window has (S / s)² times the pixels on the smaller scale. Maximised on that 1440p screen: 14.7 million in place of 3.7, 56 MiB a buffer in place of 14, for the app to draw and for us to shrink where it changed. At 1.25 beside 1 it is 1.56 times. A shrunk window is never scanned out. With equal scales nothing of this exists.
Above a ratio of 2 the shrinking takes a mean of all the points under a pixel, not of four.

**What it breaks:**

* A program that ignores `Xft.dpi` (Motif, Tk, xterm with bitmap fonts, many a game in a window) is small on every screen, as it is on one screen at S. `apps."<id>".x11-scale = "own-pixels"` puts its windows in the output for games: one to one, so right on the smaller scale.
* An app that is no game has its text S / s times too large when it is fullscreen on the smaller scale. `apps."<id>".x11-scale = "same-size"` keeps it in the output for windows then, too.
* A list of monitors in a program shows one more than there are.

GTK 2 and Qt 5 have run with it on scales 1 and 2 and on 1 and 1.25: each menu is exactly where it is on one display of the larger scale. So have a game by SDL and one under Wine. Steam has not.

### X11 games

On x86 a game is an X11 window unless told otherwise, since Valve's Proton never has Wine's Wayland driver ([gaming-x11.md](research/gaming-x11.md)). What the runs on the real screens settled:

* **Xwayland is offered the discrete GPU while an output on it is lit,** and the integrated one otherwise. All X11 windows are one Wayland client, and none can be told apart before it opens a GPU. Vulkan and D3D find the NVIDIA by themselves, OpenGL takes what Xwayland offers: on the Intel the same game needed 27 ms a picture instead of 5.
  The price is that an ordinary X11 app draws there too. With nothing on the NVIDIA's outputs a game gets it at its start, by `__NV_PRIME_RENDER_OFFLOAD`.
* **A fullscreen X11 window reaches scanout on the screen's own GPU, at the screen's own pixels.** A native game did so in the example compositor of our Smithay branch, with the NVIDIA as its main device. Under Proton the picture had the right size and was still composited, which the next two rules are for.
* **An undecorated X11 window at the corner of an output that covers it counts as fullscreen,** on either of [the two outputs of a screen](#sizes-in-x11), also when it is one row or column larger, and scanout crops it. Godot's games under Proton are 2560x1441 and never ask for the state.
* **A game with 8 bits on a desktop with 10** goes on the plane in its own format (`ALLOW_PRIMARY_PLANE_SCANOUT_ANY`).

The check is in 2O and 2R: a game under Proton is scanned out on the NVIDIA's screen at 2560x1440, beside a screen at 1.25.

## Games

The owner plays while Discord and other apps run beside the game. A window is **taken for a game** by its content type, by its app id (`steam_app_<id>`, an `.exe`, gamescope), or because the
file its process runs is Wine's own (Proton's too) or in a Steam library (`steamapps`). Of an X11 window that is the process at the other end of its connection to Xwayland. Where the file is an emulator's (FEX, box64, box86, QEMU), the program that it was told to run is looked at too. `apps."<id>".game` corrects a wrong guess either way. `WINEPREFIX`, `SteamAppId` and Steam's `reaper` as a parent say nothing: a profile
can set the first for the whole session, and a browser that a game opens inherits the others. A program from elsewhere that was added to Steam by hand needs the setting, unless it runs in Wine.

What follows from it:

* **Nothing takes the focus from it.** A window that opens meanwhile opens behind it and asks for attention. Banners are held back while it is fullscreen and focused, and counted afterwards; calls
  and critical ones come through. A click on one of those gives its app the keyboard, showing it does not.
* **Fullscreen is what fills the screen.** A window of a game that has exactly the output's size and place counts as fullscreen, whether or not it asked, since most "borderless" modes do not, and so does an X11 one that is [a row larger](#x11-games). All that is said here of fullscreen holds for it, scanout included.
* **It hears of its own output only.** A window enters the output it belongs to at rest, never one that it touches while it opens or moves by itself, and it enters a second one only where the user has put it across both. Wine took a neighbour that was touched for a moment as the screen to fill.
* **The pointer stays with it.** While a fullscreen game is in use the pointer does not leave its output, also when the game has not locked it, or a click at the edge would land on the next screen. An overlay or anything of the shell's that takes the keyboard lets it go. `apps."<id>".hold-pointer` turns it off, or on for another app.
* **It keeps what it has.** Losing the focus changes neither its size nor its fullscreen state. An overlay that comes or goes changes neither those nor its pointer lock. When a layer surface gives the
  keyboard back, the game has it in the same step.
* **It goes fullscreen on the output it asked for,** or else on the one it is on, also when its own size limits say no.
* **It does not stall when hidden.** Every hidden window gets a frame callback once a second. A game gets them at the output's rate for 30 s and then ten a second, and the barrier of `fifo-v1` on
  a hidden surface is cleared.
* **It is offered the strong GPU** through its dmabuf feedback, on a machine [with two](#two-gpus), and reaches scanout there. An X11 game gets it [through Xwayland](#x11-games).
* **It does not keep an OLED on for ever.** A fullscreen window holds off the screensaver, and so do most games by D-Bus, so a paused game would stand still all night. On a display marked as OLED a game's hold ends `power.game-idle` after the last input, 10 minutes by default. Gamepads count as input: they do not come through
  libinput, so 2K listens on their devices for that something happened, and for nothing else. A film is not a game and holds it as long as it plays.
* **What the machine has to do for it is not Dwerg's.** Dwerg changes no setting of the kernel. The largest one found, an idle governor that made games stutter, is in [`GAMES.md`](GAMES.md) for whoever sets a machine up, and `dwerg-session report` names it when it is wrong.
* The rest of the desktop takes little from it: at rest it wakes nothing, a covered shell surface is not drawn, and memory that runs out costs a frame and not the session.

## The session

GDM starts `dwerg-session`, which is **the login for as long as it lives**, and everything else is a unit of the user's systemd (`packaging/systemd`):

| Unit | What it is |
| --- | --- |
| `dwerg-session.target` | the session, bound to `graphical-session.target`, on which the user's own services and the apps hang |
| `dwerg.service` | the compositor. It is ready with the first frame that was seen, and only then the rest starts and GDM puts its login screen away. Without a display it waits for one |
| `dwerg-leader.service` | waits on a file lock that `dwerg-session` holds, so the kernel tells of the login's end also when that was killed. First to start and last to stop, and its last step cleans up |
| `dwerg-autostart.target` | the programs that start with the desktop, and `xdg-desktop-portal`, which some apps do not wait for when they ask whether to be dark. Started once the session is complete, so none of them makes the first frame late |
| `dwerg-housekeeping.service` | the cores that hidden apps run on, and the word about a disk that is almost full. At its end every app has all cores again |
| `dwerg-clean.timer` | once a day old thumbnails and what a crash left half written |

* **Any end is the end of all:** a logout (`systemctl --user stop graphical-session.target`, which ends the apps before the compositor), a compositor that dies, a login that is ended from outside. `dwerg-session` ends when everything has stopped, and GDM comes back. At a logout a unit of the user's that ignores `SIGTERM` holds that up for its own stop limit, 90 s if it names none.
* **The machine's services are followed in the shell** (`dwerg-services`, `machine`): UPower, power-profiles-daemon, NetworkManager, BlueZ and logind on the system's bus, and the radios' switches of the kernel in `/dev/rfkill`. Each is told of by its own signals and none is asked again and again, so at rest nothing wakes for them (`budgets/2F.toml`). A service that is missing is a part that the machine does not have, and its tile is not shown. A switch shows at once what it is about to be, and goes back when the service refuses. The log has the name of an error and never its text, since that can hold a network's name or a device's address.
* **The desktop's own sounds** (`chimes` in `dwerg-services` and the shell) follow `appearance.sounds` and `appearance.event-sounds`. A volume key plays `audio-volume-change` when the output level changes. The Quick Settings slider waits until the user lets go. Both stay quiet while the output is muted or an app is already audible. Notifications play the file or sound an app requests when the banner appears or is replaced. A held notification waits for its banner. A summary stays silent. The server leaves the `sound` capability unadvertised so apps that check it can keep playing their own sounds. PipeWire's `pw-play` decodes files in a separate process. The shell allows one sound at a time for up to 10 seconds and keeps file and sound names out of its log.
* **Apps without a window** (`dwerg-services`, `background`) are the Flatpaks that the portal's frontend tells of in `org.freedesktop.background.Monitor`. It asks our backend which of them have windows, and that asks the compositor, so an app is never known by what its window calls itself ([`PROTOCOL.md`](PROTOCOL.md), "Sharing the screen"). The frontend looks 5 to 15 s after a change. The button beside one calls its `quit` action. If that is unavailable, a separate Force Quit row offers `flatpak kill` for those same instances. The shell hides the row as soon as it sees a window for the app. After five seconds it is there again for one that stays: it is not killed then, since it was asked and can be writing something.
* **The question comes first,** from a key, the power button with `power.button = "ask"` or the power menu (`dialogs/end.rs` of the shell). It names the apps that asked `org.gnome.SessionManager` for a session that does not end, and for a machine that is to stop also whoever blocks `shutdown` at logind. It has GNOME's measures and its minute, after which it goes on by itself, with two differences: with an app that would lose something it waits for good, and the minute only runs while the dialog can be seen, so not behind the lock. The list is read once before the dialog opens and stays as it is, so the buttons never move under the pointer. It is read again before the session ends, and somebody who was not in it is another question, whose button takes nothing for half a second. After the yes the shell calls `end_session`, and the rest is the compositor's.
* **The environment is set before the first unit starts,** so nothing starts without `WAYLAND_DISPLAY`. For that the socket has a name of its own, `wayland-dwerg`, and not the next free one. The user's login shell runs first, as in other desktops, so what the profile sets is there too. The number of the login, its seat and its terminal go to the compositor only.
* **What is set is taken back.** `dwerg-session` writes down each variable with its value from before. At the end each gets that value again, or goes, unless somebody has changed it since. The user's systemd can go on after a logout, and GNOME would find ours otherwise. For the same reason services that the bus or a socket started in this session, which the display's name in their environment tells, are stopped with it: they start again when somebody asks. One that ran before the login and was started again in it is started once more. One that the user began stays, also with a name on the bus, if the bus cannot start it by that, and so do one that is not done yet and one that serves a single connection of a socket. The ssh agent is among those that are stopped, so **the keys that were added to it in the session are gone after it.**
* **The bus has no environment of its own** with `dbus-broker`, which starts its services through systemd. With `dbus-daemon`, services without a unit would not find the display.
* **The keyring and the ssh agent** are the ones GNOME uses, by their sockets. Chromium and Electron use the keyring only on a desktop they know, so `GNOME_DESKTOP_SESSION_ID` is set, which they and `xdg-open` look at last.
* **What the system asks goes through the shell.** The agents in `dwerg-services` (`agents/`) speak gcr's prompter, NetworkManager's
  secret agent and GTK's mount handler, and put each question to the shell as one typed request, over a channel inside of the process:
  an answer can be a password, which is on no bus but where the caller's own protocol has it. gcr's is encrypted there. The process of the
  login has both names of gcr's prompter before the shell takes them and after it ends, so the bus never starts `gcr-prompter`. That is
  why `packaging/dbus` has no file for them: it would be in the way of gcr's own. polkit's comes before any other question.
* **Networks and Bluetooth** are services without a page of their own (`dwerg-services`). `network` offers the sign-in page of a
  network once for each connection, by NetworkManager's `Connectivity`, and takes the notification back when all of the internet
  is there. `hotspot` and `network/enterprise` write NetworkManager's own profiles. Every secret is in those or with its secret
  agent, and in no file or log of Dwerg's. The list and the join are in `dwerg-setup` (`wifi`), so an installer has them without
  a session. The proxy is in `org.gnome.system.proxy`, where GTK and Chromium look for it, and the portal serves the same keys
  since the GTK one does not. `bluetooth_agent` is BlueZ's default agent, and answers before BlueZ gives up after 60 s. `obex`
  keeps obexd running for as long as there is a BlueZ, takes no file that the user was not asked about, and gives a file its name
  in Downloads when all of it is there.
* **The care of the machine** is four more of them. `updates` puts what `dwerg-store` has newer beside the firmware that fwupd has,
  and has no way of its own to install a package. Nothing of it stays in memory: `dwerg-update-check.timer` starts a program once a
  day, which looks when `updates.check` says so and tells the user once of each new version. A kernel whose modules are gone, a
  systemd that is newer than the start and firmware that waits for one are what "restart needed" means. `power_care` keeps the
  battery at `power.charge-limit`, by UPower where that has a mark and else by the kernel's file. That file and the time in
  `power.hibernate-after`, which is a file of systemd's, are root's, so `dwerg-power-helper` writes both and nothing else, through
  polkit. Hibernation is there only when logind says yes. `printers` speaks IPP with CUPS over its socket, which knows the user from
  the kernel, and goes to `cups-pk-helper` with what CUPS refuses. `default_apps` changes single lines of the user's `mimeapps.list`.

* **Hidden apps run on the efficient cores** of a processor that has two kinds (`dwerg-session housekeeping`, `apps.rs`). Which ones
  those are is the kernel's word: Intel's `cpu_atom`, else the lowest `cpu_capacity`. The compositor says over the user's bus which
  units have something in sight, hold the displays or the machine, or are a game (`idle/rest.rs`), and the shell which ones play or
  record. When nothing of an app was seen for 3 s and heard for 2 s, systemd puts its unit on the efficient cores (`AllowedCPUs`).
  With the frame that shows its first pixel it gets all of them by name and not an empty list, since the unit then keeps its cpuset
  and the way back is a single write. That is sent at once, and sent again until systemd says that it did it. A game never goes, for as long as its unit is there. Neither does an app with something in a
  terminal, since somebody waits for a build that nobody looks at, or one whose cores somebody else has chosen. Those that went are
  looked at every 10 s for a terminal, of which the kernel tells nobody, and logind is asked again then what holds the machine. A lock at logind that only delays the sleep keeps nobody:
  apps have it to hear of it. While either side or logind is not there or does not answer, nobody goes, and those that went come back. The user's systemd can only give out cores with `cpuset` delegated, for which
  `packaging/system/user-cores.conf` is, from the next start of `user@.service` on. `housekeeping.efficiency-cores` turns it off.
* **A disk that is almost full** is one with less than 5% and less than 1 GiB free, as in GNOME. It is told of once, again after
  another 1% and ten minutes, and anew after there was room. What is read only, under 1 GiB or the system's own says nothing. Emptying
  the trash asks first and names the disk and its place. It follows no link, also on the way to the trash, and goes into no other
  volume: the kernel's number of the mount that an open folder is in says which one that is. The answer counts for the trash folders
  that were there with the question, by the number of their mount that no other mount gets (Linux 6.8; before that it is not offered)
  and their own. A note of where something was goes only with that, and the user hears when something stays.
* **Cleaning** (`dwerg-session clean`) deletes thumbnails that nobody has looked at for 180 days, then the oldest until 512 MiB are
  left, and files of Dwerg's own that a crash left half written a day ago: only names as `tempfile` makes them, right in the two
  folders where Dwerg writes such files (`clean.rs`), and only while no process has them open, which a write lease of the kernel's
  says. So whoever writes one there keeps it open until it has its last name. Where the file system has no leases they stay. Without following a link, so a cache folder that is one is left alone. It is niced, and waits while the machine saves power.

* **What starts with it** is in the standard autostart folders, of which `session.autostart` is a view (`dwerg-settings`, `Startups`), so other desktops start the same programs. systemd makes a unit of each file. It knows no delay and no program that is turned off by GNOME's key, so `dwerg-session` adds both to the units for as long as the session lasts.
* **The compositor's right to `SCHED_RR`** comes from rtkit, over the system's bus, as for GNOME's. It is asked beside the start and nothing waits for it; without it the thread is an ordinary one. The file has no capability: every library that the user has the compositor load, by a variable of EGL's or GBM's, would have it too, and libxkbcommon would not find the user's own layouts.
* **The shell sees the integrated GPU's drivers only** when there are GPUs with different ones, since a program that lists them opens them all. The compositor tells them apart by the kernel's list, without opening any.
* **NVIDIA's pool of freed buffers** is off for the compositor and the shell, by a file in NVIDIA's own folder for such profiles.

`dev/vm/session` runs all of this with GDM and GNOME in turns.

**The login screen** is Dwerg's compositor, locked from the start and with nothing behind it (`dwerg --greeter`), for whoever chooses it over GDM. It has the lock's machinery: one connection that can end it, black until that draws, and another process when one dies. The end of the lock is the end of the compositor. No app can connect to it, it starts no Xwayland, and it reads no settings but those of displays, which the session before has left.
greetd has PAM and starts both sessions, by a unit and settings of ours (`packaging/system/dwerg-greeter.service`, `greetd.toml`), so another use of greetd is left alone. The greeter's user, `dwerg-greeter`, is the boundary: it has no file of anybody's and no right but greetd's socket. Only greetd's `start_session` after PAM's yes begins a session, so no end of a process lets anybody in.
**The curtain** (`dwerg-curtain`) is what outlives the change from the login screen to a session and back: a service with a user, a terminal and a socket of its own. It holds the last picture, as the file of the card, until the next one has shown a picture on each display, and changes the terminal in between. It also keeps who logged in last, whether their desktop came (the session says `Shown`), what somebody needs to use the login screen (large text, contrast, less motion), and what each session leaves of its user's look.
`dwerg-session greet` starts the compositor again when it dies. After three short lives in a row it ends, and after the third such end systemd starts GDM instead. `dev/vm/login` runs this with a real greetd, and [greeter.md](research/greeter.md) has the plan for the rest.
**Another user** comes in without a logout: `switch-user` on the shell's bus locks the session and brings a login screen beside it, by a greetd of its own (`dwerg-switch@.service`) or by GDM where that started the session. Whoever has a session open gets back to it there, and no second one is started. [greeter.md](research/greeter.md#a-second-user) has the rules.
**Users** are AccountsService's (`dwerg-setup`, `Users`), so Settings and an installer add and change them in the same way. Only a hash of a password goes to it. Users change their own through `passwd`, since PAM can write it only in a program of root's.

## When something crashes

**An app.** The shell started it as a service, and `ExecMainCode` of the unit says how its main process ended. A signal or a core dump gives one notification with "Open again", and a loop of them one and not ten. Not when the session ends, and not when the user
forced it to quit. Nothing is sent anywhere.

**The shell.** Windows, focus, input and motion do not notice. The compositor drops open popups and keeps the last picture of the panel until a
new shell commits its own. That takes work: Smithay lets go of a surface's textures when the surface is destroyed, and the panel of a
dead client is destroyed with it. So the compositor holds a reference to the last texture of each role that is always open. **The spike did not do this**:
its picture after the crash (`no-shell.png`) has windows and overview, and no panel. It is a picture test (`tests/desk/shell.rs`).

**The compositor alone starts and restarts the shell,** since only it can hand over the socket. The shell is therefore not a systemd unit of
its own, as `docs/research/session-services.md` proposed. The compositor moves it into a scope of its own and undoes the
protection from the out-of-memory killer it inherits, so that a shell that eats the memory is killed and the compositor is not.

It starts it again at once. The new shell gets the model of windows and workspaces in its first message and holds no state
that is not in settings or the compositor. One that has not bound the shell's protocol 10 s after its start is ended, which counts as a crash.
**One that hangs** is noticed when the user does something with it: a press, a key or a finger on something of the shell's, or a popup that is to open. Then it gets an `xdg_wm_base.ping`, and is ended when it has not answered after 5 s, which counts as a crash too. At rest it is never asked, so it costs no wakeup.
After three crashes in a minute it starts without plugins, and the compositor says so in a message it draws itself. In the spike the overview kept animating with the shell killed, and a new shell showed its content 0.7 s after it was
started, on a host at load 60.

**The compositor.** Every app loses its connection, and nearly all toolkits then exit. So the session ends and the login
screen returns, which is also the only state that cannot show a locked desktop. systemd does not restart it in place.
What makes that rare matters more:

* A panic while handling a client's request disconnects that client. The owner's wayland-rs fork catches it at the
  dispatch boundary; Dwerg pins it.
* The scene and the layout have no `unsafe` and no indexing by a client's numbers.
* A lost GPU context is rebuilt from shm and dmabufs the clients still hold; it is not a crash.
* Windows' places are written when they change, so session restore works after a crash too. They are in
  `~/.local/state/dwerg/session.json`, which is replaced in one step, 3 s after a change and at the logout. The next session begins
  with the whole layout of the last one and room in it for each window: workspaces, orders, shares, widths, stacking and the homes on
  monitors that are away. A window takes its old place when its app opens it, by its name in `xdg-session-management-v1`, or by its app
  and the order in which the app's windows open. After 60 s nobody is waited for, and a window that comes then is a new one, also one with a name. Apps are not
  started: that is for autostart and for the user. When systemd stops the apps before the compositor, what was there before the first of
  them closed is what is kept, if that was less than 10 s ago. A file that cannot be understood is renamed to `session.json.corrupt`.
  After the login only the thread `session` touches the file, in the order in which it is asked. The Settings app has the session
  forgotten through `dwerg-saved-session-v1`, and hears of it once neither memory nor disk has it.

**The lock.** Locked is a state of the compositor, not of a surface. The compositor starts `dwerg-shell --lock` with an
inherited socket, and only that connection can unlock, not one of an earlier lock and not logind's `Unlock` signal. If the process dies the outputs show a plain screen and it starts
again, at once and from the third time in a minute on once a second. The program is the one from when the session began: the compositor opens the file then, so an update never puts a lock beside a compositor that it does not know. Black is on the displays before the process is started. One that leaves a display that is on without a picture for 10 s, or does not answer within 5 s of a key, is ended and replaced, and each time that happens the next one has twice as long.
Nothing the user's other programs send can end the lock. They run as the same user, so they can end the compositor, and with it the session. They cannot read a password from the lock's memory: it and its PAM processes are not dumpable, which also keeps `ptrace` out.
**PAM runs outside of it:** each conversation has a process of its own, so a module that hangs or crashes never takes the lock with it, and Escape leads out of one that hangs. One that still looks at an answer has 10 s, or as long as PAM says that a wrong one has to wait (`PAM_FAIL_DELAY`), and no other try begins before. The compositor knows until when that is, so the end of the lock's process is no way around it either.
**It counts the wrong tries too,** of passwords and fingers together and over all processes of a lock, and `pam_faillock` has no part in it: it would refuse the right password for ten minutes after three wrong ones, those of `sudo` among them, and cannot always write its count for a program that runs as the user. Three are free, then the next one waits for 5 s, 10, 20, 40 and at most 60, and the prompt counts that down. Only an unlock sets it back. A try that had an answer and did not open the lock is a wrong one, also when PAM's process or the lock's ended in the middle of it. For a finger, PAM's whole conversation is one try, and one that ends with the lock's process is not counted. After a sleep the reader is asked anew, and what was wrong before it counts. Services are `dwerg` and `dwerg-fingerprint` (`packaging/pam`); without the first it is `gdm-password`, `password-auth` or `login`. An account that has expired since the login is still let in, or its work would be lost. The lock is offered no clipboard and can set none, since what is pasted at a locked
screen can be read there. Data control goes on: its programs are allowed ones, and a password manager has to clear what it copied.
What is typed within half a second of a key after a finger has opened it is thrown away, for two seconds at most, so the rest of a password is not written into an app.
**Known:** an account without a password is let in with any key where the system's own rule says so (`nullok`, which Arch Linux has), as at the login. What is written is wiped in the lock's own memory, but not the copies of single keys that GPUI makes on the way.
**When the lock is of no use,** Ctrl+Alt+F3 leads to another terminal. After a login there `pkill -f 'dwerg-shell --lock'` has the compositor start another one, and the session stays locked.
A display that has shown no picture of the lock a second after it began still has the session on it. It is switched off, and lit again a second later with a commit that sets the mode, for as long as that takes. No frame drawn before the lock is handed to the kernel after it, no commit that sets a mode has a window in it, and the machine sleeps only when every pipe that is on shows the lock ([displays.md](design/displays.md#the-lock)).
**Sleep.** logind waits for that, since the compositor holds an inhibitor of the kind `delay`. Each sleep has a number, so an answer that comes late never lets the next one begin. From logind's signal until the wake nothing unlocks, and the keyboards and mice are closed: the kernel lets go of what is held, which would look like a hand. When it takes more than 10 s they are open again, and logind is asked whether the machine is still about to sleep (`PreparingForSleep`). Nothing unlocks while it says so. Without an answer in 5 s, or without a bus, the machine counts as awake, so nobody is locked out by that. While another terminal is seen the machine sleeps at once: nothing can be drawn from here then, and the lock is the first new picture when the desktop comes back. **Known:** the kernel draws its text terminals on one GPU only. A display on another one keeps the desktop's last picture for as long as such a terminal is seen, with a sleep or without.
The compositor has the power button from logind (`handle-power-key`), so `power.button` says what it does. The button is not heard for a second after a wake, since it may be what woke the machine.
**The lid is logind's while it is alone and `power.lid` is `suspend`,** and the compositor's (`handle-lid-switch`) otherwise: beside a monitor, for `lock` and `nothing`, for 30 s when it was closed before the session began, and while it is closed for 3 s after the last monitor has gone, which may only have lost its link, or for as long as one is on its way. When the displays are off since nobody is there, it stays the compositor's for as long as the machine is plugged in, which is asked every 30 s: a monitor that sleeps can look like one that is gone. logind looks at a lid that is closed already as soon as the inhibitor goes, and then again after everything it does (`button_recheck` in `logind-button.c`). So a machine that wakes with its lid closed sleeps again, one whose sleep failed tries it again, both after 30 s (`HoldoffTimeoutSec`), in which a dock can light its monitors, and a program's `block` inhibitor does not keep it awake in a bag (`LidSwitchIgnoreInhibited`). With a clock and a repeated call of our own all of that would have to be built again, and logind would still refuse the last. The session is locked before the lid is handed over. Who sets `HandleLidSwitch` in `logind.conf` to something else gets that. A laptop in a dock without a monitor stays awake by logind's rules (`HandleLidSwitchDocked`).
**Idle.** One clock counts from the last thing a hand did. A display goes darker for the last fifth of `power.screen-off` (`power.dim`), then its pipe is off. The session is locked before that, or `lock.delay` seconds later, and the machine sleeps after `power.suspend-plugged` or `power.suspend-battery`. The lid that opens counts as a hand.

**Screensaver.** The compositor covers each display on its own saver layer above both the session and the lock.
The cover is independent of the picture. The worker shapes up to 128 characters of `power.screensaver-text` into
a mask, then samples its density into a grid of ASCII glyphs. Each ASCII activation rotates the typeface unless `power.shuffle-font` is off. The other
`power.screensaver-style` choices show local time, draw ribbons or keep the cover black. With `power.screensaver-shuffle` on, the
first display chooses among the three visible styles, excluding the previous style. Other displays join that
selection. A screensaver corner starts the cover on all displays regardless of the idle delay and uses the same
lock preference. Each display runs Omarchy's ttfx library
in a short-lived child process with centered text, a black canvas and the effect's own colors. The helper exits
after each reveal so its interned visuals are released. A worker reads at most 3,600 frames and settles on the
finished lettering even when a long effect reaches that limit. Each upload permits
one more frame. The terminal spans the display and the lettering stays centered. Each worker caches
monospace glyphs in device pixels and uploads only the bounding rectangle of occupied cells. The raster
is limited to 4096 pixels per side. After five seconds at rest, a different effect begins. Reduce Motion bypasses ttfx and repositions the static texture every 15 seconds. Waking or
powering down removes the picture, timer and animation channel. Replies belong only to the requesting cover.

`power.screensaver` sets the delay in seconds, with zero disabling it. Automatic starts at three minutes on
OLEDs and with the ordinary five-minute screen timeout. With a longer timeout it starts after five minutes on
other displays. With a shorter timeout or screen-off disabled, only OLEDs get it automatically.
`lock.on-screensaver` asks the existing session lock to take the keyboard as soon as the saver starts.
Otherwise the usual screen-off lock policy remains in effect. Waking removes the cover and leaves authentication
to the lock. The login screen never shows personal text.

**What holds that off is one list,** whichever way it was asked for: `idle-inhibit` of a surface that is seen, a window that fills the screen, `org.freedesktop.ScreenSaver` and `Inhibit` of `org.gnome.SessionManager` on the session bus, a blocking inhibitor of logind's against `idle` (`systemd-inhibit --what=idle`, this user's or root's only, since another user's would keep the session from being locked; each logind that takes the name is asked anew), and the user's own wish (`keep_awake` of the shell's protocol, which outlives the shell). A program's holds go with its connection. A program has 64 of them at most on the bus, 256 programs can, and the compositor hears of changes ten times a second at most, so none can cost the desktop anything. While the session is locked nothing holds the displays, only the machine. A name that another program has is left to it, and the log says so.

## Tests

| Layer | How | Where |
| --- | --- | --- |
| Motion, layout | Unit and property tests with a virtual clock: random interruptions never jump, random commands and layouts never lose a window, overlap no tile and make none smaller than it can be | `dwerg-anim`, `dwerg-layout` |
| Protocols | `dwerg-test`'s scripted client against the compositor in the same process; wlcs as its own job; a client that sends nonsense | `dwerg-comp/tests` |
| Real apps | GTK 3 and 4, Qt 6, Chromium, Electron, Firefox, Ghostty and a NativeDesktop app, each in a compositor of its own and without a network: opened, typed into, copied from and pasted into, a menu, the title bar, closed, and a picture of each. fcitx5 composes in GTK 3, GTK 4, Qt 6 and Firefox. `just apps`, with an image of its own, so not at each push | `tests/apps` |
| Picture | Golden images from the headless backend at fixed times, dark and light, scale 1 and 2. The container fixes llvmpipe by the image digest and a dated package snapshot. A set for x86-64 and one for aarch64, since the two need not round alike. A partial redraw equals a full one | `tests/golden/<package>` |
| Likeness to GNOME | Rectangles of the shell's elements against `docs/research/gnome/geometry.json`, which came out of a real GNOME Shell 51.2, within 1 px; the rows of `features.md` as test names; then the shots side by side for a person to judge. Pixels are not compared across the two, since the text renderers differ | `tests/gnome` |
| Colours | Every pair of text and surface at 4.5:1 in dark and light, for each scheme, over a set of difficult wallpapers: one grey, black, white, one pure red, yellow and blue, a photo of snow, one of a night, and a picture of 1x1. Then a GTK 3, a GTK 4, a Qt 6 and a NativeDesktop window open while the wallpaper changes | `dwerg-theme`, `tests/desk` |
| Games and X11 | Synthetic clients for each rule: a toast as Steam makes it, managed and override-redirect, in four corners of both outputs, stacked and sliding, also over a fullscreen game; an overlay; a game as Wine makes it; a hostile X11 client. The list is in `gaming-x11.md`, "Test plan" | `dwerg-comp/tests` |
| Buffers that are not ready | In the container, a blocker the test holds and lets go: the logic, without a device. The real `linux-drm-syncobj` protocol needs a DRM device, so it runs in the VM. A missing device is a failure there, and `just ci` prints the test as not run | `dwerg-comp/tests`, `dev/vm` |
| Whole desktop | `Desk`: compositor, real shell and clients in one container, driven by keys and finger traces. Drags as a row of pictures from one run | `tests/desk` |
| Against GNOME | Both desktops in one VM, the same scripted input; pictures, latency and memory after each milestone | `dev/lab` |
| Two GPUs | The rules and the life cycle in a VM with two virtual GPUs and a screen on each, `dev/lab/lab run two-gpus`. Its times mean nothing | `dev/lab` |
| Two GPUs, for real | `dev/lab/lab run --real` on the g815, as a test account while the owner's session is locked ([LAB.md](LAB.md)): scanout or copy, missed frames, memory, power. `spikes/two-gpus/run-as-slot.sh` after each driver update | the g815 |
| Displays that come and go | Random rows of events on a virtual clock; films of both displays from `Desk`; random changes of `vkms` connectors through configfs in the VM, which have no EDID and never disturb a staying display; a list by hand on the MacBook | `dwerg-layout`, `tests/desk`, `dev/vm`, `dev/lab` |
| Display paths | A VM with two `vkms` outputs and recorded libinput traces through `uinput`. `vkms` lists no mode above 61 Hz, so the test sets a mode of its own at 144 Hz. In the lab's VM, `dev/vm/run`, and for each merge on GitHub's runners themselves, `dev/vm/runner`: their kernel has `vkms`, and the files of the container are the root directory. That script names the few tests that only the VM can run | `dev/vm` |
| Hardware only | VRR (`vkms` has none), the overlay plane for the cursor, scanout, the colour matrix. Listed in `dwerg-session report` as seen or not seen | the owner's sessions, and `--real` on the g815 |
| Speed and memory | The budgets above, in each of the runs above | `budgets/` |

The virtual clock is the point of the headless backend: a test asks for the frame at 83 ms and gets the same one each
time, however busy the host is. Wall-clock runs exist only for the latency numbers.

## Measurements

**Command:** `spikes/foundation/run.sh`. It builds the spike in the `dwerg-dev` container and writes
`artifacts/foundation.json` and pictures to `artifacts/foundation/`. Run on 2026-12-24 from a clean unpack.

**Read them with this in mind.** The skaibox has no usable GPU, so Mesa draws in software (llvmpipe, 1920x1080, a simulated
120 Hz vblank), and other people's work kept the 16-thread host at load 58 to 65. Counts, memory and processor time of the
main threads carry over to hardware; PSS and wakeups under load partly do not, as said below. Time spent drawing does not, so "start" (when the compositor begins the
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
| Gap without a new frame when the shell blocks for 500 ms: the longest in the first 250 ms after the key, median of 5 presses | 27 ms | 194 ms, which the 250 ms window caps: the real stall is the whole 500 ms |

For the overview under the same block that figure was 31 ms, which is llvmpipe drawing 2 megapixels, not the shell.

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
| the same, in the run of 200 animations: before | 90.6 | 58.3 | 18.9 |
| the same, in the run of 200 animations: after | 116.0 | 58.3 | 36.5 |

PSS splits shared pages between the processes alive at that moment, and other parts of the run ended in between, so the
growth in "software GL" is mostly accounting: the shell's own memory did not change over the 200 animations, while its PSS went from
90.6 to 116.0 MB. That last figure is what a system monitor would show, and it is above the 100 MB this document first set as a budget.
The budget now counts anonymous memory. Each further GPUI surface adds 10 to
14 MB of it, mostly the atlas, pipelines and path textures the patches in [section B](#b-how-the-shell-draws) remove.

**The spectrum**, six bars at 30 steps a second, for each second:

| | In its own surface | Inside the panel |
| --- | --- | --- |
| Shell processor time | 36 ms | 76 ms |
| Compositor processor time | 22 ms | 38 ms |
| Damage a step | 1,056 pixels | 61,440 pixels |
| Context switches, shell, all threads | 1,001 | 1,018 |
| Context switches, compositor, all threads | 781 | 499 |

That is 33 switches a step in the shell and 27 in the compositor, not one. The count is of all threads of a process. The likely
cause was the worker threads Mesa draws with in software, and a later run that counted by thread confirms most of it: 701 of the compositor's 789 switches a second
were llvmpipe's, and 714 of the shell's 941. What is left without them is 3 a step in the compositor and 8 in the shell, 3 of those in GPUI's worker threads.

### Two outputs

`spikes/foundation/run.sh artifacts/foundation.json two_outputs`, twice on 2026-12-24, at loads 73 to 91 and 62 to 86 on 16 threads. 3024x1964 at 120 Hz and scale 2 beside 2560x1440 at 144 Hz and scale 1. Both draw on every
refresh, each with a blurred surface over moving windows, with the real shell and its spectrum. "Full" adds a client that redraws a whole
2560x1440 shm buffer for every frame. The five arrangements run for real, with Mesa doing its work on the processor and a driver that draws nothing
(`GALLIUM_NOOP=1`). On this host that says little about deadlines, so their processor times are then replayed for 5 minutes on a timeline without other load.

Missed frames in 10,000 at 120 and at 144 Hz, with 1.5 ms of GPU time a frame, first run and second run:

| | Windows | Full | Drawing starts before the vblank, windows |
| --- | --- | --- | --- |
| One thread, each output planned alone | 4, 6 and 3, 7 | 103, 35 and 18, 0 | 4.2 ms |
| **One thread, planned together** | 0, 0 and 0, 0 | 52, 24 and 0, 0 | 3.7 ms |
| **the same, large uploads on their own thread** | as above, there are none | **0, 0 and 0, 0** | as above |
| A thread per output, planned alone | 4, 6 and 6, 6 | 5, 59 and 4, 6 | 4.2 ms |
| A thread per output, planned together | 0, 0 and 0, 0 | 58, 45 and 23, 0 | 3.7 ms |

At 2.5 ms of GPU time, "full" on one thread without the upload thread misses 335 and 111 at 120 Hz, and the chosen arrangement still none. With processor times doubled as
well it misses 1.2 at most. A frame costs the thread 0.21 ms, and 1.6 ms with the full buffer's upload in it.

The table leaves out the slowest 1% of the samples, taken to be the host's: caches and cores shared with others. With them every
arrangement misses 4 to 31 in 10,000 with windows alone, without a clear order, and the chosen one up to 2 in the first run and 21 in the second under "full". A frame
that suddenly takes more than the margin is late in any arrangement. So these figures compare arrangements; they do not show that the 1 in 1,000 of
the [budget](#budgets) is met.

**What drawing in software lets this say.** Processor time of the compositor and of Mesa's front, the order of the work, and that the plan holds.
**What it does not:** the GPU times are assumed, not measured. The driver's own share is missing: building its command buffers, copying a buffer into the GPU's
layout, waiting between two contexts. The missed frames of 2A's first hardware report
are the check on both. Both outputs are on one GPU here. With one on each of two, the plan was measured on real drivers, offscreen ([gaming-x11.md](research/gaming-x11.md#one-thread-two-devices)).

**Idle.** No wakeups in 20 s in either process, before and after the 200 animations. The first runs had 2 a second for each
worker thread of the shell. The cause was `blocking` 1.7.0, whose idle threads no longer end but wake every 500 ms. The
spike pins 1.6.2. NativeDesktop's lock file has 1.7.0, so its apps are expected to do the same until it is pinned there.

**Real GPU memory**, read from running NativeDesktop apps on the owner's MacBook on 2026-12-24 through `smaps_rollup` and DRM
`fdinfo`, counting each process's own DRM client only (children inherit the shell's): Kopuz 147 MB of PSS and swap and 206 MB
of GPU memory, 35 MB of it resident; Messages 93 MB and 125 MB, 28 MB resident.

## Open questions

* **Rows of late frames in a video on the M4's panel,** which refuses them. Four ways to end them were tried and none is good enough ([Budgets](#budgets)). The 1 in 1,000 is met there only by the overview at rest without a hand. Owner: 2A.
* **The old pixels between the Intel and the NVIDIA.** Owner: 2R, before its other work. The test of a cure and the way until then are under [Two GPUs](#two-gpus).
* **A compositor on a real screen of the Intel,** a game there, and the cursor's plane on it. The screen was dark on the day of the runs. Owner: 2R.
* **Whether one thread is enough** for two displays. Owner: 2A, on the MacBook. The first run lit only the panel.
* **Whether NVIDIA puts an overlay on a plane, and an Intel `LINEAR` buffer on its primary one.** `lab run --real`, first thing in 2R.
* **What each driver does to a staying display** when another is lit, above all Apple's and NVIDIA's, and how long links take and drop. Owner: 2A, on the MacBook with its monitor. The first run lit only the panel. The waits of 1.5 and 5 s are guesses until then.
* **How a plugin that is a window manager answers.** Owner: 4A's spike, by [its list](design/tiling.md#what-the-spike-has-to-settle).
* **`X11Wm` with two outputs, and [two sizes for one screen](#sizes-in-x11),** has not run: the toasts were right on two outputs under labwc, and on one under Smithay's example compositor. 2O starts with it. Should a game not follow to its output, or a toolkit take the wrong one, the menus keep their place and the game pays in pixels.
* **A smaller mode asked for by a game** had no result in the test, and SuperTuxKart ended with `BadMatch` under `formalwm`. Owner: 2O.
* **What Discord's overlay listens to** is known from the strings in its client only, since its overlay starts after a login. The view of the game was made from those strings, and tried in the nested compositor with a scripted overlay that finds a game, opens over it and follows it to another output (`tests/desk/guests/`). The owner tries the real one in M2.
