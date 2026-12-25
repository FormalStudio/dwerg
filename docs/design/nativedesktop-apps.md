# NativeDesktop apps on Dwerg

An app made with NativeDesktop should feel like a part of the desktop: the right colours in its first frame, the same buttons, springs and menus
as the shell, its settings and its files found where the user looks for them. This page says what that takes, who does it, and what the
same app does on GNOME, KDE, macOS and Windows, where none of it may be missed.

## In short

* **One file says how the desktop looks.** An app reads it once before its first window and watches it. That replaces four processes and a portal
  round trip at the start, and the change of colours after it.
* **The compositor frames the window.** The app draws a square, opaque picture without a shadow. Corners, shadow, hairline and the border to resize by
  are Dwerg's, for every window alike.
* **The app's id is its name everywhere:** window, desktop file, bus, notifications, media, settings. With it the dash icon, the dock's menu,
  progress, search and settings need no protocol of ours.
* **Existing protocols do nearly all of it.** One is ours: `dwerg_drag_items_v1`, which drag and drop has already.
* **Dwerg gives its own apps no secret advantage.** The file is documented, the bus names are the common ones, and a GTK or Qt app that uses them gets
  the same.

## Who does what

| | Compositor | Shell | NativeDesktop | Elsewhere, without Dwerg |
| --- | --- | --- | --- | --- |
| [Colours, fonts, motion](#the-look-from-one-file) | holds the old picture while they change | writes the file | reads it before the first window, watches it | the Settings portal, `gsettings`, matugen's file |
| [Window frame](#the-window-frame) | corners, shadow, hairline, resize border | | draws none, says what is opaque | draws libadwaita's frame itself, as today |
| [Blur](#blur-behind-sidebars-and-popovers) | blurs the region the app names | | names it, makes the colour above it see-through | opaque colour, unless the compositor offers the effect (KWin does) |
| [Menus and popovers](#menus-and-popovers) | | | in the window, on the next frame | the same |
| [Scrolling and gestures](#scrolling-gestures-and-springs) | scroll speed, gestures over the whole desktop | | curves inside the window, from the shell's table | the same curves; on macOS the system's |
| [Opening and closing](#opening-from-the-icon) | the motion | gives the token, and the icon's place while the dock is visible | its id on the window, the token back | that desktop's motion |
| [Dock: actions, progress, badge](#the-dock) | | shows them | says them on the bus and in the desktop file | KDE and Ubuntu's dock show them, GNOME the actions; macOS and Windows have their own calls |
| [Settings](#settings-in-one-app) | | | installs a description of its settings | its own Preferences window, which exists on Dwerg too |
| [Search](#search) | | asks and shows | answers `org.gnome.Shell.SearchProvider2` | the same in GNOME |
| [Emoji, paste, undo](#text-emoji-and-undo) | picker at the caret, commits text | draws the picker | tells the text around the caret, one undo step for a commit | its own emoji picker |
| [Media, tray, notifications](#media-tray-and-notifications) | | shows them | the common bus names | the same |
| [Crashes and updates](#crashes-and-updates) | | says that an app crashed | the report, the update | says it itself at the next start |
| [Drag and drop](drag-and-drop.md) | | | | has its own page, with the work list |

## The look, from one file

**Today** an app starts `gsettings` four times, opens its window, and asks the Settings portal on the side. What the portal says differently
arrives later, and the window changes under the user's eyes. Neither source knows a surface colour, only dark or light and an accent.

**On Dwerg** the shell writes the finished answer to `$XDG_STATE_HOME/dwerg/theme.json` (by default `~/.local/state/dwerg/theme.json`). The palettes are in it
already ([ARCHITECTURE.md, "Colours"](../ARCHITECTURE.md#colours)); this adds what else an app draws with:

```json
{
  "colors": { "dark": { "surface": "#36363a", "text": "#ffffff" }, "light": { "surface": "#fafafb", "text": "#222226" } },
  "desktop": {
    "style": "dark",
    "contrast": "normal",
    "reduced-motion": false,
    "motion-speed": 1.0,
    "font": "Adwaita Sans 11",
    "document-font": "Adwaita Sans 12",
    "monospace-font": "Adwaita Mono 11",
    "text-scale": 1.0,
    "hinting": "slight",
    "antialiasing": "greyscale",
    "window-buttons": ["close"],
    "window-buttons-side": "right"
  }
}
```

* **It is a result, not a setting.** Dwerg's `settings.toml` has layers, defaults and plugins, and an app should know none of that. Nobody edits this
  file, and every key may be missing. It is there from the session's first app on, also with GNOME's own colours. The portal is told the same values, after the file.
* **One file, because it is one moment.** Written under another name and renamed into place, it is never read half. A change to dark sets the palette,
  the style and the contrast in one step.
* **Read before the first window,** on the main thread. It is a few kilobytes. No process is started and no bus call is waited for.
* **Watched after that.** `nd-theme` watches the folder, so a file that is renamed into place, or appears later, is seen.
* **The app does not fade its colours.** The compositor keeps the old picture over all windows while they change and fades it once, so a
  second fade below it would be seen as a delay. An app has its new colours complete in one frame, on every desktop.
* **Settings an app has of its own win:** a theme picked in the app, a text size for its editor.

`XDG_CURRENT_DESKTOP` naming Dwerg is what decides that this file is read: after a change to GNOME it is still there, and old. Without the file the app gets GNOME's colours, and the
portal is asked as today. The portal still serves everybody else: GTK, Qt, Chromium and sandboxed apps, which cannot see the file.

### Token names

`nd-theme` maps Dwerg's names ([`shared/spec.md`](shared/spec.md#colour-roles)) to its own. Apps draw more than panels, so the file has names that
the shell has no use for. When a file lacks one, the app draws GNOME's value in its place, which looks right with GNOME's own
colours and wrong with any other palette: a Flexoki card on GNOME's grey window. 2P's test therefore wants every name in every palette.

| Name | For |
| --- | --- |
| `window`, `view`, `sidebar`, `window-card` | the window, a list or text in it, the column beside it, a group of rows on it |
| `danger`, `success`, `warning` | destructive buttons, wrong input, banners |
| `selection` | selected text |
| `osd`, `on-osd` | controls over a video or a picture |
| `shadow` | popovers and cards |

### On other desktops

`nd-theme` takes the first of these that has colours in it, and follows it live:

1. The file named in `ND_THEME_JSON`, on any system. Empty turns this off.
2. `~/.config/<app>/theme.json`, which the user's own matugen writes from the template in `nd-theme/templates/matugen`.
3. `$XDG_STATE_HOME/formalshell/theme.json`.

Material's names, FormalShell's and Dwerg's are told apart by their keys, and matugen's own dump (`matugen --json hex`) can be read too. With none of them the
app has GNOME's colours and the portal's accent.

## The window frame

**Today** the app draws libadwaita's corners, shadow and resize border itself, into a surface that is larger than the window. Dwerg's
[window frames](../ARCHITECTURE.md#window-frames) would leave those corners alone, and the user's radius would not reach the app.

**On Dwerg** the app keeps its header bar and drops the rest: its surface is the window, square, without a margin. That is the case the
compositor already finishes: a square corner is clipped, and a window with opaque edges whose geometry is its whole surface gets
shadow and hairline. The gains:

* One radius for all windows, changed by one setting, without a commit of any app.
* The buffers lose the margin for the shadow, on every side and in each buffer of the swapchain.
* The window under the shadow is culled by its true outline, and nothing has to blend a margin that is nearly empty.

**Said with the opaque region.** The app sets it to the whole window, and the twelve pixels need not be read. The compositor can clip from the first frame.

**A see-through sidebar is the exception.** Its corners are neither opaque nor cut, and the middle of its edge is not opaque, so 2N would take it for a window
with a shadow of its own. The rule that closes this: **a pixel in the app's blur region counts as the window's.** Nobody blurs behind
their own shadow, so a blur region that reaches the edge says that the window does. The surface must be no larger than the window, as here. It costs no protocol and is right for any
app that uses `ext-background-effect-v1`.

**Resizing.** Without a margin the app has nothing outside its window to grab. The 10 px border that Dwerg has around windows with its own title bar must therefore
be there for every window whose shadow it draws and that can be resized. Until it is, `nd` keeps its handles inside the edge.

**The standard way is on its way.** An [open merge request](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/537) adds a mode to `xdg-decoration`
in which the compositor draws "shadows, outlines, rounded corners" and no title bar, with patches for KWin and Qt. It says exactly this. When it is merged, Dwerg offers it and
`nd` asks for it. Then the app knows from the compositor, on any desktop, and the test for Dwerg's name goes. Not used: [`xdg-surface-shape`](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/449),
by which the app tells its own radius. Here it has none.

**Elsewhere:** `nd-os-linux`'s client frame, as it is. GNOME offers no frame to an app that draws its own bar.

## Blur behind sidebars and popovers

`ext-background-effect-v1` is the protocol. NativeDesktop's GPUI speaks it, and sends the regions of its scene with each commit. Dwerg offers it and
draws the effect with the blur it has for its popups: radius 30, brightness 0.6 in dark.

* **The app makes its colour see-through only while the compositor says it can blur** (the `capabilities` event). Dwerg has the capability while `appearance.blur` is above 0, and takes it back
  in power saver. The app then commits an opaque sidebar, and the blur goes with that commit. So text never lies on an unblurred window.
* **The same numbers as the shell:** 80% in dark, 86% in light, and the second text a step stronger, as in [`shared/spec.md`](shared/spec.md#material).
* **A popover inside the window** needs nothing from the compositor: GPUI blurs its own window under it.
* **One setting for shell and apps together,** `appearance.blur`. At 0 both are opaque, as in GNOME.

**Elsewhere:** KWin offers the same protocol, and it works there as is. On GNOME the sidebar is opaque.

## Menus and popovers

**In the window they open on the next frame already.** The menu is part of the app's own scene: a press, one layout, one commit. An `xdg_popup` cannot do that. It needs a
configure and a buffer first, which is one or two frames more, and a swapchain for each.

* **They stay in the window,** with `nd-adwaita`'s popover: the same surface, arrow, row height and shadow as the shell's.
* **`xdg_popup` only where the window is too small** for the menu: a combo box in a small dialog, a long menu in a narrow window. GPUI has the
  window kind (`AnchoredPopup`), and `nd` does not use it yet. A keyboard grab belongs to it.
* **One motion:** opacity and a scale from 0.96, springs `open` and `close`. A menu from a key has none.
* **Not worth it:** a kept, hidden popup surface for apps, as the shell has. It would need a private protocol and memory for each app to save one frame, for the rare
  menu that does not fit.

**Measured as:** the frame after the press shows the popover at its first step, in `nd`'s own tests with a virtual clock, and once in Dwerg's container by the frame log.

**Elsewhere:** the same.

## Scrolling, gestures and springs

Inside apps there is one source of numbers: `nd-gesture`, with the springs, the release speed, the friction and the rubber band. The shell gets it with
`nd-adwaita`. The compositor has its own in `dwerg-anim`, which depends on nothing and stays so.

* **The named springs** `quick`, `open`, `close`, `move` and `settle` of [`shared/spec.md`](shared/spec.md#motion) become constants there, as they are in `dwerg-anim`. A test in `dwerg-ui`,
  which can see both, compares the two. `nd-adwaita`'s moving selection and its icons use them too.
* **`motion-speed` and reduced motion** apply to an app's springs as to the shell's: times are divided, springs stiffened, a gesture under the finger is not touched.
* **Friction** after a flick is GTK's, in `nd` already, so a list in Trove and one in Nautilus stop at the same place.
* **Scroll speed is the compositor's.** It scales the wheel and the touchpad before the app hears of them, per app if the user wants. `nd` must not
  scale again. Two fingers laid on a list that still moves stop it, over the hold gesture of `pointer-gestures`.
* **Who has a swipe:** three and four fingers are the desktop's. Two fingers and pinches are the app's.

The selection in sidebars, view switchers and segmented controls moves to the new item, by the rule in `shared/spec.md`.

**Elsewhere:** the same curves on every Linux desktop. macOS scrolls by itself.

## Opening from the icon

The compositor does this alone, for every app, while the dock is visible. What it needs from the app is to know which icon.

1. The shell starts the app with an `XDG_ACTIVATION_TOKEN`, and the dock says where the icon of that app is.
2. The app's first window hands the token back with `xdg_activation_v1`. GPUI does. Its `app_id` is the name of its desktop file, which `nd` sets.
3. The window opens out of the icon if the dock is still visible when it comes. Otherwise with GNOME's motion: the dash and a search result are gone by then, since the overview closes at the click and a window opens after that.
4. **Closing and minimising go back to the icon,** also only while the dock is visible. A window that flies to an icon nobody sees looks lost.

A second window, opened by the app, comes out of nothing with GNOME's motion, and a dialog over its parent. No request for a source
rectangle: an app would have to say it for each window, and few would.

**What `nd` has to do:** nothing new while it runs. `nd package` has to fail when the desktop file's name and the app's id differ.

**Elsewhere:** that desktop's motion.

## The dock

| | How the app says it | The shell |
| --- | --- | --- |
| **Fixed actions** ("New window") | `Actions=` in the desktop file | in the menu of dash, dock and search |
| **Running an action** | `ActivateAction` of `org.freedesktop.Application`, with `DBusActivatable=true`; else the action's `Exec` | calls it, with an activation token |
| **Recent files** | `recently-used.xbel`, which `nd-system` writes | lists the app's last five in the menu |
| **Windows** | nothing | knows them from the compositor |
| **Badge, progress, attention** | the signal `com.canonical.Unity.LauncherEntry.Update` with `count`, `progress`, `urgent` | a badge, a bar under the icon. Taken from a process of that app only, told by the unit the shell started it in, and dropped when it leaves the bus |

* `LauncherEntry` has an old name and no home, but it is what Chromium, Electron, Firefox and Nautilus send and what KDE and Ubuntu's dock show.
  A new interface would be spoken by our apps only.
* **In NativeDesktop** this is one API, `app.dock()`, with `badge`, `progress` and `actions`. macOS has it in `NSDockTile`, and Windows in the taskbar's `ITaskbarList3` and jump lists.
* **An app that runs already gets the action or the file,** and starts no second process. `nd` has no such thing today on Linux: it has to own its id on the session bus and
  answer `Activate`, `Open` and `ActivateAction`. This comes first, since search and settings use it as well.
* **Not worth it:** a menu that an app fills while it is open. It would wait for the app at each right click.

**Elsewhere:** GNOME shows the actions, no badge and no progress. The app shows its progress in its own window in every case.

## Settings in one app

Each `nd` app describes its settings already: one struct, from which come the checks, its Preferences page and the Nix and fspec modules (`nd-settings`). Dwerg's Settings app
reads the same description and shows a page for the app, under Apps.

1. `nd package` writes the schema to `share/nd-settings/<app id>.json`: keys, titles, help, kinds, ranges, and defaults. No path: the file is always `config.toml` in the config folder under the app's id.
2. Settings lists the files, draws the page with the same form as the app, and finds each control in its search.
3. A change is written by `nd-settings` into that `config.toml`, with the user's comments and order kept. The app watches the file and follows, running or
   not. Settings starts no app.
4. A value that a layer above fixes (fspec, an administrator) is shown locked, with its source, as Dwerg's own settings are.

* **The app keeps its own Preferences,** at Ctrl+comma. It is the same form over the same file, so the two cannot differ.
* **What is not a plain setting stays in the app:** accounts, sync, a key that is recorded. The page has one row for those, "More in Trove", which calls the app's action `preferences`.
* **No passwords:** those belong in the Secret Service, never in `config.toml`, so the page has none to show.
* **Sandboxed apps** are left out at first. Their file is elsewhere, and their schema is not in a folder that Settings looks into.
* **Not worth it:** pages that an app draws inside Settings, over a protocol or as a plugin. That is code of others in the app that changes the system, to save one click.

**Elsewhere:** the Preferences window.

## Search

GNOME's `org.gnome.Shell.SearchProvider2` over D-Bus, with a file in `share/gnome-shell/search-providers`. Package 3C asks such providers in any case, for every app that has one.

* **In NativeDesktop** an app implements one trait: words in, results out, activate one. `nd package` writes the provider's file and the bus service.
* **The provider starts without a window.** No GPU, no theme, no fonts, and it exits after 10 s without a question. `nd` needs a way to start only this part, or each
  search would cost the memory of an app.
* **Which apps:** those with things of their own to find, such as notes, tasks, songs and messages. Files are found by the shell itself, and an app's name and actions come from the desktop file.
* A provider that does not answer in time is left out for that query, so a slow one delays nobody.

**Elsewhere:** works in GNOME as is. KDE's KRunner has an interface of its own, which is left out until somebody asks.

## Text, emoji and undo

Dwerg's [emoji picker](emoji-picker/spec.md) and its clipboard history open at the caret of the focused field and write into it with `text-input-v3`. For that a field has to
speak the protocol fully. What NativeDesktop's GPUI lacks today:

| Missing | Without it |
| --- | --- |
| `set_surrounding_text` with the cursor, after each change | the picker cannot take back what it wrote, and an input method cannot see the word it corrects |
| `delete_surrounding_text` | "take back" does nothing |
| `set_content_type` for passwords, numbers and mail | clipboard history opens over a password, and the on-screen keyboard shows letters for a number |
| One undo step for one commit | Ctrl+Z after an emoji of several code points leaves half of it |

* **The caret's rectangle** has to be sent with the same commit as the text, also while the field scrolls. Otherwise the picker opens a line away.
* **One picker, not two.** On Dwerg, `nd`'s own picker gives way to the shell's. The key belongs to the desktop anyway. A button in the app ("smiley" in a chat) opens it
  by the shell's actions `emoji-picker` and `clipboard-history` on the bus (`org.freedesktop.Application`), with an activation token for the press. The compositor opens it at the caret only for a token of the last press or key on the
  focused surface, so an app can only answer its user ([ARCHITECTURE.md](../ARCHITECTURE.md#asking-for-the-picker)). Nothing comes back: the text arrives as if typed. An app in a sandbox cannot reach the name and keeps its own picker.

* **Paste** keeps formats: `nd` offers and reads plain text, HTML, images and files. An entry of the history is committed as text or offered as the clipboard to the focused app alone.

**Elsewhere:** `nd`'s own picker behind the same button. The first four rows help every input method on every desktop.

## Media, tray and notifications

NativeDesktop has all three (`nd-system`). Dwerg shows them like anybody's. The work is in details that decide whether they look at home:

| | Has to be right | Then |
| --- | --- | --- |
| **MPRIS** | `DesktopEntry` is the app's id, `mpris:artUrl` a file, `Position` right after a seek, `CanSeek` true only when it is | Now Playing shows the app's icon and cover, and a click opens the window |
| **StatusNotifierItem** | a symbolic icon by name, a menu over `dbusmenu` | it takes the bar's colour. An app must not depend on it: GNOME has no tray |
| **Notifications** | `desktop-entry` hint, `replaces_id` for news on the same thing, actions, the picture as a file, `activation-token` on a click | the banner has the icon, one row per thing in the list, and its window comes to the front |

NativeDesktop apps are the first test of these bus names, as [`reuse.md`](../research/reuse.md) proposes.

**Elsewhere:** the same names.

## Crashes and updates

**A crash.** The app cannot say it, and today nobody does. The shell can, for every app: when it starts apps as transient services
(`app-dwerg-<id>@<random>.service`, as systemd's rules for desktops allow besides scopes, with `ExitType=cgroup` so that a launcher which ends does not take its app along), systemd keeps how the main process ended, and a signal or a core dump is a
crash, unless the user forced the app to quit. A scope has no exit status. One notification follows: "Trove quit unexpectedly", with **Open again**. At its next start the app offers its own report, which `nd-diag` has
written. Nothing is sent without a click. A crash loop gives one notification and not ten.

**An app that hangs** is seen by the compositor, from an unanswered `ping`. That is the window dialog of 2C and needs nothing from the app, except that `nd` keeps answering on its main thread and not on another.

**Updates.** An app from a package manager or fspec is updated there, and `nd-update` is off (a build with `ND_NO_UPDATES`). An app that updates itself says it in
its own window and shows what is new after it. No update centre in the shell, no notification for "up to date".

**Elsewhere:** the app says it at its next start.

## Windows after a login

`xdg-session-management-v1` is in the staging protocols: an app names its windows, and the compositor puts them back on their workspace and output. Package 4E restores with it, and `nd` keeps
the session's id in its state folder, next to the open documents and the scroll position, which only the app knows. Windows of apps that do not speak it are placed by app id and order.

**Elsewhere:** any compositor with the protocol. Without it `nd` restores size and documents, as now.

## Plugins

A plugin gives a tree of parts, and the shell draws it ([`plugins.md`](../research/plugins.md)). Those parts are `nd-adwaita`'s, which apps use as well.

* **One set of controls.** `button`, `toggle`, `slider`, `choice`, `entry`, `progress` and `badge` of the plugin API are each one function of `nd-adwaita`, with its variants (suggested,
  destructive, flat, checked). A control or a variant that is missing is added to the crate first, and then apps have it too.
* **No colours in the tree,** only roles, so a plugin follows the palette, high contrast and the text size without knowing.
* **Two dialects.** On the bar, in a popup and in quick settings a part has the shell's look. A plugin's settings page in Settings has an app's. The place decides, not the plugin.
* An app and a plugin are separate things. An app that wants a place in the bar has the tray, or ships a plugin beside it.

## Left out

| Idea | Why not |
| --- | --- |
| A private protocol for colours and settings | the file does it, before the first connection, and works in a script as well |
| Dwerg's settings read by apps directly | layers and defaults would have to be the same in two programs |
| Kept popups, app-drawn pages in Settings, live dock menus | see above |
| Source rectangles for menus and ordinary windows | see above. A [preview](quick-preview.md#where-it-grows-from) has one, since its icon is still there to return to |
| Global menu in the bar | GNOME has none, and the owner's apps have a header bar |
| `xdg-toplevel-icon` | an installed app has an icon by its id |
| A badge counted from unread notifications | the app knows what is unread; a count of banners is another number |
| `dwerg_caret_popup_v1`, a protocol to open the picker | an action on the bus and an activation token do it, with the same proof that the user pressed something. A sandboxed app loses the button, not the key |
| `window-radius` in the file | no app draws its corners here, and nothing else asked for it |
| `blur` in the file | the protocol's capability says it, and two sources can differ for a frame |
| A window that flies out of the dash or a search result | the overview has closed before the app's first window comes |
| Badges only from the owner of the bus name with the app's id | an app can send the signal without owning such a name, and would lose its badge. The sender's process says whose it is |
| The path of its settings file in an app's schema | a file that is installed could have Settings write anywhere |
| Rows for 2B, 2C, 2G, 2H and 3C | nothing changes there: they had these rules already, or 2P and 3H do the work |
| Live tiles or widgets of apps on the desktop | nobody asked. A plugin can do it |

## The order

What is seen most comes first, and the first three make the difference between "an app on Dwerg" and "a part of Dwerg":

1. **The look from one file.** Every start and every change of colours. NativeDesktop has the palette part; the rest is the `desktop` key.
2. **The window frame.** Every window, all the time.
3. **The app on the bus under its id.** Actions, open files in the running app, and then badge and progress, search, settings.
4. `text-input` in full, since Dwerg's picker and its clipboard history need it in our own apps first.
5. Settings, search, crash notices, session restore.

## The packages

Dwerg's part is in [`ROADMAP.md`](../ROADMAP.md), in the rows of 1D, 2D, 2F, 2I, 2N, 2P, 3G, 3H, 3K, 3L, 3N, 4A, 4C, 4E and 4F, and the reasons are in [`ARCHITECTURE.md`](../ARCHITECTURE.md#apps).

## The work list for NativeDesktop

| NativeDesktop | Change | Its check |
| --- | --- | --- |
| `nd-theme`, `nd-os-linux` | reads `desktop` from Dwerg's file before the first window; no `gsettings` and no portal for what the file has; follows it live | in a Dwerg session the first frame is the last one that changes colour, and no process is started |
| `nd-os-linux` | no client frame in a Dwerg session; opaque region over the window; blur region up to the edge; later the border mode | the surface is as large as the window |
| `nd-gesture` | the named springs; `motion-speed` | |
| `nd-gpui` | `text-input-v3`: surrounding text both ways, content type, caret with the text; the picker by the shell's action with a token; `xdg-session-management-v1`; `AnchoredPopup` for menus that do not fit | a scripted input method reads back what it wrote, and deletes it |
| `nd-ui`, `nd-system` | `app.dock()`: badge, progress, actions, on Linux, macOS and Windows; owns its id on the bus with `org.freedesktop.Application` | a second start opens the file in the first |
| `nd-system` | a `SearchProvider` trait and a start without a window; the MPRIS and notification details above | the provider's process opens no GPU device |
| `nd-settings`, `nd-cli` | `nd package` writes the schema, the provider's file, the bus service and the desktop actions, and fails when id and desktop file differ | the files of a packaged example are valid |
| `nd-adwaita` | parts that plugins need and apps do not have yet; the numbers for blurred surfaces | contrast over white and black |

**For live activities.** The types are in [activities.md](activities.md#the-call).

Done, on the branch `dwerg-activities`:

| NativeDesktop | What is there | Its check |
| --- | --- | --- |
| `nd-system` | `System::activities()` with `set`, `end`, `reach`; `SystemEvent::Activity { id, action }`; four updates a second at most; `System::fake()` records them | **ran:** the fake gets the last update of a burst of 1,000 |
| `nd-core` | `Feature::LiveActivities`, true on Linux | |
| `nd-system` on Linux | the hints where the server has `x-dwerg-live-1`; else KDE's job; else launcher progress and a notification at the end; `Off` without a bus or a notification server. Sends again when the name comes back. Signals count only from the name's owner | **ran:** each against scripted servers on a bus of its own. Not run: a real Plasma, GNOME or Dwerg |

Left, in this order. First what has no open question, then the Mac's trial, whose answers decide the rest, and last what waits for a branch:

| | NativeDesktop | Change | Its check |
| --- | --- | --- | --- |
| 1 | on Linux | the packaged example against Plasma and against 3K's shell, as soon as that has the hints | what `reach()` says is what is seen |
| 2 | Windows | `ITaskbarList3`, and a toast updated by its tag. `reach()` is `Progress` | on a Windows machine: progress, a press, the end |
| 3 | macOS before 27.3 | `NSDockTile`, and a notification at the end. `reach()` is `Progress` | the packaged example on macOS 26 |
| 4 | macOS 27.3, a trial, thrown away | an empty widget extension, built with `swiftc`, signed with a Developer ID, in a packaged example; started from the front and from an app without a Dock icon; which picture the menu bar takes with and without a notch; whether `NSSupportsLiveActivities` is needed; whether the App Intent's description can be made without Xcode's build | the answers replace "unproven" in activities.md |
| 5 | macOS 27.3, `nd-system`, a Swift leaf | request, update, end and the list of what an earlier run left, which gets its call here; calls behind a check of the version, so the app starts on older ones | the packaged example on macOS 26 and 27.3 |
| 6 | macOS 27.3, `nd-cli` | `[activities]` in `nativedesktop.toml`: `nd package mac` generates and compiles the extension from one template, writes the key into `Info.plist`, signs the extension first and with its own entitlements; `nd doctor` asks for the SDK of 27.3 only then | `codesign --verify --deep --strict`, and an activity on a Mac |
| 7 | Android | `Notification.ProgressStyle`, asked to be promoted from 16 on, the ongoing notification before | waits for `nd-os-android` on the main branch and in `nd package` |
| 8 | iOS | 5 and 6 once more, with the same template | waits for 6, and for `nd-os-ios` on the main branch |

**For private windows** ([private-sharing.md](private-sharing.md#for-apps-made-with-nd)).

Done, on the same branch: `WindowOptions::private()`, `App::set_window_private(id, bool) -> CapturePrivacy`, `Feature::PrivateWindows`; `SetWindowDisplayAffinity` on Windows; `[app] private = true` writes `X-Dwerg-Private=true` into the desktop file. **Ran:** the backend hides a window before its first draw, and a window with several tabs while one is private. The Windows part is type-checked only.

| | Left | Its check |
| --- | --- | --- |
| 1 | Windows: run what is there | a recording on Windows 10 2004 or later has no window in it, first frame included |
| 2 | Android: `FLAG_SECURE`, in `OsHooks::capture_privacy` | waits for `nd-os-android` on the main branch. A screenshot of the app is refused |
| 3 | Dwerg: a single window, when one of the open protocols is merged | the colour test of 3N |
| | macOS, iOS: nothing. macOS has no way for a window to ask. iOS was not looked into | |

**For the quick preview** ([quick-preview.md](quick-preview.md)). `nd::preview`, `nd-preview` and `nd-helper` are on its main branch since `e294754f`. In this order:

| | NativeDesktop | Change | Its check |
| --- | --- | --- | --- |
| 1 | the branch `preview` | **done:** merged | its own tests |
| 2 | `nd::preview` | `open` for a window whose parent is in another program: a `ForeignParent` (`WindowOptions::child_of` takes one already) and an activation token, where it takes only a window of the app today | a scripted caller of the viewer |
| 3 | `nd::preview` | the file can be dragged out | a drop on a scripted window |
| 4 | `nd::system` | `quick_look` on Linux through `org.dwerg.FilePreview1`; if that cannot be started, `nd::preview` in the app where it has the feature, else `false`; `quick_look_open`, `close_quick_look`; new on all systems: `on_quick_look(cx, f) -> Subscription` with `QuickLookEvent::{Moved { index }, Closed}` | a scripted viewer, and none |
| 5 | `nd-gpui` | `dwerg_open_origin_v1`: the rectangle of `PreviewItem::source`, sent with the token and again when the element moves, emptied when it is out of view | no commit while nothing moves |
| 6 | `nd-helper` | the spike for film and sound in the sandbox | an answer in quick-preview.md |

## The work list for Trove

For the [quick preview](quick-preview.md), on NativeDesktop's `nd::preview`, `nd-preview` and `nd-helper`. No reader, sandbox or view of Trove's own. Each step works on every desktop by itself.

| | Trove | Change | Its check |
| --- | --- | --- | --- |
| 1 | `src/quicklook.rs` | the window as a program, `trove --preview`: `org.dwerg.FilePreview1` around `nd::preview` with `Form::Window`; it hands over the files near the present one with `set_place`, "Open With" as an action, a folder's number and size as facts; `Event::Current` becomes `Moved`, `Event::Close` becomes `Closed`; ends after 30 s | 50 cold starts, median and worst; one hostile file |
| 2 | the same | answers `org.gnome.NautilusPreviewer2`, if started for that name | a recording of Nautilus |
| 3 | `src/tab.rs`, `src/portal.rs` | the call in tabs and in `trove --pick` passes `source`, the icon's element, and follows `Moved`. The old window in `src/quicklook.rs` goes | the selection goes along |
| 4 | `src/preview.rs` | the pane beside a folder is `nd::preview` with `Form::Pane` | the hostile file in a selected row |
| 5 | `trove-preview` | what the four steps above no longer use is deleted. Thumbnails in the list stay, and read through `nd`'s pictures. Thumbnailers of others only under `bwrap` | no decoder is linked by Trove itself |
| 6 | Packaging | the service file for `org.dwerg.FilePreview`; `nd-preview`'s optional libraries as the guide on packaging names them | |

## Sources

Read on 24 December 2026: NativeDesktop's branch `nd-adwaita` (on `land4`, `0d6a4bec`): `nd-os-linux/src/desktop.rs` and `hooks.rs`, `nd-theme`, `nd-gesture`, `nd-settings`, `nd-system`, `nd-diag`, `nd-update`, `nd-cli/src/package`, and the
Wayland client of its GPUI; the XML of `wayland-protocols` as the crate 0.32.13 has it, and the two open merge requests named above. What is said about other desktops comes from the protocols and interfaces they publish and was not run here. Of this page
are built: the palette part of the file, live activities on Linux and private windows (branch `dwerg-activities`), and the view and readers of the quick preview (on the main branch).
