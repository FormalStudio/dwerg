# Tiling layouts

Requirement 11 of [`VISION.md`](../VISION.md): three layouts in the core, chosen per workspace, and window managers as plugins. This says how they behave,
what model carries all of them, and which package builds what.

## In short

* **A layout is one function:** the arrangement as it was, and what happened, give the next arrangement. An arrangement is a small tree, never rectangles. Free, dwindle, scrolling
  and a plugin's layout all answer in it.
* **Everything else is written once** and works on the tree: smallest sizes, gaps, borders to pull, places to drop on, focus by direction, the view of a strip, motion.
* **A layout that stops moves nothing.** The next one starts from the arrangement that is there, since it speaks the same language. That holds for a plugin that hangs and for a shell that crashed.
* **The order of the windows belongs to the workspace,** not to a layout, so it survives every switch. Each layout's sizes are kept beside it, and a window that is away for a while keeps its place in them.
* **The compositor moves frames at once and waits for no app.** Only while a border is pulled do neighbours wait for each other, 100 ms at most.
* **Three fingers sideways move the strip under the pointer, and at its end the next workspace follows.** With one or two windows it is GNOME's swipe, unchanged.
* **The model comes with 2C, the two layouts with a package of their own, 2S.**

## What was read

Behaviour from the documents and sources of both, on 2026-12-24. No code is taken from either.

| | Commit | Licence |
| --- | --- | --- |
| [niri](https://github.com/YaLTeR/niri) | `7ad955d` | GPL-3.0: facts only |
| [Hyprland](https://github.com/hyprwm/Hyprland) | `f6bd81b` | BSD-3-Clause, checked in its `LICENSE` |
| [Hyprland's wiki](https://github.com/hyprwm/hyprland-wiki) | `b557374` | |

| Fact | Where |
| --- | --- |
| Opening a window should not change the size of others, and the focused window should not move by itself | niri, `docs/wiki/Development:-Design-Principles.md` |
| A focused column that is out of view is scrolled to the nearer edge. Centring it is a setting | niri, `docs/wiki/Configuration:-Layout.md`, `center-focused-column` |
| A column's widths go through 1/3, 1/2, 2/3; a new one has 1/2 | the same, `preset-column-widths`, `default-column-width` |
| Three fingers sideways move the view, up and down switch workspaces, four open the overview. 1,200 units of finger are one width of the working area | niri, `docs/wiki/Gestures.md`, `src/layout/scrolling.rs`, `VIEW_GESTURE_WORKING_AREA_MOVEMENT` |
| After a swipe the view rests where a column's edge meets the area's, or a column is in the middle, at the place nearest to where the speed would end | niri, `src/layout/scrolling.rs`, `view_offset_gesture_end` |
| Windows that resize together wait for each other, 300 ms at most | niri, `src/utils/transaction.rs`, `TIME_LIMIT` |
| A window that is out of sight for 3 s is told that it is suspended. niri took the time from Mutter | niri, `src/window/mapped.rs`, `mark_invisible` |
| Windows with a parent and windows of a fixed height float, over the tiled ones | niri, `docs/wiki/Floating-Windows.md`, `src/window/mod.rs`, `compute_open_floating` |
| Views, moves and sizes follow one critically damped spring of stiffness 800 | niri, `docs/wiki/Configuration:-Animations.md` |
| Dwindle splits the longer side of the active window's place. The new window takes the right or lower half, or with the default `force_split = 0` the half the pointer is on | Hyprland, `DwindleAlgorithm.cpp`, `addTarget`; wiki, `dwindle-layout.md` |
| The direction of a split is found again at each change, unless `preserve_split` is on. | wiki, `dwindle-layout.md`, "Quirks" |
| When a window closes, its sibling takes the whole place | `DwindleAlgorithm.cpp`, `removeTarget` |
| Shares go from 5% to 95%. Pulling a border keeps the size of the inner window that does not touch it | `DwindleAlgorithm.cpp`, `resizeTarget`, with `smart_resizing` |
| A lone column fills the screen by default | wiki, `scrolling-layout.md`, `fullscreen_on_one_column` |
| A layout can be a function in the user's Lua file that gets the area and the windows and places them | wiki, `custom-layouts.md`. It runs inside the compositor, which Dwerg does not allow |

## The model

In `crates/dwerg-layout`. No Wayland, no GPU and no time in it, like the rest of that crate.

```rust
/// How the windows of a workspace share it. Never says a pixel.
pub enum Arrangement {
    /// Windows lie where the user put them. What is snapped together is a group.
    Free { groups: Vec<Node> },
    /// One tree fills the work area.
    Fill(Node),
    /// Columns side by side, as long as they need. A width is a share of the work area's.
    Strip(Vec<Column>),
}

/// Its share of the width, and whether the user gave it that one.
pub struct Column { width: f64, by_hand: bool, node: Node }

pub enum Node {
    /// Also a window that is away for a while: `resolve` skips it, its share stays written.
    Window(WindowId),
    /// Room without a window, only in a group.
    Hole,
    /// Side by side or one over another. The shares of one split add up to 1.
    Split { axis: Axis, parts: Vec<(f64, Node)> },
}

pub trait Layout {
    /// Its name in the settings.
    fn name(&self) -> &str;
    /// What tells it from every other layout, also from one with the same name: two plugins may both have a "columns".
    fn id(&self) -> &str { self.name() }
    /// The next arrangement. `last` may come from any other layout.
    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement;
}

/// The workspace, the number of this question, the work area, the gap, the order, the focus, and of each window that is laid out its limits, its age and whether it is away.
pub struct Field<'a> { /* … */ }

/// Opened, closed, dropped somewhere, moved in a direction, next size, turned, the area changed, a window's limits changed.
pub enum Event { /* … */ }

/// Two of the commands of `Desktop`.
pub enum Command {
    /// The late answer to the question with that number. Changes nothing when the workspace has moved on since.
    Arrange { workspace: WorkspaceId, question: u32, arrangement: Arrangement, focus: Option<WindowId> },
    /// Another layout goes on where that of a workspace stops, with the arrangement on the screen. No window moves.
    TakeOver { workspace: WorkspaceId, layout: &'static dyn Layout },
    /* … */
}
```

* **A layout answers at once.** One that has to ask a plugin first answers `next` with what will do until then, and sends the plugin's answer as `Arrange`, with the number it found in the `Field`.
* **`Arrangement::resolve(&Field)`** is the one place that knows pixels. It gives each window its rectangle, the borders that can be pulled, the resting places of a strip, and the windows
  [there was no room for](#windows-that-float). 2C uses it for groups before a layout exists.
* **An absent window keeps its leaf.** Absent is one that is minimised, floats for now, is in the user's hand, or [has no room](#when-it-does-not-fit). `resolve` skips it: its neighbours in the split share its room in proportion, a split or a column with nobody present is skipped whole, and in a group its room stays open.
  So it comes back to its place and its share, and nobody has to remember them elsewhere. A window that closes, goes to another workspace or lands elsewhere loses its leaf. Who has no room is found by `resolve` itself, from the oldest window on, so it is right again by itself when there is room.
* **No two windows share a place.** A stack, where one hides the others, is not in the model. If a plugin needs it, 4A adds it together with a rule for how the hidden ones are shown and reached.
* **The core's layouts have no state.** What they need is in `last`. So they cost a function call for each change, and nothing while something moves.
* **Per workspace** the model keeps: the choice of a layout or none for the display's, the order, the last arrangement of each layout that was used there, and where the strip rests.
* **`Window::rect` stays what it is:** where the window is at rest, on the desktop, with the strip's position taken off. It may lie outside the output. Popups, the caret, X11 and the overview read it as before.
* **The free layout goes through the same type.** `Free` is an arrangement whose windows keep their own rectangles, and its groups are the same trees. What it costs the core is one `match`.
* **`last` keeps the unused layouts honest.** On a switch the kept arrangement of that layout is brought up to date first: windows that are gone leave it, new ones enter in the workspace's order. It is kept with the order it was left with, which says whether [the leaves are filled anew](#the-order).

### The order

A tree is read left before right and upper before lower. A new window comes after the one whose place it shares, or after the focused one, which for a dialog is the window it belongs to. Only the user's moving of a window changes the order, in whichever layout: it goes next to the window
it was put beside. Minimised and floating windows keep their place in it.

**In the layout that is in use a window that is moved moves its own leaf and no other.** Only an arrangement that was put away and comes back is brought in line with the order, and only when the order of its windows has changed since:

* in dwindle the *places* keep their shares and the windows fill them in order,
* in scrolling the *columns* keep their widths, sort by the order of their first window, and hold together. That a column holds a later window does not change the order.

Without a change of the order every leaf stays where it is. So free, dwindle and back gives every window its old rectangle, and so does dwindle, scrolling and back.

**A layout that takes over** from another, as when a plugin stops, gets the arrangement on the screen as its `last` and keeps each leaf, also when a plugin's tree does not follow the order. Nothing is filled anew then, since nobody has moved a window.

## Which windows are laid out

### Windows that float

Over the tiles, wherever the user puts them, and with everything a free window can do except snapping to edges.

| Floats | Why |
| --- | --- |
| dialogs and all windows with a parent | they belong to a window, not beside it |
| a window with a smallest size equal to its largest, in either direction | it cannot take a place |
| picture-in-picture, "always on top", "on every workspace" | the user or the app said that it lies over others |
| a [game](../ARCHITECTURE.md#games) that is not fullscreen | a change of size can cost it its picture |
| an X11 window that asks for a place and says that the user chose it, and every window in no list | it knows where it belongs |
| what `[[windows.rule]]` or the user says | always wins, both ways |
| a window [there is no room for](#when-it-does-not-fit) | until there is |

It is decided at the window's first commit, which has no picture yet, because its size is sent right after it. By then an app has said its parent, its limits and its name. An X11 window is asked when it wants to be shown. It is decided again when a window becomes a dialog.
Later limits change nothing: some apps fix their size for a moment at the start, and a window in use must not jump out of its place.

A dialog lies over the middle of its parent and moves with it when the strip moves, unless the user keeps it above others or on every workspace. Every other floating window stays on the screen.

### Fullscreen, maximised, minimised

* **Fullscreen** covers the output and leaves the arrangement as it is. In a strip it is a column as wide as the output, so a swipe goes away from it and back without ending it. The bar is under it while it has
  the focus and rests; its layer changes only when nothing moves, so the bar never appears over half of a moving window.
* **Maximised** covers the work area. In a strip it is a column of the full width.
* **Minimised** is absent: the others close up, its leaf stays, and it comes back to its place with the share it had.

### When it does not fit

A tile is never smaller than the window's smallest size, and never than 200 by 120 px.

* **Dwindle, a new window:** split the focused place along its longer side; if one half would be too small, along the other; if that fails too, the largest place that can be split. If no half is large enough, the others make room: it splits the focused place, and all shares give way down to the smallest sizes.
  Only if that is not enough either does it get its leaf beside the focused one and is absent: it floats until there is room.
* **Dwindle, a smaller area** (another display, a dock at an edge): shares give way down to the smallest sizes. If that is not enough, windows are absent and float, and return to their leaves when there is room. Room is given from the oldest window on: each keeps its place if it fits beside those that have one already. So one window that is too large for the screen floats alone, and the younger ones stay.
* **Scrolling:** a column is as wide as its widest smallest size, also wider than the screen; then it has a resting place at each end. A window that has no room under the others of its column has a column of its own right after it, whatever took the room: a limit that changed, a lower display, or its return from being minimised.
  `resolve` does this and the arrangement does not change, so the column is whole again when there is room. Once the user moves or resizes something in the strip, the columns stay as they are seen then. A window that is taller than the area floats.
* **Whoever is moved gives way.** A key or a drop that would cost another window its place does nothing, and a dropped window goes back to where it was; the places it cannot have are not offered while it is dragged. In a strip a window that is dropped on a column without room for it gets a column of its own beside it.
  A window that comes from another workspace, or floated until now, counts as opened last, so it is the one that floats.

A client that still draws larger than its place is cut off at the place, with its upper left corner kept. One that draws smaller, as terminals do for whole letters, stays at the upper left, and corners and shadow follow the picture.

## Free

GNOME, with 2C's halves, quarters and groups. It is the default, and nothing here changes it. Groups are the trees above, with holes where nothing lies yet.

## Dwindle

* **A new window halves the focused one's place,** along its longer side, and takes the right or lower half.
* **A split keeps its direction,** so pulling a border never flips two windows. Hyprland does this only with `preserve_split`. When the area turns from wide to tall, every split turns with it, and back again when it turns back.
  `Super+Shift+R` turns the split of the focused window by hand.
* **A border has a share, and the share stays** when windows open and close elsewhere. Pulling a border changes the windows that touch it; those behind them keep their pixels, and their shares are written anew. `Super+R` takes the focused window through those of `tiling.widths` that are less than 1, as shares of the smallest split it shares with a window that can be seen, and leaves out what would change nothing.
* **A key moves a window one step.** It takes the near half of the place of the next window on that side, and from there it goes past it: 2 in `H[1 V[2 3]]` goes left to `1 2 3` and then to `2 1 3`. The same keys lead back along the row.
* **When a window closes,** its leaf goes and the other half of its split takes the place, with its inner shares as they were. Only that half changes size.
* **The focus** then goes to the window used last on the workspace, as everywhere.

## Scrolling

* **A new window is a column to the right of the focused one,** half as wide as the work area. No other window changes its size.
* **A lone column fills the area,** unless the user gave it a width. The second window takes the right half. This is the only time opening a window changes another one, and it is what two halves in GNOME look like.
* **Widths:** `Super+R` goes through `tiling.widths`: 1/3, 1/2, 2/3 and the whole. A border can be pulled to any width. The edge that is not pulled stays where it is on the screen, and the columns beyond the pulled edge are pushed.
  While it is pulled the strip may stand past its end, and goes back to it when the button is released.
* **A column's width follows from its share, the area and the gap alone,** rounded down to a whole pixel. So no column depends on another one, and those whose shares make 1 always fit into the area. What the rounding leaves, less than a pixel for each column, stays open at the end. In a tree the last part takes it.
* **Several windows in a column** share its height by shares. `Super+Ctrl+Left` or `Right` puts a window into the column beside it, or out of a shared column to that side.

### What the view does

* **It moves as little as possible:** the focused column is shown whole, at the edge it came in from. `tiling.follow = "centre"` puts it in the middle instead.
* **A window to the left that opens, closes or changes its width does not move the focused one.** The view takes up the difference.
* **A strip narrower than the area** is in the middle of it.
* **It rests** where the left edge of a column is at the area's left, or its right edge at the area's right, never past the first or the last column.
* **After a swipe** the focus stays with its window if that is still whole in the view. If not, it goes to the nearest column that is.
* **A press on a column at the edge** gives it the focus at once and brings it into view when the button is released, so that a selection does not run away from the pointer.

### Three fingers sideways

The strip and the workspaces lie on one line, which is what GNOME's sideways workspaces suggest.

1. **The strip under the pointer moves,** that of the display the pointer is on when the fingers go down, whichever has the focus. It stays the same one until they are lifted. This is how GNOME chooses the display of a swipe.
2. The strip follows the finger. 400 units of the touchpad are one width of the area, the same speed as GNOME's workspaces, so the hand feels no change where one passes into the other.
3. **At the end** it gives way like every last stop, and the swipe does not go on to the next workspace. What gives way is the workspace with everything on it, so **the edge of the next workspace shows** beyond a gap, as in the middle of a switch, and goes back when the fingers are lifted. Where nothing follows only the wallpaper shows. So the
   user sees at the end whether another swipe leads on.
4. **A swipe that begins at the end and goes on outward switches the workspace.** "At the end" means where the strip is going to rest and not where it is: after a flick to the last column a second flick outward switches at once, also while the strip is still on its way. It goes on to its end by itself while the workspace follows the finger.
   With a strip that fits the screen both ends are here, so it is GNOME's swipe.
5. **Fingers that go down on a moving strip catch it** and move it on from where it is. Only outward, on a strip that is on its way to its end, do they switch the workspace. The first direction decides, by the distance at which every swipe chooses its axis.
6. **A swipe that is taken away,** as when a fourth finger comes down, puts the strip back and leaves the focus.
7. **`touchpad.natural-scroll = false` turns every swipe of the desktop round,** as in GNOME. An app hears what the fingers did.

With `workspaces.displays = "primary"` a secondary display has one workspace, so nothing follows its strip: it gives way on both sides and stops there, with the wallpaper beyond it. The workspaces of the primary display do not move by a swipe over another one, as in GNOME.

`gestures.three-horizontal` has the new default `"sideways"` for this, which on other layouts is `"workspaces"`. Four fingers sideways switch the workspace wherever the strip is, and up and down stays the overview. 1A's tracker does the rest: no filter, the speed of the last 150 ms, a rest counts as no speed, any
motion can be caught, the focus changes on release. A strip may cross any number of stops in one swipe.

Super with the wheel stays GNOME's switch between workspaces.

### Out of view

* **A window is drawn on its workspace's output only.** The scene has a tree for each output, so nothing of the strip can appear on the next display. A free window that lies over two displays is drawn on both, which 2C builds, and it asks the model which of
  the two it has. It never decides by where the rectangle lies.
* **During a switch between workspaces** a strip is clipped to its own workspace. A clip as large as the output must not end scanout.
* **Frame callbacks:** a window with a pixel on the output gets them at the output's rate, every other one once a second, as on a hidden workspace. A window is woken before it is seen: when a key moves the view, what lies on the way, and under the fingers what is less than a width away.
* **After 3 s without a pixel** a window is told `suspended`, on hidden workspaces and minimised as well. That is GNOME's time.
* **A window that is being recorded** counts as seen (3B).
* **While the strip moves** a thin bar at the lower edge shows the columns and the part in view, and goes a second later, like GTK's scroll bars. A window that opens out of view without the focus lights its part of the bar. It is as wide as 40 % of the area, 480 px at most, and is not there when every column is in view,
  in the overview, over a fullscreen window and on a workspace that is left. It stays as long as fingers have the strip, and past the end of a strip its lighter part stays at the end.

## Both

### Keys

Super and the arrows put a window at a side in GNOME. On a laid out workspace every window has a side already, so there the arrows go from window to window. A binding has a scope for this, *free* or *laid out*, and two actions may
share a shortcut when their scopes do not meet. GNOME's bindings have such a list of modes too.

| Keys, laid out | Action |
| --- | --- |
| Super+arrows | focus the window in that direction, and at the end of the strip or tree the next display |
| Super+Shift+arrows | move the window that way: to a tile, or out of a column it shares. At the end of the strip or tree the next press moves it to the next display. One that has no room there stays where it is and does not go on to the display |
| Super+Ctrl+Shift+arrows | move the window to the display in that direction at once, on every workspace. This is what Super+Shift+arrows do in GNOME and among free windows. GNOME binds nothing to these keys |
| Super+R; Super+Shift+R | next size; in dwindle turn the split, in scrolling the size before |
| Super+Ctrl+Left, Right | into and out of a column, scrolling only |
| Super+T | choose the layout, on every workspace |
| Super+Shift+T | let the window float, or take it back |

Everything else is as in free: Alt+F10 and the title bar maximise, Super+H minimises, Super and a number go to a workspace. Direction means the nearest tile whose place lies that way and shares at least 8 px of the side, or half of the shorter side if that is less; among several, the one used last. The focus and a window that moves go to the same one. Floating windows are reached by Alt+Tab and by a click, and an arrow leads from
them to a tile. `Super+T` and `Super+Shift+T` belong to the core and no plugin can take them.

### Dragging

* **A tile comes loose after 48 px,** as in GNOME. Its leaf stays until it lands elsewhere, and its room stays open meanwhile, the one case where an absent window's does outside a group. A mark like GNOME's tile preview shows after 200 ms where it would go.
* **Where it lands:** in the outer quarter of a tile, beside that tile on that side; in its middle, the two change places; between two columns, as a new column.
* **Ctrl turns it round:** a tile stays floating where it is dropped, a floating window becomes a tile. Without Ctrl, a floating window goes on floating.
* **At the left and right edge** of a strip, within 48 px, the strip moves toward the pointer, one width of the area a second at most.
* **Escape** puts everything back.

### Between workspaces and displays

* **A window that goes elsewhere** enters there as a new window would, after the focused one. Its free rectangle goes along, and so does its column's width from strip to strip.
* **A workspace that goes to another display** keeps a layout the user chose for it, and else takes the display's. So on the owner's laptop alone the monitor's workspaces scroll, and at the desk they are free again, with every window where it was.
  The free rectangles are kept as they were on that display, not as they would be cut down for the smaller one. [displays.md](displays.md#what-returns-and-what-the-user-changed-meanwhile) has the rule for all of it, and a display that is held for a moment counts as there, so its layouts stay.
* **A dynamic workspace** that is made new has the display's layout.

### Gaps and corners

`tiling.gap` and `tiling.outer-gap` hold for all layouts and are 0 by default, as halves in GNOME are. At 0 the windows get `tiled` for the sides that touch something, so apps draw no shadow and square corners there. With a gap they
get no such state and stay round, with their shadow in it. Sizes are the layout's in both cases.

### Overview and Alt+Tab

* **The overview shows every window of a strip,** also those out of view, in the order of the workspace. Nothing in it scrolls. Those out of view fly in from the side they lie on.
* **The small workspaces** in the strip under the search show what the workspace shows, clipped to it.
* **Alt+Tab** knows nothing of layouts. The view follows the window that was chosen.

### X11

A laid out X11 window is told its real place whenever the view rests with a part of it on the output, since programs place their menus by it. One that is out of view hears nothing. Its override-redirect windows
are drawn on its output, also when their place lies on the next one. Asking for a place is answered with the place it has. An X11 window has answered a size with its first picture of that size, since it cannot acknowledge one.

### Notch and safe area

The work area is without the notch, so nothing here knows it. Fullscreen follows the rule all windows have.

### After login

The layout, the order, the shares and widths, the resting place and each free rectangle are written with the window's place (4E). A window that returns late enters at its old place in the order, and the arrangement grows as they come.

## What is drawn while windows change size

An app answers a new size when it is ready, and each takes its own time. The arrangement is already the new one by then: focus, clicks and keys use it from the first moment.

**On a command** (a window opens or closes, a key, another layout):

1. Every frame moves to its new place at once, all by the spring `move` of [`shared/spec.md`](shared/spec.md#motion). An arrangement always uses the spring and never GNOME's curve: two neighbours stay together only when both
   follow the same linear law from where they are, however often it is interrupted.
2. In its frame each window shows its old picture, stretched, as GNOME does when a window is maximised. When the new picture comes it fades over the old one until the frame rests, or in 100 ms if it rests already.
3. **The limit is 1 s.** A window that has not answered then is shown at its own size, cut off at its place. Nobody else waited for it at any time.

A new window is given its size before its first picture, from the arrangement it will be in, so it draws once. The others make room when it has that picture and not before: an app that takes two seconds to start leaves no hole.

**While a border is pulled** the pictures have to fit each other at every moment, and stretched text under the hand looks broken. So here the windows of a border are one set:

1. The set gets one size and no other until all have answered. Then the newest one is sent.
2. The screen shows the last size that all have answered: windows, border and gap from the same moment. An app that was faster is held back like a picture whose fence is not ready.
3. **The limit is 100 ms,** which [no app has needed](#how-fast-apps-answer). After it the others go on without the late one. That window is stretched until it answers, and it is not waited for again during this pull unless it answers in time once.
4. A border that moves only the windows of one column, or a free pair, is the same thing with a smaller set.

When only one X11 window resizes, its frame follows the pointer while Xwayland delivers the next picture. The app still has only one size to answer.

A shared border can lag behind the pointer by the answer of the slowest app that is still in time. The alternative is a border under the pointer with a hole or a cut on one side of it, which is what people call flicker.

**Edges are on whole pixels, also while they move,** and both neighbours round the same number. Otherwise a line of wallpaper shimmers between them. The offset of a strip is rounded too: it is a shift without a change of size, and text stays sharp in it.

### How fast apps answer

From the size that is sent to the commit that answers it, with its buffer ready, while the border of half the panel goes to and fro for five seconds. An M4 laptop at 120 Hz and scale 2, 2026-12-25. Two runs, one of them with ten processes
that keep the cores busy, which made no difference. Each app alone, then with Ghostty at the other side of the border. In ms, the highest of the four:

| App | Half of them | 95% | Longest |
| --- | --- | --- | --- |
| GTK 3 | 16 | 21 | 35 |
| GTK 4 | 23 | 41 | 57 |
| Qt 6 | 9 | 16 | 27 |
| Chromium | 12 | 23 | 59 |
| Electron | 8 | 16 | 36 |
| Firefox | 18 | 38 | 67 |
| Ghostty | 13 | 23 | 40 |
| NativeDesktop | 11 | 20 | 34 |

Of 15,000 answers 6 took more than 50 ms and none 100. `just apps` measures the same in the container, where the drawing is done by the processor.

## Finding it and switching it

Names a person can read: **Free**, **Split**, **Scrolling**. In the file they are `"free"`, `"dwindle"` and `"scrolling"`. The search in Settings finds them by "tiling", "dwindle", "niri" and "Hyprland" as well.

| Where | What is there |
| --- | --- |
| **Settings, "Windows and tiling"**, at the top | Three large pictures side by side, chosen like the light and dark style. Each shows its windows moving when it is pointed at or focused, and one line below: "Windows stay where you put them", "Windows share the screen", "Windows stand in a row you swipe through". With two displays a row for each. Below: gap, widths |
| **Right click or a long press with a finger on the desktop** and on a workspace in the overview | "Window Layout" with the three, and "As the Display". It is for this workspace |
| **Super+T** | A small popup in the middle, like the one for input languages: the three pictures with their names. The first press selects the one after the layout in use and each further press goes on, as do the arrows. Letting Super go chooses, Escape leaves everything as it was. It comes up after 150 ms, so a short press just takes the next one. |
| **Quick settings** | A tile "Window Layout" with the current name and the same three below. It is there once a layout other than Free is in use somewhere, as the Wi-Fi tile is there once there is Wi-Fi. Somebody who never tiles never sees it |
| **Window menu**, laid out | "Float", and "Always Float" for the app, which writes a rule |

* A layout of a plugin appears in each of these places beside the three, with the plugin's icon.
* **What a screen reader gets of the popup** was read once, on 25 December 2026: a list box "Window Layout" with the options "Free", "Split" and "Scrolling", each with a click, and one of them selected. The one selected was "Free" after "Scrolling" had been chosen and the key pressed again, as on the screen.
  For that `render` in `crates/dwerg-shell/src/layouts` called `window.activate_a11y()` and wrote `window.debug_a11y_tree_json()` to a file after each frame, with `gpui-pre`'s feature `test-support` turned on in a copy of the repository, during `cargo nextest run -p dwerg-test --test desk -E 'test(/tiling::shown::a_click/)'`. None of that is in the shell: the feature changes how its tasks run.
* The switch happens at the choice and not while going through the list, so an app gets one new size and not three. All windows go to their new places in one movement.
* On a workspace with a fixed number the choice is written to `[[workspaces.layout]]` in the user's file, and "As the Display" takes it out again. The choice counts until the file says it; from then on, and as soon as something else is written there by hand, the file does. On a dynamic one it lives as long as the workspace.
* The pictures come from a design package, in `docs/design/tiling/`: the popup, the cards, the menu, the tile, the mark for a drop, the bar under the strip.

## Settings

| Key | Type | Default |
| --- | --- | --- |
| `tiling.layout` | name of a layout | `"free"` |
| `layout` in `[[display]]` | the same | none: `tiling.layout` |
| `[[workspaces.layout]]` | workspace number, layout | none: the display's |
| `tiling.gap`, `tiling.outer-gap` | 0 to 64 px | 0, 0 |
| `tiling.widths` | list of shares, 0.1 to 1 | 1/3, 1/2, 2/3, 1 |
| `tiling.column-width` | share for a new column | 1/2 |
| `tiling.follow` | `"least"`, `"centre"` | `"least"` |
| `gestures.three-horizontal` | action, with `"sideways"` new | `"sideways"` |

A change in the file is applied like one in Settings, while windows are open. A name nobody knows, such as that of a plugin that was removed, counts as the core's layout next to it: the arrangement stays, and the page says so.

## A plugin as window manager

The plugin is one more `next`, with the wire in between. The compositor keeps the arrangement and does all the work with it, so a plugin has no part in any frame.

```toml
[permissions]
windows = "control"

[[layout]]
id = "main-and-stack"
label = "Main and Stack"

[[layout.command]]
id = "promote"
label = "Make this window the main one"
key = "Super+Return"
```

```js
layout.on("main-and-stack", ({ windows, area, focus, event, last, state }) => ({
  arrangement: split("row", [[0.6, windows[0]], [0.4, column(windows.slice(1))]]),
  next: …,        // the same with one more window, for the moment one opens
  focus: …,       // only as the answer to a command of its own
}));
```

The default key has to hold Super, or Ctrl and Alt together. Any other, a plain letter or Ctrl+V, would be taken from the apps: it stays unbound until the user gives the command a key.

What a plugin may own, and how it is carried out:

| | The plugin says | The compositor |
| --- | --- | --- |
| Where windows go | an arrangement: a tree or a strip | checks it, resolves it, moves the windows |
| Focus by direction | a table with the answer, if it wants others than the nearest tile | uses the table that is there when the key is pressed |
| Moving a window | nothing: it hears where a window was dropped or sent | edits the tree at once, and takes the plugin's correction |
| Its own commands and keys | id, label and a default key | binds them. A taken key stays unbound, as for all plugins |
| State per workspace | up to 4 KB of text with an answer | keeps it with the workspace, hands it back after a restart of the plugin or the session |
| Windows it does not want | leaves them out | they float. An absent window is marked in the question; left out, it loses its leaf and comes back as a new one does |

**It is never waited for.** The question goes out with a serial, and the compositor goes on with what it has:

* A window opens: the last answer's `next` is used if there is one. Else the core's layout puts it beside the focused one.
* A window closes: the core's rule, the others take its room.
* The answer comes: the windows go there by the same spring. An answer to an old serial is dropped, and there is one question at a time, with the newest state.
* **After 100 ms without an answer the question is withdrawn and counted as late.** The next one goes out at once, with the newest state and as "changed", never as the command again. So a slow moment costs one answer, and a plugin that hangs is found 300 ms after the first change, without another one having to happen.
* **An answer moves the focus only if it is one to the plugin's own command, and no key, button or touch came after the one that gave it.** If one did, the arrangement counts and the focus stays, or what is being typed, a password perhaps, would land in another window. A late answer counts for nothing, as above.
* The question waits while a border is pulled, a window is dragged or a finger is down. One that is open when that begins is withdrawn and not counted.

**What a hostile or broken one can do** is in [plugins.md](../research/plugins.md#window-layouts): an answer needs a question, each window is in it at most once, at most 64 windows and 32 levels, shares from 5 to 95%, no window behind another tile, no focus without a key of its own, no title without the permission. More than 64 windows on the workspace: it is not asked.

**When it dies, or is late or wrong three times in a row,** the core's layout takes over, from the arrangement that is there: scrolling for a strip, dwindle for a tree. [Each leaf stays](#the-order), so no window moves until the next change, and then only as far as that change asks. The same happens when the shell dies, since the plugins go with it.
A plugin that is started again gets its state and the arrangement and goes on.

### What the spike has to settle

It decides how a plugin answers, not whether it may. In `spikes/plugins`, before 4A fixes the message, with 20 windows opened and closed in a row, and a plugin that answers after 0, 20 and 200 ms, through the shell, on a host at rest and a busy one:

1. **Three ways to answer an opening:** the question alone; with `next` said beforehand; with an arrangement for each window that may close as well. Counted for each: sizes sent to each app, movements that can be seen, frames. The least of the three that gives one movement at 200 ms wins. If none does, `next` stays, and the second movement is a glide.
2. **How often a round trip through the shell misses the next frame.** 29 µs were measured without a shell that is busy drawing. Whether 100 ms and three in a row are the right point to give up follows from it.
3. **The change of hands:** the plugin killed in the middle of an answer, during a drag and during a swipe. 0 px of movement.
4. **64 windows** in one answer: processor time in the plugin, the shell and the compositor, and what a hostile tree of that size costs the check.

One more question is not the plugin's:

* **The hand:** 400 units for a width against niri's 1,200, and the spring `move`. Only the owner's touchpad answers it, so both are constants in one place, tried in the first hardware session, and no settings.

## Budgets and tests

Counts, in `budgets/2S.toml`, those for groups in `budgets/2C.toml`:

| | Budget |
| --- | --- |
| Sizes sent to a new window before its first picture and after it | 1 and 0 |
| Sizes sent to other windows when a column opens or closes, from the third on | 0 |
| Sizes sent to a window for one command or one change of the layout | 1 at most |
| Sizes without an answer, for each window, while a border is pulled | 1 at most |
| Sizes, calls of a layout and commits by the shell while a strip moves under the finger | 0 |
| Finger to the frame that shows the strip moved | the next frame |
| Quads for windows without a pixel on the output | 0 |
| Frame callbacks to them | 1 a second |
| Full-screen passes a moving strip or arrangement adds | 0 |
| Pictures drawn for a window that changes size | 2 until the fade ends, then 1 |
| Wakeups at rest | 0 |
| Frames missed because of a layout plugin (4A) | 0 |

**The model,** with random commands, limits, areas and layouts, after each command:

* every window is in exactly one place: a tile, a group, floating or minimised, and has one leaf at most; none is lost by any row of switches,
* a window that was away and comes back without a change between has its old rectangle, and so have all others: minimised, floated, dragged and put back, without room for a while,
* tiles do not overlap, fill the area exactly at gap 0, and none is smaller than its smallest size,
* the focused column is whole in the view, or wider than it; resting places ascend,
* a switch away and back without a change between gives the same rectangles, and so does another display and back,
* a takeover by the core's layout changes no rectangle, from random trees whose leaves do not follow the order, and a window moved after it moves its own leaf only,
* two edges that meet at rest meet at each of 20 random moments of a motion that was interrupted at random.

**The desktop,** in `tests/desk/tiling.rs` with the virtual clock:

* Two outputs, a strip on the first, eight columns. In no frame of a swipe is a pixel of it on the second. Golden pictures at rest, in the middle of a swipe, and in a switch of workspaces.
* A swipe over the strip, one to its end, one that begins there. With two columns the third is a switch of workspaces with GNOME's numbers.
* A second flick 50 ms after a first one to the end switches the workspace, a second one inward catches the strip. A picture at the end, with a workspace beyond it and without.
* Strips on both displays, the focus on one and the pointer on the other: the second moves. In `"primary"` mode the secondary's gives way at its end, and no workspace changes.
* Clients that answer a size after 0, 50 and 300 ms, with another size than asked, and never: commands and pulled borders, each picture at the limits above. No frame in time shows two windows of a border from two moments, and at gap 0 no pixel of wallpaper is between two neighbours.
* Each row of [the table of floating windows](#windows-that-float), and a dialog that moves with its parent.
* A game, fullscreen in a strip: swiped away and back without another size, and scanned out again after it (2A's list of reasons).
* A monitor unplugged and plugged in again, with free on it and scrolling on the panel: every rectangle as before. Then the random rows of 2T's tests ([displays.md](displays.md#budgets-and-tests)) with dwindle, with scrolling, and with a different one on each display.
* `suspended` after 3 s, gone with the first pixel.
* The layout changed in the file, by key and in Settings, with ten windows open.

**On hardware:** missed frames in 200 swipes over a strip with eight windows, on the panel beside a monitor in use, in `dwerg-session report`, within the budget the overview has.

## Who builds it

* **2C lands the model first:** the arrangement, `resolve`, the choice per workspace, the free layout with its groups, floating, the sets for a pulled border. It needs all of it for groups anyway, and a tree of its own beside this one would be written twice. The rest of 2C goes on after it.
* **2S begins on that,** beside the rest of 2C: dwindle, scrolling, the strip in the compositor, the keys, the places to choose a layout. It is small, since `resolve`, borders, dragging and floating are there.
* **The owner's first login does not wait for 2S, the end of M2 does.** So he starts with the halves and groups he has now, and gets the layouts on his laptop as an update in the same milestone.
* **4A** spikes and builds the plugin's side. The core owner adds the message.
* Small parts elsewhere: scopes of bindings in 2B, the settings in 2G and 3G, places of X11 windows in 2O, a recorded window out of view in 3B, the arrangement after login in 4E.

What 1A, 1C and 1F must have for this, so that no layout has to change them later:

| | |
| --- | --- |
| 1A | A size that a window took by itself is a command of its own, which never changes its output. Only its place changed is a change of its own, which the shell does not hear. The model answers which windows have a size from it, which sides touch, and the size of a window before it opens. `Window::rect` may lie outside the output. A tracker's stops need not be evenly spaced |
| 1C | Asks those questions and knows no kind of tile. A window without a pixel on its output counts as hidden |
| 1F | One node for each workspace in each layer of windows, with its windows and their popups in it. A strip's offset and clip go there |
