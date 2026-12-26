# Drag and drop

What is dragged is one object. It is lifted out of the place where it lay, it hangs under the pointer or the finger, it shows whether
it may be set down, and it ends in a place: the new one, or the one it came from. It looks and moves the same in the shell, in
NativeDesktop apps and, as far as they allow, in every other app.

[`film-dark.mp4`](drag-and-drop/film-dark.mp4) and [`film-light.mp4`](drag-and-drop/film-light.mp4) show the whole way. The strips and
the program that draws them are in [`drag-and-drop/`](drag-and-drop/), and [the film](#the-film) says what each moment proves.

## In short

* **The compositor carries the object.** It has the pointer's position before any app has it, it is the only one that can draw across
  windows and screens, and it goes on when an app hangs. An app says what the picture is, where it lay and where it goes.
* **An app that says nothing still gets most of it:** lifting, no lag, one set of signs, a visible refusal, a flight home, windows that
  come to the front. What it does not get is the flight into the exact place.
* **One small protocol,** `dwerg_drag_items_v1`, open to every app. All else is `wl_data_device`, `xdg-toplevel-drag` and the FileTransfer portal.
* **Moving is the default, and the system never asks by itself.** Ctrl copies, Shift moves, Ctrl+Shift links, Alt asks.
* **Nothing is lost.** A source deletes only after the target has said that it has the data. Everything else ends where it began.

## Who does what

| | Compositor | Shell | NativeDesktop | Trove |
| --- | --- | --- | --- | --- |
| The object under the pointer: size, stack, lag, shadow, count | draws it | supplies pictures for its own items | supplies a picture for each item | says which part of a tile is the picture |
| The original while it is away | | dims it | dims it | |
| May it land here | sends enter, motion and leave, picks the action from the keys, shows the sign | answers for dash, grid, dock | asks the app's rule and answers | rules for folders, file systems and rights |
| The mark on a target | nothing | on its icons | ring, insertion line, gap | |
| A folder opens under it | | | the timer and the ring | shows the folder |
| Scrolling at an edge | hands on the wheel | | does it | |
| A window under it comes to the front | does it | | | |
| Set down | flies each item to its place | says the place | says the place, opens the gap | says which rows are new |
| Refused, or Escape | flies it home | | says where home is now, if it moved | |
| The copy that takes time | | | a tile with progress and a cancel button | does the work |

On another desktop the first column is that desktop's. [NativeDesktop on another desktop](#nativedesktop-on-another-desktop) says what an app still does itself.

## The object

All springs are critically damped, with mass 1. `ω` is per second; stiffness is `ω²` and damping `2ω`. `quick`, `open` and `move` are the
springs of [`shared/spec.md`](shared/spec.md). Every value can turn round at any time from where it is and with the speed it has: there
is no step that has to finish first.

### Lifted

| What | Value |
| --- | --- |
| When | 6 px after the press; a long press of 500 ms on a touch screen |
| The picture | the thing itself: a file's thumbnail or icon, a row, a card, a tab. Not a new icon and not a semi-transparent copy |
| Where | exactly over the original in the first frame, so nothing jumps. The point that was pressed stays under the pointer |
| Size | 1.06 times its own, spring `move`. A picture above 96 px (a row: 320 by 48 px) shrinks to that around the pressed point |
| Height | shadow from nothing to `0 18 px`, blur 30 px, 55% black (dark) or 36% (light), and a close one of `0 2 px`, blur 6 px, spring `move` |
| Lag of what you hold | none. It is drawn at the pointer's position of the same frame |
| The original | stays in its place at 34% while it would be moved, comes back to full while it would be copied or linked. It never leaves a hole and the rest does not close up: it can still come back |

### Several at once

The one you pressed is on top. The others leave their own places and gather under it, so the hand can see what it took.

| What | Value |
| --- | --- |
| Gathering | each its own spring, `ω` 24 and 20, so they arrive one after the other |
| In the stack | at most 3 sheets, each 7 px further right and down. Sheets are pictures, unturned: a turned bitmap goes soft at scale 1 |
| Count | from 2 items on, an accent circle of 23 px on the top right corner with the number, bold 13 px. It appears with spring `open` when the first sheet has arrived. Above 999 it says `999+` |
| Weight | the lower sheets trail behind the movement, by speed times 13 ms and 22 ms, never more than 13 and 20 px. At rest they are home again |
| Items beyond the third | fade out on their way to the stack |
| Items outside the visible part of a list | are not drawn flying. The count has them |

### What each kind looks like

| Kind | Picture | Notes |
| --- | --- | --- |
| File, folder, image | thumbnail or icon, up to 96 px, its own corners | an image dragged out of a page is the image, not an icon of one |
| Text | the selected words themselves on a sheet in the window's colour, at most 320 by 64 px, the end fades out | corners 9 px |
| Link | favicon and title in a row of 36 px | |
| Colour | a circle of 32 px in that colour | |
| Contact | photo and name in a row of 44 px | |
| App | its icon, 1.0 of its size in the dash | |
| Tab, window | the window itself, through `xdg-toplevel-drag`. It is the real window that hangs under the pointer, at full size | the tab strip under it takes it in: the window shrinks into the tab |

An app gives these pictures. Nothing here is recognised by the compositor.

### Over a target

| Over | The object | The sign at the pointer | The target |
| --- | --- | --- | --- |
| Its own folder, or nothing | as lifted | none | nothing |
| A thing that takes it: a folder, an icon, a tab | 0.6 around the pointer and half its height, so the folder can still be seen under it. At full size three pictures hide the very folder they go into | none for the usual action | ring and tint, see [targets](#targets) |
| A place that takes it: a view, a list, a text | as lifted, a tenth lower | none for the usual action | the same |
| Something that takes a copy, a link, or asks | the same | plus, arrow, menu | the same |
| Something that takes it as something else (a file as an attachment, a colour as a fill) | the same. What it becomes is shown where it lands: the picture flies into the place and fades over to what the target draws there, 150 ms | as above | the same, with the insertion line where the new thing comes |
| Something that takes nothing | 0.86, the sheets close up to 3 px, nearly on the surface, the whole object at 72% | no entry | **nothing at all.** A target that turns red says "you did wrong" for a place you only cross |

The step between two rows is spring `move`, about 220 ms. Crossing a strip of refusal in 60 ms therefore only dips the object a little and does not blink.

The signs are the pointer's own shapes from the cursor theme (`copy`, `alias`, `dnd-ask`, `no-drop`), and the compositor sets them. Today
GTK, Qt and Chromium each draw their own, and some draw none.

### Keys

| Keys | Action | Notes |
| --- | --- | --- |
| none | what the target prefers: move on the same file system, copy from another one, link in a text | the target knows, the system does not |
| Ctrl | copy | also on macOS with Option, by NativeDesktop |
| Shift | move, also between file systems | |
| Ctrl+Shift | link | |
| Alt, or the middle button | ask | on the drop a menu opens at the object: "Move here", "Copy here", "Link here", "Cancel". The object hovers above the place until one is chosen |
| Escape | home | works during the menu too |
| Space | opens the folder under the pointer at once | |
| Super | the overview, as always | the object stays in the hand |
| Super+Page Up, Page Down | the next workspace, as always | the same |

A key pressed or let go during the drag changes the sign and the original at once.

### Set down

The target answers the drop with the place of each item. The object comes apart, and each sheet goes to its own place.

| What | Value |
| --- | --- |
| Way | a spring for x and one for y with the speed of the hand at the release, `ω` 25 for the one you held, 22.5 and 20.5 for the others. 90% of the way in 160 ms, still after about 400 ms |
| Height and size | follow the way that is left, not the clock: with 40% of the way to go it still has 64% of its height. So it touches down exactly where it arrives |
| Opacity | full, all the way. It does not dissolve: it is the thing itself, and at the end it lies there |
| The gap | neighbours make room at the release, spring `ω` 26, just ahead of the object. When the user makes the order himself, the gap is open before the release |
| Name and selection | the name fades in at the place while the picture is on its way, and what was set down is selected |
| Handover | when a sheet has arrived the target draws the real thing in that very place, and the sheet goes with that frame, or after 100 ms |
| Count | shrinks away, spring `quick` |
| More items than were shown | the others fade in at their places as the last sheet arrives |
| Not a place but a thing (a closed folder, an icon in the dash, the trash) | the object shrinks into its middle to 0.3 and fades in the last third, and the thing takes it: 1.0, 1.08, 1.0 in 200 ms |

### Home

| What | Value |
| --- | --- |
| When | let go over nothing or over something that refuses, Escape, the target could not do it after all |
| Way | as set down, `ω` 16.5, 15.2 and 14.1: 90% of the way in 240 ms, and still after about 600 ms. It is slower because it has further to go and has to be seen |
| Opacity | back to full in the first 150 ms. It can be seen until it lies there again |
| Where | the place of each original **now**. When the list has scrolled, that is where the app says it is. When the place is not visible, the object shrinks into the window's nearest edge and fades |
| Caught | a press on it while it flies takes it back in the hand, from where it is. This works for the shell and NativeDesktop, whose apps start a new drag with the same items; others get a normal press |

### Reduced motion

Nothing travels. The object appears under the pointer in 100 ms, without trailing and without gathering (the stack is there at once). Opacity and
signs change as above. Set down and home: it fades out where it is and in where it goes, 100 ms each. A gap opens at once.

## Targets

**A target shows itself only when it takes the object.** The mark is the accent colour: a ring of 2 px and a tint of 17%, corners of the thing
itself, spring `quick`. There is one mark at a time, and the innermost target has it.

| Target | Mark | Notes |
| --- | --- | --- |
| Folder, app, icon | ring and tint, and a folder's front leaf leans open | |
| A whole view | a ring inside its edge, tint of 6% | the drop lands in the folder that is shown |
| Between two rows, tabs or sidebar entries | a line of 2 px with a round end at the depth it would get | only where the user makes the order |
| Grid or list with an order of its own (dash, app grid, bookmarks, tabs) | the gap itself opens, spring `move`, as large as the thing | after 80 ms over the same slot, so a quick pass does not make a wave |
| Grid or list that sorts itself (a folder by name) | nothing until the release, then the gap at the sorted place | a gap under the pointer would lie: the file goes somewhere else. It would also push away the folder you aim at |
| Text | the caret, at the character | |

**Folders spring open.** A rest of 500 ms on a folder opens it. The leaf leans out by half the moment the object is over it, so it is clear that
this one will react, and entirely when it opens. The content grows out of the folder's place, and the object stays in the hand. A path
part, a tab, a sidebar entry and "Back" do the same.

* A rest means within 8 px. Nothing opens while the view scrolls under the object.
* The time is a setting, 300 ms to 1 s or never. That people cannot set it is an old complaint about Nautilus.
* Let go in the 150 ms after a folder opened, the drop still goes to that folder, and not to one of its subfolders that happened to appear under the
  pointer. This is the slip people report: the folder opens in the moment they let go.
* Leaving the window closes nothing. After Escape or a refusal the view goes back to the folder where the drag began, since that is where the
  files fly to. After a drop it stays.

**Edges scroll.** Within 48 px of an edge the view scrolls, from 0 at the inner side to 1200 px/s at the edge, after 200 ms so that carrying
something out does not scroll. The wheel and two fingers scroll too.

**A window that is covered** comes to the front after a rest of 500 ms on it, without taking the focus. When nothing is dropped on it, it goes back to where it was.
When something is, it stays in front and gets the focus. The same rest on a window in the overview opens it.
A rest is within 8 px here too. The window that the drag comes from is left out, and one that a click brought to the front on the way stays there.

**The window you drag from does not jump in front.** A press on a window in the background gives it the focus at once and raises it at the release, or after 200 ms. A drag that
starts before that leaves it where it is, and one that starts later puts it back. Otherwise it would cover the very window you want to drag to. This needs nothing from the app.
A press on a title bar raises at once.

## The shell

### As a target

| Where | A file | An app icon | A window |
| --- | --- | --- | --- |
| Icon in the dash, app grid or dock | opens the file with it. Icons of apps that cannot open the type go to 40% when the file comes over the dash or the grid. A rest of 500 ms shows its windows as previews | puts it before or after, or makes a folder in the grid | |
| Preview of a window, in the overview and over the dock | drops at that point of the window, which opens, since the app can have a question. A rest opens it | | |
| Workspace in the overview | a rest goes there | opens the app there | moves it there |
| Edge of the screen | in the overview, a rest of 750 ms goes to the next workspace. Not on the desktop: people drop things at edges | the same | snaps, as without this document |
| Trash in the dock | trashes, without a question | takes it out of the dash | |
| A drive in the dock | copies to it, a rest opens it | | |
| Result of a file search | a folder takes it, as in Trove | | |

Dragging from an app, the overview opens with the hot corner, Super, or the three finger swipe. It is the way from any app to any other, and
the reason why there is no shelf.

A file of the wrong type held over an app icon says so before the drop. The shell learns the types from the offer when it enters, and the kind of a
file from its name when the source gives `text/uri-list`. It reads the list only then, never while the drag passes elsewhere.

### As a source

| What | Gives | |
| --- | --- | --- |
| Screenshot, from its banner and from the preview after capture | the PNG file, and the picture itself | the picture lifts off the banner and the banner closes |
| Notification with a picture or a file | the same | |
| Cover in Now Playing | the picture, and the song's link if the player has one | |
| File and contact in the search results | the file, the contact | |
| App in the dash, grid or search | the app, for the shell only | an app that takes `.desktop` files gets that too |
| Colour in the picker of a screenshot | the colour, and its hex code as text | |

A popup from which something is dragged closes when the object has left it, since it would cover the target. The drag goes on.

### Plugins

A plugin can take a drop on what it draws, and it gets the data at the drop through the plugin host. It is not told that something is being dragged
past it, and never what. It can be a source like the shell. This needs one word in its manifest, `drag`.

### Left out

| What | Why |
| --- | --- |
| **A shelf to put things down in between** | On macOS people buy one (Yoink, Dropover) because full screen apps and Spaces get in the way of a drag. Windows built one into the top edge and took it back after complaints that it appeared while dragging windows and files. Here a rest opens windows, the overview is one key or swipe away during the drag, and Cut and Paste do the same with two hands free. It can be a plugin |
| Emoji picker as a source | typing puts the emoji at the caret already. Nobody drags a character |
| Headphones and Bluetooth panel as a target ("send to device") | sending a file over Bluetooth needs a device that accepts it, a question on the other side, and a place for progress. It belongs in Trove's share menu |
| Quick settings, clock, tray icons, wallpaper | nobody tries it. A tray icon cannot say what it takes: StatusNotifier has no drops |
| Ejecting a drive by dragging it to the trash | a known riddle of the Mac. The drive has a button |
| Clipboard history as a source | clicking an entry pastes it |
| Shaking to clear the stack, turning the sheets, sounds | decoration |

## Two screens, touch, touchpad, keyboard

**Two screens of different scale on two GPUs.** The object exists once and has one position on the desktop. While it lies over both screens, each shows its part.

* Pictures are asked for at the highest scale in use, and each GPU gets its own copy when the drag begins, not when the object crosses over. That is at most
  4 pictures of 192 by 192 px, 600 KB for each GPU.
* Each output draws it at its own refresh and for its own moment of display. A picture drawn for scale 2 is shown on a scale 1 screen with mipmaps.
* The size in logical pixels does not change at the border. The sign is the pointer's and has the scale of the screen the pointer is on.

**Touch.** A long press of 500 ms lifts, with the same spring, so the finger feels that it has something. The object hangs 24 px above the finger and not under it. A second finger
works on as usual: it scrolls, opens folders, presses Back, swipes to another workspace. More items join with a tap of another finger, as on the iPad: they fly to the stack.
Smithay's touch grab drops all other fingers, so the compositor holds the drag itself and takes no grab.

**Touchpad.** With a finger holding a clickpad down, libinput gives no gestures, except when it recognises that finger as a thumb. During
tap and drag it gives none at all. So three fingers during a drag work with a thumb on the pad, or with a mouse in the other hand. Dwerg does not depend on it: the hot corner, Super and Super+Page Down do
the same. Scrolling with two fingers works under the same condition, and goes to the view under the object.

**Keyboard and screen reader.** The way without a drag is Cut, Copy and Paste, and it is the same operation with the same pictures.

* Ctrl+X dims the original as lifting does. Paste makes the gap and sets the items down in it from above (height only, no flight across the screen). Escape after
  Ctrl+X brings the originals back.
* In a list with an order of its own Alt+Up and Alt+Down move the row. In the dash it is Alt+Left and Alt+Right.
* "Open with" in the menu of a file does what dropping it on an app does. **Everything a drop can do has a menu entry or a key:** WCAG 2.5.7 asks for this too.
* While a pointer drag runs, the screen reader says what is held once ("3 files"), then the target when it changes ("Harbour, move"), the refusal ("not here"), and
  the end ("3 files moved to Harbour", "back in Pictures"). NativeDesktop says it as a polite announcement through AccessKit.

## What the app tells the compositor

### What exists already is used first

| For | Protocol | Dwerg | NativeDesktop |
| --- | --- | --- | --- |
| Data, types, actions, the drop, `finish` | `wl_data_device` version 3 | Smithay has it | has it |
| Its picture | the icon surface of `start_drag` | is carried as it is | has it, as one picture |
| Tabs and windows torn off | `xdg-toplevel-drag-v1` | has it (`drag/tow.rs`), Smithay has none. The window is moved as any other, so it snaps and goes back with Escape. After a drop that somebody takes it stays in front: a browser also takes a tab over its page, where that stays a window of its own. KWin and Mutter 51 have it, Qt and Chromium use it, GTK 4.24 does not yet | to be written |
| Icon of a window torn off | `xdg-toplevel-icon-v1` | in 2D | later |
| Files into a sandbox | FileTransfer portal, `application/vnd.portal.filetransfer` | 3B | has it, both ways |
| The pointer's shape | `cursor-shape-v1` | ignored during a drag: the compositor's sign counts | has it |

`wayland-protocols` 1.50 has nothing for several pictures, for the place where something lay, or for the place where it lands.

### `dwerg_drag_items_v1`

One file, `protocol/dwerg-drag-items-v1.xml`, three interfaces, open to every app without a permission. It only adds to a drag of `wl_data_device`, and an app that stops
using it halfway has a normal drag.

**`dwerg_drag_items_manager_v1`**

| Message | Meaning |
| --- | --- |
| `get_source(id, wl_data_source)` | before `start_drag`; afterwards it is the error `used` |
| `get_offer(id, wl_data_offer)` | in `wl_data_device.enter` or later |

**`dwerg_drag_item_source_v1`**, the app where it began

| Message | Meaning |
| --- | --- |
| request `add_item(wl_surface, x, y, width, height, radius)` | a picture and the rectangle it covers in the `origin` surface of `start_drag`. The surface gets the role `dwerg_drag_item`: it can have any buffer, scale and viewport, and be drawn again. The first is the one under the pointer, the others in the order of the data. At most 8, more is the error `too_many` |
| request `set_count(count)` | how many things there are, for the circle. Without it, the number of items |
| request `set_origin(item, x, y, width, height)` | where the original is now. Empty, with width and height 0, when it cannot be seen. Any time until `returned` |
| event `returned(item)` | this one is home: show the original in full |

**`dwerg_drag_item_offer_v1`**, the app under it

| Message | Meaning |
| --- | --- |
| request `set_target(x, y, width, height)` | the thing that is marked, in the surface under the pointer: a folder, an icon, a tab. Over it the object gets small, and into it it shrinks when no place follows. Not sent for a view, a list or a text: nothing else tells the two apart. Empty when the pointer leaves the thing for such a place in the same surface; `leave` clears it too |
| request `add_place(x, y, width, height, radius)` | after the drop and before `finish`: where the next item lands, in the order of the data. They count when there is one for each picture, or with `finish`, or after 200 ms. Places that are too many are ignored, items without a place shrink into the last one |
| request `hold()` | after the drop: the object stays in the air while a menu asks. Ends with a place, with `finish`, by destroying the offer, or when the user goes to another app |
| event `landed` | the pictures lie in their places. The app commits its real view, and the pictures go with that commit or after 100 ms |
| event `scroll(axis, value)` | the wheel or two fingers over this surface. `wl_pointer` is silent during a drag |
| event `link(wanted)` | Ctrl+Shift is held or not. `wl_data_device` has copy, move and ask, and no link |

Four things need no message. **The lift** is the first `wl_surface.frame` callback of the first item: its picture is on the screen, and the source dims the originals. **Refusing after the drop** is destroying `wl_data_offer` without `finish`: the source gets `cancelled` and the object flies home. **A changed picture** is a commit on
the item's surface. **The end** is `wl_data_offer.finish` and `wl_data_source.dnd_finished`, as today.

A source that has not heard of `add_item` and sets an icon surface has one item with that surface, without a place where it lay.

**What an app learns.**

* The target learns nothing it does not have today. The count, the pictures and where they came from stay with the compositor. `add_place` is not answered with how many were used.
* The source learns that its drag went well or not, as today. It is not told over what it is, nor on which screen.
* `scroll` and `link` go to the surface under the object only, which has the position already.
* A picture hangs under the pointer at the compositor's size. An app cannot put anything over another window with this that it could not with an icon surface: the middle of a rectangle is brought
  into the window that names it, and none is larger than that.

**When an answer is late.** `accept` and `set_actions` missing for 100 ms after enter leaves the object neutral, not refused. After the drop the object waits in the air for 200 ms for a place. Then it shrinks into the rectangle of `set_target`, or
into the pointer's position without one. The data goes on being read all the same. An app that does not answer the drop for 10 s, with a dead `wl_display` ping, counts as gone: `cancelled`, home.

## What each kind of app gets

| | Carried by Dwerg | Lands | Flies home to | Files | Not possible, and why |
| --- | --- | --- | --- | --- | --- |
| **NativeDesktop, shell** | each item | in its exact place | its exact place | all, promised ones too | |
| **GTK 4 and 3** | its icon surface, one picture. GTK 4 draws the stack of Nautilus and its count itself | shrinks into the pointer's place in 200 ms | the point where it was pressed, at the size it had | yes | the original is not dimmed: GTK does not do it |
| **Qt 6** | the same | the same | the same | yes | |
| **Chromium, Electron, Firefox** | the same. The page's picture is half transparent, and stays so | the same | the same | files, and images as `application/octet-stream` with a name | pages see no rest on a folder but their own |
| **X11** | its `_NET_WM_WINDOW_TYPE_DND` window, which the compositor puts at the pointer itself, so it does not trail | the same | the same | through Smithay's XWM bridge, both ways | asking works when the target speaks XDND's ask |
| **Flatpak** | as its toolkit | the same | the same | the portal, see [failures](#when-something-goes-wrong) for a source that does not use it | |
| **All of them** | the sign and the refused look, since action and acceptance pass through the compositor; Escape; the rest that raises a window; overview and workspaces during the drag; copy, move and ask with the same keys | | | | |

An icon surface arrives from 0.92 to 1 and from clear to its own opacity, spring `open`. It gets no shadow and no edge: many already have one in the picture.

### NativeDesktop on another desktop

* **GNOME, KDE and other Wayland desktops:** no `dwerg_drag_items_v1`. The app has one icon surface, on which it draws the lift, the gathering stack and the count itself. It follows the pointer as the desktop does it.
  Set down inside the app's own windows it flies to its place, since the app then draws it as an overlay in that window. Between apps it ends as that desktop does it.
  Springing folders, gaps, marks, scrolling edges and keys are the same, since they are in the app.
* **macOS:** the system's session with an `NSDraggingItem` for each item. Gathering (`draggingFormation`), the count, the flight home and the look belong to macOS, and nothing of the values above is copied there.
* **Windows:** `DoDragDrop` with a drag image. Later, see the work list.

## When something goes wrong

| What | What is seen | What holds |
| --- | --- | --- |
| The source quits or crashes during the drag | the object dissolves in 150 ms, the target's mark goes | `leave` to the target |
| It crashes after the drop, while data is read | the target's tile with progress turns into a message with "Remove" | a half file has the ending `.part` until it is whole |
| The target crashes before `finish` | the object, if it can still be seen, flies home. Otherwise the original comes back to full | the source gets `cancelled` and deletes nothing |
| The target never reads the data | as with a late answer: it shrinks into the target after 200 ms | the source keeps the original until `dnd_finished`, forever if need be |
| A promised file takes long (a photo from a phone, an attachment) | it lands at once as a tile with a ring for the progress and a cross to cancel. No dialog | the target creates it, `.part` until whole. Cancelling closes the pipe, and the source stops with that |
| Disk full, or no right to write, known while hovering | refused, and the status line in the target says why ("Not enough space on USB drive") | the target asks the file system once on enter |
| The same, only after the drop | the pictures lift from where they lie and fly home, with a banner from the target app | no `finish`; what was already copied is removed |
| Name already taken | the object hovers above the place while the app asks. "Skip" flies that one home | `hold` |
| Files for a sandboxed app without access | nothing: it works | the FileTransfer portal. When the source gives only `text/uri-list`, the compositor adds the portal's type to the offer, and only on the drop hands the paths to the portal helper (3B). It does this only for a source without a sandbox: otherwise an app could get paths opened that it cannot open itself |
| The lock, or a dialog of the session, opens | home at once, without a flight behind the lock | cancelled |
| The screen under it is unplugged | it goes on at the pointer's new place | |

## What others do

| | Good | Complaints and gaps | Here |
| --- | --- | --- | --- |
| **GNOME 51** | the count and stack in Nautilus, folders that open on hover, the shell's dash with its gap | measured below. The folder opens in the moment of the release and the time [cannot be set](https://bugs.launchpad.net/ubuntu/+source/nautilus/+bug/1301083); folders [open while scrolling](https://gitlab.gnome.org/GNOME/nautilus/-/issues/3009); no drop on a dash icon, [asked for since 2011](https://bugzilla.gnome.org/show_bug.cgi?id=661275); the hot corner [does nothing for a dragged file](https://bugs.launchpad.net/bugs/2012954) | all of it answered above |
| **macOS** | items [gather](https://developer.apple.com/documentation/appkit/nsdraggingformation) from their places, [spring loading](https://developer.apple.com/documentation/appkit/nsspringloadingdestination) with Space for "now", a slide back that you see, targets can say how items look | no place to put things when the target is hidden, so [people](https://apps.apple.com/us/app/yoink-improved-drag-and-drop/id457622435) [buy](https://apps.apple.com/app/dropover/id1355679052) a shelf | gathering, Space and the way home taken over |
| **Windows 11** | the target says in words what will happen ("Move to Pictures") | dropping on the taskbar [removed, and back a year later](https://www.ghacks.net/2022/08/21/windows-11-version-22h2-taskbar-changes/); a tray at the top edge [withdrawn after complaints](https://www.windowscentral.com/microsoft/windows-11/microsoft-pulls-frustrating-drag-tray-file-sharing-feature-from-windows-11-in-latest-preview-builds-promises-to-explore-improvements-after-feedback-from-users) | words only for the screen reader and in "ask"; the sign is enough |
| **KDE Plasma 6** | windows come to the front under a drag, drags work by touch, many targets | [asks](https://bugs.kde.org/show_bug.cgi?id=486881) [every time](https://discuss.kde.org/t/change-drag-and-drop-default-setting/45975) whether to move, copy or link; [breaks](https://bugs.kde.org/show_bug.cgi?id=487859) at scales above 100% | asks only with Alt |
| **iPadOS** | [lifting](https://support.apple.com/guide/ipad/drag-and-drop-ipadaa83b207/15.0/ipados) feels like taking hold, a second finger works on, tapping adds items to the stack | hard to discover; nothing says what is draggable | all of it on touch screens; the pointer has it easier |

Sources of behaviour: GNOME Shell, Mutter and Nautilus 51.2, GTK 4.24, KWin's master branch, Chromium's `ui/ozone` and libinput, read for facts and numbers only. Apple's
[guidelines](https://developer.apple.com/design/human-interface-guidelines/drag-and-drop) and [`NSDraggingSession`](https://developer.apple.com/documentation/appkit/nsdraggingsession).

### GNOME 51, measured

GNOME Shell 51.2 with Nautilus, headless at 1920 by 1080 and scale 1, with a virtual pointer and the drag actor's geometry read out every frame.

| | GNOME 51 | Dwerg |
| --- | --- | --- |
| Lifting | a smaller picture (64 px icon, 82 by 86 px in all) appears at a fixed offset from the pointer | the thing itself, from where it lies, the pressed point stays under the pointer |
| The original | unchanged | 34% |
| Several files | up to 4 icons in one ready picture | they gather from their places |
| Over a place that refuses | the picture does not change | smaller, lower, 72% |
| Refused | flies back in 524 ms while it fades with an ease out: 82% after 77 ms, 44% after 170 ms, 20% after 251 ms, 9% after 320 ms. You do not see it arrive | full opacity the whole way, and it arrives in its own place |
| Dropped | the picture is gone in one frame, and the file appears elsewhere in the folder | flies to that place, and the gap opens for it |
| A folder opens | after 500 ms, with a cut | after 500 ms, growing out of the folder |

## The film

One scene, drawn frame by frame with GPUI (the version of NativeDesktop) without a display. The windows are GPUI's. The carried object, its shadow and the
pointer are put over the finished frame as textures at positions between pixels, since that is the compositor's part. The motion is
[`prototype/src/motion.rs`](drag-and-drop/prototype/src/motion.rs): the rules above as code, with a hand that moves and presses, and nothing else on a timeline. Whether the folder opens, what
refuses and where it lands follows from where the hand is. It showed one mistake in the first draft, the stack that hid its folder.

| Time | What happens | Row of the strip |
| --- | --- | --- |
| 0.7 s | three selected files are pressed at the middle one, it lifts, the others gather, the count appears | 1 |
| 1.5 s | over Clocks, which takes nothing: smaller, lower, no entry. Clocks itself does not react | 2 |
| 2.7 s | on the folder Harbour: the stack gets small enough to see the folder, which is marked and leans its leaf open. After a rest of 500 ms it opens and its content grows out of it | 3 |
| 4.0 s | let go while still moving. Three files make room, each sheet goes to its place in the order of names | 4 |
| 5.2 s | the same three again, let go over Clocks: home, at full opacity, into the exact places | 5 |

Strips, one row for each moment: [dark at 1](drag-and-drop/strip-dark-1x.webp), [dark at 2](drag-and-drop/strip-dark-2x.webp),
[light at 1](drag-and-drop/strip-light-1x.webp), [light at 2](drag-and-drop/strip-light-2x.webp).

![Five moments, dark](drag-and-drop/strip-dark-2x.webp)

The change from a carried picture to the real file cannot be seen: between the last frame in the air and the first at rest, fewer than 20 of
the 91 800 pixels round the three files differ by more than 2% (`./render at 4.40,4.42 1 light`, compared with ImageMagick).

[`drag-and-drop/render`](drag-and-drop/render) unpacks the pinned NativeDesktop, builds the program in the project's container, draws dark and light at scale 1 and 2 and makes the strips and films.

## What NativeDesktop and Trove have

Read on 24 December 2026 in NativeDesktop's branch `land4` (`0d6a4bec`) and Trove's (`023c6db`).

| Part of this design | Linux | macOS | Missing |
| --- | --- | --- | --- |
| One drag across the app's windows, accept, refuse, own rows refuse themselves | works | works | |
| Files out to other apps | Wayland, one finished picture; X11 no | no (`Feature::DragFilesOut` is off) | AppKit, X11 |
| Files in, also waited for up to 10 s | Wayland, X11 and the portal | works | |
| Text, links, images, colours, contacts out and in | no | no | all of it |
| Promised files | no | no | both ways |
| Copy and move | Ctrl at the start gives copy only | from lists | a change on the way, link, ask |
| Lifted picture | one, 1.04, for `lift_on_drag` | the same in a panel of its own, and the system's for lists | a picture for each item, where it lay, the stack |
| Landing | 0.25 s ease out into the target's frame, inside the app | the same | keeping the speed, a place for each item, between apps |
| Ring, insertion line | works | works | |
| Gap | tabs | | lists, grids and sidebars with an order of their own |
| Springing folders | 0.5 s, slack of 8 px, one per rest | 0.7 s | Space, the 150 ms after opening, going back after Escape |
| Scrolling at edges | works | the system's | the wheel during a drag |
| Tabs torn off | a new window at the drop, `window_tabs.rs:12` | the system's | `xdg-toplevel-drag` |
| Screen reader | no | the system's for its own lists | announcements |

The tests are `nd-ui/tests/drag.rs` and, in `nd-backend-gpui/tests`, `drop_targets.rs` and `tab_drag.rs`, with `list_drop_slot.rs` for AppKit.

**Trove** drags from every view, column and result, and takes drops on folders, path parts, places, tabs and the view. It moves on one file system and copies across, Ctrl copies, Shift moves, folders
spring open, the trash trashes, a folder between places becomes a bookmark. It lacks: ask and link, the place where things land, a place for a file that still has to come, a reason for a refusal, going back after Escape.

### As the author of an app writes it

One description for all systems. The names that exist stay: `DragItem`, `draggable`, `drag_rows`, `accepts_drops`, `on_drop`, `on_spring_load`. New is what an item carries, what a target chooses, and where it lands.

```rust
// A source: every row knows what it is. The closure runs at the lift, not for each row drawn.
tile_grid(files)
    .draggable_tiles(|file, _| {
        DragItem::new(DragItem::FILES, file.id.clone())
            .carries(DragData::File(file.path.clone()))
            .named(file.name.clone()) // for the screen reader and as the text form
    })
    .drag_part("thumbnail") // the element with this id is the picture; without it, the tile

// Something that is not a file yet, in the forms a target may want, the best first.
div()
    .child(img(cover.clone()))
    .draggable(
        DragItem::new(DragItem::IMAGE, track.id.clone())
            .carries(DragData::Image(cover.clone()))
            .carries(DragData::Promise(FilePromise::new("Cover.jpg", "image/jpeg", Some(size), {
                move |sink, cx| cx.spawn(async move { sink.write_all(&fetch(track).await?).await })
            })))
            .carries(DragData::Link { url: track.url.clone(), title: track.title.clone() }),
    )

// A target: which kinds, what would happen, and what did.
tile_grid(files)
    .accepts_drops([DragItem::FILES, DragItem::IMAGE])
    .choose_drop(|over, cx| {
        let folder = target_folder(over);
        if !folder.writable() {
            return DropChoice::Refuse("You cannot write to this folder".into());
        }
        // Ctrl, Shift and Alt are applied by the framework to what is allowed here.
        DropChoice::prefer(if over.same_volume(&folder) { DropAction::Move } else { DropAction::Copy })
            .or([DropAction::Copy, DropAction::Move, DropAction::Link])
    })
    .on_drop(|dropped, _, cx| {
        let rows = cx.global::<Files>().begin(dropped.action, dropped.data(), target_folder(dropped));
        dropped.lands_at(rows) // ids of the new rows: the gap, the flight and the handover follow
    })
```

* `DragData` has `File`, `Promise`, `Text`, `Html`, `Link`, `Image`, `Color`, `Contact` and `App { kind, id }`. The backend turns them into types: `text/uri-list` and the portal, `text/plain;charset=utf-8`,
  `text/html`, `text/x-moz-url`, `image/png`, `application/x-color`, `text/vcard`, and `application/octet-stream;name=".."` for a promise. On macOS into `NSURL`, `NSFilePromiseProvider`, `NSString`, `NSImage`, `NSColor` and a vCard.
* `kind` stays the app's own word inside its windows. `accepts_drops` takes it together with the constants.
* `choose_drop` runs on enter, when the slot changes and when a key changes, not for each motion. What it returns is final until then. Without it, an accepted drop means move inside the app and copy from outside.
* `on_drop` gets the action that was chosen, also from the menu of "ask", which the framework opens with the actions allowed. It is never called with "ask".
* `lands_at(ids)` ends the drop. Before the ids are in the list, the framework waits for the next layout with them, 200 ms at most. `dropped.fail(reason)` sends everything home and shows the reason. Dropping `dropped` without either means the same as `fail`.
* An unfinished promise is a row with `Progress`: `DropFiles` (it exists) gets `progress()` and `cancel()`.
* `.ordered()` on a list or grid says that the user makes the order: gap while hovering, Alt+arrows, an insertion slot in `on_drop`. Without it the list counts as sorted.

`Feature::DragPromises`, `Feature::DragLink` and `Feature::DragLandsBetweenApps` say what a system lacks, as `Feature::DragFilesOut` does today.

## Changes for each package

[`ROADMAP.md`](../ROADMAP.md) has taken these over and counts where the two differ: it puts the drags of apps, the way through the desktop, the protocol's server and the two settings together in package 2Q. The checks use `Desk` with its virtual clock, scripted clients and `golden!`.

### M1

| WP | Gets | Done when |
| --- | --- | --- |
| 0 core | `protocol/dwerg-drag-items-v1.xml` and its scanner line; in `PROTOCOL.md`, "Dragging", the public protocol, and `finish` of `dwerg_drag_v1` gets a landing rectangle in the target's picture instead of "goes at once"; in the Smithay fork's queue: a hook for the end of a drag that keeps the icon surface alive until the compositor lets go, axis and second touch points passed on during a drag, `xdg-toplevel-drag` | a scripted client binds it, sends two items, and gets `used` for a source that is already dragging |
| 1A motion | `Motion` with a spring for position that takes over the hand's speed, height as a function of the way left; the constants above as checked data | the values of `prototype/src/motion.rs` at 20 moments come out within 0.1 px, at 60 and at 165 Hz |
| 1B picture | the node `carried`: up to 3 sheets, count, two shadows, opacity of the whole as one group, positions not rounded, mipmaps; one copy for each GPU | goldens of the stack lifted, over a target, refused, half way home, dark and light at 1 and 2; the group at 72% does not show the lower sheets through the upper one |
| 1C protocols | `wl_data_device` between two clients with that node: lift, sign, refusal, home, late answer. Role drags use the same node | a client that never answers costs the drag nothing: position follows the pointer in the same frame; no commit of any client while it is carried |
| 1D shell | dash and grid use it for reordering: gap while hovering, dimmed original, landing in the gap. This replaces the plain flight back | golden film strip of moving a dash icon, and of one let go outside |
| 1E test bench | `Client::drag(items)`, `Client::drop_target(answer)`, `Desk::strip(times)` for a row of pictures from one run | used by the checks above |
| 1F desktop | during a drag: hot corner and Super open the overview, a rest on a preview opens the window, a rest on a workspace goes there, coordinates in a preview reach the app | drop into a window through its preview in the overview lands on the right pixel at two scales |

### M2

| WP | Gets | Done when |
| --- | --- | --- |
| 2A display | the pictures on every GPU at the lift; the sign on the cursor plane, the object in the scene | two outputs of 1 and 2 on two GPUs: the object lies over the border in both halves at one position, and no upload happens after the first 2 frames |
| 2B input | the actions and signs by key while dragging, a changed key without a motion, long press, second finger, tap to add, tap and drag, scrolling handed on | a recorded touch log with a second finger scrolls the target and keeps the first one's object |
| 2C window management | the raise after a rest and its undoing, the raise at the release, focus at the drop, tabs through `xdg-toplevel-drag` with snapping | Chromium tears a tab off and puts it back in a VM; a covered window comes up after 500 ms and goes down when nothing was dropped |
| 2D app compatibility | the server of `dwerg_drag_items_v1` and `xdg-toplevel-drag`, fallbacks for icon surfaces, the time limits, the portal's type added for a sandboxed target | the table of [kinds of apps](#what-each-kind-of-app-gets), one row one test: GTK 4, Qt 6, Chromium, Firefox, a Flatpak, as source and as target |
| 2F status | notifications and banners as a source, a popup that closes while its drag goes on | the thumbnail of a banner dropped in a client gives the file's bytes |
| 2H Now Playing | the cover as a source | the same |
| 2K lock | ends a drag | the source hears `cancelled`, and nothing of the picture is on the lock |
| 2O X11 | XDND both ways through the bridge, the picture window placed by the compositor, the refused look from `XdndStatus` | a file from an X11 client into a Wayland one and back, moved and copied |
| 2G settings | `drag.spring-delay` (300 to 1000 ms, or off), `drag.raise-delay`, one record each | changing them takes effect in the next drag |

### M3 and later

| WP | Gets | Done when |
| --- | --- | --- |
| 3B portal | the helper that gives a sandboxed app the dropped files | a Flatpak without file access opens a file dropped from an X11 app |
| 3C app grid and search | a file on an app icon opens it, unfit icons dim, files and contacts from results, folders by dropping one app on another | "x.png" on a text editor that does not take it is refused, on a picture viewer starts it with the file |
| 3F capture | the screenshot as a source, the picked colour | the PNG's bytes arrive in a client |
| 3G Settings | the two times under "Mouse and touchpad" | |
| 3H dock | trash, drives, previews after a rest, a file on an icon | a file on the trash is in the trash, and one on a full drive is refused while hovering |
| 4A plugins | `drag` in the manifest, the data only at the drop | a plugin without a drop hears nothing of a drag over it |
| 4D accessibility | says target and result, works with Orca's review pointer | the four announcements in order in a log |

**Budget** for 1B and 1C, to be measured there: 1 MB for the pictures on each GPU, no wakeup of the shell while an object is carried over windows, and no commit of the source between dimming its originals and the drop.

### The work list for NativeDesktop

After `nd-adwaita`, in this order. Each step can land alone.

1. **What an item carries.** `DragData`, `DragItem::carries`, `named`; the Wayland source offers all types and writes the one asked for, and targets read them. Inside the app nothing changes. *Check:* `nd-ui/tests/drag.rs` gets text, link and image from one window to another, and in a Wayland test from one process to another.
2. **Choosing.** `choose_drop`, `DropChoice`, `DropAction`, modifiers on the way, the "ask" menu, a reason for a refusal; actions Copy, Move and Ask from the start instead of fixed by Ctrl. *Check:* pressing Ctrl without moving changes the action and brings the original back to full.
3. **Pictures for each item.** `drag_part`; the renderer already draws one element to a picture, do it for the first 8 with their rectangles; dim the originals. The stack, the count and the lag drawn into the one icon surface when the compositor has no `dwerg_drag_items_v1`. *Check:* a strip in the golden tests against the first row of [`strip-dark-2x.webp`](drag-and-drop/strip-dark-2x.webp), and nothing is drawn again while the pointer rests.
4. **Landing.** Replace the 0.25 s ease out by the springs above with the speed at the release; `lands_at`, the gap, the handover, `fail`; `.ordered()` with a gap while hovering. Reduced motion. *Check:* the first frame after the release lies less than 1 px off the pointer's own line; the last frame of the flight equals the settled one.
5. **The protocol's client side.** `dwerg_drag_items_v1` when it is there: items, places, `scroll`, `link`, `hold`; `set_target` for a thing and empty over a view; originals dimmed on the first frame callback. *Check:* against `dwerg-test`'s `Desk`, two apps, three files, each lands in its row.
6. **macOS.** `NSDraggingItem` for each item with its frame, `draggingFormation` `.pile` for tiles and `.list` for rows, `animatesToStartingPositionsOnCancelOrFail`, files and promises out, `enumerateDraggingItems` to place them over a list. Turn on `DragFilesOut`. Remove the panel snapshot for what the system can do. *Check:* on the studio, Finder takes three files and a promise; a drag back over Finder's desktop slides home.
7. **Promises and progress.** `FilePromise` both ways, `DropFiles::progress` and `cancel`, `.part` files. *Check:* a writer that stops half way leaves no file.
8. **Folders and scrolling.** Space opens now, the 150 ms rule, back to the start after Escape, one setting for the time read from the desktop. *Check:* four cases with a virtual clock.
9. **Tabs.** `xdg-toplevel-drag` for `TabStrip` and window tabs, with today's way where it is missing. *Check:* tear off, carry over a strip, let go, in Dwerg and in KWin.
10. **Said aloud.** The announcements through AccessKit, Alt+arrows for `.ordered()`, Cut and Paste with dimming and gap. *Check:* the order of announcements in the accessibility tree's log.
11. **X11 out, then Windows out** (`DoDragDrop` with `IDragSourceHelper`). *Check:* a file into a GTK app under Xwayland, a file into Explorer.

### The work list for Trove

1. After 2: `choose_drop` with the rule it has, free space and rights known at enter, "Link here", the menu of "ask".
2. After 3: `drag_part("thumbnail")` in the grid, the icon and name in lists.
3. After 4: `lands_at` with the new rows; a name that is taken asks while the object hovers; bookmarks and tabs `.ordered()`.
4. After 7: rows that are still coming, with their ring and cross.
5. After 8: back to the first folder after Escape or a refusal; the setting for the time in its preferences only where the desktop has none.

