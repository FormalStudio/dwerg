# Dialogs, lock screen, greeter, screenshots, keyboard, accessibility

Units and source names as in [foundation.md](foundation.md).

## Modal dialogs

`modalDialog.js` unless named. Shot: `end-session-dark-1`.

* Centred on the primary monitor. Radius 18, padding 24, spacing 18, text at most 28em wide
  (`css:.modal-dialog`). Buttons share the full width, 12 apart, radius 12, padding 12
  (`css:.modal-dialog-linked-button`).
* Opens and closes in 100 ms, ease-out-quad, opacity only (`OPEN_AND_CLOSE_TIME`).
* The rest of every monitor dims with a radial vignette: brightness 0.5, sharpness 0.7 (`lightbox.js:VIGNETTE_*`).
* It grabs all input. Escape is the cancel button, Enter the default one. When a dialog cannot get the grab, it
  does not open.

| Dialog | Where | Content and rules |
| --- | --- | --- |
| Log out, power off, restart | `endSessionDialog.js` | 400 x 208 with two buttons of 170 x 43 (measured, `end-session`). Counts down from the time the session manager gives, 60 s in stock GNOME, and then goes ahead. Lists apps that block the logout (icon 64) and up to 5 other sessions. Offers pending updates as a check box, with a warning on battery below 30%. Holding Alt changes Restart into Boot Options |
| Run a command | `runDialog.js` | 24em, one entry. Tab completes, Up and Down go through history, Ctrl+Enter runs in a terminal. A path opens in its default app. An error replaces the hint and the dialog stays open |
| Authentication (polkit) | `components/polkitAgent.js` | avatar 96, name, password entry, Cancel and Authenticate. A wrong password shakes the entry and shows "Sorry, that didn't work. Please try again.". Picks the current user when that one is an administrator, else root, else the first |
| Keyring | `components/keyring.js` | title, text, password and (for a new keyring) confirm entry, caps lock warning, optional check box; labels come from the caller (`Shell.KeyringPrompt`) |
| Network secrets | `components/networkAgent.js` | Wi-Fi, 802.1X, mobile PIN, VPN. A request the user did not start arrives as a notification first |
| Mount password, processes in use | `shellMountOperation.js` | password with "Remember Password", and hidden, system and PIM fields for encrypted volumes |
| Location, shortcut inhibition | `status/location.js`, `inhibitShortcutsDialog.js` | Deny Access or Grant Access; Deny or Allow |

* Wrong password feedback everywhere: the entry moves 6 px sideways, 65 ms per move, 3 times
  (`misc/animationUtils.js:wiggle`).
* On the lock screen and in the greeter only the network and polkit agents run (`sessionMode.js`). A keyring prompt
  there is refused.

## Lock screen

Shots: `lock-*`. `screenShield.js` (S) and `unlockDialog.js` (U). The hint is shown at once in the shots.

* **Idle.** After `idle-delay` (300 s) the screen fades to black over 10 s (`S:STANDARD_FADE_TIME`). Any input in that
  time brings it back unlocked. Then the lock follows, `lock-delay` (0) later, never sooner than the 10 s fade.
* **Super+L or suspend.** The curtain slides down from the top in 250 ms, ease-out-quad, then the screen
  goes black in 300 ms (`S:MANUAL_FADE_TIME`).
* **Clock.** Wallpaper with blur 90 and brightness 0.65 on every monitor (`U:BLUR_RADIUS`, `BLUR_BRIGHTNESS`). The
  clock is on the primary monitor only: 274 x 118 at y 405, date at 552, hint at 643 (measured, `lock`).
* The hint "Click or press a key" (or "Swipe up" on touch) fades in after 4 s (`U:HINT_TIMEOUT`).
* **To the prompt.** Any key, click, scroll or swipe up. A typed character is the first one of the password, so
  nothing is lost. 300 ms, ease-out-quad (`U:CROSSFADE_TIME`): the clock moves 200 px and shrinks to scale 0.3
  while it fades, and the prompt does the reverse (`FADE_OUT_TRANSLATION`, `FADE_OUT_SCALE`). A swipe drives the same value.
* Escape goes back. So does 120 s without input (`U:IDLE_TIMEOUT`).
* **Prompt.** 30em wide: avatar, name, entry, message. Fingerprint and smart card work beside the password.
* **Notifications** are listed under the clock, 29em wide, one per app with a count. Text only when the app's
  settings allow it (`show-in-lock-screen`, `details-in-lock-screen`).
* **Switch user** is a 64 circle in the bottom right corner (measured), when there is more than one user.
* The bar has accessibility, input source and quick settings. Settings and the lock button are hidden there (`misc/systemActions.js:_updateLockScreen`).
* **Unlock.** The curtain slides up in 250 ms. With reduced motion it fades.
* When the shell crashes while locked, it starts locked again (`S:lockIfWasLocked`).

## Greeter

`js/gdm/`. Not in the shots: it needs GDM.

* User list 25em wide in the centre, one row per user with avatar and a mark when logged in, then "Not listed?".
  The logo is at the bottom.
* List to prompt and back: 250 ms fade, ease-out-quad; the list scrolls in 500 ms (`loginDialog.js:_FADE_ANIMATION_TIME`,
  `_SCROLL_ANIMATION_TIME`).
* The gear button lists the sessions, and there is a second menu for the login method when there are several.
* Messages stay 48 ms per character, at least 2000 ms (`userVerifier.js`).
* On success the prompt fades, and the session appears out of a 1000 ms fade, ease-in-quad.
* A user who is logged in elsewhere gets a dialog that waits 60 s (`conflictingSessionDialog.js`).
* The session starts in the overview. The greeter's own bar slides in from above in 500 ms, ease-out-quad
  (`layout.js:_startupAnimationGreeter`, `_startupAnimationSession`).

## Screenshot and recording

Shot: `screenshot-ui-dark-1`. `screenshot.js`.

* Print freezes the screen at that moment, pointer included, and shows the UI over the still image. That is what
  makes open menus capturable.
* Panel 329 x 168 (measured), radius 32, at the bottom of the primary monitor: Selection, Screen, Window (89 x 76, radius 14);
  photo or video switch; capture button (ring of 48 around a disc of 32); pointer toggle. Close button of 48 at the corner.
* **Selection** starts as a centred quarter of the monitor (480 x 270) and is remembered while the session lasts.
  Handles of 24 at the corners, everything outside at 50% black. The panel fades while a drag is under it.
* **Screen** picks a monitor. **Window** shows the picker of the overview with one window chosen.
* UI transitions take 200 ms. The flash is white, 500 ms, ease-out-quad (`FLASHSPOT_ANIMATION_OUT_TIME`), with a sound.
* The picture goes to the clipboard and to `Pictures/Screenshots`, and a notification offers "Show in Files".

| Key | Does |
| --- | --- |
| S, C, W | selection, screen, window |
| V, P | video, pointer |
| R | reset the selection |
| Enter, Space, Ctrl+C | capture |
| arrows | in selection mode move one side by 5 px, 1 px with Ctrl, to the screen edge with Shift; with Alt they move the whole area; in the other modes they move the choice |
| Escape | close |

* **Recording:** whole screen or selection, no window. 30 fps, H.264 in MP4 with a hardware encoder first, WebM as
  the fallback (`js/dbusServices/screencast/`). No sound. Saved to `Videos/Screencasts`. The bar shows the red pill with
  the time, and a click on it stops.

## On-screen keyboard

`keyboard.js`.

* Shows when a text field gets focus by touch, or by an edge swipe from the bottom. Always when the
  accessibility setting is on.
* Height: a third of the monitor in landscape, a quarter in portrait, at most half. 150 ms up (ease-out-quad) and down
  (ease-in-quad) (`KEYBOARD_ANIMATION_TIME`).
* The focused window moves up when the keyboard would cover its caret.
* Key 16 pt, radius 0.546em. Long press opens variants. Backspace repeats and deletes words after 50 repeats.
* A row above the keys has suggestions from ibus. An emoji page has categories and swiping pages.
* Layouts are JSON files per XKB layout (`data/osk-layouts`).

## Input sources

`status/keyboard.js`. The bar item appears with 2 or more sources.

* Super+Space: a switcher like Alt+Tab, tiles of 96 with the short name at 34 pt, in most recently used order.
* The menu lists the sources, input method properties and Show Keyboard Layout. A source can be kept per window
  (`per-window`).
* The candidate popup of an input method follows the caret, radius 12, at most 16 rows (`ibusCandidatePopup.js`).

## Accessibility

* The bar menu is hidden until a feature is on or the setting `always-show-universal-access-status` is
  (`status/accessibility.js`). Rows: High Contrast, Zoom, Large Text, Screen Reader, Screen Keyboard, Visual Alerts, Sticky
  Keys, Slow Keys, Bounce Keys, Mouse Keys, Accessibility Settings.
* High contrast has its own style sheet, `gnome-shell-high-contrast.css`, with borders on every control.
* Large text sets the text scale to 1.25. Everything in `em` grows.
* Shift 5 times or 8 s turns sticky or slow keys on, after a dialog (`kbdA11yDialog.js`).
* The magnifier can fill the screen or a part, follow pointer, focus and caret, and invert or change contrast
  (`magnifier.js`). Dwell click draws a 60 px pie timer (`pointerA11yTimeout.js`).

## Notifications the shell makes itself

* Removable drives: a notification with the actions the apps offer; it expires after 10 s for autorun
  (`components/autorunManager.js`).
* "... is ready" for a window that asked for focus (`windowAttentionHandler.js`).
* Low battery, updates and disk space come from other services over the normal notification interface.
