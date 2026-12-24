# The owner's GNOME setup, and where each part goes in Dwerg

Read off the MacBook on 2026-12-24 (GNOME Shell 51.2, Aurora Silicon, Linux 7.3.0), read only. Every
extension claim comes from the installed source; the file is named. The extensions and GNOME are
GPL: this file records behaviour and numbers, not code.

Homes used below:

* **core**: always there, no switch needed.
* **setting**: core code with a switch or a value.
* **plugin**: a first-party plugin through the public plugin API.
* **gone**: GNOME caused the problem, so Dwerg has nothing to build.

## Summary

| Extension | State | Home in Dwerg |
| --- | --- | --- |
| caffeine | on | core quick-settings toggle |
| tiling-assistant | on | core window management |
| blur-my-shell | on | core material in the compositor, setting for strength |
| even-scroll | on | setting: scroll factor per app |
| notch-strip | on | core: safe area per output |
| active-brightness | on | core: brightness per output, DDC/CI included |
| session-resume | on | core per-output workspaces; settings for window rules and restore |
| steady-logout | on | gone |
| emoji-paste | on | core: built-in picker (owner's decision, 2026-12-24) |
| touchid-ready | on | gone, plus one rule for the lock screen |
| extra-brightness | on | setting per output, core colour pipeline |
| aurora-shell | on | split, see its table |
| now-playing | on | core: built in, bar slot around the notch (owner's decision, 2026-12-24) |
| aurora-topbar | on | core: bar layout around the notch, capture indicator |
| user-theme | on | setting: theme tokens |
| dash-to-dock | off, kept | same dock as aurora-shell's |
| clipboard-indicator | off, kept | same clipboard history as aurora-shell's |
| appindicatorsupport | off, kept | same tray as aurora-shell's |

Not in the brief, but installed: `aurora-focus@axxzywastaken.github.io` (see the end of the next
section).

User extensions live in `~/.local/share/gnome-shell/extensions/`, `aurora-topbar` and `user-theme` in
`/usr/share/gnome-shell/extensions/`, and `aurora-shell`, `now-playing` and `aurora-focus` in
`/usr/local/share/gnome-shell/extensions/`. File names below are relative to the extension.

## Extensions

### caffeine (`caffeine@patapon.info`, version 61)

* **Does for him:** a quick-settings toggle that keeps the screen on. It is on right now and has
  been turned on by hand (`user-enabled=true`). It also turns itself on while a window is fullscreen
  (`enable-fullscreen`, on by default). Timers of 15, 30 and 60 minutes are in its menu. The bar icon
  shows only while active. It does not come back on after a login (`restore-state` is off).
* **Hooks** (`extension.js`): `org.gnome.SessionManager.Inhibit` with flag 8 (idle), because his
  `screen-blank` is `never`; the display's `in-fullscreen-changed` signal; a quick-settings toggle.
* **Home:** core. A toggle with durations, and idle inhibition for fullscreen windows. The compositor
  knows both facts already. `zwp_idle_inhibit_v1` and the portal `Inhibit` must feed the same state.

### tiling-assistant (`tiling-assistant@leleat-on-github`, version 56)

All settings are at their defaults.

* **Does for him:**
  * Super+Left and Super+Right tile to a half, Super+Up maximises, Super+Down restores. Super with
    the numeric keypad gives halves and quarters.
  * Dragging to an edge or corner previews and tiles. Holding a window at the top edge switches the
    preview between maximised and top half after 600 ms.
  * After a tile, a popup offers the other windows for the space that is left.
  * Tiled windows form a group: raising one raises all, and resizing one resizes its neighbours.
  * Holding Ctrl while dragging inserts the window into an existing group.
  * Dragging a tiled window restores its earlier size, after 10 px of movement or 400 ms.
  * Gaps are 0.
* **Hooks** (`src/extension/moveHandler.js`, `resizeHandler.js`, `tilingWindowManager.js`,
  `tilingPopup.js`, `layoutPicker.js`, `keybindingHandler.js`): grab begin and end on the display,
  private window-manager animation methods, `Main.panel._getDraggableWindowForPosition`, and its own
  copies of the shell's Alt+Tab code. It also blanks mutter's own tiling keys while enabled, which is
  why `edge-tiling`, `maximize` and `toggle-tiled-left/right` look empty in dconf. Those empty values are
  the extension's doing, not the owner's choice.
* It writes tile rectangles to `~/.config/tiling-assistant/tiledSessionRestore2.json` so a shell
  restart does not lose them.
* **Home:** core. Tile groups belong in the window model, since raise order, resize and the size to
  restore all depend on them.

### blur-my-shell (`blur-my-shell@aunetx`, version 80)

* **Does for him:** blurs what is behind the overview, menus, notifications, OSDs, dialogs, the
  screenshot UI and the lock screen. Turned off by him: blur of the top bar (it is solid black to hide
  the notch) and of app windows. Menus use the dark style (`style-popup=2`), app folders the light one
  (`style-dialogs=0`).
* **Values:** dual kawase blur, radius 30. Brightness 0.6 for the default pipeline, 1.0 for the
  backdrop pipeline. Corner radii: menu 20, quick settings 36, submenu 24, calendar 30, notification
  16, OSD 28, dialog 18, screenshot UI 32, candidate popup 12, workspace 30.
* **Power:** it turns all blur off while the power-saver profile is active (`extension.js`, lines 82
  to 259).
* **Its dock blur does nothing here:** it targets dash-to-dock, which is off. It has no support for
  the aurora-shell dock.
* **Hooks:** private actors of the overview, message tray, OSD manager, screenshot UI and lock screen.
* **Home:** core. A blur material the compositor draws for shell surfaces, with radius, tint and
  corner radius per role, and off in power saver.

### even-scroll (`even-scroll@mbp14-linux`, the owner's)

* **Does for him:** makes touchpad scrolling equally fast in every app. Chromium multiplies touchpad
  deltas by 12 and GTK by 2.5, so it sets the touchpad's `scroll-speed` to 0.21 while the pointer is
  over the Chromium-based browser or CanaryCode, and to 1.0 elsewhere (`extension.js`).
* Firefox gets the same result from two preferences in the spec
  (`~/.config/formalspec/hosts/mbp14-linux/scroll/`).
* **So the 0.21 in his dconf is not a preference.** It is whatever the pointer was over at that
  moment. Do not import it.
* **Home:** setting. A table from app id to scroll factor, applied when the compositor sends axis
  events to that surface. This also removes the race where the pointer changes window mid-scroll,
  because the global setting is never touched.

### notch-strip (`notch-strip@mbp14-linux`, the owner's)

* **Does for him:** when the external monitor is primary, the built-in panel has no top bar, and
  windows would run under the notch. It reserves a black strip there, read from
  `/sys/class/drm/card*-eDP-1/panel_geometry`. The strip hides in fullscreen and is skipped when the
  output is rotated.
* The same feature is now in the Aurora top bar's source (commit `a70b0ea` in `fedora-aurora`), but not in
  the version installed on the MacBook.
* **Home:** core. Every output has a safe area; layout and maximise use it whether or not a bar is
  shown.

### active-brightness (`active-brightness@mbp14-linux`, the owner's)

* **Does for him:** the brightness keys change the monitor under the pointer, with Shift they change
  all monitors. The external monitor gets a real backlight slider over DDC/CI. The ambient light
  sensor moves only the built-in panel.
* **Hooks** (`extension.js`): replaces `Meta.Monitor.prototype.get_backlight` and two private methods of
  `Main.brightnessManager`. It runs `ddcutil --bus N` for VCP code 0x10, with N from
  `/sys/class/drm/*/ddc`.
* **Hardware lesson:** the monitor drops writes. The extension reads the value back and retries up to
  12 times, waiting 50 ms and doubling up to 2 s. Dwerg needs the same loop, off the render thread, with
  only the newest value kept.
* **Home:** core. Brightness is a property of an output, with a kernel-backlight and a DDC/CI backend.

### session-resume (`session-resume@mbp14-linux`, the owner's)

Four features in one file (`extension.js`, `rules.json`, `outputs.json`):

1. **Restore.** Saves the running apps and their workspace to `~/.local/state/session-resume.json`
   5 seconds after a change, stops saving when logout starts, and starts them again at login. Window
   placement is followed for the first 30 seconds. Apps in autostart are skipped.
2. **Window rules.** App id or title to workspace: browser 1; editors and CanaryCode 3; chat apps 4;
   Obsidian 5; Claude 7; music 8; games 9.
3. **Workspaces per output.** Workspaces 4 (chat) and 8 (media) belong to the built-in panel, the rest
   to the external monitor. GNOME has one workspace switch for all outputs, or outputs without
   workspaces. The extension fakes it with sticky windows and by minimising and unminimising them.
4. **Keys.** It replaces the handlers for Super+1 to 9 and Super+Shift+1 to 9 so that focus and
   pointer go to the output that owns the workspace.

* **Home:** core for workspaces per output, with a workspace-to-output pin. That deletes most of this
  extension. Settings for window rules and for restore. Restore should use the compositor's own window
  list and the xdg-session-management protocol where the app supports it.
* Laptop alone: all nine workspaces are on the built-in panel, so pins must be soft.

### steady-logout (`steady-logout@mbp14-linux`, the owner's)

* **Does for him:** makes the Log Out button clickable. gnome-session reopens the dialog every time an
  inhibitor changes and the shell rebuilds it under the pointer (`extension.js` patches
  `EndSessionDialog`).
* **Home:** gone. Rule for Dwerg's dialog: the list of blocking apps may update in place, the buttons
  never move or get rebuilt.

### emoji-paste (`emoji-paste@mbp14-linux`, the owner's)

* **Does for him:** Super+. opens the Smile emoji picker at the text caret, and the picked emoji is
  pasted into the app he was in.
* **Hooks** (`extension.js`): the shell's input-method cursor rectangle for placement, then a synthetic
  Ctrl+V, or Ctrl+Shift+V in terminals. Smile is a Flatpak kept running hidden by a user service
  (`fspec-smile`), 52 MiB today, almost all of it swapped out.
* **Home:** plugin for the picker. The core provides two things: a popup at the caret, and committing text
  to the focused text input. With the commit there is no clipboard round trip and no fake keys. Apps
  without text-input support still need the paste path.

### touchid-ready (`touchid-ready@mbp14-linux`, the owner's)

* **Does for him:** makes Touch ID work on the first touch at the lock screen. GNOME's lock screen
  starts its unlock conversation twice, and GDM leaves the dropped attempt holding the fingerprint
  reader (`extension.js`, override of `AuthServicesLegacy._handleCanStartService`). The greeter has the
  same fix through `/usr/local/libexec/touchid-greeter`.
* **Home:** gone. Rule for Dwerg's lock: one fingerprint conversation per lock, started once, and
  closed before a new one opens. It starts again after resume from suspend.

### extra-brightness (`extra-brightness@mbp14-linux`, the owner's)

* **Does for him:** a quick-settings toggle that takes the built-in panel past its normal white, for
  use in sunlight.
* **How** (`extension.js`): switches the output to BT.2100 through
  `org.gnome.Mutter.DisplayConfig.ApplyMonitorsConfig` (temporary, not saved), sets the backlight to
  full, and multiplies every frame by (1600/600)^(1/2.2) in a fullscreen layer. The change fades over
  600 ms, screenshots stay normal, and it survives a lock.
* **Cost today:** it must turn off direct scan-out, so every frame is composited.
* **Home:** setting per output. A gain in the compositor's own output colour step, which can keep the
  frame in one pass.

### aurora-shell (`aurora-shell@luminusos.github.io`, version 51.1)

22 modules (`moduleCatalog.js`), each with a switch. He turned `aurora-menu` and
`focus-launched-windows` off; `auto-theme-switcher` and `vela-vpn` are off by default. The rest is on:

| Module | Does | Home |
| --- | --- | --- |
| dock (`dock/`) | dock on the right edge, see below | core |
| tray-icons (`desktop/trayIcons/`) | StatusNotifier host, 4 icons at 18 px before overflow, recoloured to match the bar | core |
| clipboard-history (`clipboard/`) | Super+ñ opens history at the pointer with search and pins, and pastes the choice into the last window | core |
| volume-mixer (`panel/volumeMixer/`) | volume per app in quick settings | core |
| bluetooth-menu (`panel/bluetoothMenu/`) | battery level of each device | core |
| low-battery-percentage (`panel/lowBatteryPercentage.js`) | shows the percentage below 30 % | core (he has the percentage always on) |
| lock-key-indicators | Caps Lock and Num Lock in the bar | core |
| pip-on-top (`patches/pipWindowPolicy.js`) | picture-in-picture windows, matched by title, stay above and on every workspace | core window rule |
| no-overview | no overview at login | core default |
| privacy: `dndOnShare.js`, `privacyPanel.js` | no banners while the screen is shared; hides the bar's left and centre content until hovered | setting, on by default |
| power-menu-avatar | user picture in quick settings | core |
| xwayland-indicator | badge on X11 windows in Alt+Tab | core, small |
| capture-tools (`capture/`) | draw on a screenshot, copy text from it (runs `tesseract` in English, Spanish and Dutch), image search | drawing core; text and search as plugin |
| weather-clock | weather next to the clock, from GNOME Weather | plugin |
| calendar-reminders | next event in the bar, 60 minutes ahead | plugin |
| theme-changer | switches light and dark | gone: one theme setting |
| icon-weave (`patches/iconWeave*.js`) | guesses icons for windows without one | gone: core matches app ids; see note |
| app-search-tooltip | full app names in search | gone: do not truncate names |

Note on icon-weave: it exists because some apps set an app id that matches no desktop file. Dwerg
needs a fallback order (desktop id, `StartupWMClass`, process executable, then a generic icon).

**Dock as configured:** right edge, 36 px icons, intelligent hide, window previews, trash and external
drives shown, visible in the overview, `subtle` motion. Behaviour values (`dock/hotArea.js`,
`shared/ui/dashVisibility.js`, `dock/intellihide.js`, `shared/ui/dashWindowPreviews.js`): 150 px of
pressure within 550 ms reveals it, 250 ms between reveals, 100 ms before it hides, 200 ms show, 160 ms
hide, 150 ms settle after windows move, previews after 300 ms. On the docked layout the dock is on the
external monitor's right edge.

The spec carries two fixes on top of it (`~/.config/formalspec/hosts/mbp14-linux/aurorashell/`): greys
to Flexoki, and a pressure-barrier bug for a dock on the right.

**Clipboard rule:** a compositor-side history sees every copy. It must skip offers that carry the
password-manager hint MIME type (`x-kde-passwordManagerHint`), since he uses 1Password. aurora-shell's history has no such check
(`clipboard/clipboardMonitor.js` reads every copy), so copied passwords end up in it today.

### now-playing (`now-playing@formalsnake.dev`, version 1.2.0, the owner's)

* **Does for him:** cover, title and a six-band spectrum in the bar, wrapped around the notch, with a
  panel for a large cover, seek bar, playback controls and the list of players (`panel.js`). The title slides out under the notch on hover
  (`hint.js`).
* **Sources:** MPRIS (`players.js`), Kopuz over gRPC on a unix socket (`kopuz.js`, `grpc.js`), Cider's
  local HTTP API, and animated Apple Music covers (`applemusic.js`).
* **Cost:** `pw-dump` and `pw-record` for the spectrum, `ffmpeg` for video covers, both as child
  processes. It stops them when nothing plays, when the screen is fullscreen, and with reduced motion
  (`extension.js`, `_syncMotion`).
* **Hooks:** two private methods of aurora-topbar, to find the notch.
* **Home:** plugin. It is the test case for the plugin API, which must offer: a bar item that can span
  the notch with the gap's rectangle, a panel attached to it, a popup under the bar, audio levels from
  the core, and "am I visible" events. FormalShell's `fs-media` and `fs-kopuz` have the same logic in
  Rust under MIT.

### aurora-topbar (`aurora-topbar@aurorasilicon.org`, package `aurora-gnome-topbar`)

* **Does for him:** makes the bar as tall as the notch, keeps items out of it, and moves the clock to
  the right (`layout='right'`). It insets the ends for the panel's rounded corners. Applies only when
  the built-in panel is primary and not mirrored.
* **Sources** (`geometry.js`): `cutout_geometry`, `panel_geometry` and `capture_indicator` under
  `/sys/class/drm/card*-eDP-1/`, with the device tree as fallback, and udev events named
  `CAPTURE_INDICATOR`.
* The kernel draws the camera and microphone light itself; Aurora's shell patch hides GNOME's own
  icons while it does.
* **Home:** core.

### user-theme (`user-theme@gnome-shell-extensions.gcampax.github.com`)

* **Does for him:** loads `~/.local/share/themes/Flexoki/gnome-shell/gnome-shell.css`. That file is made
  at each login by `~/.local/bin/flexoki-shell`, which recolours the running shell's own stylesheet.
* **Home:** setting. Theme tokens replace the recolouring step.

### Disabled, kept as a fallback

aurora-shell replaced all three (`aurorashell/aurorashell.star` in the spec), and turns them off at login.

* **dash-to-dock** (`dash-to-dock@micxgx.gmail.com`, version 111): right edge, hides for any window, no
  Super+number keys, because those are his workspaces.
* **clipboard-indicator** (`clipboard-indicator@tudmotu.com`, version 74): Super+ñ, opens at the pointer,
  no bar icon, only favourites kept on disk, images not cached.
* **appindicatorsupport** (`appindicatorsupport@rgcjonas.gmail.com`, version 66): defaults. Also handles
  old XEmbed icons.

One preference here is worth more than the current state: he had clipboard history **not** written to
disk except favourites. aurora-shell writes it. Proposed default for Dwerg: history in memory, pins on
disk.

### aurora-focus (`aurora-focus@axxzywastaken.github.io`), found on the machine

* A Python user service (`fspec-aurora-focus`, 20 MiB) keeps apps with no visible window on the
  efficiency cores. The extension only sends it window id, process id and visibility
  (`extension.js`). Installed, but the running shell had not loaded it yet.
* **Home:** core. The compositor knows visibility and can put each app in its own systemd scope and set
  CPU affinity or weight there. Audio-playing apps need an exception.

## Settings that differ from the defaults

Compared with the schema defaults through `Gio.Settings`, read only.

### Keys

| Keys | Action |
| --- | --- |
| Super+Q, Alt+F4 | close window |
| Super+1 to 9 | go to workspace (GNOME's app switching on these keys is cleared) |
| Super+Shift+1 to 9 | move window to workspace |
| Super+arrows, Super+keypad | tiling, see tiling-assistant |
| Super+. | emoji picker (the ibus emoji key is cleared) |
| Super+ñ | clipboard history |
| Brightness keys, with Shift | monitor under the pointer, all monitors |
| Ctrl+Shift+Space | 1Password quick access, through the GlobalShortcuts portal |

Everything else is GNOME's default. The layout is `es`, so shortcuts must match by key symbol with a
Latin fallback, and `ñ` has to be bindable.

### Desktop

* Nine fixed workspaces: web, term, dev, chat, prod, print, ai, media, game.
* Dark, accent blue, 24 hour clock, date hidden, battery percentage shown.
* Night light on, automatic by location. Automatic time zone.
* Screen turns off after 300 seconds idle. It suspends after 900 seconds idle, also on
  mains power, and locks at once when the screen turns off.
* Automatic screen brightness on.
* Mouse speed -0.525. Touchpad at GNOME's defaults, with natural scrolling and tap to click.
* World clocks and weather are configured. App grid has folders.
* `toolkit-accessibility` is on, so apps publish accessibility trees.
* Dock favourites: Trove, Nautilus, browser, Ghostty, CanaryCode, Messages, Settings, Discord client,
  Kopuz.

### Fonts, icons, cursor

Geist 11 for the interface, Geist Serif 12 for documents, Geist Mono 11. Icons Colloid-Dark. Cursor
Bibata-Modern-Classic at 24. GTK 3 theme adw-gtk3-dark. Apps read these through the Settings portal
and XSETTINGS, see `session-services.md`.

### Theme: Flexoki dark

| Role | Colour |
| --- | --- |
| background, wallpaper base | `#100f0f` |
| surface, raised surface | `#1c1b1a`, `#282726` |
| borders | `#343331`, `#403e3c` |
| text, muted text | `#cecdc3`, `#878580` |
| accent, text on accent | `#4385be`, `#fffcf0` |

The spec's `flexoki/` folder renders it for GTK 3 and 4, btop, yazi, chat apps, Kopuz, Messages and Trove.
The role mapping comes from FormalShell's `crates/fs-theme/src/flexoki.rs`, so Dwerg should take the
tokens from there.

## Displays

From `~/.config/monitors.xml` and `org.gnome.Mutter.DisplayConfig`.

* **Alone:** built-in 3024x1964 at up to 120 Hz variable, scale 2.
* **Docked:** external 2560x1440 at 143.973 Hz, scale 1, primary, at 0,0. The built-in panel sits
  below it at 524,1440, scale 2. Mixed scale and mixed refresh rate are the normal case, not a corner
  case.
* Both report support for BT.2100. Both run in the default mode.
* **Built-in panel** (`panel_geometry`, `cutout_geometry`): 254 ppi, corner radius 39 px, notch 368x63 px
  at x 1328, safe area 3024x1890 from y 74. Backlight `apple-panel-bl`, 0 to 600, in nits.

What Aurora's patches to mutter and GNOME Shell do, which Smithay will not do by itself (specs in
`fedora-aurora`, `packages/mutter` and `packages/gnome-shell`):

* Prefer the variable refresh mode on the built-in panel and use it for the whole desktop. Hold the
  external monitor at its highest rate.
* Take the PQ reference white from the connector property `PQ_REFERENCE_LUMINANCE` (100 cd/m²).
* Map the brightness slider to the backlight along perceived lightness (CIE L*), never below 1 nit.
* Night light through the colour matrix (CTM), since this display driver has no gamma table.
* Reschedule a cursor update that arrives during a page flip.
* Treat a graphics card behind an external PCI bridge as removable, and survive its removal.
* Use the V4L2 H.264 encoder for screen recordings.

## Ambient light and brightness

* **Sensor:** `iio-sensor-proxy-aurora` gives lux and a colour temperature on `net.hadess.SensorProxy`.
* **Screen:** gsd-power maps 0, 10, 100, 500 and 2000 lux to 27, 41, 65, 84 and 100 % on a logarithmic
  scale, and tells the shell through `org.gnome.Shell.Brightness`. The user's own slider moves are an
  offset on that.
* **White point:** gsd-color (Aurora patch) shifts the screen's white towards the room's light. Night
  light wins when both apply.
* **Keyboard light:** the system service `aurora-kbd-light` follows the sensor and does not need GNOME.
  Dwerg only has to handle the keys: 22 steps, through UPower's `KbdBacklight`.
* `aurora-panel-nits` hands the brightness to the boot loader. It also runs without GNOME.

**Home:** core. Brightness curve and white point move into the compositor; keyboard following stays with
Aurora's daemon.

## Touch ID

* The reader is the Mac's secure enclave through `fprintd-aurora`, on fprintd's normal D-Bus name.
* **Greeter and lock:** `/usr/lib/pam.d/gdm-fingerprint` and `gdm-password`, two PAM conversations next to
  each other.
* **polkit and sudo:** `/etc/pam.d/polkit-1` tries `pam_fprintd` before the password. Any polkit agent
  gets Touch ID with no extra code.
* A fingerprint login cannot unlock the keyring, because there is no password to unlock it with. The
  keyring prompt therefore appears after a fingerprint login. This is true in any desktop.
* **Home:** core. The lock screen runs both conversations at once. It needs a PAM service file of its
  own, installed by the package.

## Proposed decisions

1. Workspaces per output with soft pins are core from the first version. It is the largest thing he
   had to fake.
2. Import settings from the tables above, not from a dconf dump. Three live values are artefacts:
   `scroll-speed`, the empty tiling keys, and `edge-tiling`.
3. Brightness, white point, HDR gain and safe area are properties of an output in one model.
4. now-playing and the emoji picker are built in (owner's decision, 2026-12-24).
5. Clipboard history stays in memory by default; only pins are written.
