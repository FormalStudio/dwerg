# Windows: animation, tiling, switchers, menus, keys

Units and source names as in [foundation.md](foundation.md). `mutter:` is a file in the mutter 51.2 source.

## Window effects

All in `windowManager.js`. Only the content moves: the window has its final geometry when the effect starts.

| Effect | Time | Curve | What moves |
| --- | --- | --- | --- |
| Open | 150 (`SHOW_WINDOW_ANIMATION_TIME`) | ease-out-expo | from scale 0.01 x 0.05 and opacity 0, pivot bottom centre |
| Open, dialog | 100 (`DIALOG_SHOW_WINDOW_ANIMATION_TIME`) | ease-out-quad | height from 0, pivot centre |
| Close | 150 (`DESTROY_WINDOW_ANIMATION_TIME`) | ease-out-quad | to scale 0.8 and opacity 0 |
| Close, dialog | 100 (`DIALOG_DESTROY_WINDOW_ANIMATION_TIME`) | ease-out-quad | height to 0 |
| Minimise, restore | 400 (`MINIMIZE_WINDOW_ANIMATION_TIME`) | ease-out-expo | to the icon geometry the client or dock gave |
| Maximise, tile, full screen, and back | 250 (`WINDOW_ANIMATION_TIME`) | ease-out-quad | a snapshot of the old size cross-fades into the new, both follow the frame |
| Parent of a modal dialog | 500 in (`DIM_TIME`), 250 out (`UNDIM_TIME`) | ease-out-quad | to 70% brightness (`DIM_BRIGHTNESS` -0.3) |

* Without icon geometry a window minimises to the top left corner of its monitor. Stock GNOME has no dock on the
  desktop, so this is the normal case.
* A window as large as its monitor only fades when it is minimised.
* A new effect on a window ends the running one at once and starts from the end state ("kill-window-effects").
  Effects are not reversed from halfway.
* Reduced motion keeps the fades and drops scale and movement.
* A window that opens while the overview is visible animates after the overview has closed.
* Shadows are drawn by the client. Mutter 51 has no shadow of its own for Wayland windows.

## The frame of a libadwaita window

Shots: `window-frame-dark-2`, `window-frame-light-2`, a window without focus on the left and one with it on the right, over `#808080`.
Libadwaita 1.10.0, GTK 4.24.2. Scenes in `geometry.json`: `window-frame-focused`, `-unfocused`, `-close-hover`, `-tiled-left` and `-maximized`,
in light with `-light` behind them. Made by `dev/gnome-shots dark-2-frame light-2-frame`.

Everything in the table was read from the running window: GTK's own render nodes and widget rectangles. The pixels of the pictures were compared
with the hairlines, the first pixels of the shadow and the corner.

| | Focused | Not focused | Tiled left | Maximised |
| --- | --- | --- | --- | --- |
| Corner radius | 15, all four | 15 | 0 | 0 |
| Inner hairline, 1 px, over the content | white 7%, also in light | the same | none | none |
| Outer hairline, 1 px, black 5% | yes | yes | instead: white 15%, light `rgba(0,0,6,0.12)` | none |
| Shadow, no offset | blur 14, spread 5, black 15%; and blur 5, spread 2, black 10% | blur 10, spread 5, black 8% | none | none |
| Header bar's opacity (title and buttons) | 1 | 0.5 | 1 | 1 |

* **Header bar:** 46 high, without a line or a colour of its own: window and bar are `#222226`, light `#fafafb`.
* **Title:** Adwaita Sans Bold 14.67 px (11 pt), white, light `rgba(0,0,6,0.8)`, centred in the window, 18 high from y 14.
* **Buttons:** a circle of 24 (radius 12) in a target of 34. The close button's circle is 11 from the top and 11 from the right edge, the next ones
  follow at a pitch of 37. Icon 16. Fill white 10%, light `rgba(0,0,6,0.08)`; **hover** white 15%, light `rgba(0,0,6,0.12)`. In light the icon has 80%.
* The outer hairline is a shadow without blur, so it lies outside the window's geometry. The one of a tiled window shows only at its free edge.

## Placement and focus

* New windows go to the centre of the work area (`center-new-windows`, true by default). When that spot is taken
  they cascade by 50 (mutter `place.c:CASCADE_INTERVAL`, `CASCADE_FUZZ` 15).
* A window that opens at more than 80% of the work area is maximised (mutter
  `window.c:MAX_UNMAXIMIZED_WINDOW_AREA`). Restoring it later gives at most the square root of 0.8 per axis.
* Focus is on click (`focus-mode`). New windows take it unless the user has typed or clicked elsewhere since
  the launch (`focus-new-windows` is `smart`). A window that is refused gets a "... is ready" notification (`windowAttentionHandler.js`).
* Modal dialogs are attached to their parent, centred, and move with it (`attach-modal-dialogs`, set in
  `data/00_org.gnome.shell.gschema.override`).
* A client that does not answer a ping in 5000 ms gets a "not responding" dialog over its window with Force Quit
  and Wait. The window dims to -0.3, the dialog scales 0.8 to 1 in 150 ms with ease-out-back, and the check
  repeats every 5000 ms (`closeDialog.js:ALIVE_TIMEOUT`, `DIALOG_TRANSITION_TIME`).
* Windows that are not visible for 3 s are told they are suspended (mutter `window.c:SUSPEND_HIDDEN_TIMEOUT_S`).

## Moving, resizing, tiling

Mutter `src/compositor/meta-window-drag.c` unless named.

* The drag threshold is 8 px (mutter `clutter-settings.c`, `dnd-drag-threshold`). Super and drag moves
  from anywhere in the window. Super and middle drag resizes; the setting `resize-with-right-button` swaps it.
* A pen moves, resizes and opens the window menu too (mutter 49.1). An app asks with the serial of the tip or of a button
  of the pen, while something of it is pressed: `meta_wayland_seat_get_grab_info` in `src/wayland/meta-wayland-seat.c` asks
  touch, the pointer and then the tablets, and `meta_wayland_tablet_tool_get_grab_info` in
  `src/wayland/meta-wayland-tablet-tool.c` knows `down_serial` and `button_serial`. Super and a press does the same as with a
  mouse, since `meta_window_handle_ungrabbed_event` in `src/core/window.c` takes any `CLUTTER_BUTTON_PRESS`, a pen's as well.
* **Tile zones.** The pointer decides, not the window. Within 48 px of the left or right edge of the work area:
  half tile. Between the top of the monitor and the top of the work area (in the panel): maximise. An edge shared
  with another monitor has the zone too, so a window that crosses slowly shows a preview
  (`update_move_maybe_tile`).
* **Preview.** It appears after 200 ms in the zone (`TILE_PREVIEW_TIMEOUT_MS`) and grows from the window to the
  target in 250 ms, ease-out-quad, while it fades in. It leaves with a 250 ms fade in place. Accent at 50% with a
  1 px accent border, square corners, below the dragged window (`windowManager.js:TilePreview`,
  `css:.tile-preview`). Release inside the zone tiles.
* **Coming loose.** A maximised window follows after 48 px of vertical movement, a tiled one after 48 px on either
  axis (six times the drag threshold). It gets its old size back, with the pointer at the same share of the
  title bar width.
* **Pairs.** A window is tiled to half, or to what the window on the other side leaves free. Resizing one of a
  touching pair resizes the other (mutter `window.c:meta_window_get_tile_fraction_with_mode`).
* There are only halves. No quarters, no thirds, no layout picker.
* Edges resist: 16 px against other windows, 32 px against monitor and screen edges (mutter `edge-resistance.c`).
  Shift snaps to edges.
* Keyboard move and resize step 10 px, 1 px with Ctrl. Escape cancels a move or resize and restores the old frame.
* The invisible resize border is 10 px (`draggable-border-width`).
* Title bar: double click toggles maximised, right click opens the window menu, middle click does nothing. The
  default has only a close button (`button-layout` is `appmenu:close`).

## Alt+Tab

Shots: `alt-tab-*`. `switcherPopup.js` and `altTab.js`.

* Super+Tab and Alt+Tab switch **apps**. The key above Tab switches windows of one app. Window switching without
  grouping exists but has no key by default.
* The popup shows after 150 ms (`POPUP_DELAY_TIMEOUT`), so a fast tap switches with no popup. It fades out in 100 ms
  (`POPUP_FADE_OUT_TIME`) and appears without an animation.
* It opens with the second app selected, or the last with Shift. With one app the first is selected.
* Release of the modifier activates. When there was no modifier to hold, 1500 ms without a key does
  (`NO_MODS_TIMEOUT`).
* Size: list 431 x 153 for 3 apps, tiles 127 x 127 at a pitch of 139, icon 96 (measured, `alt-tab`). List radius
  28, padding 12; tile radius 16. The selected tile is white 20%.
* When the row does not fit, icons step down through 96, 64, 48, 32, 22 (`altTab.js:baseIconSizes`), then the list
  scrolls in 100 ms steps (`POPUP_SCROLL_TIME`).
* An app with several windows has an arrow under its tile. Its window thumbnails (256, `THUMBNAIL_DEFAULT_SIZE`)
  open after 500 ms on the app, or with Down, and fade in 100 ms (`THUMBNAIL_POPUP_TIME`, `THUMBNAIL_FADE_TIME`).
* Same-app switcher: the popup opens with the thumbnails visible and the second window of the current app selected.

| Key in the popup | Does |
| --- | --- |
| Tab, Shift+Tab, Left, Right | next, previous |
| Key above Tab | next window of the selected app |
| Down, Up | into and out of the thumbnails |
| Q | quits the app |
| W, F4 | closes the window, in the thumbnails |
| Escape | cancels, focus stays |

* Hover selects after 200 ms on an app (`APP_ICON_HOVER_TIMEOUT`), and is ignored for 500 ms after a key
  (`DISABLE_HOVER_TIMEOUT`). Click activates, scroll moves, a click outside cancels.
* The app list covers all workspaces. The window switcher covers the current one (`current-workspace-only` in
  `org.gnome.shell.app-switcher` false, in `window-switcher` true).
* Activating an app raises its most recent window only, and switches workspace when that window is elsewhere.
* The popup is on the primary monitor.
* Alt+Escape cycles windows with no popup, with a 5 px accent frame around the target (`css:.cycler-highlight`).
* Ctrl+Alt+Tab moves the keyboard between top bar, dash and windows (`ctrlAltTab.js`).
* Super+P is the same popup for monitors: Mirror, Join Displays, External Only, Built-in Only. It needs
  more than one output, the last two rows need a laptop panel, and it starts at the entry after the current one
  (`switchMonitor.js`, mutter `meta_monitor_manager_can_switch_config`).

## Menus

* **Window menu** (`windowMenu.js`; Alt+Space or right click on the title bar): Take Screenshot, Hide, Restore or Maximize,
  Move, Resize, Always on Top, Always on Visible Workspace, Move to Workspace Left or Right, Move to Monitor (one
  row per neighbour), Close. Rows that cannot work are greyed out. It only fades, and the first row has focus.
* **App menu** (`appMenu.js`; right click in dash or grid): Open Windows, New Window, the app's own actions, Launch
  using Discrete Graphics Card (two GPUs only), Pin to Dash or Unpin, App Details, Quit.

## Keys

Defaults from the mutter and gnome-shell schemas (`org.gnome.desktop.wm.keybindings`, `org.gnome.mutter`,
`org.gnome.shell.keybindings`) and gnome-settings-daemon (media keys). "Workspace" is ws.

| Keys | Action |
| --- | --- |
| Super (tap) | overview; again: app grid |
| Super+A | app grid |
| Super+Alt+Up, Down | next, previous overview state |
| Super+S | quick settings |
| Super+V, Super+M | calendar and messages |
| Super+N | focus the current notification |
| Super+1 to 9 | app n of the dash; with Ctrl a new window |
| Super+Tab, Alt+Tab | switch apps |
| Super or Alt + key above Tab | switch windows of the app |
| Alt+Escape, Alt+F6 | cycle windows, cycle windows of the app |
| Ctrl+Alt+Tab, Ctrl+Alt+Escape | switch, cycle shell regions |
| Super+Up; Super+Down, Alt+F5 | maximise; restore |
| Alt+F10 | toggle maximised |
| Super+Left, Right | tile left, right; again: restore |
| Super+H | minimise |
| Alt+F4, F7, F8 | close, move, resize |
| Alt+Space | window menu |
| Alt+F2 | run dialog |
| Super+Page Up, Page Down; Super+Alt+Left, Right; Ctrl+Alt+Left, Right | switch ws |
| the same with Shift | move the window to that ws |
| Super+Home, End | first, last ws; with Shift the window goes along |
| Super+Shift+arrows | move the window to the monitor in that direction |
| Super+P | monitor layout |
| Super+Space, with Shift | next, previous input source |
| Super+O | lock rotation |
| Print; Alt+Print; Shift+Print | screenshot UI; window now; screen now |
| Ctrl+Alt+Shift+R | screen recording UI |
| Super+L | lock |
| Ctrl+Alt+Delete | log out dialog |
| Super+F1 | help |
| Alt+Super+8, =, - | zoom on or off, in, out |
| Alt+Super+S | screen reader |
| Super+Escape | give the shell its shortcuts back from an app that took them |
| Super+Shift+Escape | stop input capture |
| Ctrl+Alt+F1 to F12 | virtual terminals |
| Volume, brightness, media keys | with OSD; volume step 6%; Shift+brightness: only the monitor under the pointer |

* A Super tap counts only when nothing else was pressed or clicked in between.
* An app may ask for all shortcuts (virtual machines, remote desktops). The user gets a dialog with Deny and Allow
  (`inhibitShortcutsDialog.js`).
* The set that works depends on the state: each binding lists the action modes it is allowed in (`Shell.ActionMode`).
  Super+Tab works on the desktop only, Super+S and Super+V also in the overview and in open menus
  (`windowManager.js:691-758`).
