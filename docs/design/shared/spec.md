# Parts the shell's panels share

Used by Now Playing, the emoji picker and the headphones panel. A part that is written here is not written again
elsewhere. Sizes are logical pixels. GNOME's numbers come from `docs/research/gnome/geometry.json` and from the values
in GNOME Shell 51.2's theme; where Dwerg differs, the reason is next to it.

`dwerg.css` and `dwerg.js` in this folder draw these parts for the HTML mockups. They are drawings, not code to port.

## Who draws what

| Compositor | Shell (GPUI) |
| --- | --- |
| Where a panel is, how large, how opaque, its opening and closing | What is in the panel |
| The surface behind it: colour, border, 1 shadow, corners, blur | Transparent where the surface should show |
| Motion of a child surface from one rectangle to another | The rectangle, once, at its target |

So a panel paints no background, no border and no shadow. Its role asks for a material.

**Child surfaces.** Anything that redraws by itself (a moving cover, a spectrum) or moves a long way is a surface of its
own, attached to the panel at a rectangle and placed above or below the panel's own picture. A new rectangle is a
target: the compositor gets there with the `move` spring. The panel itself is not redrawn meanwhile.

## Colour roles

| Role | Dark | Light | Flexoki dark | For |
| --- | --- | --- | --- | --- |
| `surface` | `#36363a` | `#fafafb` | `#1c1b1a` | behind a panel |
| `border` | `#424247` | `#e6e6eb` | `#343331` | 1 px, inside the edge |
| `card` | `#47474c` | `#ffffff` | `#282726` | a group of rows, a menu |
| `control` | `#48484c` | `#e0e0e1` | `#343331` | button, entry |
| `control-hover` | `#525256` | `#d6d6d7` | `#403e3c` | |
| `control-press` | `#5f5f63` | `#c9c9cb` | `#575653` | |
| `text` | `#ffffff` | `#222226` | `#cecdc3` | |
| `text-second` | `#b8b8ba` | `#626265` | `#9f9d96` | second lines, times, names |
| `track` | `text` at 10 % | `text` at 10 % | `text` at 10 % | the empty part of a slider |
| `knob` | `#e8e8e8` | `#222226` | `#cecdc3` | |
| `accent`, `on-accent` | theme, `#ffffff` | theme, `#ffffff` | `#4385be`, `#fffcf0` | |
| `focus` | 60 % accent, 40 % white, at 80 % | accent at 80 % | as dark | the 2 px ring |

The palette file has more names than the shell needs, since it draws no window and apps do ([`nativedesktop-apps.md`](../nativedesktop-apps.md#token-names)):

| Role | Dark | Light | Flexoki dark | For |
| --- | --- | --- | --- | --- |
| `window` | `#222226` | `#fafafb` | `#100f0f` | an app's window |
| `view` | `#1d1d20` | `#ffffff` | `#100f0f` | a list or a text in it |
| `sidebar` | `#2e2e32` | `#ebebed` | `#1c1b1a` | the column beside it |
| `window-card` | `#333337` | `#ffffff` | `#1c1b1a` | a group of rows on `window`. `card` is the one on `surface` |
| `danger` | `#c01c28` | `#e01b24` | `#af3029` | fill of a destructive button, wrong input |
| `success` | `#26a269` | `#2ec27e` | `#66800b` | |
| `warning` | `#cd9309` | `#e5a50a` | `#ad8301` | |
| `selection` | accent at 40 % | accent at 25 % | accent at 40 % | selected text |
| `osd`, `on-osd` | `#2e2e33`, `#ffffff` | as dark | `#282726`, `#cecdc3` | the OSD, controls over a picture |
| `shadow` | `#000000` | `#000000` | `#000000` | each part takes its own share of it |

GNOME's values are libadwaita 1.10's, as `nd-theme` has them.

GNOME's second text is `#b2b2b4` and `#6b6b6e`. On a card or a button those are 4.4:1 and 4.0:1, so both move a
step towards the text colour. Every pair in the table that text uses is 4.5:1 or more, with one rule: on
`control-hover` and `control-press` the second text becomes `text`.

**White on GNOME's accent is 3.8:1.** That is enough for an icon (3:1), not for text. No text on `accent` in any size
used here: labels go beside or under the accent, never on it.

### In the bar and on the lock screen

* The bar on an output with a notch is black in light mode as well, with the dark roles.
* On a bar item's hover and open fill, the second text becomes `text`.
* A card on the lock screen is black at 32 % over GNOME's lock wallpaper (blurred, 65 % brightness), with all text and icons
  `#fafafb` in both modes: 4.7:1 over a white wallpaper.

### Material

| | Surface colour over what is behind | Behind it |
| --- | --- | --- |
| Blur off (GNOME's look, and always in power saver) | opaque | nothing |
| Blur on, dark | 80 % | blur radius 30, brightness 0.6 |
| Blur on, light | 86 % | blur radius 30, brightness 1.0 |

With blur on, `text-second` is `#c2c2c4` in dark and `#565659` in light, so it stays above 4.5:1 with a white window
behind a dark panel and a black one behind a light panel. Shadow: 0 2 px 4 px, black at 20 % (dark) or 5 % (light).

## Type

Adwaita Sans, or the interface font from Settings. One scale, GNOME's, at 11 pt.

| Name | Size, weight | Line | For |
| --- | --- | --- | --- |
| `heading` | 20 px, 800 | 25 | one per panel |
| `title` | 14.667 px, 700 | 19 | rows, buttons |
| `body` | 14.667 px, 400 | 19 | |
| `caption` | 12 px, 400 | 15 | second lines |
| `caption-strong` | 12 px, 700 | 15 | section names |

Digits that change use tabular figures. Text that does not fit ends in `…`. Nothing scrolls sideways.

## Panel frame

The quick settings popup.

* Width 402: 1 px border, 18 px padding, 364 px of content. Corners 36 px.
* 6 px under the bar, at least 6 px from the output's edges. Centred on what opened it, then pushed inside.
* Rows are 12 px apart. Corners inside are concentric: 36 - 19 gives **18 px** for anything as wide as the content
  (card, menu, cover).
* Never taller than the work area minus 12 px. What scrolls is the list inside, not the panel.
* One panel is open at a time. Opening another from the bar moves the focus, and both motions run together.

A small popup at the caret (emoji picker, clipboard history) has GNOME's menu corners instead, 20 px, with 8 px of
padding and 12 px corners inside.

## Header row

38 px high, the first row, laid out as the top row of quick settings.

* **Left:** the switcher (below), or a title in `title`. On a second page: a 38 px back button (`go-previous`), 12 px,
  then the title.
* **Right:** up to three 38 px icon buttons, 12 px apart.
* A second page replaces the content of the same panel. The new content fades in, the old one is gone at once, and the
  frame changes height with the `move` spring. `Escape` goes back one page, then closes.

## Switcher

Which player, which headset. A pill in the header, like the battery pill of quick settings.

* 38 px high, corners 19, `control`. 15 px, icon 16, 9 px, name in `title`, 8 px, `pan-down` 16, 12 px. At most 250 px
  wide; the name gets the `…`.
* **With one thing to show it is not a button:** no fill, no arrow, the same place.
* It opens a **menu**: a `card` with 18 px corners, 364 px wide, 6 px under the header, over the content. Rows of
  48 px with 12 px corners and 6 px around them. Shadow 0 4 px 16 px, black at 30 %.
* Row: 12 px, icon 16, 12 px, name in `title` over a `caption`, `object-select` 16 on the current one, then one
  32 px icon button for the thing people open the menu for (play and pause, connect).
* More than five rows scroll, see Lists.
* Keys: `Enter`, `Space` or `Down` opens with the focus on the current row. `Up` and `Down` move, `Right` reaches the
  row's button, `Enter` picks and closes, `Escape` closes and gives the pill its focus back.
* Name: "Player, Kopuz", role button with popup, expanded or collapsed. Rows are menu items with a checked state.

## Icon buttons

| | Size | Icon | Fill |
| --- | --- | --- | --- |
| Header | 38 | 16 | `control` |
| Plain (shuffle, like) | 38 | 16 | none, `control` on hover |
| Main (play) | 48 | 24 | `control` |
| In a row | 32 | 16 | none, `control-hover` on hover |

* **On** is `accent` behind an `on-accent` icon, as a quick toggle that is on. The accessible state says it as well,
  and the icon differs where the set has two (a filled and an open star).
* **Unavailable:** the icon at 40 %, no hover, out of the focus order. It keeps its place.
* **Pressed:** `control-press`, at once. No change in size: GNOME has none, and these are pressed all day.
* A tooltip after 500 ms names it, at once when another tooltip was open in the last 500 ms. Black at 90 %, white
  `title`, 6 by 12 px of padding, fully round, 6 px away.

## Slider

GNOME's quick slider.

* Row of 28 px. Left a 28 px icon button (icon 16), 6 px, then the slider: 330 px, its bar 318 px, 4 px thick, fully
  round. Knob 16 px.
* Filled part `accent`, the rest `track`. **The colour is the theme's in every panel**, never a cover's or a product's.
* Optional value on the right: `caption`, tabular, right aligned, 44 px wide, 8 px from the bar. The bar gets shorter.
* Optional stops: 4 px dots in `text-second`, under the knob, which holds within 6 px of one.
* A click on the bar moves the knob there. A drag starts anywhere in the 28 px row. The knob is under the pointer on the
  next frame, with no smoothing.
* Keys: `Left` and `Right` one step, `Page Up` and `Page Down` ten (a song: 5 s and 30 s), `Home` and `End`. The scroll wheel is one step.
* When the value changes from elsewhere, the knob jumps. It is never animated.

## Rows and cards

* **Card:** `card`, 18 px corners, no border, no shadow. Rows inside have no lines between them.
* **Row:** at least 48 px high, 15 px at the sides. Title in `title`, optional second line in `caption`. On the right a
  value in `body` and `text-second`, a switch, or `pan-end` 16.
* **Switch:** 46 by 26, knob 20, `accent` when on. The whole row is the target.
* Hover fills the row with `control-hover`, corners 12, 6 px inside the card.
* No coloured bar along a side of anything.

## Toggle group

One of a few choices with icons. The noise control switch in `docs/design/earbuds/spec.md` is the reference: a 56 px
track, an accent thumb that slides, labels under the track. Neither Now Playing nor the emoji picker needs one.

## Lists

Nothing is ever cut by a straight edge.

* A list is a grid of equal steps (40 px in the emoji picker, 48 px in a menu) and its height is a whole number of
  steps. At rest the scroll position is always a whole step, so the first and the last row are whole.
* While it moves, a row that crosses an edge has the opacity of the part of it that is inside.
* On release a touchpad scroll runs out by itself, then the `settle` spring takes it to the nearest step, at most half a
  step away. A wheel click moves three steps.
* Content without equal steps (lyrics) fades line by line: opacity goes from 0 to 1 over the 32 px from the edge.

This needs only per-element opacity, which GPUI has. It has no alpha mask, and a painted gradient would show over blur.

## Motion

A spring is written as stiffness `k` and damping `c` for a mass of 1. All are critically damped (`c = 2 * sqrt(k)`), so
none overshoots. Each starts from the value and speed of the moment, so each can be turned round at any point.

| Name | k | c | 99 % after | For |
| --- | --- | --- | --- | --- |
| `quick` | 3600 | 120 | 110 ms | menus and strips inside a panel |
| `open` | 1960 | 88.5 | 150 ms | a panel opening |
| `close` | 3600 | 120 | 110 ms | a panel closing |
| `move` | 900 | 60 | 220 ms | a child surface or a frame changing size |
| `settle` | 1600 | 80 | 165 ms | the last bit of a scroll |

* **Panel from a click:** opacity 0 to 1 and scale 0.96 to 1 from the middle of its top edge, `open`. Closing is the
  same way back with `close`.
* **Menu or tooltip of the shell in a popup of its own:** the same, from the middle of what it hangs from. A tooltip that
  replaces another is there at once.
* **Popup from a key at the caret:** no motion, in or out.
* **Reduced motion:** opacity stays, scale and travel go. `move` becomes a jump with a 100 ms fade.

* **The selection moves.** Where one item of a group is chosen (a menu, a switch with several places, the dash), its fill is one shape that
  travels to the new item, `move`, from where it is and with the speed it has. It jumps when the key repeats, when nothing was
  chosen before, and with reduced motion. `nd-adwaita` draws it, in apps too. The emoji picker's grid is the exception: it
  is for typing, and jumps.

Does not animate: hover, press, focus, switching tracks or devices, values, times, the height of a list while typing.

## Focus

* The ring is 2 px of `focus`, inside the control's edge, with 5 % of it over the fill. It shows once a key was used, not
  after a click.
* A panel opened from the keyboard focuses its main control. Closing gives the focus back to the window.
* `Tab` follows reading order. Arrows move inside a group.
* Nothing smaller than 28 px takes a click. In the bar, whose items are 26 px high, 26.

## Icons

**Adwaita symbolic**, at 16 or 24 px, in the text colour, for everything it has: GNOME uses it, apps ship icons drawn to
match it, and the bar beside these panels is full of it. What it lacks comes from Lucide (`nd-icons`), at 16 px with a
stroke of 2 px. Never both in one row of buttons, and nothing drawn by hand. A player or device shows its app's symbolic
icon, else the app's colour icon at 20 px.

## Words

Sentence case. A button says what it does ("Play"), a state says what is ("Paused"). No hints about keys, no
explanations, no notes about where data comes from.
