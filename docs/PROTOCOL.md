# The role protocol

What each role does, for whoever draws it in the shell and whoever places it in the compositor. The messages are in
[`protocol/dwerg-shell-v1.xml`](../protocol/dwerg-shell-v1.xml), and a request or event named here is described there. The reasons are
in [`ARCHITECTURE.md`](ARCHITECTURE.md), "The role protocol". Measures and motions come from `docs/research/gnome/`.

The shell supplies a picture and a role. The compositor decides where it is, what is behind it, how it opens and who gets the keys.

## Brightness keys

Version 8 sends local brightness keys as `action_on(name, output)` with the display under the pointer at key press.
Earlier versions use `action(name)` and the focused display. All-display keys continue to use `action`.
External monitors need ddcutil and a readable DDC bus for their DRM connector.

## Clipboard history

Version 10 adds `dwerg_input_method_v1.paste`. The shell restores the chosen bytes with
`ext-data-control-v1` on the same connection first. The compositor sends the paste shortcut
only while the original surface still has focus and the popup is open. The selection stays available
for subsequent pastes. The clipboard popup is omitted from screen shares and recordings.

## Night light and colour

Version 11 has the shell say what only D-Bus knows: `set_place` for sunset and sunrise, `set_room_light` with the colour that a
light sensor sees, and `offer_colour_profile` with what colord has for a display, which it knows by the `monitor` event. The compositor keeps the schedule and tells
`night_light(state)`. `skip_night_light` is the tile's "off until tomorrow". It is no setting, so it is forgotten with the compositor.

## Accessibility

Version 11 also tells the shell what the compositor does for other eyes and hands: `zoom(output, level)`, `sticky_keys(on, latched, locked)`,
`key_feedback(kind, way)` and `text_field(state, output, purpose)`. The shell plays the sound for `key_feedback` when `way` is `sound`, since the
compositor has none, and does nothing for `flash`. `sticky_keys` with `on` 0 while the setting is on means that two keys at once turned them off, so
the shell writes the setting. `text_field` says `touched` when the last press was a finger's, which is when an on-screen keyboard comes.
The search entry has the focus whenever the overview opens, so it is `touched` only when the finger was on it.

## Old tray icons

Version 11 has the shell serve X11 programs that dock a window as their icon (`xembed.rs` in `dwerg-services`). `x11(scale)` says that Xwayland runs and how many
points it has for each of the desktop's, or 0. The shell must not connect before that, since a connection starts it. Before a click on such an
icon goes to its program the shell sends `place_x11(panel, x, y)`, and the compositor answers `x11_place(x, y)`: the point in X11's coordinates where the
click is to be. Version 13 has the shell send `x11_icon_clicked(window)` right after it, with the icon's window in X11. The first menu that a program of that icon's
app opens after that, within 5 s and before another press, comes to be at that point, and a window of it that asks for the focus gets it. The click counts for one of
the two and for no other app. Without `x11_icon_clicked`, as for a StatusNotifier item of an app that is no old program, the point is only told.

## Bar menus

Version 8 sends `popup_on(output)` immediately before a popup opens. The shell uses the compositor's choice to
light the right button and follow pointer motion on that display, including when a shortcut opened the menu.

## Screenshots

Version 5 adds `capture_targets(output)` on the desktop. It returns listed, visible windows in front-to-back order as `capture_target` with output-local logical bounds, then `capture_ready(output)`. In the overview the bounds are those of the previews, and right after `frozen` they are the ones in the frozen picture. The locked desktop sends only the terminator. This request gives no access to pixels. The shell uses its existing image-copy access for one frame after Quick Settings closes. The separate `capture_window(window)` request gives the shell an image source for a listed, visible window while unlocked. A frozen window preview and the saved window use that source, leaving out windows above it. Missing images block clicks through to windows underneath. Screen and area captures use the frozen display. App requests keep using the portal.

Version 9 adds `recording_source(output, window)`. Zero selects the output, otherwise only the named window can supply pixels.
The shell requests each video frame through this source with cursor painting. The compositor applies the same privacy
covers as a remote share. If the compositor predates version 9, the shell refuses to record.

With `privacy.hide-now-playing`, which is on by default, video has the bar without what plays. That is every frame of a recording, of a
portal cast and of any other program that copies the display. The compositor leaves out each `bar_item` and `popup` whose name begins with
`now-playing`, with their parts under the notch, and the picture of the panel where the button is: from `now-playing-cover` to `now-playing-spectrum`, with the space that
the shell has around them. The panel's `solid` parts stay, so the background of the bar shows there. The bars say with their parts that
something plays. A still has it all: the screenshot of the shell and the one of the portal. `wlr-screencopy` does not tell a still from
video, so its pictures have none of it. Mirrored displays keep it.

Version 6 adds `frozen(name, output, serial)` for a screenshot shortcut. The compositor draws the display at the key press, including a gesture in progress. The shell asks for that frame with `capture_frozen(serial)` and copies it through the same image-copy protocol. One display image can wait for up to three seconds. Another press on the same display replaces an image that the shell has not asked for, and the new one answers to both serials. Locking or removing the output discards it. A local image cannot be collected during sharing. Quick Settings still closes before its own capture.

## Optional Dwindle provider

Version 7 adds three messages on `dwerg_desktop_v1`. The shell registers an enabled plugin with `layout_provider(id)`. The compositor sends questions only when that ID matches the user's nonempty `tiling.plugin` setting and the workspace uses Dwindle. Registration and settings may arrive in either order. The empty ID unregisters the sender. Destroying the registering desktop object also withdraws its questions. Register again to replace or reload a provider.

`layout_question(serial, count)` asks for a tree over anonymous slots numbered 1 through `count`. The slot list is the current leaves in workspace order. A temporarily absent leaf keeps its slot. Windows outside the tree stay outside it. Empty trees and workspaces with more than 64 windows receive no question. The serial is opaque and belongs to the desktop object that got it. The layout messages expose no window IDs, titles, display metadata or coordinates. Other desktop messages still belong to the trusted shell.

`layout_answer(serial, tree)` supplies up to 3500 UTF-8 bytes of JSON. A positive integer names a leaf. A split is `[axis, share, first, second]`, with integer axis 0 for left and right or 1 for top and bottom. The first child takes a finite share from 0.05 through 0.95. For example, `[0,0.7,1,2]` places slot 1 on the left with 70% of the width. Every slot must appear exactly once within 32 levels including the root. The compositor resolves minimum sizes and rejects a tree that would lose a currently placed tile. There is no field for focus or commands. An empty string reports failure.

Dwindle continues immediately. Each workspace can have one outstanding question. Changes coalesce until the answer or the 100 ms deadline, then only the newest state is eligible. A reply is discarded if its owner, serial, workspace revision or slot list has changed. A valid answer applies once, without generating a question of its own. During a drag, resize, desktop swipe, button or touch hold, or lock, outstanding questions are withdrawn without penalty. Three consecutive late or invalid replies suspend questions for that workspace. A new registration or selection starts fresh. Losing the provider keeps the latest usable arrangement in place.

## Roles

| Role | Output | Shown | Layer, behind it | Keyboard | A press outside |
| --- | --- | --- | --- | --- | --- |
| `panel` | one each | always | panel; nothing | with `set_keyboard` | nothing |
| `bar_item` | one each | always | panel; nothing | none | nothing |
| `dash` | one each | with the overview | overview; dash material | with `set_keyboard` | on empty background it closes the overview |
| `search` | one each | with the overview | overview; nothing | while it is shown | the same |
| `labels` | one each | with the overview | overview; nothing | none | the same |
| `grid_page` | one each | in the app grid | overview; nothing | none | the same |
| `popup` | in use | `open`, a key, a click | popup; popup material, shadow | while open, unless it has an input method | closes it, and goes no further |
| `banner` | primary, at the edge or corner of `notifications.position` | `open` | banner; popup material, shadow | with `set_keyboard` | nothing |
| `osd` | one each | a key, `open` | OSD; popup material | none, and lets the pointer through | nothing |
| `switcher` | primary, or the one with the pointer by `switcher.display` | its key | OSD; popup material, shadow | none: the compositor reads the keys itself | cancels it |
| `dialog` | in use | `open` | dialog; popup material over dimmed outputs, or nothing when it is as large as its output, since something on that is marked in it then | while open, nobody else gets it | nothing: it is modal |
| `window_dialog` | its window's | `open`; its name is the window's number | in the window, over its pictures, which are darkened; popup material, shadow | while its window has the focus | nothing |
| `drag_icon` | in use | during a drag | drag; nothing | none | |
| `lock` | one each | while locked | lock; black | always | |

**Output.** "One each" is a surface for every output, made with that output. "In use" is one surface without an output: the output with the
pointer or, after a key, with the focused window. "Primary" is made with the output that has the `primary` flag, and made again when
that moves.

**The highest one with a claim has the keyboard,** in the order lock, dialog, popup, search, dash, banner, panel, then the
focused window. Letting go or closing gives it back to where it was. The app hears `wl_keyboard.leave`, unless the popup borrows.
A dash that asked for it with `set_keyboard` goes before the search entry until it lets go or the overview closes, so that
Tab leads from the entry to the dash.

**Input region.** A surface takes the pointer inside its frame and corners, cut to its `wl_surface.set_input_region`. With parts, only
picture parts take it. A `solid` part and an area no part covers let it through to what is below.

**Modality.** `dialog` and `lock` keep every key and press from what is under them. `popup` keeps the one press that closes it: a press on another
item of the panel closes the popup and opens that item's. All others let the rest of the desktop work.

## Opening and closing

* `open` takes effect with the next commit, `close` at once. A key or a click on the background opens and closes in the compositor, which
  tells the shell with `opened` or `closed` and the reason.
* **Opened by a reason other than `request`,** the surface shows what was committed last. So a closed popup is always drawn as it
  should open: after `settled(closed)` the shell puts it back to its first page, and it commits when its data changes while it is closed.
* **One popup is open at a time.** Another one closes it with the reason `replaced`, without a gap between them.
* The overview, the lock and a removed output close popups with the reason `desktop`.
* Input reaches a surface from `opened` on. From `closed` on it gets none.
* **A panel is made for every output,** and hidden with its items where `bar.displays` has no bar. It hears `visibility` hidden then and draws
  nothing. When it is to come, because another output is the primary one or may soon be, it hears shown and `update`. Its items hear `update`
  once it has answered, since it says where they are. The bar comes when all have answered with the commit that `ready` announces, in the
  frame in which the other one goes, and after 100 ms with its last picture.
* **A bar that hides** (`bar.hide`) is hidden in the same way, and so it is drawn for nobody. It slides in for a pointer that is pushed
  against its edge, for the overview, for a popup that hangs from it, and while it has the keyboard. No window is kept out of its place.
  What the panel attaches to `bar` stays where the bar was: the signs that somebody is seen, heard or found. The shell keeps it current
  while there is such a sign.
* **At the bottom** (`bar.edge`) the panel hears of no `notch`, and what is anchored to it opens over it. The shell does nothing else for it.
* **A dialog that goes without an answer** goes with `withdraw`. The user may be in the middle of a password, so the next keys go to nobody
  until none came for half a second, and for two seconds at most. A dialog whose process ends does the same.

| Role | What the shell has to commit first | Without it |
| --- | --- | --- |
| `popup`, `banner`, `dialog` | nothing | it opens on the next frame with the last picture |
| `osd` that the shell opens for a key it was told of | the picture, the parts and the track, in the commit that `open` counts from | it stays closed |
| `osd` that a key names itself | the commit that answers `update` with `ready` | after 100 ms it opens with the last picture, and the answer replaces it |
| `switcher` | the same, from 150 ms after the key | it opens on the first frame after the answer; never when the key was let go before that |

Alt+Tab changes the window in the compositor with or without a switcher on the screen.

**There are three switchers,** told apart by their names: the one of windows, `window-layout` for `Super+T`, and `displays` for `Super+P`. The second one goes by
`layout_selected`. The compositor counts through the layouts, takes the arrows and Escape while the keys are held, and lays the windows out
once when they are let go. A shell that makes it only when it is wanted has it open with its first picture, and never after the keys were let go.
A click on a layout in it is `set_workspace_layout`.

The third is the same with `displays_selected` and `set_displays`. The display key of a keyboard opens it with nothing held, so it takes what
is selected 1.5 s after the last press, or at once with Enter. What was chosen is not written into the file. It holds until the settings say
something else of displays or the session ends. The shell says with `set_direction` when its rows go from right to left, and the arrow keys
of both turn round with them.

**A choice for a workspace with a fixed number is written by the shell:** `save_workspace_layout` follows the choice, whichever way it was
made. Until the settings say it, the compositor goes by the choice and not by what the file said before. Where the file cannot be written the
choice lives as long as the workspace. What the user writes there later counts again.

## What is kept ready

* **Kept mapped while closed:** quick settings, calendar, emoji picker, switcher, the panel of Now Playing, and an OSD for each output.
  `ARCHITECTURE.md` has their memory budget.
* **Made when asked:** everything else. `toggle_surface` or a key for a name that does not exist sends `wanted`, and the surface the shell makes
  opens with its first picture. App grid pages and search results are made when `overview` says that it begins to open, and
  destroyed 10 s after it closed.
* A surface without an output is told the scale, the bounds and a configure when another output comes into use while it is closed. A picture of the
  other scale is shown scaled until the new one is there, at the same size on the screen.
* Frame callbacks reach a hidden surface at most ten times a second, and at once when an `update` waits for it.

## Parts

A surface is shown whole, or cut into parts. The shell declares how a part looks at each stop, and the compositor draws every step
between them. **A declared motion costs one commit at its start and none on the way.**

| What moves | Driver | Stops |
| --- | --- | --- |
| Workspace dots in the panel | `workspace` | one for each workspace: the pill long at its own, short at the others |
| The panel's background, and its text where that has another colour in the overview | `overview` | 0 and 1. The second text lies under the first in the picture, and a `frame` part says how high the panel is |
| A banner that expands | `track` | the card with one line in front at 0, all of it at 100, and the `frame` part for the height. All of it is not there at 0, or it would shine through while the banner fades in. At the lower edge the frame grows upwards |
| A submenu that opens in place | `track` | rows below it at 0 and at 1, and the `frame` part for the height |
| The bar of an OSD | `track` | empty at 0, full at 1, and what is louder in a part of its own from 1 on; `set_track` to the volume, with a time of 0 when it opens |
| The title under a window's preview | `hover` | 0 and 1 |
| The title of Now Playing under the notch | `track` | 0 behind the bar, 1 out |
| A long title that scrolls | `track` | `source_x` at 0 and at its end, `fade_left` and `fade_right` for the soft edges |

What cannot be said this way the shell animates itself, with one commit a frame **of that surface only**: a slider under the finger, a
toggle's colour, a spinner, the cards of the message list when one of them leaves. A colour that changes under a pointer is one of these, and lasts 150 ms.

* A press belongs to the part it began on. Positions keep counting from that part until the release, wherever it moves.
* Positions are in the picture, never on the screen. For assistive technology there is `position`, sent at rest.
* All parts of a surface are replaced together, with the commit that has the picture they cut.

**The notch.** A `bar_item` attaches parts to `notch_left`, `notch_right` and `notch_bottom`. On an output without a notch it is as wide as
nothing and in the middle of the bar, so left and right meet. What is attached to `notch_bottom` is drawn behind the bar and comes out
from under it.

**Labels.** One `labels` surface holds the text of all previews of an output. Each part names its window with `target` and follows the
preview through every motion. The surface lies over the dash, the search and the grid, which a title may reach into.

## Children

* **A picture that redraws by itself** (a spectrum, a moving cover) is a desynchronised `wl_subsurface`. It costs no commit of its parent,
  is clipped by the parent's corners and moves with the picture part that its middle lies in.
* **Menus, submenus and tooltips** are `xdg_popup`s with a null parent, handed over with `get_popup` before their first commit. With a grab it is a
  menu: it takes the keyboard, and a press outside closes it and all under it, but not the surface it hangs from. Without one it is a tooltip.
  A menu of a popup that types into the app (below) takes no focus: its keys come through the input method as well, the app keeps its caret and
  what it has open, and a press outside of both closes both. It has them after `give_back` too, until it closes. The compositor moves them all: they grow from the rectangle of their positioner and
  fade, with the springs `open` and `close`, or only fade with reduced motion. One that comes back at the same rectangle while it closes turns
  round. A tooltip takes the place of another of the same surface without a fade, so it does not matter which of the two requests comes first.
* No role is the child of another. A popup belongs to a rectangle in the panel or in a `bar_item` through `set_anchor`.

## Starting an app

The shell asks `xdg_activation_v1` for a token before it starts an app, and gives it to the app. It names the app and no press. A token that
the shell's own client asked for is good without a serial, since the shell starts nothing unless the user asked for it, with a key as well
as with the pointer. Without the global the app starts without a token.

The token of an app that the dash starts also names the dash's surface (`set_surface`), with a click, a key or its menu. The first window
that comes with a token opens on the display of the surface that it names, wherever the pointer is by then. That holds for the token of any
app. Without a token or a surface, or when the surface or its display is gone, it opens on the display with the pointer. What the window asks
for itself, a rule and a place that is restored come before the token.

## Opening from an icon

Any app can bind `dwerg_open_origin_manager_v1` from [dwerg-open-origin-v1.xml](../protocol/dwerg-open-origin-v1.xml).
The caller asks `xdg_activation_v1` for a token with its surface and the serial of the last key or press on it. It calls
`get_origin` with that surface and token, sets the rectangle and gives the same token to the viewer. Only one origin can use
the press. A refused origin gets `done` and leaves activation alone. Only the shell can `prepare` the selected file for the
next Space, so the icon can lift before the key reaches search. An empty rectangle clears that selection.

`set_rectangle` gives the position, size and corner radius in surface coordinates. The compositor clips the picture to the
surface. Send it again after scrolling or changing the selection, or `unset` if the icon is out of sight. The first picture of
the activated window grows from the icon. If it takes more than 1.5 s, the icon goes back and the window opens as usual.
Closing uses the last rectangle without waiting for an answer. The caller destroys the origin on `done`.
See [Quick preview](design/quick-preview.md) for what the viewer and the session bus do.

## Dragging

| Between | How |
| --- | --- |
| Two surfaces of the shell (dash, app grid, folders) | `start_drag` with a `drag_icon`, and `add_drop_target` on both |
| A surface of the shell and a workspace | the same; the compositor tells `over_workspace` |
| The shell and an app, or two apps | `wl_data_device`. There is one drag at a time: one asked for while another is held is refused with `cancelled` |

During a drag the shell gets no pointer events but those of `dwerg_drag_v1`. Drop targets are in the picture and move with their part.
After `dropped` the shell has to answer with `finish`: accepted with the rectangle where the thing now lies, into which the icon flies, or refused, and then it
flies back: to where it was pressed, or to where `set_home` said last that this place is now, since a list can scroll during a drag. When it is there `landed` says so, and the picture that the surface commits next has the thing itself: the icon goes with that very frame. Its shadow comes from the compositor when the shell gives the `drag_icon` its corners with `set_radius`; one without a radius has none, since its
outline is not known. How a carried thing looks and moves is in [`design/drag-and-drop.md`](design/drag-and-drop.md), the same for the shell and for apps.

Between apps `wl_data_device` has one picture and says nothing of where that lay or where it lands. `dwerg_drag_items_v1` (`protocol/dwerg-drag-items-v1.xml`) adds
that, for every app and without a permission. The source gives each thing a surface and the rectangle that it covers, before `start_drag`. The target marks the thing
that takes it with `set_target`, and after the drop names a place for each with `add_place`, or asks for time with `hold`. A place counts as soon as it is there for
each of the pictures; otherwise the compositor waits for 200 ms or for `wl_data_offer.finish`. `returned` and `landed` say that a picture lies where it belongs, and it
goes with the next commit of that surface, or after 100 ms. The middle of every rectangle is brought into the window that names it.

## Typing into an app

Only a `popup` can, after `get_input_method`, and that is for the emoji picker. It opens at the caret, or in the middle of the focused
window without one. From `opened` it borrows the keyboard: the app keeps its focus, its caret and its selection. The shell gets each key with
its text and the compositor repeats them. `commit` types through text-input, or pastes where there is none, and says which. An app that owns the clipboard would paste its own
copy, so it gets the text as keys, and so does an X11 app. Without a window the text is copied. When nothing took it, because
the keyboard is not at the app any more, the answer is `not_delivered` and the text is nowhere, not on the clipboard either. `take_back`
removes the last commit, back to when the popup opened.

## Caps Lock and Num Lock

The bar can show which of the two is on. `lock_keys` says so with the model and when one of them changes, behind the lock too. Nothing else is ever
told that way: no other key, not when a key is pressed, and not what is typed.

## Asking the user

Some things an app gets only after the user has said yes, like all keys for a virtual machine. The compositor sends `question` with what it is
about and the app, the shell shows a dialog, and the user's `answer` goes back with the serial. The question names the shortcut that takes the keys
back, as it is set, and the dialog says it. The compositor keeps the answer until the user logs out, so that the app is asked about once, however
often it tries. The shell writes what a button said to `settings.toml`, as `all-keys` or `overlays` of `apps."<id>"`, for the sessions after that. What
that file says of the app comes before the answer. A question that was closed with Escape is asked once more after the app has started again, and is a
no for this session the second time. Neither is written.

* The Settings app has all keys without a question, for it records shortcuts. It is known by its file, `/usr/bin/dwerg-settings`, that only root
  can write to. A build that runs from elsewhere is asked about like any other app.
* One question is open at a time, until its `answer` or `question_gone`. A dialog that closes for another reason (its output is
  gone, the shell crashed) is no answer: it opens again, and a new shell gets the open question after its first `done`.
* It stays open for as long as the surface that asked is there. Apps that use SDL want all keys only while they have the keyboard, and the dialog
  takes that from them. The answer holds when they ask again.
* Only `allow` is a yes. The user was typing into the app when the dialog opened, so it does not begin with the focus on a button, and
  it takes nothing until 500 ms have gone by without a key or a button of the mouse. Each one starts that time again, Tab and Escape too.
* A sandbox vouches for its app's id, and `vouched` says so. Any other app says its own, and one that says none is allowed only while it is
  connected. An answer for a vouched id does not count for an app that only says the same, until it is in `settings.toml`: a program without a
  sandbox could write that file itself. No answer is written for an app without an id, or with one that no file could be named after.
* The id can be long and hold anything. The dialog shows the name in a line of its own, cut where it ends, without the characters that turn text
  round.
* A program that goes on asking, as another app or in a new connection each time, brings up three questions in ten minutes that the user does not
  say yes to. After that it is refused, which is in the log. A sandbox counts as the program that made it. This is a wall for an app in a sandbox. One
  without can start others that count for themselves.

## Sharing the screen

An app asks the portal, the portal asks the compositor with [`protocol/dwerg-share-v1.xml`](../protocol/dwerg-share-v1.xml), and the compositor asks the user
through the shell. `share_question` is a question like those above: in the same row, one at a time, with the same dialog, serial and `answer`. What is
different:

* The user chooses first: `choose_display`, `choose_window` or `choose_area`, then `answer`. `allow` with nothing chosen is a no. So is anything but
  `allow`, and without an answer nothing starts. What a shell chose is forgotten when it goes away before the answer, and the next one is asked anew.
* The answer goes out when the dialog has closed, so that the dialog is not in the picture.
* It holds for this share. An app that kept a restore token is not asked again when all it names is there. A display is the same one with the same maker,
  model, serial and connector: many monitors that are alike have no serial, or all the same. With two that fit the user is asked. One without a serial
  that is replaced by its twin on the same connector passes for it, since nothing tells them apart. A window is by its identifier, for as long as it is
  open and has the same app id: its title is its own word, which another one can say too. With anything else the user is asked. A no uses the token up,
  and ending the share does not.
* A token lasts while the app runs, and nobody is asked about that. When the app wants one that outlasts it, the dialog has a switch for it, which is
  off, and only `remember` before the answer gives it one. A share that is restored without a question makes no token last longer than it did.
* An app that got no yes ten times in ten minutes is refused without a question. The user begins a share in the app, so that is more than for the others.
* A question waits until the session is unlocked. Nothing of the session is in a picture while it is locked, and a cast goes on after that. The [one exception](ARCHITECTURE.md#who-may-use-it) is no share, and shows the lock alone.
* `share` and `share_gone` say what is shared as a cast, for the sign in the bar. A new shell hears it after its first `done`.
* `end_share` is done by the compositor: it stops the pictures and then tells the portal, so one that hangs shows nothing more. The same happens when a
  window closes and nothing else is shared with it. A display that goes has ten seconds to come back.
* A screenshot of everything is no question here, because the frontend of the portal has asked by then. It is refused while the session is locked.
* A screenshot, an area and a colour give one picture of each display, in shared memory, and are over after ten seconds. So a portal that goes on
  asking follows nothing, and what can be followed is always in the bar.
* A cast that is restored is granted while the session is locked. Its first picture comes after the unlock.

Two more kinds of shares give an app no picture, or not only that. `purpose` in the question says which, and `share_is` follows `share` for them, so the bar
can say what it stops:

* **`control`: the app does what hands do.** The kinds say with which devices, and it can have displays and windows beside them. Without those there is nothing
  to choose, and `allow` alone is a yes. What it does goes the way of a real mouse and keyboard, but never into the dialog that asks the user something,
  nor to the lock. It ends with the share: what was held is let go.
* **`capture`: the app has what the hands do,** from when the pointer goes over a barrier at an edge of the displays until the app releases it. The desktop hears
  of none of it meanwhile. The barriers count for the zones that the app was told of, and are gone when the displays are others. The way back is the user's:
  `stop-input-capture` (Super+Shift+Escape), which no app can take, ends it and turns the barriers off until the app enables them again.

The same global tells the portal which sandboxed apps have windows (`follow_apps`), so that its frontend can end one that has none and may not go on
without. An app is known by its sandbox, or by the scope that Flatpak runs it in, for one that came through Xwayland or whose Flatpak is older. With a
window whose app cannot be known the list is not whole, and the portal says that it does not know: an app that is not in its answer can be ended.

## An app that does not answer

The compositor asks an app with `xdg_wm_base.ping` when the user presses something in a window, types into it or closes it, at most once a second. After
5 s without an answer the window is `hanging`, and the shell opens a `window_dialog` over it. `wait_for_window` gives it another 5 s, `end_window` kills
the process. When the app answers after all, the state goes and the shell closes the dialog. An app that nobody uses is never asked, so it sleeps on.

## Changing the colours

1. The user picks a wallpaper. The compositor sends `wallpaper` with a copy of 128 px at most and keeps showing the old one.
2. The shell makes the palette and sends `recolour` with that serial. For a change of theme alone the serial is 0 and there was no `wallpaper`.
3. The compositor holds the last picture of each output, changes what is beneath, and fades. The shell writes the files of the toolkits in that
   time. Without `recolour` within 500 ms the wallpaper changes alone, and one that comes later is treated like a change of theme.

## Ending the session

With version 4 the desktop sends `extra_brightness(available, enabled)` at bind, on a change and in answer to every
`set_extra_brightness(enabled)`. The shell controls the internal backlight. The compositor applies the boost only to
the built-in panel at scanout, leaving captures and other outputs alone. Losing the last desktop resets the boost.
Aurora maps the connector’s immutable `PQ_REFERENCE_LUMINANCE` to the white set by the backlight. At full backlight
the 600–1600 nit fade therefore runs from PQ 100 to about 267 on the Apple panel. Both the first frame and later
frames use this mapping. Without a usable reference the control stays unavailable.

With version 2 the shell can send `dwerg_desktop_v1.end_session(how)` after it has asked about unsaved work.
The choices are `log_out`, `restart` and `power_off`. Only the first request counts. The compositor takes input
away at once and shows the clock on the wallpaper. It waits for this frame on every lit display, at most 600 ms.
For logout it asks the user manager to stop `graphical-session.target` without waiting for the answer. For restart
and power off it asks logind. A refusal brings back the desktop, or the lock if the session was locked.
The last picture stays while apps end, until SIGTERM or for ten seconds. A SIGTERM on its own plays the exit first.
A client bound at version 1 cannot send this request.

## When the shell goes away

* Its connection ends, open popups disappear, and windows go on.
* The last picture of every `panel` stays until a new shell commits one for the same output.
* The new shell gets the whole model after `get_desktop`, up to `done`, and starts from that. It keeps nothing across a restart that is not in the
  settings.
* A wrong request is a protocol error and ends the connection, like a crash. A request about something that is gone (a window, a workspace, a
  name) is ignored, because the model moves on by itself.

## Who may use it

The compositor hands the socket to what it starts: the shell, and the lock. No other client is told that `dwerg_shell_v1` exists. The lock can
make `lock` surfaces and unlock, and nothing else; the shell can do all but that. `dwerg_share_manager_v1` is there for the portal and for nobody else,
the shell included. `ARCHITECTURE.md`, "Who may use it", has the
other privileged globals.

The shell can lock the session too, with `lock` of version 3, for the button in the quick settings. It is the same lock that the key makes, and the shell
cannot end it. `end_session` is for the user who has said yes to the shell's question (`ARCHITECTURE.md`, "The question comes first"): the
compositor asks nothing more and has the desktop leave before the session ends.

## Asking for a change

The protocol, this file, `crates/dwerg-comp/src/state.rs` and `frame.rs`, and the patch queues of the Smithay fork and of GPUI's roles have one owner,
the core owner of `ROADMAP.md`. Everyone else asks, like this:

1. Write the test that fails without it, in your own files, with `#[ignore = "needs <what>"]`, and commit it.
2. Say in one paragraph what the shell or the compositor cannot say today, which test shows it, and what you would add. A part, a stop or a
   commit budget is often enough, and needs no change.
3. The core owner adds it with its description, a row here and the generated code, and takes the `#[ignore]` away.

* A version only adds, as the head of the XML says.
* A role is new when its keyboard, its modality or its layer is new. A new popup is a name and not a role.
* A module or a field of `State` is one line. Ask for it before you start on what needs it.
* A plugin has no protocol of its own. The shell draws what it describes, into the same roles, also when it replaces a whole part of the shell.
