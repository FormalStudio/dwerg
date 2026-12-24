# Touchpad, gestures, scrolling and pointer

What GNOME Shell 51.2, Mutter 51.2 and libinput 1.33.1 do with a touchpad, as facts. [overview.md](overview.md#gestures) has the short
version of the swipe rules; this file has the rest, and three corrections to it. Files are under `gnome-shell/js/ui/` unless a path
says otherwise. "px" is the unit of an unaccelerated libinput delta, which is not a pixel of the screen
([physical distance](#physical-distance)).

GTK's numbers come from its `main` branch on 2026-12-24, not from a release.

## Who does what

| Layer | Does |
| --- | --- |
| libinput | tells swipe, pinch, hold, scroll and tap apart; acceleration; palms; disable while typing |
| Mutter | applies the settings, forwards gestures to the shell first and then to the window under the pointer |
| GNOME Shell | three-finger swipes, two-finger workspace switching in the overview, Super+scroll |
| the app's toolkit | two-finger scrolling, kinetic scrolling, pinch to zoom |

## Three-finger swipes

`swipeTracker.js`. One `SwipeTracker` per thing that can be swiped; each owns a direction and the shell states it works in.

| Tracker | Direction | Works in | One step |
| --- | --- | --- | --- |
| Overview, `overview.js` | vertical | desktop, overview | 300 px |
| Workspaces, `workspaceAnimation.js:WorkspaceAnimationController` | horizontal | desktop | 400 px |
| Workspaces in the overview, `workspacesView.js` | horizontal | overview | 400 px |
| App grid pages, `appDisplay.js` | horizontal | app grid | 400 px |

### Recognising one

* **Fingers.** Three or more. Four fingers do the same as three (`TouchpadSwipeGesture._handleEvent`, `GESTURE_FINGER_COUNT` 3).
  Before that, libinput has decided that it is a swipe: `tp_gesture_detect_motion_gestures` in `evdev-mt-touchpad-gestures.c` waits until
  fingers have moved 1.5 mm, plus 0.5 mm for each finger over two, in one direction. Two fingers in one direction are a scroll. Different
  directions are a pinch.
* **Direction lock.** The shell adds up the movement until it is 16 px long (`DRAG_THRESHOLD_DISTANCE`), then takes the axis with the larger
  part; a tie is vertical. Those 16 px are thrown away: progress starts at zero after them. A swipe on the wrong axis is ignored until
  all fingers have lifted. There is no way to go from a workspace swipe into the overview without lifting.
* **Natural scrolling** flips the sign. It is the only touchpad setting the tracker reads.

### While the fingers move

* Progress grows by the delta divided by 300 (vertical, `TOUCHPAD_BASE_HEIGHT`) or 400 (horizontal, `TOUCHPAD_BASE_WIDTH`). No smoothing,
  no acceleration, no resistance at the ends: it stops there (`_updateGesture`).
* **How far one swipe goes** (`_getBounds`): one snap point to either side of where it began. From the desktop, a swipe up can end in the
  window picker and not in the app grid. If it begins between two points, because it caught an animation, the limits are one beyond
  each of the two.
* The overview's own workspace tracker is the exception: `allowLongSwipes` lets one swipe cross any number of workspaces.
* **Displays.** All of them move together, each by the same fraction (`updateSwipeForMonitor`). When workspaces are on the primary
  display only, a swipe with the pointer on another display does nothing. The overview has one state for all displays.

### Release

1. **Speed.** The sum of the deltas over their time span, from the events of the last 150 ms (`EventHistory.calculateVelocity`,
   `EVENT_HISTORY_THRESHOLD_MS`).
2. **Slow, below 0.6 px/ms** (`VELOCITY_THRESHOLD_TOUCHPAD`; 0.3 on a touch screen): the nearest snap point.
3. **Fast.** The end is projected ahead of the finger (`_getEndProgress`). With s = 0.997 / 0.003 / 1000 = 0.332 and speed v, the
   projection adds v·s up to v = 2. Above that it adds 2s + 0.35(x² − c²), where c = s / 0.7 and x = v − 2 + c. On a touch screen the
   deceleration is 0.998, so s = 0.499.
4. The nearest snap point to the projection wins, with one exception: when that would be the point the swipe began at, the next one in the
   direction of movement is taken (`_findPointForProjection`). So **any release above 0.6 px/ms changes the workspace**, however short the
   swipe was.
5. **Duration** (`_endGesture`): the remaining distance over the speed, times 3 (`DURATION_MULTIPLIER`), from 100 to 400 ms. The upper
   limit is multiplied by log2(1 + points crossed). When the finger was going the other way, the speed counts as 0.002 steps per ms.
6. The curve is ease-out-cubic, set by each caller. Its slope at the start is 3, which is why the factor is 3: the picture leaves
   at the finger's speed, unless the 100 or 400 ms limit changed the duration.

The projection compares units that do not match: v is in px/ms and the result is added to a progress in steps, without dividing by the 300 or
400. It works because of the limit in "how far one swipe goes". Where long swipes are allowed it makes strong flings run far.

| Released at | v | GNOME's code gives |
| --- | --- | --- |
| 45% of a step | 0.4 | back, in 400 ms |
| 55% of a step | 0.4 | on, in 400 ms |
| 10% of a step | 1 | on, in 400 ms |
| 60% of a step | 3 | on, in 160 ms |
| 20%, long swipes | 1, 4, 8 | 1st, 3rd, 8th workspace, in 400, 800, 1170 ms |

**A held swipe still flings.** `EventHistory.trim` looks for the first event inside the 150 ms and removes what came before it. When no
event is inside, `findIndex` gives −1 and nothing is removed. A finger that rests longer than 150 ms before lifting therefore keeps the speed
it had before the rest. Swipe fast to 25%, hold still for 160 ms, lift: GNOME goes to the next workspace. Rest exactly 150 ms and it goes back.
Dwerg drops old events for real, so a rest counts as standing still.

### Cancelling and interrupting

* **On a touchpad a cancelled swipe is a normal release.** `_handleEvent` treats libinput's `END` and `CANCEL` alike. Only a touch
  screen pan returns to where it began (`_cancelPanGesture`). `overview.md` says both return.
* **A swipe catches the end of another swipe**, at the value that is on the screen, and an overview animation
  (`overviewControls.js:gestureBegin`, `workspaceAnimation.js:_switchWorkspaceBegin`). The speed of the caught motion is lost.
* **It does not catch a workspace switch started by a key.** `WorkspaceAnimationController.animateSwitch` turns the tracker off
  for its 250 ms (`windowManager.js:WINDOW_ANIMATION_TIME`). `overview.md` and the parity test in `features.md` say any animation can be caught.
  Dwerg does what they say, which is better than GNOME.
* A workspace becomes the active one when its animation has ended, not when the finger lifts (`_switchWorkspaceEnd`). Keys typed in up to 400 ms
  after the release still go to the old workspace's window. Dwerg activates on release.
* If the shell state changes, or the tracker is turned off, during a swipe, it ends at once with duration 0 (`_interrupt`).

### Physical distance

The base distances do not know the size of the touchpad; a comment in `swipeTracker.js` says they should. They are still the same length on every pad, because
libinput scales deltas to 1000 dpi first. `filter-touchpad.c:touchpad_constant_filter` then multiplies by 0.9 × 0.2968
(`TP_MAGIC_SLOWDOWN`).

| | px | On the pad |
| --- | --- | --- |
| Direction lock | 16 | 1.5 mm |
| Overview, one step | 300 | 28.5 mm |
| Workspace, one step | 400 | 38.0 mm |
| Fast release | 0.6 px/ms | 57 mm/s |

A small pad needs the same finger travel as a large one. **The flat acceleration profile breaks this.** There, gestures and scrolling
go through the same factor as the pointer (`filter-touchpad-flat.c:accelerator_filter_constant_touchpad_flat`), so the pointer speed setting
changes how far one has to swipe.

## Two-finger scrolling as a gesture

`swipeTracker.js:ScrollGesture`. In the overview, two fingers sideways switch workspaces and app grid pages with the same rules as three. On the desktop it
needs Super. Deltas are multiplied by 10 (`SCROLL_MULTIPLIER`), because Mutter divides them by 10 before
(`mutter/src/backends/native/meta-seat-impl.c`, `notify_scroll`). The modifier only has to be down at the start.

A mouse wheel moves one workspace per notch and not more than one per 150 ms (`windowManager.js:handleWorkspaceScroll`,
`SCROLL_TIMEOUT_TIME`).

## Pinch, hold and touch

* **The shell uses neither pinch nor hold.** Both go to the app under the pointer through `pointer-gestures`
  (`mutter/src/wayland/meta-wayland-pointer-gesture-*.c`), and end when the pointer moves to another surface.
* libinput reports a hold after 40 ms for one or two fingers and after 180 ms for more (`tp_gesture_set_hold_timer`). GTK uses it to stop a
  kinetic scroll.
* A change of finger count is accepted after 100 ms (`evdev-mt-touchpad-gestures.c`, `DEFAULT_GESTURE_SWITCH_TIMEOUT`).
* libinput has three-finger drag, with three or four fingers. GNOME has no key for it; the request was
  [closed in 2026](https://gitlab.gnome.org/GNOME/gnome-control-center/-/work_items/3351).
* **Touch screens:** three fingers with one step being the display's height, or its width plus 100 px. One finger from the edge
  (`gnome-shell/src/shell-edge-drag-gesture.c`; in earlier versions `edgeDragAction.js`): it starts within 20 px of the edge and acts after 80 px, unless it has gone
  100 px sideways or is still at the edge after 200 ms. The bottom edge opens the keyboard, the top one leaves fullscreen.

## Scrolling

* **Touchpad scrolling is never accelerated.** `touchpad_scroll_filter` applies the constant 0.9 × 0.2968, whatever the pointer speed is, unless the
  profile is flat.
* **Direction.** Scrolling keeps to one axis until the other has moved enough: `tp_gesture_apply_scroll_constraints` compares slopes, and
  a diagonal movement of more than 5 mm frees both axes for the rest of the gesture.
* **Wheels.** One notch is 10 px in Mutter (`DISCRETE_SCROLL_STEP`), and high-resolution wheels send fractions of it.
* **Kinetic scrolling is each toolkit's own.** Neither libinput nor Mutter does any. GTK takes the speed of the last 150 ms
  (`gtkeventcontrollerscroll.c`) and lets it fall by e^(−4t) (`gtkscrolledwindow.c`, `gtkkineticscrolling.c`). Qt, Chromium and Firefox each have their own, or
  none. That is why the same flick goes a different distance in each app.
* **Units differ as well.** GTK multiplies touchpad deltas by 2.5 (`gtkscrolledwindow.c`, `MAGIC_SCROLL_FACTOR`), others do not.

**Scroll speed.** `org.gnome.desktop.peripherals.touchpad scroll-speed` exists since gsettings-desktop-schemas 51.0 (a number from 0.01 to 100,
default 1). **Nothing reads it**: no line in Mutter 51.2, GNOME Shell 51.2, Settings 51.2.1 or GTK uses it. The merge requests that would do so
([!4952](https://gitlab.gnome.org/GNOME/mutter/-/merge_requests/4952), [!5434](https://gitlab.gnome.org/GNOME/mutter/-/merge_requests/5434)) are open.

## Pointer

| Setting, under `org.gnome.desktop.peripherals` | Default | Does |
| --- | --- | --- |
| `touchpad speed`, `mouse speed` | 0 | −1 to 1. Factor 0.95(s + 1)^2.38 + 0.05: 0.05, 1 and 5.0 at −1, 0 and 1 (`filter-touchpad.c:speed_factor`) |
| `touchpad accel-profile`, `mouse accel-profile` | `default` | `flat` or `adaptive`. The device's own default is adaptive |
| `touchpad click-method` | `fingers` | `areas` divides the bottom of the pad into buttons |
| `touchpad tap-to-click` | true | one, two, three fingers: left, right, middle |
| `touchpad tap-and-drag` | true | tap, then touch and move |
| `touchpad tap-and-drag-lock` | false | the drag survives a short lift |
| `touchpad disable-while-typing` | true | |
| `touchpad disable-while-typing-timeout` | 500 | 100 to 5000 ms |
| `touchpad natural-scroll`, `mouse natural-scroll` | true, false | |
| `touchpad two-finger-scrolling-enabled`, `edge-scrolling-enabled` | true, false | |
| `touchpad send-events` | `enabled` | also off, or off while a mouse is connected |
| `touchpad middle-click-emulation` | false | |

* **The adaptive curve** of a touchpad (`filter-touchpad.c:touchpad_accel_profile_linear`), before the speed setting: 0.3 at rest, rising to 0.9 at 6 mm/s, 0.9 up to
  130 mm/s, then 1.17 at 200, 1.88 at 300 and 4.8 from 520 mm/s on.
* **Tapping** (`evdev-mt-touchpad-tap.c`): lifted within 180 ms, moved less than 1.3 mm. A drag may start for 160 ms after it, and 20 ms more for each finger.
  With drag lock a lift of up to 300 ms does not end it.
* **Clicking with fingers:** two fingers count as a right click when they are within 40 × 30 mm (`evdev-mt-touchpad-buttons.c`).
* **While typing** (`evdev-mt-touchpad.c:tp_keyboard_event`): the pad is off for 200 ms after the first key and for the configured time after the ones that
  follow. Modifiers alone do not count. A gesture that is already going on continues.
* **Palms:** a touch that starts in the outer 8 mm at the left or right edge (at most 8% of the width, on pads of 70 mm and wider) is ignored
  until it leaves there within 200 ms. Pads taller than 55 mm have a strip at the top as well. Apple's pads use touch size instead.

## What people miss

| Asked for | Votes | In Dwerg |
| --- | --- | --- |
| Scroll speed: [Settings #379](https://gitlab.gnome.org/GNOME/gnome-control-center/-/work_items/379), [Discourse](https://discourse.gnome.org/t/touchpad-scroll-sensitivity/18097) | 72, open since 2019; 22,857 views | `touchpad.scroll-speed`, and per app |
| Scrolling is too fast in GTK: [gtk #1308](https://gitlab.gnome.org/GNOME/gtk/-/work_items/1308) | 37 | the same |
| Gestures in two directions at once: [shell #3615](https://gitlab.gnome.org/GNOME/gnome-shell/-/work_items/3615) | 23 | no setting. The second axis would need a layout of workspaces that has one |
| A swipe for notifications: [shell #3975](https://gitlab.gnome.org/GNOME/gnome-shell/-/work_items/3975) | 14 | an action any gesture can have |
| Three-finger drag: [Settings #3351](https://gitlab.gnome.org/GNOME/gnome-control-center/-/work_items/3351) | 13 | `touchpad.three-finger-drag` |
| Mouse acceleration off: [Settings #94](https://gitlab.gnome.org/GNOME/gnome-control-center/-/work_items/94) | 25 | in GNOME's Settings now, and in Dwerg |

## What Dwerg offers

Keys, types and defaults are in [settings.md](../../design/settings.md#touchpad-mouse-and-gestures). The rules behind them:

* **Every gesture has an action:** three or four fingers, up and down or left and right, and a pinch or hold of three or four. The defaults are GNOME's, with
  pinch and hold empty. An action that has a halfway state (overview, workspaces, a popup) follows the finger; others run on release.
* **Which fingers do it.** Three and four are separate entries. Someone who uses three-finger drag gives four fingers the swipes.
* **Sensitivity** is one factor on the distance of a step. The 16 px lock and the 0.6 px/ms stay as they are, since they separate a
  swipe from an accident and not a long one from a short one.
* **Scroll speed** is a factor in the compositor on touchpad deltas before an app sees them. Per device, and per app on top, because the toolkits
  differ. It does not apply to swipes, and does not multiply a wheel's notches. A wheel has its own factor.
* **Flat profile:** the pointer speed is taken out of gesture and scroll deltas again, so a step is always the same length.
* **A plugin can offer an action** for a gesture ([plugins.md](../plugins.md)). It never receives finger positions.

## Checked

On 2026-12-24, by running the source and not only reading it:

* `swipeTracker.js` of 51.2, with GNOME's toolkit replaced by empty stand-ins, fed synthetic swipes at 125 events a second. The table under
  "Release", the held swipe and the one-step limit are its output. The formula in step 3 gives the same end points.
* `touchpad_accel_profile_linear` and `speed_factor` of libinput 1.33.1, compiled alone with the default threshold of 130 mm/s. The values of the
  curve are its output.
* The distances in millimetres, from 25.4 / 1000 / (0.9 × 0.2968) per px. Not measured on a pad.
* Every settings key above was found in the schema files of 51.0.
