# Private while sharing

While the screen is shared or recorded, what is nobody else's business stays out of that picture and stays on the user's screen. Password managers from the start, notifications, and any app the user chooses.
Package 3N, on top of 3B (the portal) and 3F (recording).

## In short

* **Two pictures of one screen:** the user's, with everything, and the shared one. The second is drawn only while something is shared *and* something private can be seen.
* **A private window is a plain cover of the same size** in the shared picture, with a crossed-out eye and no name. What belongs to the shell itself, a banner or the message list, is not in it at all.
* **The user sees what the others see:** the sharing indicator opens a small live picture of it, with Stop, Pause and "Show Everything".
* **It holds from the first frame.** What is private is known by the app's id and its process before its window has a picture.
* **All ways out of the compositor give the shared picture:** the portal, the capture protocols, a mirrored projector. Only the user's own screenshot has everything.
* **It is no protection against the app one shares with**, nor against X11 programs reading each other. The page [says what it cannot do](#what-it-cannot-protect), and so does the setting, in one sentence.

## What was read

| Fact | Where |
| --- | --- |
| KWin leaves a window out of a screen cast since 6.6, with its popups and dialogs, and out of screenshots since 6.7. The user sets it from the window's menu or by a rule | [6.6](https://invent.kde.org/plasma/kwin/-/merge_requests/8442), [6.7](https://invent.kde.org/plasma/kwin/-/merge_requests/9171) |
| Hyprland draws a black rectangle instead, and refuses to share such a window alone | [rules](https://github.com/hyprwm/hyprland-wiki/blob/main/content/configuring/core/rules/window-rules.md), [source](https://github.com/hyprwm/Hyprland/blob/main/src/screenshare/ScreenshareFrame.cpp) |
| niri does the same, and names two leaks: the preview of a screenshot program that shows the window again, and a rule by title that comes a frame late | [rules](https://github.com/niri-wm/niri/blob/main/docs/wiki/Configuration:-Window-Rules.md) |
| GNOME has open requests for it and nothing built | [overlays](https://gitlab.gnome.org/GNOME/mutter/-/work_items/4104), [do not disturb while sharing](https://gitlab.gnome.org/GNOME/gnome-shell/-/work_items/7360) |
| No Wayland protocol lets an app ask for it yet. Two are open, one is closed | [554](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/554), [450](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/450), [384](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/384) |
| KeePassXC and Bitwarden hide themselves on Windows and macOS only | [KeePassXC](https://github.com/keepassxreboot/keepassxc/issues/12617), [Electron](https://github.com/electron/electron/blob/main/docs/api/browser-window.md) |
| Android hides notifications and one-time codes while the screen is shared | [Android 15](https://developer.android.com/about/versions/15/behavior-changes-all) |
| A portal cast can be ended by the portal at any time. Its frames come from the compositor | [ScreenCast](https://github.com/flatpak/xdg-desktop-portal/blob/main/data/org.freedesktop.portal.ScreenCast.xml) |
| Under Xwayland the root window has no picture, and X11 clients can read each other's windows | [Xwayland](https://gitlab.freedesktop.org/xorg/xserver/-/blob/master/hw/xwayland/xwayland-screen.c), [GetImage](https://gitlab.freedesktop.org/xorg/xserver/-/blob/master/dix/dispatch.c). What follows from it is our reading and was not tried |

## What is private

| | In the shared picture | The user's switch |
| --- | --- | --- |
| Password managers, by the list below | covered | per app |
| Apps the user chose | covered | per app, also in the window's menu: "Hide While Sharing" |
| Windows by a rule | covered | `[[windows.rule]]` with `private = true` |
| An app that says so itself | covered | per app, which wins |
| Dwerg's banners, message list, calendar, clipboard history, live activities, the sharing popup itself | **not there** | one switch for all |
| Now Playing's title and cover | the place is there, empty | the same switch |
| Password dialogs of Dwerg: polkit, keyring, Wi-Fi | not there | none |
| Everything else in the bar, dash, overview, quick settings | as it is | |

**The list from the start:** 1Password (`com.onepassword.OnePassword`), KeePassXC (`org.keepassxc.KeePassXC`), Bitwarden (`com.bitwarden.desktop`), Proton Pass (`me.proton.Pass`), Secrets (`org.gnome.World.Secrets`), Passwords and Keys (`org.gnome.seahorse.Application`), KWalletManager (`org.kde.kwalletmanager`, `org.kde.kwalletmanager5`).
The ids are Flathub's. Which one each window has when it was installed otherwise was **not checked**; the first step of the package reads them off. The list is data in `dwerg-settings`, compared with the id of the window *and* of the app that its process belongs to (2F), so another `WM_CLASS` does not get past it.

**An app that says so itself:** with `X-Dwerg-Private=true` in its desktop file, for the whole app and so from its first frame. For single windows a protocol is needed. As soon as one of the open ones is merged Dwerg takes it, and tells the app the truth about whether it holds.

**With its window goes** what belongs to it: popups, menus, dialogs, tooltips, the icon under the pointer when something is dragged out of it.

### Why a cover

KWin leaves the window out, and the others see what is behind it. Then the user talks about a window that nobody else sees, and what lies behind may be stranger than a cover. Black, as in Hyprland and niri, looks like a fault. A plain surface in the window's shape, with the crossed-out eye, tells both sides what is going on, and everything else is where the user sees it.

It gives away that a window is there, how large, and when it moves. For the shell's banners even that is too much ("something just came in"), so they are missing altogether.

| Rule for the cover | |
| --- | --- |
| Colour | the neutral of the style in use, the same for all. Nothing of the window's own colours |
| Sign | the crossed-out eye, if it fits. No name, no title, no icon of the app |
| In the overview, the switcher, the dock's previews, under a drag | covered too, and its title is missing there |
| Its icon in dash, dock and switcher | as always. It says that the app is installed, not what is in it |
| Blur | nothing in the shared picture is blurred while a cover is in it: a blurred password behind the bar's glass is still one. Materials are opaque, as on power saver |
| Shadow | as the window's |
| Motion | the cover moves exactly as the window does |

## What the user sees

**Nothing changes on the user's own screen,** except:

* **An eye crossed out** in the corner of each private window, for as long as something is shared. It is in the user's picture only.
* **Banners come as always, without sound,** since the sound goes out with a call. So the rule that 3B had, no banners while sharing, is gone: they were kept away because others could see them. If the output is mirrored without a picture of its own ([below](#a-projector)), they wait as in a game.
* **The bar keeps its content.** Nothing has to be uncovered by hovering, as it was planned: the others do not see it.

**The indicator** (3B) opens a popup:

| | |
| --- | --- |
| Line for each share | the app that shares, what ("Built-in display", "Terminal"), since when |
| **What others see** | a small live picture, five times a second, only while the popup is open. The real shared picture, not a drawing of it |
| Stop | ends it |
| Pause | the others see a plain cover with "Paused". The sound of the share, if Dwerg sends it, stops too |
| Show Everything | for this share, until it ends. The next one hides again |
| "2 windows hidden" | which ones. A press on one: "Show this one in this share" |

**Before it starts,** in the portal's dialog: the list of windows has the crossed-out eye beside private ones, and with a whole screen chosen the line "2 windows will be hidden". Nothing to decide in the usual case.

**A share that was allowed for good** (a restore token) starts with the settings of now, never those of then.

### One window instead of the screen

* Only that window is in the picture, with its popups and dialogs. No banner can get in, so nothing is hidden and nothing extra is drawn.
* A dialog of *another* app over it is not in it.
* **A private window can be shared alone,** if the user picks it. The dialog says once "1Password is normally hidden. Others will see it." Refusing it, as Hyprland does, would leave no way to show it on purpose.
* Another window of the same app that is private by a rule stays out.

### Screenshots and recordings

| | Has the private things |
| --- | --- |
| The user's own screenshot (Print) | **yes.** It is the user's picture. The capture bar has "Hide Private", off, and it is on by itself while something is shared, since then the screenshot is mostly for the others |
| The user's own recording | no. "Hide Private" is on in the capture bar and can be switched off |
| Screenshot through the portal, by an app | no |
| Any program through `ext-image-copy-capture` or `wlr-screencopy` | no, whoever it is. Those that may use them at all are [few](../ARCHITECTURE.md#who-may-use-it) |
| Picking a colour | the user's picture, one pixel |
| The capture tool itself, while it is open during a share | not in the shared picture. It shows a frozen picture with everything in it, and would be niri's first leak |

### A projector

Mirroring is the oldest way of sharing, and no program asks for it. **A display that mirrors another one gets the shared picture,** from the moment it lights up, and counts as a share: the indicator is there, named after the display. `private.mirrored` turns it off, for someone whose mirror is a television at home.

A second display with a desktop of its own is no share. Dwerg cannot know who looks at it. Private windows can be kept off it with a rule.

### Remote control

A RemoteDesktop session (3B) shows the shared picture and also sends input:

* Keys and clicks from the other side do not reach a private window. Otherwise it could be typed into unseen.
* The dialog at the start has "Show Private Windows Too", off. For those who reach their own machine that way it is stored with the permission.

## X11 programs

* An X11 program that captures the whole screen gets nothing from Xwayland, so it has no password manager in its picture either, if that is a Wayland window. It has to go through the portal, and gets the shared picture.
* **An X11 program can read the windows of other X11 programs,** past the compositor. A password manager that runs under X11 is open to it. This cannot be prevented here without breaking the programs that need it. The app's page in Settings says for such an app: "Runs through X11. Other X11 apps can see it."
* `xwaylandvideobridge` and its kind take their picture from the portal, so all of this holds.

## What it cannot protect

* **What the shared window shows itself.** A password shown by the browser's own extension is part of the browser's window.
* A camera pointed at the screen, a second display somebody can see, a capture card behind the cable.
* An app that may read a thing directly: a file, the clipboard. This is about pictures.
* What a program heard: sounds that apps play themselves.
* The moment before a rule by title fits. A window that is private only by its title can be seen until it has that title. Rules by app have no such moment, and Settings makes those.
* That something is there, and how large.

## The second picture

It is the same scene, drawn once more with other content for some nodes. Not the user's picture with rectangles painted over: a window that overlaps half of a private one is right only if the whole is drawn in order.

| State of the output | What is drawn |
| --- | --- |
| Not shared | as always |
| Shared, nothing private on it | as always. The frame that is on the screen is copied, as 3B does |
| Shared, something private on it | a second pass, at the rate of the share (60 a second, unless asked), only where something changed |
| A game scanned out, something private over it (a banner) | the game's buffer is copied as before. The banner is not in it, so there is no second pass, and scanout goes on |

* **Each frame is decided as a whole, before drawing.** The set of private nodes is worked out from the same state the frame is drawn from. There is no frame in which a window is private in one and not in the other.
* **A window is never seen before it is judged.** If it is not known yet which app it belongs to, it counts as private in the shared picture. That takes a few milliseconds (2F asks the bus of systemd), and the others see it open a little later.
* **From private to not private** happens only by the user's hand, or when it was settled by 2F.
* **Damage** that comes from a private window alone is not reported to the one who captures. Otherwise it could count the letters of a password.
* **If there is no memory for the second picture,** the share gets "Paused" and not the first picture. It fails closed.
* The pointer is in the picture as the share asked. Over a cover it is the plain arrow: a text cursor would tell of a field.

## The parts

| Part | Where | Owner |
| --- | --- | --- |
| What is private: the list, rules, the app's word, the judgement | `crates/dwerg-comp/src/private` | 3N |
| The second pass: a scene sampled with replaced nodes | `crates/dwerg-scene`, `crates/dwerg-render` | asked of 1B by 3N: `Scene::sample(output, time, Audience::{User, Others})` |
| Who gets which picture | `crates/dwerg-comp/src/capture` | 3F, 3B, through one function that has no way to the user's picture except for the capture tool |
| Indicator and its popup | `crates/dwerg-shell/src/sharing` | 3N, the indicator's place 2M |
| Portal dialogs | `crates/dwerg-portal` | 3B |
| Mirrored outputs | `crates/dwerg-comp/src/output` | 2T's mirroring, with `Audience::Others` |
| Window's menu | `crates/dwerg-shell/src/window_menu` | 2C, a line |

**In the role protocol:** a flag on a surface, `private`, which the shell sets for what is its own business, and on a part, for Now Playing's title. A list of the shares, for the indicator. And a picture of the shared output for the popup, as a node the compositor draws, so its pixels never reach the shell.

### For apps made with `nd`

Built on NativeDesktop's branch `dwerg-activities`:

```rust
impl WindowOptions {
    /// Out of screen shares and recordings from the first frame, where the system can.
    pub fn private(self) -> Self;
}

/// `Hidden`: left out of every capture. `Shown`: in them, because the app wants that.
/// `Unsupported`: in them, and this system has nothing against it.
pub enum CapturePrivacy { Hidden, Shown, Unsupported }

impl App {
    pub fn set_window_private(&mut self, id: WindowId, private: bool) -> CapturePrivacy;
}
```

* `Feature::PrivateWindows` answers ahead of time: true on Windows today.
* **While a window is still opening** the answer only says what the system can do. An app asks again once it is open, before it promises anything.
* **Drawn tabs share one window of the system,** which is hidden while any of them is private. A floating window has a setting of its own.

| System | |
| --- | --- |
| Dwerg | the desktop file's line for a whole app, written by `nd package` from `[app] private = true`. A single window when a protocol is merged, `Unsupported` until then, also in an app that is private as a whole: it cannot see that |
| Windows 10 2004 on | [`SetWindowDisplayAffinity`](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity) with `WDA_EXCLUDEFROMCAPTURE`. Microsoft calls it no guarantee. Built and type-checked, **not run on Windows yet** |
| macOS | `Unsupported`. `sharingType = .none` is documented as a [value macOS no longer uses](https://developer.apple.com/documentation/appkit/nswindow/sharingtype-swift.enum/none). Only the one who captures can leave a window out |
| Android | [`FLAG_SECURE`](https://developer.android.com/security/fraud-prevention/activities), which forbids the user's own screenshots as well. **Not built:** `nd` has no Android on its main branch. Its place is ready (`OsHooks::capture_privacy`) |
| Other Linux desktops | `Unsupported`. KDE's users can set it in the window's menu |

`nd` says so in the return value, so an app does not promise what is not kept.

## Settings

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `apps."<id>".private` | `"auto"`, switch | `"auto"`: the list, and what the app says | s, on the app's page and in the window's menu | O | never |
| `[[windows.rule]]`, `private` | switch | | a | O | never |
| `private.desktop` | switch: notifications and the like stay out | true | s | O | never |
| `private.mirrored` | switch: a mirrored display gets the shared picture | true | s | O | never |
| `capture.hide-private` | switch, for recordings | true | in the capture bar | O | never |

"Never" for all: a plugin that could switch this off would be the way around it. A plugin's own surfaces are out of the shared picture if `private.desktop` is on, since a plugin may show mail or a calendar.

## Budgets and tests

In `budgets/3N.toml`:

| | Budget |
| --- | --- |
| Not sharing: passes, memory, wakeups | 0 more |
| Sharing with nothing private in sight: passes | 0 more than 3B's copy |
| With something private: passes for one shared frame | 1, only over what changed |
| Memory of the second picture | one buffer for each shared output beside the cast's own |
| Frames the user's screen misses because of it | 0 |
| Private pixels in any shared frame | **0** |

**The colour test,** `tests/desk/private.rs`. A client paints itself, its popups and its drag icon in one colour that nothing else has. A second one does so in its title, as letters of a font whose pixels have that colour. A recorder takes every frame that leaves the compositor, by the portal, both capture protocols, a mirrored output and a screenshot. **No frame may have a pixel of that colour, or one mixed from it.** Under it, on a virtual clock:

* opening, first frame included, with the answer about its app after 0, 5 and 500 ms and never,
* moving, resizing, tiling, minimising, going to another workspace, the overview and back at 20 random moments, the switcher, the dock's preview,
* behind the bar and behind a blurred sidebar,
* an X11 window with a wrong class, and one with none,
* the switch turned on during a share, and off, and on,
* the share started while the window is in the middle of a motion,
* no memory for the second picture,
* a random walk over all of these, 10,000 steps.

And the other way round: the user's picture always has the colour where the window is. The capture tool open during a share. A banner, a call, a live activity and the clipboard history during a share: in the user's frames and in none of the others. Damage reported to the recorder while somebody types into a private window: none.
A remote session clicks and types into it: nothing arrives.

**With real apps** in the container: a browser's call shares an output with KeePassXC open.

## Who builds it

3N, after 3B's cast works, with 1B's `Audience`. What is private and the test can be there before the portal is: the capture protocols of 2D are enough to record.

**For the design owner:** the cover, the sign in the corner of private windows, the popup with the small picture, the line in the portal's dialog.

## Left out

| Idea | Why not |
| --- | --- |
| Finding passwords or card numbers in the picture and covering them | it would be wrong sometimes, and people would rely on it |
| Another wallpaper, a tidied desktop, icons gone while sharing | not private, and a plugin can do it |
| Blurring instead of covering | blurred text can be read again |
| Private windows closed or minimised when sharing starts | the user needs them |
| A key that hides everything at once | Pause does it, and can be given a key |
| Hiding from one app and not from another | one more question in the dialog, for a case nobody named |

## Not proven

* The cost of the second pass on the laptop with a 4K monitor shared. The budget is a goal until 3B's cast runs.
* The ids the password managers' windows really have.
* That X11 programs see each other's pictures under our Xwayland, and only those. 2O's hostile client can test it.
