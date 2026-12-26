# Top bar, menus, notifications and OSD

Units and source names as in [foundation.md](foundation.md). "Measured" means the logical geometry in
[geometry.json](geometry.json), taken in the scene that is named.

## Top bar

Shots: `topbar-notification-*`.

* 32 high on the primary monitor only, bold, tabular figures (`css:#panel` 2.2em; measured 1920 x 32).
* Black in dark. `#fafafb` in light, with a 0.5 px line of text colour at 10% at the bottom.
  Transparent in the overview, on the lock screen and in the greeter, with a 250 ms cross-fade
  (`sass:_panel.scss`).
* Left: Activities. Centre: clock. Right: recording, sharing, dwell click, accessibility, input source, quick
  settings (`sessionMode.js`, mode `user`). The lock screen has no left or centre item, the greeter keeps the
  clock and drops accessibility from the right.
* A button is a pill inside a 3 px transparent border, so the hover fill is 26 high. Side padding is 12, minimum 6.
* Drag something over a button for 250 ms and it opens (`panel.js:BUTTON_DND_ACTIVATION_TIMEOUT`).
* Status icons are 16 with 4 on each side (measured: 24 pitch plus 4 between groups, `notification`).
* Order of the quick settings icons: remote access, camera, microphone, location, brightness, Thunderbolt, night
  light, network, dark style, do not disturb, keyboard backlight, Bluetooth, airplane, rotation, volume, unsafe
  mode, power profile, battery (`panel.js:QuickSettings`).
* A screen recording shows a red pill (`#c01c28`) with a timer that stops it when clicked. Screen sharing and
  other privacy icons are orange, `#ff7800` in dark and `#e66100` in light (`sass:_panel.scss`).

**Activities button.** A row of dots, one per workspace (`panel.js:WorkspaceIndicators`).

* Dots are 8 high, 5 apart. Inactive ones are scaled to 0.75 at 50% opacity (`INACTIVE_WORKSPACE_DOT_SCALE`).
* The active one is a bar 3.625 times as wide with up to 2 workspaces, 3.25 with up to 5, 2.75 with more
  (measured 29 x 8 with 2).
* Width and opacity follow the workspace position, so they track a swipe. New dots grow in 500 ms, ease-out-cubic.
* Click toggles the overview. Scroll switches workspaces, one step per 150 ms
  (`windowManager.js:SCROLL_TIMEOUT_TIME`).

**Clock.** Date and time, plus a dot when there are unread notifications and do not disturb is off
(`dateMenu.js:MessagesIndicator`). The clock stays centred: an empty pad as wide as the dot sits on the other
side (`dateMenu.js:DateMenuButton`). The dot is 8 wide, 19 after the text, and the button is 18 wider at each side for it
(measured in `clock-dot`).

**Hot corner** (`layout.js:HotCorner`, `PressureBarrier`).

* The top left corner of the primary monitor, and of every other monitor with no neighbour to the left of or
  above that corner (`layout.js:_updateHotCorners`).
* It needs 100 px of push within 1000 ms (`HOT_CORNER_PRESSURE_THRESHOLD`, `_TIMEOUT`). One event counts for at
  most 15 px, unless it is 100 px on its own. Movement along the edge more than across it does not count.
* It fires once, then waits until the pointer leaves.
* Ignored while a window is full screen, unless the overview is already open.
* Three ripples of 52 px, white 20%: 830 ms from scale 0.25 to 1.5, then 1000 ms after 50 ms to 1.25, then
  1000 ms after 350 ms to 1. Scale is ease-out-quad and opacity ease-in-quad (`ripples.js:playAnimation`).
* A second toggle within 0.5 s is ignored (`overview.js:OVERVIEW_ACTIVATION_TIMEOUT`).

## Menus

* A menu hangs 6 below its button and at least 6 from the screen edge (`css:.popup-menu-boxpointer -arrow-rise`;
  measured 38 from the top and 6 from the right, `quick-settings`). There is no visible arrow.
* Open and close: 150 ms ease-out-quad, opacity, scale 0.96 to 1 and a slide of 6 from the button
  (`boxpointer.js:open`). Context menus only fade.
* Input to the menu is blocked until the open animation ends; keys work at once (`boxpointer.js:open`).
* Rows: padding 9 x 12, radius 12, minimum menu width 15em. Submenus open in place with ease-out-expo
  (`popupMenu.js:PopupSubMenu`).
* Sliding the pointer to another panel button while a menu is open switches menus without the animation.
* Escape or a click outside closes. The click that closes is not passed to the window.

## Quick settings

Shots: `quick-settings-*`, `quick-settings-menu-dark-1`. Headless monitors have no backlight or gamma table, so
the script forces the brightness slider and the night light tile on.

* Two columns of tiles, 176 x 48 each, 12 apart, padding 18, radius 36: 402 wide in all (measured).
* Tile: icon 16, 15 from the left, 9 to the text. Title bold, optional subtitle in caption size.
* A tile with a menu is split by a 1 px line, with a 36 wide arrow part. The arrow part of an active tile is
  the accent mixed with 15% white.
* Rows from the top (`panel.js:QuickSettings`):
  1. Battery percentage (opens power settings), then screenshot, settings, lock and power. Round buttons of 38,
     12 apart.
  2. Volume, microphone (only while an app records), brightness (with a slider per monitor in its menu). Rows of 28 with 12 between.
  3. Tiles, then the background apps row across both columns.

| Tile | Click | Menu |
| --- | --- | --- |
| Wired, Wi-Fi, mobile, Bluetooth tether, VPN | toggle | connections; Wi-Fi shows the 8 best networks (`network.js:MAX_VISIBLE_NETWORKS`), known first, then by strength, and rescans every 15 s while open (`WIFI_SCAN_FREQUENCY`) |
| Bluetooth | toggle | paired devices, connect or disconnect in place |
| Power mode | switches between balanced and the last other profile | all profiles, when there are more than 2 |
| Night light, dark style, do not disturb, airplane, rotation | toggle | none |
| Keyboard | toggle | off, low, high buttons, or a slider when the hardware has more steps |
| Camera, remote access, Thunderbolt, location | shown only in use | none |
| Accessibility tiles | hidden until set to show | none |

* A tile whose hardware is absent is hidden, and the ones after it move up.
* Volume: each change plays a sound, unless audio is already playing on that output. The arrow with the output
  list appears with more than one device (`volume.js:menuEnabled`). Muting keeps the level. Unmuting from 0 goes to
  25% (`UNMUTE_DEFAULT_VOLUME`). Over 100% needs a setting and draws the excess in red.
* Slider: scroll or arrow step 2%, snaps within 4% of a mark (`slider.js:SLIDER_SCROLL_STEP`, `SNAP_THRESHOLD`).
  Track 4 high, handle radius 8 (`css:.slider`).
* **Submenu:** a card of radius 24 opens under its row and pushes the rest down. Height grows in 200 ms, then the
  content fades in over 200 ms; closing is the reverse. A reversed animation takes time in proportion to the
  distance left (`quickSettings.js:480,510`). Everything outside the card dims to brightness -0.4 in 400 ms
  (`DIM_BRIGHTNESS`, `POPUP_ANIMATION_TIME`). One submenu at a time.
* Submenu header: icon 24 in a circle of 42 (accent when active), title 15 pt bold.
* Power menu: Suspend, Restart, Power Off, a separator, Log Out, Switch User. Entries that are not possible are
  hidden (`status/system.js:ShutdownItem`).
* Background apps: sandboxed apps that run without a window, each with a close button
  (`status/backgroundApps.js`).

## Calendar and message list

Shots: `calendar-*`. 754 x 497, centred under the clock (measured).

* Left: messages, 29em wide (measured 432 with borders), then Clear at the bottom. Right: today button, month,
  events, world clocks, weather. A 1 px line separates them.
* Day cell 36 in a 40 grid, round. Today is filled with the accent. Weekend days use dimmed text, days of other
  months are regular weight at 50%. Week numbers are off by default.
* Scroll changes the month, one per notch. The menu always opens on today
  (`calendar.js`, `dateMenu.js`).
* A day with events has a dot. The events card lists them, or "No Events".
* World clocks appear when Clocks is installed, weather when Weather is. Weather shows 5 forecasts
  (`dateMenu.js:MAX_FORECASTS`).
* Messages group by app. A group shows at most 3 stacked cards, each 6 narrower per side and 10 lower, with the
  offset divided by 1.4 per level (`messageList.js:MAX_VISIBLE_STACKED_MESSAGES`, `WIDTH_OFFSET_STACKED`,
  `HEIGHT_OFFSET_STACKED`). Click expands the group in 200 ms, ease-out-quad.
* Measured with notifications that came over the bus (`calendar-groups`, `calendar-expanded`): cards 413 wide and
  102 high with one line of text, 108 with a picture, 12 apart. The second and the third card of a stack show 10
  and 7 of themselves, in `#45454a` and `#3f3f44` on dark, `#f4f4f5` and `#eaeaeb` on light, where the front one is
  `#54545a` and `#fbfbfc`. The front card of a stack has only the close button.
* An open group has its app's name over it, 20 px bold in a row of 32 with 6 below, and a round button of 32 that
  folds it. All other cards are 40% on their way to the colour of the popup. The popup grows with its list.
* The notification icon of 16 px is drawn without its colours.
* Media players are cards on top, with art, title, artist, previous, play and next.
* A message is added and removed in 100 ms with scale and opacity (`MESSAGE_ANIMATION_TIME`). Clear removes them
  one after the other. Delete or Backspace removes the focused one.
* With nothing to show: a 96 px bell and "No Notifications".

## Notification banner

Shots: `topbar-notification-*`. The shot uses critical urgency: that is the expanded form with the buttons
visible. A normal banner starts collapsed with one line of body text.

Measured in `banner`, `banner-expanded` and `banner-picture`, with notifications that came over the bus:

| What | Height | From the card's corner |
| --- | --- | --- |
| One line of text | 102 | icon at 13, 16; name at 35, 14; title at 13, 47; text at 13, 70 with lines of 19 |
| With a picture of 48 | 108 | picture at 13, 47; title and text begin at 73 |
| With buttons under one line | 141 | buttons 31 high, 11 from the edges and from the bottom, 8 apart |
| Expanded, three lines and buttons | 179 | |

The close button is 28 wide, at 475, 10. There is no button that expands a banner: the pointer on it does.

* Centred at the top of the primary monitor, 4 below the bar, 513 wide, at least 64 high, radius 16 (measured;
  `css:.notification-banner`).
* Header: app icon 16, app name bold, relative time, expand and close buttons of 28. Then title, body, buttons.
* Expanded: up to 6 lines of body and 3 buttons (`messageList.js:DEFAULT_EXPAND_LINES`,
  `MAX_NOTIFICATION_BUTTONS`). Title is cut at 150 characters and body at 850.
* In and out: 200 ms. Position and scale 0.9 to 1 use ease-out-back, opacity ease-out-quad
  (`messageTray.js:ANIMATION_TIME`).
* It stays 4000 ms (`NOTIFICATION_TIMEOUT`). If the user has been idle for 1000 ms when it appears, the clock
  starts after their next input, so a banner is not missed.
* Hover expands it and holds it. After the pointer leaves it goes in 200 ms (`HIDE_TIMEOUT`). A pointer that is
  still within 20 px then extends that once (`MOUSE_LEFT_ACTOR_THRESHOLD`).
* A banner that appears under the pointer does not expand. The pointer has to leave and come back, and gets
  600 ms for that (`LONGER_HIDE_TIMEOUT`).

| Urgency | Banner | Do not disturb | Full screen on the primary monitor |
| --- | --- | --- | --- |
| Low | no, list only | list only | list only |
| Normal, high | yes, high goes first in the queue | list only | waits in the queue until full screen ends |
| Critical | yes, expanded, stays until answered | shown | shown |

* The queue holds 3, the visible banner included. When it is full a new one gets no banner, only the dot by the
  clock; critical ones still queue. An app keeps its last 10 (`MAX_NOTIFICATIONS_IN_QUEUE`,
  `MAX_NOTIFICATIONS_PER_SOURCE`).
* A notification that replaces a visible one updates in place and restarts the timer.
* **When the sender leaves the bus** (`dev/gnome-shots dark-1-senders`): everything of a program with a known
  `desktop-entry` is taken back at once, with or without buttons, resident or not. What comes from a program without
  one stays, also with buttons that nobody hears any more. A transient one goes with its banner either way.
* Super+N expands the current banner and gives it the keyboard (`focus-active-notification`).

## OSD

Shots: `osd-*`.

* A pill at the bottom centre, 4em (59) above the edge, on every monitor for volume, on the affected one for
  brightness (measured 248 x 63, `osd`).
* Icon 32, optional bold label, bar 6 high and at least 160 wide (`css:.osd-window .level`).
* Fades in 100 ms and hides 1500 ms after the last change. A repeat keeps the window and moves the bar in 100 ms
  (`osdWindow.js:FADE_TIME`, `HIDE_TIMEOUT`, `LEVEL_ANIMATION_TIME`).
* The workspace switcher is the same pill with dots. It shows for 600 ms and fades in 100 ms
  (`workspaceSwitcherPopup.js`). It does not appear for swipes.
