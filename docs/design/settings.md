# Settings

What can be configured, where each value lives, and the one app that shows it all. Requirement 9 of [VISION.md](../VISION.md). The complaints behind
the settings are in [gnome-complaints.md](../research/gnome-complaints.md), what plugins may do with them in [plugins.md](../research/plugins.md).

## The rules

1. **A setting exists because someone asked for it.** The "from" column says who. What has no such mark stays out until somebody does.
2. **The default is GNOME's**, unless the complaints table changed it. Those are marked **new**.
3. **Three levels.** *Shown* is on its page. *Advanced* is on the same page behind one row, "Advanced". *File* is only in the file and in the search
   of Settings, which offers to open the file at the line. A setting on a level nobody finds is the same as none, so the search covers all three.
4. **One record per setting, in code** (`dwerg-settings`): key, type and range, default, level, page, label, search words, GNOME's name
   for the import, unit, when a change is seen, and what a plugin may do (`set`, `read`, `never`). The file's checks, the Settings app's controls, its search, the reference for users and the
   permission dialog are all made from that record. A setting that is missing in one of them cannot exist.
5. **No control pretends.** A setting that nothing acts on yet says so in its record (`waits`), with the package that will, and the
   reference shows it. Settings has it nowhere until it works. A test fails when the package is done and the record still waits.

## Where a value comes from

```
default in code  <  plugin  <  fspec  <  Home Manager  <  your file
```

| Layer | Where | Written by |
| --- | --- | --- |
| Default | code | |
| Plugin | `~/.local/state/dwerg/plugin-settings.toml`, one table per plugin | the shell, never by hand |
| fspec | `~/.config/dwerg/fspec.toml` | fspec |
| Home Manager | `~/.config/dwerg/home-manager.toml` | Home Manager |
| You | `~/.config/dwerg/settings.toml` | Settings or an editor |

See [declarative settings](../declarative.md) for both modules and examples.

* **Only what differs is written.** The file of someone who changed four things has four lines. Resetting a setting removes its line.
* **A plugin's values go when the plugin goes.** Turning it off drops its table, and what was below shows again. No clean-up code runs in the
  plugin, so none can be forgotten. The owner's machine shows what this prevents: three dconf values there were left or blanked by extensions
  (`docs/research/owner-setup.md`).
* **You win.** A value in your file beats a plugin's.
* **Unless you hand the setting over.** The rule above alone would break the plugins people want: anyone has set a wallpaper, so a wallpaper plugin would never
  show one. When a plugin is turned on and wants a setting you have set, the dialog lists it with your value: "Wallpaper: *Dunes.jxl*. Let Wallpaper of the Day change it?" Yes
  writes one line to your file, `plugins.may-change."org.example.wallpapers" = ["appearance.wallpaper"]`. For that key the plugin is above you until it is
  off, and your value is still there underneath. Changing the setting by hand takes it back.
* **Two plugins, one setting:** the one turned on last wins, the dialog says so when it happens, and the setting's page lets you choose.
* **A crash changes nothing.** The layer stays while a plugin restarts. After the shell has given up on it, or started without plugins, the
  shell clears the layer. If the shell itself is dead, the compositor keeps the last values, so the desktop does not rearrange itself during a restart.

**In the Settings app** a value that is not the default has a dot beside its label. Its menu says where it came from and offers the way back:

> Set by **Night Colours** (a plugin) · Default: off · *Use my own value* · *Open plugin*

**Both processes read both files**, on a worker, and swap the merged value whole. A swap costs the main thread a pointer; what follows from it (a
new bar, other gaps) is a normal animated change. Every value is checked against its record:

| In the file | What happens |
| --- | --- |
| A wrong value | Its key stays as it was, and the line is named |
| A key nobody knows, or one that a plugin may not set | It counts for nothing, and the line is named |
| Text that is no TOML | All stays as it was, and the line is named |
| More than 256 KB, or no text in UTF-8 | All stays as it was |

* **"As it was" also holds at login.** What was in effect last is kept in `~/.local/state/dwerg/last-settings.toml`, which nobody edits. A setting that opens
  something up, such as `privacy.allowed-programs`, is never taken from there: a right that the user has taken back does not return with an old file.
* A hundred mistakes are told for each file, and then how many more there are. In a plugin's layer a mistake is the plugin's.
* **What can not be read or watched is tried again**, after a quarter of a second and then at longer steps up to a minute, only while it is broken.

**Writing one key replaces one part of the file**: the value, its lines when the setting is reset, or a new line where there was none. All else stays byte for byte, with
its order, its comments and its line ends. A map or a list of tables takes one such step for each value in it that changes. The value may have been wrong before, in any
form; mistakes elsewhere stay. Not written are:

* a file that is no TOML, since what is broken could be the key;
* a key under something that is no table, such as `dock.click` under `[[dock]]`: the line in the way is named, and nothing of it is removed;
* a file that would be too large to be read;
* a file that is read-only: something else makes that one, so Settings shows its keys as locked.

**Two that write at once lose nothing.** Dwerg's own programs wait for each other. An editor does not, so the new file and the old one change places in one step, and if the old one is not
what was read it goes back and the change is made again on top of it. Two gaps are left: file systems that can not do this, where the last look is just before the
rename, and an editor that opened the file before ours took its place and writes more than ten milliseconds after.
What a crash in the middle leaves is tidied up at the next login: files of ours go, and one that another program had saved is kept beside the settings as
`settings-recovered-1.toml`, which is told.

### GTK's apps, and GNOME afterwards

GTK reads its fonts, theme, cursor and title bar buttons from GNOME's own keys in dconf. They are the user's GNOME too, so **Dwerg only borrows them, and GNOME is as it was
after every session**:

* Only what the user or a plugin has set here is written there, 20 keys at most. A default is not, so what is set in GNOME stays until it is set here as well.
* What a key had, or that it had nothing, is in `~/.local/state/dwerg/gnome-before.toml` and on the disk before anything is written into it. A shell that starts again
  finds it there and does not take Dwerg's value for the user's.
* A key goes back when its line leaves the file, and all of them at the end of the session. `dwerg-give-back` does that: the session's leader runs it when it stops, for
  whatever reason, and after a power cut an autostart entry does at the next login into any other desktop. It ends at once when nothing is borrowed or a session of Dwerg's still runs.
* A key that has neither what Dwerg wrote nor what it had before was changed by somebody else, and stays. One that still has the old value gets it once more: what a shell sent before it
  died can be on its way yet, and the service writes in the order in which it was told.
* `dconf` has five seconds. What went wrong is told, and tried once again ten seconds later. A value that `dconf` does not take stays in the ledger alone, and the others go back.
* A key that the administrator has locked is left out, and told once.
* A theme is named only when it is installed. A font's hinting and smoothing need `font-rendering = 'manual'` beside them, which goes with them and only then.
* Nothing is written outside of a session of Dwerg's, such as by a shell in a window or in a test.
* The files of Qt's apps are borrowed in the same way ([ARCHITECTURE.md](../ARCHITECTURE.md#how-it-reaches-a-running-app)), and `dwerg-give-back` gives them back as well.

`just gnome` runs the tests of this with the real `dconf`, on a bus of its own in a container.

**The import** (`dwerg-import`) reads what the user has set in GNOME and what the distribution has set in place of GNOME's defaults, prints it as a settings file, and names
what is not taken over. With `--write` it prints each key that changes and then writes only what the file says nothing of. What it writes is the user's own from then on:
a shortcut from GNOME comes before a plugin's and before that of an action nobody touched.

* **The first login does it by itself**, before the compositor starts (`dwerg-import.service`), so the first picture has the user's style. It is tried once, which
  `~/.local/state/dwerg/gnome-imported` says from then on, and never where there is a settings file. It has five seconds, and the login goes on without it when it
  fails. All keys are written in one step, so that nobody gets a half of them.
* A shortcut set in GNOME takes the place of the one here. Where GNOME has a second name for the keys that a keyboard has for it (`volume-up-static`), those stay. If one of an action's shortcuts can not be had, all of them are named and none is written.
* Shortcuts that an extension wrote are nobody's choice, as those of Tiling Assistant. One of an action that Dwerg has not is named only if it had a key.
* `switch-applications` and `switch-windows` are named and not taken over: they say what Alt+Tab goes through, which is `switcher.alt-tab`.
* Of the input sources the first four layouts are taken. Input methods are not, and are named.

## The settings

"From": **S** GNOME Settings, **T** Tweaks, **G** guides through dconf or gsettings, **X** a popular extension, **I** issue or thread, **O** the owner's setup. Level: **s** shown,
**a** advanced, **f** file. "Plugin": what a plugin may do with the right permission; empty means set and read.

### Touchpad, mouse and gestures

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `touchpad.enabled` | `"always"`, `"no-mouse"`, `"never"` | `"always"` | s | S | never |
| `touchpad.speed`, `mouse.speed` | −1 to 1 | 0 | s | S | |
| `touchpad.acceleration`, `mouse.acceleration` | `"adaptive"`, `"flat"` | `"adaptive"` | a, s | S T | |
| `touchpad.scroll-speed`, `mouse.scroll-speed` | 0.05 to 5 | 1 | s | I O | |
| `touchpad.natural-scroll`, `mouse.natural-scroll` | switch | true, false | s | S | |
| `touchpad.scroll-method` | `"two-fingers"`, `"edge"` | `"two-fingers"` | s | S | |
| `touchpad.tap-to-click` | switch | true | s | S | |
| `touchpad.tap-and-drag`, `touchpad.drag-lock` | switch | true, false | a | G | |
| `touchpad.three-finger-drag` | switch | false | a | I | |
| `touchpad.secondary-click` | `"two-fingers"`, `"corner"`, `"none"` | `"two-fingers"` | s | S T | |
| `touchpad.off-while-typing` | 0 to 5000 ms, 0 is off | 500 | s, as a switch | S | |
| `mouse.primary-button` | `"left"`, `"right"` | `"left"` | s | S | |
| `mouse.middle-click-paste` | switch | false | s | T G | |
| `mouse.double-click` | 100 to 1000 ms | 400 | a | S | |
| `pointing-stick.speed`, `pointing-stick.acceleration` | as above | 0, `"adaptive"` | s, when there is one | T | |
| `[[input.device]]` | a name, and any key above | none | s, under each device | I O | never |
| `apps."<id>".scroll-speed` | 0.05 to 5 | 1 | a | O | |
| `apps."<id>".touchpad-scroll-speed`, `apps."<id>".mouse-scroll-speed` | 0.05 to 5 | inherit the shared app factor | a | O | |

On the desktop, swipes skip empty workspaces. In the overview, a swipe can land on any preview, including the empty one at the end.
Scrolling over the workspace dots and relative keyboard shortcuts skip empty workspaces.
A minimized window still counts. Use Super with a number to visit an empty workspace, or move a window there.

The direction of the workspace you leave sets the default gestures. With vertical switching, three or four fingers
up and down switch workspaces. Sideways swipes open the overview, except that three fingers on a scrolling desktop
move the columns and stop at either end. A gesture set explicitly takes precedence on its axis.

| Key | Type | Default for horizontal switching | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `gestures.three-vertical`, `gestures.four-vertical` | action | `"overview"` | s | I | read |
| `gestures.three-horizontal` | action | `"sideways"`: the strip under the pointer on a scrolling workspace, and from its end or in another layout the workspaces | s | I | read |
| `gestures.four-horizontal` | action | `"workspaces"` | s | I | read |
| `gestures.<three or four>-<pinch or hold>` | action | `"none"` | a | I | read |
| `gestures.distance` | 0.5 to 2, a factor on a step | 1 | s | I | |
| `drag.spring-delay` | 300 to 1000 ms, or `"off"`: a rest on a folder, icon or workspace opens it | 500 | s | O | read |
| `drag.raise-delay` | 300 to 1000 ms, or `"off"`: a rest on a covered window brings it up | 500 | a | O | read |

* **Actions** are the ones of the key bindings, and `none`. Settings lists those that make sense. A plugin's action is `"plugin:<id>/<name>"`.
* Two devices of a kind differ: a scroll speed for the built-in pad should not change the one on the desk. `[[input.device]]` overrides by name.
* Each device has its own pointer speed, acceleration, scroll speed and natural scrolling switch. The pointer slider shows 0 to 100%, with 50% at libinput's default. A scroll speed of 100% leaves the distance unchanged.
* The app under the pointer can adjust that distance. For example, `[apps."helium"]` with `touchpad-scroll-speed = 0.21` compensates for Chromium's handling of finger movement and leaves the wheel alone. The applicable device factor replaces the shared app factor and multiplies the device's scroll speed. Neither changes direction.
* With `three-finger-drag` on, the three-finger gestures are off and Settings shows them so. libinput calls it a swipe all the same when the fingers
  go 5 mm in their first 80 ms: that is the app's, and nothing of the desktop's.

### Keyboard and shortcuts

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `keyboard.layouts` | list of layout and variant | the system's | s | S | read |
| `keyboard.layout-per-window` | switch | false | s | S | |
| `power.automatic-keyboard-light` | switch, where there is a light sensor | false | s | S | never |
| `keyboard.options` | list of xkb options | none | s, as a list with search | T G | never |
| `keyboard.repeat`, `.repeat-delay`, `.repeat-rate` | switch, ms, per second | true, 500, 33 | s | S | |
| `keyboard.num-lock` | `"remember"`, `"on"`, `"off"` | `"remember"` | a | G | |
| `keys.<action>` | list of shortcuts | [GNOME's](../research/gnome/windows.md#keys) | s | S G | read |
| `[[keys.command]]` | name, shortcut, command as a text, split into words like a shell does | none | s | S | never |
| `keys.super` | action for a tap of Super, or `"none"` | `"overview"` | s | G T | never |
| `keys.super-right` | the same for the right one | as `keys.super` | s | G | never |

**A command is a program and its words, and no shell reads it.** A text is split by a shell's rules for quotes, as GNOME does with its custom shortcuts, so theirs mean the same after the import: `"foot -e 'my editor'"`.
`~`, `$HOME`, `|` and `>` are plain letters. Who wants them writes `"sh -c '...'"`.

**Every binding is in `keys`**, those that GNOME keeps in four schemas and those of plugins too. An empty list removes one. Two actions on one shortcut
are shown on both rows, and the second stays unbound. An action can be for free windows or for tiles only, and two such actions may share a shortcut: Super+Left puts a free window at the left and moves the focus among tiles. A plugin's default shortcut has to hold Super, or Ctrl and Alt, else it stays unbound.

### Bar

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `bar.left`, `bar.center`, `bar.right` | lists of items | `["workspaces", "live"]`, `["clock"]`, `["now-playing", "plugins", "tray", "indicators", "input", "status"]` | s, by dragging | X I | read |
| `bar.displays` | `"primary"`, `"all"` | `"primary"` | s | I | |
| `bar.hide` | `"never"`, `"windows"`, `"always"` | `"never"` | s | X | |
| `bar.edge` | `"top"`, `"bottom"` | `"top"` | s | X | |
| `bar.height` | 24 to 48 px, or `"notch"` | GNOME's, `"notch"` where there is one | a | X O | |
| `bar.tray` | `"shown"`, `"menu"`, `"off"` | `"shown"` **new** | s | X I | |
| `bar.tray-max` | 0 to 20 before the menu | 5 | a | O | |
| `bar.battery-percentage` | switch | false | s | S | |
| `bar.lock-keys` | `"caps-lock"`, `"both"`, `"off"` | `"caps-lock"` **new** | s | X I | |
| `now-playing.show-title` | switch: the song's title beside its cover | true | s | X | |
| `now-playing.wrap-notch` | switch: the song lies around the notch. Off, it looks the same on every display | true | s | X | |
| `now-playing.moving-covers` | switch: the cover moves, for an album that has such a cover. Looks up the artist and the album of what plays at Apple Music. Off, nothing is asked there. It holds still on battery with the power saver on | true | s | X | |
| `quick-settings.tiles` | ordered list of tiles; what is not in it is hidden | GNOME's | s, with an edit button in the popup | I | read |
| `clock.format` | `"24h"`, `"12h"` | the region's | s | S | |
| `clock.date`, `clock.weekday`, `clock.seconds` | switch | true, false, false | s | S | |
| `clock.week-numbers` | switch | false | s | S | |
| `clock.automatic-zone` | switch | false | s | S | never |
| `clock.first-day` | a day, or `"region"` | `"region"` | s | S | |

A tile is a name: `wired`, `wi-fi`, `vpn`, `bluetooth`, `power-mode`, `night-light`, `dark-style`, `do-not-disturb`, `keep-awake`,
`keyboard-light`, `airplane-mode`, `window-layout`, and with 3S `nearby` ([nearby-sharing.md](nearby-sharing.md)). That is the order without the setting. One for something that the machine lacks is not
shown, so the same list fits a laptop and a desk. The sliders and the row above them are no tiles and stay where they are.

The tiles can be arranged because GNOME's own designers
[plan the same](https://discourse.gnome.org/t/gnome-shell-and-mutter-development-gnome-shell-design-dreams/37690) for the reason people give: not everyone needs the same ones.

An item is a name: `workspaces`, `live`, `clock`, `now-playing`, `tray`, `indicators`, `input`, `status`, `drives`, or `"plugin:<id>/<panel>"`. `plugins` stands for all of a plugin's items
that are not named elsewhere, so a new plugin appears without a change here. An item in no list is hidden, with one exception: camera, microphone and
screen sharing are shown while they are in use, whatever the lists say. Around a notch, `center` is divided over its two sides.

With `bar.edge = "bottom"` what hangs from the bar opens upward, the dash is above it, and the bar is one piece on a display with a notch as well: the strip beside the
notch stays free. A bar that hides takes no room from the windows and comes over them. With `"windows"` it is there until a window is where it would be, and with `"always"` only
when it is called: by a pointer pushed against its edge, which a game in fullscreen does not hear of, and by the overview. It stays while the pointer is on it, while something hangs
from it and while it has the keyboard. The signs of the camera and the microphone go with it.

`tray` has the icons of apps in the order of their names, so that each login has them in the same places. Those over `bar.tray-max`, and those that would have no room beside the
notch or the clock, are behind an arrow. An icon in one shade of grey takes the colour of the bar, and any other keeps its own. A click does what the app says, or opens its
menu when the app knows no click; the right button and the menu key always open the menu. With `"off"`, or with `tray` in no list, apps are told that there is no place for icons,
so that none hides its last window behind one.

`input` has an A before it while Caps Lock is on, and with `bar.lock-keys = "both"` a 1 while Num Lock is. That is on all day on most keyboards with a number pad, so it is not
the default. They are no button.

`drives` has the USB sticks, memory cards and discs that are mounted, and is seen only while there is one. Its menu opens the folder of each and
ejects a drive once everything is written. The icon goes when it is safe to take it out, and the menu says so when an app still uses it. Only
what is mounted below `/run/media`, `/media`, `/mnt` or the user's home is in the menu, and a drive of which anything else is mounted can not be ejected: the system may have been
started from it.

### Dock and dash

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `dock.show` | `"overview"`, `"windows"` (hides from them), `"always"` | `"overview"` | s | X I O | |
| `dock.edge` | `"bottom"`, `"left"`, `"right"` | `"bottom"` | s | X O | |
| `dock.icon-size` | 24 to 96 px | GNOME's | s | X O | |
| `dock.displays` | `"primary"`, `"all"` | `"primary"` | s | X | |
| `dock.click` | `"focus"`, `"focus-or-minimise"`, `"new-window"`, `"previews"` | `"focus"` | s | X | |
| `dock.running` | switch: running apps that are not pinned | true | a | X | |
| `dock.trash`, `dock.drives` | switch | false, false | s | X O | |
| `dock.pressure`, `dock.show-time`, `dock.hide-time` | px, ms, ms | 150, 200, 160 | f | O | |
| `dock.pinned` | list of app ids | GNOME's | s, by dragging | S | read |

`"overview"` means the dash, exactly as GNOME has it. The dash and the dock are one part with one list and one look.

### Workspaces and overview

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `workspaces.count` | `"dynamic"`, or 1 to 36 | `"dynamic"` | s | S O | |
| `workspaces.names` | list | none | s | O | |
| `workspaces.displays` | `"primary"`, `"together"`, `"separate"` | `"primary"` | s | S I O | |
| `workspaces.free-direction` | `"horizontal"`, `"vertical"` | `"horizontal"` | s | O | |
| `workspaces.dwindle-direction` | `"horizontal"`, `"vertical"` | `"horizontal"` | s | O | |
| `workspaces.scrolling-direction` | `"horizontal"`, `"vertical"` | `"vertical"` | s | O | |
| `[[workspaces.pin]]` | workspace number, display by its connector or by maker and model. It counts with `"separate"` and a fixed count, and of several for one number the first whose display is there | none | s, under each display | O | |
| `overview.at-login` | switch | false **new** | s | I X | |
| `overview.hot-corner` | `"off"`, or a corner | `"top-left"` | a | S | |
| `overview.top-left`, `overview.top-right`, `overview.bottom-left`, `overview.bottom-right` | `"off"`, `"overview"`, `"apps"`, `"calendar"`, `"quick-settings"`, `"screenshot"`, `"screensaver"`, `"lock"` | overview at the default corner, off elsewhere | s | O | never |
| `overview.middle-click-closes` | switch | false | a | I | |
| `overview.grid-order` | `"manual"`, `"alphabetical"` | `"manual"` | s, with a reset button | X I | |
| `overview.providers` | ordered list of the ids of apps that find something, and `files` for the user's files. One with a `-` in front is not asked, and those that are not in it come after the others | all | s | S | read |

Right-click the workspace dots in the bar to open **Settings > Workspaces > Names**. The active name appears beside
the dots. Names follow workspace numbers across displays. For example, `workspaces.names = ["Web", "", "Code"]`
leaves the second workspace with dots alone.

### Windows

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `windows.buttons` | `"close"`, `"minimise-close"`, `"all"`, or a list | `"close"` | s | T G I | |
| `windows.buttons-side` | `"left"`, `"right"` | `"right"` | s | T G | |
| `windows.double-click`, `.middle-click`, `.right-click` | action on a title bar | `"maximise"`, `"none"`, `"menu"` | a | T | |
| `windows.focus` | `"click"`, `"sloppy"`, `"mouse"` | `"click"` | s | S T | |
| `windows.raise` | `"click"`, `"never"`, or ms after focus | `"click"` | a | T | |
| `windows.focus-new` | `"asked"`, `"always"`, `"never"` | `"asked"` **new** | a | I | |
| `windows.centre-new` | switch | true | a | T | |
| `windows.attach-dialogs` | switch | true | a | T | |
| `windows.modifier` | `"super"`, `"alt"`, `"none"` | `"super"` | s | T G | |
| `windows.modifier-resizes` | switch: right button resizes | false | s | T G | |
| `windows.round-corners` | switch | true **new** | s | O X | |
| `windows.corner-radius` | `"gnome"`, or 0 to 24 px | `"gnome"` | a | X | |
| `apps."<id>".round-corners` | switch | as `windows.round-corners` | a, also in the window menu | O | |
| `tiling.edges` | `"halves"`, `"quarters"`, `"off"` | `"quarters"` **new** | s | S X I | |
| `tiling.together` | switch: neighbours resize together | true **new** | s | X | |
| `tiling.offer` | switch: other windows for the space beside a tiled one | true **new** | s | X | |
| `tiling.gap`, `tiling.outer-gap` | 0 to 64 px, in every layout | 0, 0 | s | X | |
| `tiling.layout` | `"free"`, `"dwindle"`, `"scrolling"`, or the name of a plugin's | `"free"` **new** | s, first on the page, as pictures | X I O | read |
| `[[workspaces.layout]]` | workspace number, layout | none: `layout` of the display, else `tiling.layout` | s, on the desktop's menu, Super+T, quick settings | O | read |
| `tiling.widths` | list of shares from 0.1 to 1, for the next size | 1/3, 1/2, 2/3, 1 | a | O | |
| `tiling.column-width` | 0.1 to 1, for a new column | 1/2 | s, with scrolling | O | |
| `tiling.follow` | `"least"`, `"centre"`: where a strip shows the focused column | `"least"` | a | O | |
| `tiling.zones` | list of named rectangles | none | s, drawn | X | |
| `switcher.alt-tab`, `switcher.super-tab` | `"apps"`, `"windows"` | `"apps"` | s | G X | |
| `switcher.workspace` | `"all"`, `"current"` | `"all"` for apps, `"current"` for windows | s | S G | |
| `switcher.display` | `"primary"`, `"pointer"` | `"primary"` | a | I | |
| `apps."<id>".game` | `"auto"`, switch | `"auto"` | a | O | |
| `apps."<id>".own-title-bar` | switch | follow the Wayland app’s request | s | | Force client decorations for an app that shows two title bars. |
| `apps."<id>".match-title-bar` | switch | false | s | | Match Dwerg's title bar to the top of the window. Apps that draw their own bars keep control of them. |
| `apps."<id>".tearing` | `"asked"`, `"always"`, `"never"`; only while the app is scanned out | `"asked"` | a | O | |
| `apps."<id>".hold-pointer` | switch: the pointer stays on the screen of the fullscreen app in use | true for a game, else false | a | O | |
| `apps."<id>".all-keys` | switch: gets all keys, the desktop's too, when it asks for them | none: the user is asked, and the answer is written here | a | O | never |
| `apps."<id>".overlays` | switch: a sandboxed app may draw over others and see which game runs | none: the user is asked at its first hotkey, and the answer is written here | a | O | never |
| `apps."<id>".vrr` | `"display"`: as the display's `vrr`, `"on"`, `"off"` | `"display"` | a, and in the game panel | O | never |
| `apps."<id>".power-profile` | `"unchanged"`, `"performance"`, `"power-saver"`, while the app is in front | `"unchanged"` | a, and in the game panel | O | never |
| `apps."<id>".overlay-plane` | `"auto"`, `"off"` | `"auto"` | a, and in the game panel | O | never |
| `apps."<id>".x11-scale` | `"auto"`: the same size on every screen, and one to one when fullscreen, `"same-size"`: also when fullscreen, `"own-pixels"`: always one to one, for an app that does not follow the size of text | `"auto"` | a, for X11 apps | O | |
| `apps."<id>".x11-global-keys` | switch: hears key combinations while another app has the focus | false | s, for X11 apps, and offered once when an app known to use them runs | O | never |
| `[[windows.rule]]` | app and title, with `*` for any text; workspace, output, width, height, state, floating or a tile, on top, on every workspace; private (3N) | none | s, "always open here" in the window menu | X O | |

* `windows.buttons` applies to title bars Dwerg draws and, through the settings portal and XSETTINGS, to GTK's. An app that draws its own bar and asks nobody keeps its
  buttons; Settings says so once.
* `windows.focus-new = "asked"`: a window that opens because of a click or a key gets the focus, proven by its activation token. Any other marks its icon.
* Every `[[windows.rule]]` that fits counts, a later one over an earlier one. Of workspace and output the last rule that names one of them decides both, and one that names both means that
  workspace of that display. Where each number is there once, with `"separate"` and a fixed count, the number decides. Workspace and output rules apply again when an app
  hides a window and shows it again, including from the tray. Other rules count once for each window, at its first picture. A dialog takes no size and no place from them. It is with its window.
* An app chooses its own id and title, so any app can be the one a rule is for. The most it gains is what the rule gives: a place on top or on every workspace, and no permission.
* A window with the title that Firefox or Chromium give a video in a window of its own, in any language, is on top and on every workspace without a rule. Any app can say that title, so it is
  a window like the others while it covers more than half of a display or has a dialog. The window menu and a rule decide over it. `dev/video-titles.py` collects the titles.
* `windows.focus = "sloppy"` and `"mouse"` go by the pointer's way to another window. A window that opens or moves under a pointer that lies still takes the focus from nobody.
* A layout is chosen for a display with `layout` in its [`[[display]]`](#displays), and for a workspace over that. A choice made on a workspace without a fixed number lives as long as the workspace. [tiling.md](tiling.md) has the rest.
* The corners are for windows that drew square ones. What an app has rounded itself stays, so a radius of another size does not change GTK's windows.

### Appearance and motion

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `appearance.style` | `"light"`, `"dark"`, `"sun"`, or two times | `"light"`: GNOME's dark shell and light apps | s | S X I | |
| `appearance.theme` | `"gnome"`, `"wallpaper"`, or the name of a fixed theme such as `"flexoki"` | `"gnome"` | s | T X O | |
| `appearance.accent` | one of GNOME's nine, a colour, `"wallpaper"`, `"theme"` | `"blue"`; `"theme"` when the theme is not GNOME's | s | S X | |
| `appearance.matugen-style` | `"off"`, `"tonal-spot"`, `"content"`, `"vibrant"`, `"expressive"`, `"neutral"`, `"monochrome"`, `"fidelity"`, `"rainbow"`, `"fruit-salad"` | `"off"` | s, generates the shell, NativeDesktop and GTK 3 palettes from the accent, including `"wallpaper"` | O | |
| `appearance.wallpaper-colour` | 1 to 4, the picture's strongest colours in order, or a colour | 1 | s, as swatches | O | |
| `appearance.recolour` | list of `"gtk"`, `"qt"`, `"terminals"`, `"matugen"` | all | s | O | never |
| `appearance.colours.<token>` | colour | the theme's | f | X O | |
| `appearance.radius` | 0 to 2, a factor | 1 | a | X | |
| `appearance.blur` | 0 to 1 | 1 **new** | s | X I | |
| `appearance.wallpaper`, `.wallpaper-dark` | file (JPEG, PNG, WebP, JPEG XL) or a colour | ours | s | S | |
| `appearance.wallpaper-folder` | folder | none | s, pictures here and one folder below appear alongside Dwerg’s collection | O | |
| `appearance.wallpaper-fit` | `"fill"`, `"fit"`, `"centre"`, `"tile"`, `"span"` | `"fill"` | s | T | |
| `appearance.background-colour` | colour | `"#242429"` | a | T | |
| `appearance.icons`, `.cursor`, `.cursor-size` | name, name, px | ours, ours, 24 | s | T G O | |
| `appearance.sounds`, `.event-sounds` | name, switch | freedesktop, true | s | T S | |
| `appearance.gtk3-theme` | name; `"Adwaita"` is dark only with `gnome-themes-extra`, as in GNOME | `"adw-gtk3"`, if installed | s, installed themes under Appearance | T | |
| `fonts.interface`, `.document`, `.monospace` | font and size | GNOME's | s | T O | |
| `fonts.scale` | 0.5 to 3 | 1 | s | S T | |
| `fonts.hinting`, `.antialiasing` | as in Tweaks | `"slight"`, `"greyscale"` | a | T | |
| `motion.speed` | 0.25 to 4, or `"off"` | 1 | s | X I | |
| `motion.reduced` | switch | false | s | S | read |
| `motion.curves` | a set of curves by name | `"gnome"` | a | X | |

* **Three kinds of colours.** `"gnome"` is GNOME's greys with the accent. `"wallpaper"` makes all colours from the picture, for dark and light. A fixed theme
  brings its own. `appearance.accent = "wallpaper"` with GNOME's theme takes only the accent from the picture.
* **`appearance.recolour`** says which apps get the palette besides the shell and NativeDesktop's apps. What is taken off the list has its files and its import line
  removed at once. `"matugen"` runs the user's own templates, if there are any. How each gets it, and which apps have to be started
  again, is in [ARCHITECTURE.md](../ARCHITECTURE.md#colours); the page shows that list too.
* **Contrast has no key.** Text is 4.5:1 in every palette, and high contrast in Accessibility raises it for all three kinds.

* **`appearance.wallpaper-fit`** places a picture as GNOME does, to the pixel. `"fill"`, `"fit"` and `"centre"` go by the display's own pixels, so a
  centred picture is half as large on a display at 2x. `"tile"` and `"span"` go by the whole desktop in logical pixels: tiles start from its middle, and `"span"`
  stretches the picture over all displays without keeping its shape. GNOME 51.2 makes each tile as large as the display. That is a fault, and tiles here have the
  picture's own size.
* **`appearance.background-colour`** is what is seen around a picture that does not cover the display, through a see-through one, and where there is no picture.
  Its default is the dark grey that Dwerg has always drawn there, in both styles. GNOME calls it `primary-color`. The import takes that over when GNOME shows
  some of it: with `none`, `centered` or `scaled`, or without a picture. A gradient to `secondary-color` has no equal here, so the import lists it as left behind.

`motion.speed` divides times and stiffens springs alike. It does not touch a gesture under the finger. Reduced motion wins over both.

### Notifications, OSD, capture and clipboard

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `notifications.position` | six places at the top and bottom | `"top"` | s | X I | |
| `notifications.time` | 1 to 60 s, or `"until-closed"` | 4 | s | X I | |
| `notifications.do-not-disturb` | switch | false | s | S | |
| `notifications.lock-screen` | `"all"`, `"names"`, `"none"` | `"names"` | s | S | never |
| `notifications.wake-screen` | switch | true | s | I | never |
| `apps."<id>".notifications` | `"always"`, `"banner"`, `"list"`, `"off"` | `"banner"` | s | S | read |
| `live.lock-screen` | `"all"`, `"names"`, `"none"`: what is under way, on the lock | `"names"` | s | O | never |
| `apps."<id>".live` | switch: [live activities](activities.md) of this app | true | s, also in the activity's menu | O | read |
| `sound.volume-step`, `sound.maximum` | 1 to 20%, 100 or 150% | 6, 100 | a, s | G S | |
| `headphones.auto-connect` | switch for [trusted earbuds](earbuds/spec.md) | true | s, on Headphones | S | |
| `capture.save` | `"both"`, `"clipboard"`, `"file"` | `"both"` | s, also in the capture bar | I | |
| `capture.folder` | folder | Pictures/Screenshots | s | I | never |
| `capture.audio` | `"none"`, `"system"`, `"microphone"`, `"both"` | `"none"` | in the capture bar | I | never |
| `capture.hide-private` | switch: a recording leaves out what is private | true | in the capture bar | O | never |
| `private.desktop` | switch: notifications and the like stay out of [a shared picture](private-sharing.md) | true | s, on Privacy | O | never |
| `private.mirrored` | switch: a mirrored display gets the shared picture | true | s, on Privacy and Displays | O | never |
| `apps."<id>".private` | `"auto"`: password managers and apps that say so, switch | `"auto"` | s, also in the window menu | O | never |
| `clipboard.history` | 0 to 500 entries | 50 **new** | s | X I O | never |

Press Print or Super+Ctrl+4 to freeze the screen. Choose **Annotate** (E) before selecting a region,
window or screen, or click a screenshot banner to edit the saved copy. Draw (D), arrow (A), box (R),
oval (E), highlight (H) and redact (G) use the original image resolution. Ctrl+Z undoes a mark,
Ctrl+Shift+Z restores it and Escape cancels. Enter saves a new PNG and copies it to the clipboard.
Editing from the banner leaves the earlier file intact. To keep sensitive information out of that
first file, turn on Annotate before selecting the area.

**`apps."<id>".notifications` is one choice** and not GNOME's five switches: `"banner"` shows them as GNOME does, `"list"` puts them in the message list only, `"off"` ends them unseen,
and `"always"` gives the app its banner over a game and with Do Not Disturb. Critical notifications have that by themselves, and calls have it over a game.

**When an app leaves the bus,** GNOME takes back all that it sent if it knows the app, also what the user has not read ([measured](../research/gnome/panel.md#notification-banner)). Dwerg takes back only
those that can be pressed, since nobody would hear of it. The rest stays in the message list: "the backup is done" is as true after the program has ended. One that asked not to be kept goes with its banner.

**A banner stays while the pointer is on it.** Once the pointer has left, it goes when its time is over, and 200 ms after at the earliest. GNOME also counts 20 px beside the banner as part of it.
Dwerg does not: a pointer that passes near is no reason to stay. A critical one stays until it is closed.

**The volume keys** do what GNOME's do. A step up from muted only lets the sound be heard again, the last step down mutes, and what was silent and
muted comes back at 25%. With Shift a step is 2%. `sound.maximum` is for the keys: what something else made louder stays, and the keys only go down
from there. While the maximum is above 100 the bar has a mark at 100, and red after it. The name of the device is shown when there are several.
**The brightness keys** change each supported display by a twentieth of its own range. By default Shift limits the
change to the display under the pointer. The two bindings can be swapped in Keyboard and Shortcuts. External
monitors use DDC/CI through `ddcutil`. The shell checks the result and retries dropped writes independently on each display.

### Displays

`vrr` is `"always"`, `"games"` or `"off"`: by default the first on a built-in panel, and the second on a monitor. `transform` is `"normal"`, `"90"`, `"180"` or `"270"`, counter clockwise as in `wlr-randr` and Hyprland, or one of these after a mirroring from left to right: `"flipped"`, `"flipped-90"`, `"flipped-180"`, `"flipped-270"`. `mode` stays what the panel has, `place` and everything else goes by the size as it is turned. One record per output, as `ARCHITECTURE.md` has it, matched by make, model and serial, and by `connector` as well for two that are alike ([displays.md](displays.md#which-monitor-it-is)). `[[display]]` holds `primary` (switch), `use` (`"extend"`, `"mirror"`, `"off"`; the only display there is is always on), `scale`, `rate`, `mode`, `place`, `transform`, `vrr`, `hdr`, `brightness`,
`white-point`, `hdr-gain`, `safe-area`, `oled`, `profile` and `layout`, which is shown with the layouts under Windows and tiling. Of these `make`, `model`, `serial` and `connector` say which monitor it is for, and one with a connector alone is for whatever nothing else is said of. All shown except them, `safe-area` and `hdr-gain`. From S and O. Plugins may read `scale`, `rate` and `place` and set nothing: a new mode
goes black for a moment, which is a dropped frame.

`profile` is an ICC file with a matrix and curves. Without it the display has the one that colord knows for it, and `""` is none. "Add Profile…" copies a file to `~/.local/share/icc` first. `white-point` is
in kelvin. Without it a display has 6500, and a built-in one goes half of the way to the colour of the light in the room where a sensor sees that.

"Off Until Tomorrow" of the night light is no setting: its tile in the quick settings leaves out the night that is on or the next one.

With `oled` on, the page offers `bar.hide = "windows"` beside it: a bar that never leaves is what such a panel wears out around.

`[[gpu]]` is for a machine where the guess about its GPUs is wrong, and is shown nowhere but in the file. It holds `pci` (`0000:02:00.0`, since card numbers change), `for`
(`"apps"`, `"games"` or `"nothing"`: whom it is offered to) and `composites` (switch: draws its own screens, or gets them as a copy). Plugins may do neither.

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `night-light.when` | `"off"`, `"sun"`, or two times | `"off"` | s | S | |
| `night-light.temperature` | 1700 to 4700 K | 2700 | s | S G | |
| `power.automatic-brightness` | switch, for the built-in display and where there is a light sensor | true | s | S | never |

### Power, lock and session

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `power.screensaver` | seconds, 0 is never | automatic: 180 on OLED or with a 300-second timeout, 300 with a longer timeout, otherwise off | s | O | never |
| `power.screensaver-style` | `"ascii"`, `"clock"`, `"ribbons"`, `"blank"` | `"ascii"` | s | O | never |
| `power.screensaver-shuffle` | switch | false | s | O | never |
| `power.shuffle-font` | switch | true | s | O | never |
| `power.screensaver-text` | text, first 128 characters | `"Dwerg"` | s | O | never |
| `lock.on-screensaver` | switch | false | s | O | never |
| `power.game-idle` | seconds without input, gamepads included, after which a game no longer holds off the screensaver; 0 is never | 0, or 600 with a display marked as OLED | a | O | never |
| `power.screen-off` | seconds, 0 is never | 300 | s | S | never |
| `power.suspend-plugged`, `power.suspend-battery` | seconds without input, while nothing holds the machine; 0 is never | 900 | s | S G | never |
| `power.dim` | switch, for the last fifth of `screen-off` | true | s | S | never |
| `power.hibernate-after` | seconds asleep before the machine hibernates, where it can; 0 is never | 0 | s | S | never |
| `power.charge-limit` | 50 to 100 percent, where the battery has a limit; 100 is none | 100 | s | S | never |
| `housekeeping.efficiency-cores` | switch, for apps that nobody sees or hears, where the processor has two kinds of cores | true | s | S | never |
| `updates.check` | `"daily"`, `"weekly"`, `"never"` | `"daily"` | s | S | never |
| `power.lid`, `power.lid-docked` | `"suspend"`, `"hibernate"`, `"lock"`, `"nothing"` | `"suspend"`, `"nothing"` | s | I | never |
| `power.button` | `"suspend"`, `"hibernate"`, `"ask"`, `"power-off"`, `"nothing"` | `"suspend"` | s | S | never |
| `power.saver-on-low-battery` | switch | true | s | S | never |
| `power.critical` | `"suspend"`, `"hibernate"`, `"power-off"` | the system's | a | G | never |
| `lock.on-screen-off`, `lock.delay` | switch, seconds | true, 0 | s | S | never |
| `lock.fingerprint` | switch | true | s | S | never |
| `session.restore` | switch | true | s | S | never |
| `session.autostart` | list of app or command, with a delay | what is in `~/.config/autostart` | s | T | never |
| `session.confirm-logout` | switch | true | a | G | never |
| `privacy.allowed-programs` | list of paths | none | s | O | never |
| `privacy.allowed-at-lock` | list of paths, of allowed programs that are also given [the lock screen](../ARCHITECTURE.md#who-may-use-it) | none | s | O | never |
| `privacy.hide-now-playing` | switch, for what plays in the bar and its panel, in recordings and shared screens | true | s | S | never |
| `privacy.show-at-login` | switch, for the wallpaper and the picture from the home folder on the login screen | true, false for a home folder that is encrypted by itself | s | S | never |

Under `session.restore` is Forget Saved Session. It removes the file, and with it the places of windows that are closed. Those that are open at the logout are kept again.

The Screensaver page starts with a preview and a gallery of four styles. ASCII Art shows the saved text.
Shuffle samples a new face and a short Omarchy animation, or just a new face with reduced motion.
For Ribbons it changes the pattern. The schedule and the switch to lock on start stay together below the gallery.
Previewing leaves the session and its idle timer alone.

What holds the displays holds the machine as well: a fullscreen window, a film, a call. Behind the lock only a program that
asked for the machine itself and "keep awake" in the quick settings do, so a film that was left open does not empty the
battery.

Whatever a hand does wakes all displays. While the session is not locked, a press that lands on a display that is off, or black
with the screensaver, does nothing else: it goes to no app and has no shortcut done, since nobody saw where it would go. A
button, a finger and the tip of a pen land where they are, and a key on the display with the window that has the keyboard, or
the one in use without such a window. So a key for a monitor that is lit still arrives while an OLED beside it is black. Moving
the pointer only wakes. At the lock the first key counts except for Space used to wake the display, dismiss the screensaver or
bring up the password prompt. A held wake press never repeats into the password. A separate Space in the prompt counts.

The ASCII saver draws the chosen text in a different face on each activation. Each reveal picks one of 37 ttfx effects at
random, excluding the previous effect on that display. Effects use the full screen. The text rests in the center for five seconds between effects.
Reduce Motion skips the effects and repositions the finished text every fifteen seconds.

`session.autostart` is a view of the standard folder and not a second list, so other desktops keep seeing the same apps. It is therefore no key of the file: `dwerg_settings::Startups` reads and changes it.

`"docked"` means an external display is connected. That is what GNOME does today without saying so.

### Not a setting

| Asked for | Why not |
| --- | --- |
| The 16 px and 0.6 px/ms of a swipe | They tell a swipe from an accident. `gestures.distance` answers the wish behind it |
| Style sheets for the shell | A style sheet is written against the shell's insides and breaks with them. Tokens do not |
| Turning off the shell's checks for old plugins | GNOME has `disable-extension-version-validation` since extensions break. Plugins have a numbered API |
| Desktop icons | See [the complaints](../research/gnome-complaints.md), row 14 |
| Legacy GTK 2 themes, Emacs keys in GTK | GTK settings, which the bridge passes on if they are already set |

## One Settings app

An `nd` app (3G). It writes your file, and asks the shell for everything that is alive: devices, networks, plugins.

### Pages

| Group | Page | Has |
| --- | --- | --- |
| | **Search**, always at the top | everything below, see "Search" |
| Devices | Wi-Fi and network · Bluetooth · Displays · Sound · Power · Printers | night light is on Displays, the lid on Power |
| | Touchpad and mouse | with a picture that shows each gesture while it is chosen |
| | Keyboard and shortcuts | layouts, xkb options, every shortcut in one list with search |
| Desktop | Appearance | style, accent, theme, wallpaper, fonts, icons, cursor, motion |
| | Bar and dock | the real bar, drawn large, whose items can be dragged |
| | Windows and tiling | the layout first, as three pictures and for each display, then buttons, focus, tiling, switcher, rules |
| | Workspaces and overview | |
| | Notifications | |
| Apps | Apps | per app: notifications, permissions, scroll speed, rules, default for file types, start at login, space used |
| | **Plugins** | next section |
| System | Privacy and lock · Accessibility · Date, language and region · Users · About | |

Everything shown can be reached in two clicks. The settings of a page stand in groups, in the order that the app has for that page, and each has one place. A new one without a place comes last on its page, under no heading, and
fails a test until it has one. Settings of single apps are with the app.

**A row** is the name and the control. A line under the name is there only for what the name does not say: an exception, a consequence, or why the last change was refused. The description in the reference is another text, and
the search reads both.

| State | What the row has |
| --- | --- |
| Set by the user or a plugin | A dot in the accent colour beside the name, 7 px in a target of 34. It opens a menu, as a secondary click on the row and Shift+F10 do: who set it, the default, and "Use Default", or "Remove My Override" where a plugin's value comes back |
| Nothing uses it yet | There is no row, and no search finds it |
| Without effect as things are set | Greyed out, and its value stays: dimming when the screen never turns off |
| Refused | The reason in place of the line, and "Try Again" |
| The file is locked or broken | One banner over the page with the reason and "Open File". Every control is off, and nothing is written |

**The end of a page** is one row, "Advanced", closed until it is pressed and open for as long as the window is, and then "Reset This Page…". That lists each setting with its value now and after it, those under "Advanced" too, before
it changes one. What a plugin set stays.

**Measures.** A column of 600 at most, 24 from the sides, or 18 in a narrow window. Groups are 24 apart, with a bold heading 10 over a box with corners of 12. A row is 54 high at least, 16 from the box's sides and 12 between name and
control, with a line of one pixel between two rows that ends 16 before each side. The sidebar is 260 wide and has the search field in its header.

**A window narrower than 740** shows one thing at a time: the list of pages with the search field over it, or a page with a way back and a search button in its header.

**Appearance** begins with the two styles as pictures: a small window in that style, in the accent there is, over the wallpaper that the style has. They are drawn from the theme's colours and show no window that is open. The accents
are discs, with the picture's, the theme's and any colour in a menu behind them. A wallpaper's row has the picture before its name.

**A setting that needs more than a row** opens a page of its own, with a way back that keeps what was searched for. A wallpaper has a large preview there, and themes have a list with some of their icons or pointers; both change at once.
A font is only looked at until "Select" is pressed, for every window would take each one on the way. The lists have what is installed, and what is set stays in them when it is not. A font keeps the parts that the page does not show, such as
its variations, until another family is chosen.

**Displays** reads the monitors, their modes and what is on now over `wlr-output-management`, and writes to the file as every other page does. The displays stand in a picture of the desktop, where they are dragged: one ends beside another
and never over it. Below are the settings of the one that is picked. What cannot make a screen dark is written at once: place, scale, orientation and which one is primary. Turning a display off, mirroring, the resolution and the
refresh rate wait for "Apply" in the header.

After "Apply" a dialog asks "Keep Display Changes?" and counts from 15 seconds. The old values come back when they are over, on "Revert", when the window closes, and before another such change. A thread of its own counts, so a window on a
display that went dark does not hold it up. What somebody else changes in the file meanwhile stays, the rest goes back within about a second, and the question goes. If the file cannot be written then, the dialog says so and tries again every two seconds.

Before the file is changed, what was there goes into `displays-before.toml` beside `last-settings.toml`, and the answer removes it. When the app is killed or the machine goes off before that, the next start of the compositor or of the app takes the
old values back. The app holds a lock on this note while it asks, so nobody takes them back under it. A note that cannot be read is renamed to `displays-before.wrong`.

The scales on offer leave at least 800 × 480 on the display, or the window that changes them back would not fit. One that is in the file is offered as well.

**Touch ID & Password** is in the list while there is a reader, and is called "Fingerprint & Password" when that is not Apple's. It talks to fprintd directly. The fingers of this account are listed by name, and one is added in a step of its own: a
drawing of a fingerprint fills from the middle outwards with each touch the reader takes, and fprintd's results are said in words. fprintd asks for the password or for an administrator itself, through the dialog of the desktop. Apple's reader has room for
three fingers of all accounts together, and an administrator has to allow an account its second one. The page says either only when it stops somebody. The reader is let go of when the step is left.

**Layouts** and **Options** of the keyboard have a page each, with the names of XKB's own list, `rules/evdev.xml`. Layouts in use are in their order, and a menu on each moves it or takes it away; a search over all others adds one, up to the four that XKB takes. Where
the user has set none, those of the system are shown, and the first change begins with them. Options are switches in XKB's groups. In a group of which only one can be on, it takes the place of the one before. An option that the list does not have stays, and can be turned off.

**Shortcuts** has every binding in one list, in groups, with a search field that finds an action by its name or by its keys. A row opens the page of the action, where shortcuts are removed one by one and a new one is typed, as in
"Super+Shift+Page Down". The key can have XKB's name or the one that is shown. One that would keep a key from typing is refused: it needs Super, Ctrl or Alt. If somebody else has the shortcut, the page says who before "Add" takes it from there. Of two
that the file gives to both, the one that lost says so under its row. A program with a shortcut has a page with its name, command and shortcut, and is written once "Add" or "Save" is pressed.

### Plugins page

| Function | GNOME has it in | Here |
| --- | --- | --- |
| Browse, search, sort by popular, new, recently updated | Extension Manager | yes, from the index |
| Screenshots, description, version, author, website, donate | Extension Manager | yes |
| Comments and ratings | Extension Manager | **no.** They need accounts and moderation. The link to the plugin's own issue tracker is there |
| Install | Extension Manager, website | yes, after the permissions in words |
| Install from a file | command line | yes, marked as not reviewed |
| Install an older version | Extension Manager | yes, from the index. It then stays there until the user updates it |
| Install one made for another GNOME version | Extension Manager | **not needed**, the API number decides |
| Check what the next GNOME release breaks | Extension Manager's upgrade assistant | **not needed**, CI starts every published plugin against a new release |
| Turn one on or off, all off at once | both | yes |
| Settings of one | both, a window by its author | yes, a page like all others, and in the search |
| Remove | both | yes, and its settings and data with it |
| Updates | shell, at the next login | at once, without logging out |
| Error with details and a copy button | both | yes |
| User and system extensions apart | both | a mark on those that came as a package. They can be turned off and not removed |
| Which settings it changes, which parts it replaces, its keys | nothing | yes, with a way to take each back |
| Processor and battery use | nothing | yes |

### Search

One index, made from the settings' records and the manifests of installed plugins, so it needs no plugin to run and cannot miss a setting. Each entry holds the label, search words, the key, and
**GNOME's old name**: `button-layout`, "minimize" and "title bar buttons" all find `windows.buttons`, so guides written for GNOME keep working as search terms. A result is the control itself and can be used
from the list, with its dot and menu. Results stand in groups by page, the best page first, and what is for all apps comes before the same for one. One that is only in the file has "Open in File…" in place of a control. Ctrl+F goes to
the field, and Escape ends the search on the page it began on. The overview's search shows the same entries through 3C.

**From outside**, `dwerg-settings windows.buttons` opens the page of that setting, scrolls to its row and marks it for a moment, and `dwerg-settings windows` opens a page by its id. A setting that is only in the file opens the file.
There is one window: another start hands on what it was asked for over `org.freedesktop.Application` as `org.dwerg.Settings`, with the action `show`, and ends. The id and the title of a setting's page are in its record
(`Page::id`, `Page::title`).

### Every switch of Tweaks

Read from GNOME Tweaks 49.0, `gtweak/tweaks/`.

| Tweaks page | Switch | Here |
| --- | --- | --- |
| Appearance | Cursor, Icons, Shell | `appearance.cursor`, `.icons`, `.theme` |
| | Legacy Applications | `appearance.gtk3-theme` |
| | Default image, Dark Style image, Adjustment | `appearance.wallpaper`, `.wallpaper-dark`, `.wallpaper-fit` |
| Fonts | Interface, Document, Monospace text | `fonts.*` |
| | Hinting, Antialiasing, Scaling Factor | `fonts.hinting`, `.antialiasing`, `.scale` |
| Keyboard | Show Extended Input Sources | **no switch**: the list has all, the common ones first |
| | Overview Shortcut (left or right Super) | `keys.super` and `keys.super-right` |
| | Additional Layout Options | `keyboard.options` |
| | Emacs Input | **no**, a GTK 3 setting that GTK 4 ignores |
| Mouse and touchpad | Middle Click Paste | `mouse.middle-click-paste` |
| | Disable Secondary Click, Touchpad Acceleration | `touchpad.secondary-click`, `.acceleration` |
| | Pointing Stick acceleration, scrolling method | `pointing-stick.*` |
| Sound | System Sound Theme | `appearance.sounds` |
| Startup Applications | add, remove | `session.autostart` |
| Windows | Double-, Middle-, Secondary-Click | `windows.double-click`, `.middle-click`, `.right-click` |
| | Maximize, Minimize, Placement | `windows.buttons`, `windows.buttons-side` |
| | Attach Modal Dialogs, Center New Windows | `windows.attach-dialogs`, `windows.centre-new` |
| | Window Action Key, Resize with Secondary-Click | `windows.modifier`, `windows.modifier-resizes` |
| | Window Focus, Raise Windows When Focused | `windows.focus`, `windows.raise` |

### What guides change with dconf or gsettings

From [Arch's GNOME page](https://wiki.archlinux.org/title/GNOME), [its tips](https://wiki.archlinux.org/title/GNOME/Tips_and_tricks) and
[It's FOSS](https://itsfoss.com/gnome-minimize-button). The schema prefix is `org.gnome.` unless a line says otherwise.

| Guides change | Here |
| --- | --- |
| `desktop.wm.preferences button-layout` | `windows.buttons` |
| `desktop.wm.keybindings switch-windows` | `switcher.alt-tab` |
| `shell.app-switcher current-workspace-only` | `switcher.workspace` |
| `mutter overlay-key` | `keys.super` |
| `desktop.input-sources xkb-options` | `keyboard.options` |
| `desktop.wm.preferences mouse-button-modifier`, `resize-with-right-button` | `windows.modifier`, `windows.modifier-resizes` |
| `desktop.interface clock-show-date`, `desktop.calendar show-weekdate` | `clock.date`, `clock.week-numbers` |
| `desktop.interface gtk-enable-primary-paste` | `mouse.middle-click-paste` |
| `desktop.interface cursor-blink` | **no control**: passed to GTK if it is set. Nobody but the guide asked |
| `desktop.background picture-uri`, `primary-color` | `appearance.wallpaper`, `appearance.background-colour`; a colour is allowed in place of a file |
| `desktop.background picture-options` | `appearance.wallpaper-fit`; `none` is a colour as wallpaper, and `stretched` has no equal here |
| `desktop.peripherals.touchpad click-method` | `touchpad.secondary-click` |
| `desktop.sound allow-volume-above-100-percent` | `sound.maximum` |
| `settings-daemon.plugins.media-keys volume-step` | `sound.volume-step` |
| `settings-daemon.plugins.color night-light-temperature` | `night-light.temperature` |
| `settings-daemon.plugins.power power-button-action`, `sleep-inactive-*` | `power.button`, `power.suspend-*` |
| `desktop.session idle-delay` | `power.screen-off` |
| `desktop.lockdown disable-lock-screen` | **no.** Turning the lock off when the screen goes dark is `lock.on-screen-off`. Super+L always works |
| `shell disable-user-extensions` | "All plugins off" on the Plugins page |
| `desktop.interface gtk-theme`, `icon-theme` | `appearance.*` |
| Dash to Dock's `disable-overview-on-startup` | `overview.at-login`, off already |
| `CriticalPowerAction` in UPower's file | `power.critical`. It asks for the password, since the file is the system's |

## The twenty most installed extensions

By downloads on 2026-12-24. **D** default, **S** setting, **P** plugin, **no** not possible.

| Extension | M | In Dwerg | What is still missing |
| --- | --- | --- | --- |
| Argos | 13.8 | **P**, rewritten in JavaScript | Its idea, any script's output in the bar, is a **no**: a plugin starts no programs |
| Dash to Dock | 12.7 | **S** `dock.*`; another look **P** | |
| User Themes | 8.0 | **S** `appearance.theme` | GNOME style sheets do not load |
| Blur my Shell | 6.4 | **D**, `appearance.blur` | Blur behind an app that does not ask for it: **no** |
| Dash to Panel | 5.5 | **S** `bar.edge`, `bar.displays`; the list of windows in it **P** | Window previews from the bar need the `window` element |
| Vitals | 3.4 | **P** with `sensors` | |
| AppIndicator | 3.3 | **D** `bar.tray` | |
| Caffeine | 3.3 | **D** | |
| Applications Menu | 3.1 | **P** with `apps` | |
| ArcMenu | 3.0 | **P** with `apps`, on Super through `keys.super` | Its thirty layouts are its author's work |
| GSConnect | 2.9 | A service and a **P** | Nothing reads the clipboard but the service |
| Clipboard Indicator | 2.7 | **D** `clipboard.history` | |
| OpenWeather | 2.6 | **P**, ours | |
| Just Perfection | 2.4 | **S** `bar.*`, `motion.speed`, `notifications.*`, `overview.*` | It has a switch for nearly every part of the shell. The rare ones have no equal here |
| Hide Top Bar | 2.1 | **S** `bar.hide` | |
| Sound Device Chooser | 2.1 | **D** | |
| Removable Drive Menu | 2.0 | **S** `drives` in the bar, `dock.drives` | |
| Desktop Icons NG | 2.0 | **no** in the shell; a program can, over layer-shell | |
| Places Status Indicator | 1.9 | **P** with `apps` | |
| Coverflow Alt-Tab | 1.7 | The list **P**, the flight through space **no** | It needs transforms of its own in every frame |

Fifteen are covered without a plugin or with one we ship. Three are possible for others to write. **Two are not possible**: Desktop Icons NG inside the shell, and Coverflow's
motion. Parts of three more are not: running scripts (Argos), style sheets (User Themes), blur for any app (Blur my Shell).

## Changes to other files

As proposed, package by package. They are in `ARCHITECTURE.md`, `ROADMAP.md` and `COVERAGE.md` now, except: the layout answer and the gesture action are not in
0 but in 4A, after its spike; layouts are 2C's model and 2S; `dock.click` is in 3H alone; the Plugins page is 4A's, since 3G ends a milestone earlier.

| Where | Change |
| --- | --- |
| `ARCHITECTURE.md`, "Settings" | Managed defaults sit between plugin and user values. Both processes read `settings.toml` and `~/.local/state/dwerg/plugin-settings.toml` on a worker and swap the merged value. One record per setting is the source of checks, controls, search and permissions |
| `ARCHITECTURE.md`, "The role protocol" | The auth dialog's role closes every popup and takes the whole picture, bar and plugin parts included. A plugin's part is drawn by the shell in the part's own role: the compositor needs no new role |
| 0 core, `protocol/` | A layout's answer: workspace, serial, an arrangement ([tiling.md](tiling.md#a-plugin-as-window-manager)). A gesture action with two declared states |
| 1A | A rest before the release counts as no speed, unlike GNOME (`docs/research/gnome/gestures.md`). A swipe catches a switch made by a key. Activate the workspace on release. `motion.speed`. Workspaces `together`, `primary`, `separate` |
| 1B | `appearance.blur` as an input of a material |
| 1D | Bar items as three lists; `dock.click`; tokens that can be replaced from a theme file |
| 2B | `apps."<id>".hold-pointer`; `gestures.*` as a table of actions, `gestures.distance`, `[[input.device]]`, scroll speed for wheels and touchpads apart, three-finger drag, gesture and scroll deltas without the pointer speed under the flat profile |
| 2N | `appearance.radius`, a factor on every corner that is ours |
| 2C | `windows.focus-new` by activation token, no "is ready" banner; quarters and `tiling.together`; the model of [tiling.md](tiling.md#the-model) in `dwerg-layout`; `switcher.*`; buttons passed on through XSETTINGS and the portal |
| 2S | `tiling.layout` and its values per display and workspace, `tiling.widths`, `tiling.column-width`, `tiling.follow`, `gestures.three-horizontal = "sideways"` |
| 2T | Of `[[display]]`: `scale`, `mode` (`"2560x1440"`), `rate` in hertz, `vrr`, `primary` (the first one that is there counts), `use`, `place` (`[1920, 0]`) closing up when one is missing. `write_display` gives back what the file said before, and writing that is the way back from a mode in which nothing can be seen, for the question of 3G. The record, its matching by monitor and `connector` come from 2S, `transform` from 2C with output management, where `wlr-randr` and `kanshi` set it as well |
| 2E | `overview.at-login`; `session.autostart` as a view of the standard folder |
| 2H | `now-playing.*` |
| 2F | Banner place and time; `notifications.wake-screen`; Log Out always shown; `quick-settings.tiles` |
| 2G | The record per setting, GNOME's names for import and search |
| 2Q | `drag.spring-delay`, `drag.raise-delay` |
| 2K | `power.game-idle`; `power.lid` and `power.lid-docked`; the lock starts with the first keyboard layout and shows it |
| 2O | `apps."<id>".x11-global-keys` and when it is offered; `apps."<id>".x11-scale` |
| 2M | `bar.*`; bar at the bottom and on every display; `drives` |
| 3C | `overview.grid-order` and its reset; settings in the search from 2G's index |
| 3F | `capture.*`, sound of the system in a recording |
| 3G | The pages and the Plugins page above. It finishes after 4A for that page |
| 3H | `dock.*`; dash and dock as one part |
| 3K | `live.lock-screen`, `apps."<id>".live`, the item `live` in `bar.left`, the action `live` in `keys` without a shortcut |
| 3M | `apps."<id>".vrr`, `.power-profile`, `.overlay-plane`; the action `game-panel` in `keys`, on Super+G |
| 3N | `private.*`, `apps."<id>".private`, `capture.hide-private`, `private` in a window rule |
| 4A | The plugins' layer and `plugins.may-change`; what [plugins.md](../research/plugins.md) adds: settings, parts, gesture actions, `motion.curves` (another set than GNOME's comes only from a plugin), layouts, `sensors`, `apps`, and their hostile tests |
| 4B | After weather: sensors, an app menu, a face for GSConnect |
| `COVERAGE.md` | Tweaks, Extensions and Extension Manager: 3G. Rows for bar at the bottom, separate workspaces and scroll speed |
| `crates/dwerg-settings` | The layers have one test each: a plugin turned off leaves no trace, your value wins, a handover returns your value, a bad value in a plugin's layer hurts only that plugin |

### Capturing a gesture

| Capture | Full keyboard | Keyboard without Print |
| --- | --- | --- |
| Select an area | Print | Super+Ctrl+4 |
| Save the screen immediately | Shift+Print | Super+Ctrl+3 |
| Choose a window | Alt+Print | Super+Ctrl+5 |

The display freezes on key-down for screen and area captures. You can finish the gesture and then
draw the rectangle. Window mode asks for each window separately so an overlapping app stays out of
the result. Quick Settings closes before capture. Change the bindings in Keyboard and Shortcuts.
