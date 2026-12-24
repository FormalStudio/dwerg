# Overview, workspaces, dash, app grid, search, gestures

Units and source names as in [foundation.md](foundation.md). Measured numbers are logical pixels on a
1920 x 1080 monitor, from [geometry.json](geometry.json).

## States

One value drives the whole overview: 0 hidden, 1 window picker, 2 app grid
(`overviewControls.js:ControlsState`). Keys, buttons and gestures all move this same value, and every actor derives
its position, scale and opacity from it. That is why any transition can be reversed halfway.

| Change | Time | Curve | Source |
| --- | --- | --- | --- |
| Open by key, button or corner | 250 | ease-out-sine | `overviewControls.js:723` |
| Close | 250 | ease-out-quad | `overviewControls.js:741` |
| Picker to app grid by button | 250 | ease-out-sine | `overviewControls.js:652` |
| Picker to app grid by Super+Alt+Up or a second Super | 250 | ease-out-quad | `overviewControls.js:684` |
| Gesture released | from velocity, 100 to 400 | ease-out-cubic | `overviewControls.js:791` |
| Session start | 500 | ease-out-quad | `overviewControls.js:825`; dash follows after 500 |

* Close during open (or the reverse) starts from the current value with a fresh 250 ms.
* Super again while the overview is opening goes on to the app grid. With animations off, a second press within
  250 ms does that (`overview.js`, `overviewControls.js`).
* Escape clears the search first, then goes from the grid to the picker, then closes.
* Activating a window, launching an app or switching to a workspace by click closes the overview.
* The panel goes transparent and the desktop windows are hidden, not dimmed. The background is flat `#222226`.
* Windows that open while the overview closes wait for it before they animate (`windowManager.js`).

## Layout

Shots: `overview-*`. Vertical spacing is 2% of the height (`VERTICAL_SPACING_RATIO`), 21 px here.

| Item | Rule | Measured |
| --- | --- | --- |
| Search entry | 24em wide, pill, 12 below the panel | 370 x 37 at y 44 |
| Workspace strip | only with more than 2 workspaces (`workspaceThumbnail.js:NUM_WORKSPACES_THRESHOLD`), at most 5% of monitor size | 924 x 52 at 498, 100 with nine; a thumbnail is 73 x 40, the frame of the active one 79 x 46. The workspace is then 1398 x 763 at 261, 172 |
| Workspace | what is left between entry and dash, monitor aspect | 1508 x 823 at 206, 112 |
| Next workspace | scale 0.94 (`WORKSPACE_INACTIVE_SCALE`), its edge visible | 1418 x 774, starts at 1826 |
| Dash | at most 16% of the height (`DASH_MAX_HEIGHT_RATIO`), 12 above the bottom | 580 x 100 at y 968 |

* The gap between workspaces is as large as fits, from 24 to 80 (`WORKSPACE_MIN_SPACING`, `_MAX_SPACING`).
* The workspace keeps the wallpaper and scales from the full monitor. Its corners grow from 0 to radius 30, with
  a shadow.
* **Secondary monitors** show their own window picker at 0.80 of the monitor, no search, dash or app grid
  (`SECONDARY_WORKSPACE_SCALE`). With workspaces only on the primary monitor (the default) their windows do not
  change when the workspace does.

## Window picker

Shots: `overview-1`, `-3`, `-8`, `-20` and `-workspaces`, each `-dark-1`. In `geometry.json` the frames of the windows on the desktop are in
`<scene>-desktop` and the previews in `<scene>`, as `#window-<n>`; scale 2 has `-scale-2` behind both. `overview-workspaces` has nine
fixed workspaces with windows on the first, fifth and ninth, and the fifth in view.

* Windows are laid out in rows. For each row count the layout is scored by window scale (weight 1) and used space
  (weight 0.1), and rows are added while the score improves (`workspace.js:LAYOUT_SCALE_WEIGHT`,
  `LAYOUT_SPACE_WEIGHT`).
* No preview is larger than 0.95 of its window (`WINDOW_PREVIEW_MAXIMUM_SCALE`). Small windows get up to 1.5
  times the common scale, falling to 1 for a window as high as the monitor.
* Order keeps windows near their place on the desktop: rows by vertical centre, then by horizontal centre.
* Each preview has its app icon, 64, centred on the bottom edge with 30% inside (`ICON_SIZE`, `ICON_OVERLAP`).
* Hover, focus or long press: the preview grows 5 px on each side in 200 ms. The title and the close button fade
  in over 200 ms and leave 750 ms after the pointer does (`windowPreview.js:WINDOW_ACTIVE_SIZE_INC`,
  `WINDOW_OVERLAY_FADE_TIME`, `WINDOW_OVERLAY_IDLE_HIDE_TIMEOUT`).
* Title: pill, 6 under the icon. Close: 32 circle, centred on the top right corner.
* Closing a window freezes the layout for 750 ms, and longer while the pointer moves over it, so the next close
  button stays under the pointer (`WINDOW_REPOSITIONING_DELAY`). The new layout is reached in 200 ms.
* A window that appears grows from scale 0 in 250 ms.
* **Dragging a window:** it shrinks to fit 256 at 39% opacity (`WINDOW_DND_SIZE`, `DRAGGING_WINDOW_OPACITY`). Drop
  it on a workspace, a thumbnail, between two thumbnails (new workspace there, 10 px target), or on another
  monitor. Held over the edge of the next workspace for 750 ms it switches there (`DND_WINDOW_SWITCH_TIMEOUT`).
  Dropped elsewhere it returns in 250 ms.
* Click on an empty part of the workspace closes the overview.

## Workspaces

* Dynamic: there is always one empty workspace at the end and never fewer than 2 (`MIN_NUM_WORKSPACES`). An empty
  one in the middle is removed, unless it is active. One whose last window just closed is kept for 1000 ms
  (`LAST_WINDOW_GRACE_TIME`).
* A row, left to right. Moving a window left from the first workspace inserts one there.
* **Switch outside the overview:** 250 ms, ease-out-cubic, workspaces slide, each with its own copy of the
  wallpaper, with a 100 px gap of plain `#2e2e33` between them (`workspaceAnimation.js:WINDOW_ANIMATION_TIME`, `WORKSPACE_SPACING`). Panel and sticky windows stay
  still, and a window that is being dragged comes along.
* A second switch during the slide continues from the current position with a fresh 250 ms.
* All monitors that take part move in step, from one progress value.
* Opening the overview during a swipe finishes the switch first.
* In the overview the switch is also 250 ms ease-out-cubic, with the scale 0.94 to 1 tied to the distance
  (`workspacesView.js:WORKSPACE_SWITCH_TIME`).
* Strip: thumbnails 6 apart, radius 4. The active one has a 3 px accent frame that moves with the switch. A new
  one slides in over 200 ms, a removed one slides out and then collapses.

## Dash

* Favourites, a 1 px separator, other running apps, then Show Apps. No separator when either group is empty.
* Icon size is the largest of 16, 22, 24, 32, 48, 64 that fits (`dash.js:baseIconSizes`). At 64 a tile is 76 and
  the pitch 80 (measured). Size changes animate in 200 ms.
* A running app has a 5 px dot under the icon. Hover fills a tile of radius 16.
* Label: pill, 8 above the tile, after 300 ms of hover. Moving to the next icon shows its label at once. In 150
  ms, out 100 ms (`DASH_ITEM_HOVER_TIMEOUT`, `DASH_ITEM_LABEL_SHOW_TIME`, `_HIDE_TIME`).
* Click: focus the app's latest window, or launch. Middle click or Ctrl+click: new window. Right click or long
  press: app menu (open windows, New Window, app actions, Pin or Unpin, App Details, Quit).
* Drag to reorder, drag in to pin, drag to Show Apps to unpin (its label changes to "Unpin").
* Launching zooms a copy of the icon to scale 3 while it fades, 250 ms, ease-out-quad
  (`iconGrid.js:APPICON_ANIMATION_OUT_SCALE`, `_TIME`).

## App grid

Shots: `app-grid-*`, `app-folder-dark-1`.

* The workspace shrinks to a strip of 15% of the height (`SMALL_WORKSPACE_RATIO`), measured 288 x 157. The grid
  slides up from the bottom edge. The strip stays usable, and the thumbnails fade out and shrink to half size.
* Page grid by aspect ratio, columns x rows: 3 x 8, 4 x 6, 6 x 4, 8 x 3 (`iconGrid.js:32`). 1920 x 1080 gives 8 x 3.
* Icon 96, stepping down to 64, 48, 32, 24, 16 when the page is small. Tile 145 x 145 with one line of label,
  pitch 181 (measured). Spacing is 12 to 36, page padding 24 above and below, 18 at the sides (`css:.icon-grid`).
* The label shows one line. Hover shows the full name, 200 ms open and 100 ms close
  (`APP_ICON_TITLE_EXPAND_TIME`, `_COLLAPSE_TIME`).
* **Order:** alphabetical until the user moves something, then saved per page (`app-picker-layout`). New apps go
  to the end. Pinned apps are not shown in the grid.
* **Pages:** 300 ms, ease-out-cubic (`PAGE_SWITCH_TIME`). Scroll moves one page per 150 ms, and a horizontal swipe
  follows the fingers. Arrows at the sides appear when there is another page. Dots of 10, inactive ones at 2/3 size and
  half opacity (`pageIndicators.js`).
* **Drag:**
  * The neighbouring pages show for 20% of the width (`PAGE_PREVIEW_RATIO`, 150 ms).
  * Icons move aside after 200 ms over a spot, 10 ms apart (`DELAYED_MOVE_TIMEOUT`, `ICON_POSITION_DELAY`).
  * Over the middle of another icon the drop makes a folder. The outer 20 px of a tile mean "beside it"
    (`LEFT_DIVIDER_LEEWAY`).
  * The page turns after 1000 ms over a page preview, then every 1000 ms. Within 20 px of the screen edge it turns
    at once, on single monitor setups (`DRAG_PAGE_SWITCH_*`).
  * A drop on nothing returns the icon in 250 ms (`dnd.js:SNAP_BACK_ANIMATION_TIME`).
* **Folders:**
  * The tile shows the first 4 icons at 40% size (`FOLDER_SUBICON_FRACTION`).
  * Click grows a 720 x 720 dialog of radius 64 from the tile, 200 ms, ease-out-expo, with the rest shaded black 80%.
    The grid inside is 3 x 3 with pages.
  * The name is a label with an edit button. A new folder is named after a category its apps share, else "Unnamed
    Folder".
  * An icon dragged out of the dialog closes it after 500 ms (`POPDOWN_DIALOG_TIMEOUT`). The shade drops to 33%
    during the drag.
  * A folder whose last app leaves is removed.

## Search

Shots: `search-*`.

* Type anywhere in the overview. The results replace workspace or grid with a 250 ms cross-fade, ease-out-quad;
  the dash stays.
* Content is at most 1044 wide. App results come first, as a single row of tiles 30 apart, as many as fit
  (measured 6 at 175 pitch).
* Every other provider is a card of radius 24. The left column of 120 has the provider's icon and name, and a click
  there opens the app with the search. The right side has at most 5 rows of title and description
  (`search.js:MAX_LIST_SEARCH_RESULTS_ROWS`), with "n more".
* The first result is selected, so Enter opens it. Arrows, Tab and Down move on.
* Built in: apps, and system actions (power off, lock, log out, screenshot, and others) mixed into the apps by
  keyword (measured: "ca" also finds "Take a Screenshot").
* **Remote providers** speak `org.gnome.Shell.SearchProvider2` over D-Bus and are declared in
  `share/gnome-shell/search-providers/*.ini`. The user can order and disable them in settings. Slow providers appear
  when they answer, and results of a more specific query are requested as a subset of the last ones.
* "No results" shows only after every provider has answered, "Searching" until then (`search.js:874`).

## Gestures

All of it is `swipeTracker.js`. [gestures.md](gestures.md) has the details, the physical distances, scrolling and the pointer.

* Three fingers or more on a touchpad: up and down for the overview, left and right for workspaces. On a touch
  screen exactly three fingers.
* The first 16 px decide the axis (`DRAG_THRESHOLD_DISTANCE`). The other axis is then ignored until all fingers lift.
* **Progress.** A touchpad swipe of 300 px vertically or 400 horizontally is one step (`TOUCHPAD_BASE_HEIGHT`,
  `_WIDTH`), in unaccelerated deltas, so the distance does not depend on the monitor. On a touch screen one step is the
  monitor height, or its width plus the gap. Progress is 1:1 with no resistance; it stops at the first and last
  point.
* Natural scrolling flips the direction.
* **Release.** Velocity is taken over the last 150 ms (`EVENT_HISTORY_THRESHOLD_MS`).
  * Below 0.6 px/ms on a touchpad (0.3 on touch) the nearest point wins.
  * Above it the end point is projected with a deceleration of 0.997 per ms (0.998 on touch), and above a velocity
    of 2 with a parabola of factor 0.35. The nearest point to the projection wins, at most one away from where
    the swipe began.
  * Time is the remaining distance over the velocity, times 3 (`DURATION_MULTIPLIER`), and stays within 100 and
    400 ms. The upper limit grows with log2 of the points crossed. A release without speed uses 0.002 per ms.
* A swipe takes over the current value of an overview animation or of an earlier swipe. It cannot start during a workspace switch made with a
  key, which turns the tracker off (`workspaceAnimation.js:animateSwitch`). A cancelled swipe returns to its start on a touch screen; on a
  touchpad it counts as a release.
* The overview swipe runs through all three states: from the desktop one long swipe up can stop at the picker only,
  a second goes to the grid.
* Super+scroll switches workspaces outside the overview, and plain scroll does so inside it. A mouse wheel moves
  one workspace per 150 ms; a touchpad follows the fingers.
* Workspace swipes that start on a secondary monitor are ignored when workspaces are only on the primary one.
