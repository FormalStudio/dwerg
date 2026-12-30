# Headphones

The panel for AirPods, Nothing and CMF: how full they are, and what you hear of the room. `docs/design/shared/spec.md`
has the frame, header, switcher, sliders, rows, lists, springs and colours. This file only says what is different or new.
What each model can do is in `docs/research/earbuds.md`.

`mockup.html` is the interactive version: open it in a browser, choose a state at the bottom, drag the noise switch,
press N. The pictures are `states`, `place` and `deeper`, each `-dark` and `-light`, `-1x` and `-2x`. `pictures-dark.png` and
`pictures-light.png` show every product picture.

## The idea

**Things stand on a floor, and one big switch lies under them.** The buds and the case are drawn at their true size next
to each other, each with its battery under it. The noise control switch has the full width of the panel and is the only
filled shape in it. Everything you set once is a page further.

## Where it shows

| Place | What | Opens |
| --- | --- | --- |
| Bar | An icon left of the system menu, while a headset is connected | The panel |
| Quick settings, Bluetooth menu | The headset's row with its picture, and a small noise switch under it | The row opens the panel in place of quick settings |
| Moment | Once when a headset connects, and when a case opens nearby | The panel, on a click |
| Key | Next noise control mode, shown as an OSD. Proposed: `Super+Shift+H` | |

**Bar item.** 26 px high, 9 px of padding, icon 16: `earbuds` (below) or `audio-headphones`. At 20 % or less the lowest
number stands beside it, 5 px away, in the bar's text colour: `title`, tabular. A click or the wheel does what it does on
the volume icon: open, or step the noise control by one mode per wheel click.

**Quick settings.** The Bluetooth tile's second line is the headset's name. In the open menu a headset is a 52 px row:
6 px, a 44 px column with the picture (`duo` 28 px high, a headphone 38 px), 12 px, the name in `title` over the mode and
the lowest battery in `caption` ("Adaptive, 79%"), `pan-end` at the end. 6 px under it the switch in its small size,
338 px wide, then 12 px. Other devices keep GNOME's 37 px row. The rest of quick settings dims as with any open menu.

**Moment.** The headset chip shares the volume OSD's size and position. At 11 pt it measures 248 by 63 px, with
fully round ends. It stays at the bottom centre as readings arrive and the connection changes. See the
[dark](place-dark-1x.png) and [light](place-light-1x.png) examples.

* The shell uses its OSD background and text colours in both schemes. The edge uses the text colour at 2 %.
  Allow 10 px at either end and 8 px between items.
* Show the Bluetooth row's picture in a 44 by 38 px space. Use the paired buds or the whole headset, with
  `audio-headphones` at 28 px when there is no picture. The individual buds and case stay in the panel.
* Put the name in `title` above a single line of `body` at 72 % opacity. Ellipsise a long name.
  Leave 16 px after the status, then show a 16 px battery icon and the lower bud reading or the headset's charge
  in `title`, 6 px apart. Omit the reading until the headset reports it. At 20 % or less, use `#ff938c` unless charging.
* Show "Connected" for 3 s. A click on the chip opens the panel.
* When a case opens nearby, show the charge or "Nearby" under the name and a "Connect" button at the end for 6 s.
  The button is 80 by 36 px with round ends and a 13 % fill. While connecting, hide the button and show
  "Connecting…". On failure, replace the reading with "Connect failed" in `caption` and show the button again.
  Fit the status to its remaining width when the interface font is wide.
  With `headphones.auto-connect` on (the default), connect once when the case opens with both paired, trusted buds
  charging inside. Otherwise offer Connect. After a manual disconnect, wait for the next opening after a close
  or a loss of contact lasting eight seconds.
* Show "Left bud low" or "Right bud low" for 3 s with the charge of the bud that crossed 20 % or 10 %. Warn once per
  threshold per bud, never while charging. If both cross together, show "Both buds low" with the lower charge and
  announce both readings. A headset with one battery says "Battery low".
* The pointer holds the chip open. Leaving closes it 1 s later. A tap does not hold it open.
* Opening the chip leaves the keyboard with the app. When no notification banner is open, Super+N focuses Connect
  and holds the chip open. Show the shell focus ring. Enter or Space connects, Escape dismisses the chip.
  Both actions return the keyboard to the app.
* Hide the chip while the panel is open or the screen is locked. Only low battery warnings bypass Do Not Disturb.

**Mode OSD.** 63 px high, fully round, 22 px, the mode's icon at 32 px, 18 px, its name in `title`, 28 px. 1.5 s after the
last press. It takes no clicks.

## The panel

Role `popup`, 402 px wide, as high as its content. From top to bottom, inside 18 px of padding:

| | Height | Space above |
| --- | --- | --- |
| Header: device icon and name, settings button `emblem-system` at the right | 38 | |
| Floor with the things | the tallest one, 124 at most, 96 for an icon | 12 |
| Battery: number, and which one it is | 36, or 19 with one battery | 12 |
| Noise control switch | 56 | 18 |
| Its labels | 15 | 8 |
| Level, or one line saying why there is no choice | 43, or 15 | 10, or 14 |

With AirPods Pro 3 on Adaptive that is 380 px, with the CMF Headphone Pro 393 px.

### The floor

* **One scale: 2 px per millimetre.** A Pro 3 bud is 62 px high and its case 94 px. The scale is
  `min(2, 124 / tallest, 150 / case width, 84 / bud width)`, the same for the three, so a wide case makes the buds
  smaller too.
* A headphone is 124 px high, in the middle.
* Middles at x 48, 144 and 278 of the 364 px, a headphone at 182. All stand on the bottom line.
* Under each a shadow: 3 px high, 14 % in from both sides, black at 34 % on dark and 20 % on light, blurred by 7 px. The
  pictures carry a soft outline shadow of their own (8 px at scale 2 around the thing), so draw them 4 px larger on each
  side.
* A bud that is charging in the case is at 45 % (60 % on light). So is everything while connecting or with the pairing lost.
* **No picture:** `audio-headphones` at 96 px in `text-second`, without a shadow. No drawing takes its place.

### Battery

* GNOME's battery icon at 16 px (`battery-level-N`, or `-charging`), 6 px, the number in `title`, tabular. 2 px under it
  the caption in `text-second`: "Left", "Right", "Case", with ", charging" or ", not worn" behind it. In the ear is the
  normal case and says nothing. A headphone has no caption.
* At 20 % or less, and not charging, icon and number are `critical`: `#ff938c` on dark, `#b3261e` on light, `#e8705f` in
  Flexoki. The number and the icon say it too.
* The case only reports now and then. Its last number stays. Until the first one the column has a caption and no number.

### Noise control

The part to get right. It is the reference for the shared toggle group.

* Track 364 by 56, corners 28, `control`. Thumb 4 px inside it, 48 px high, corners 24, `accent`. Each mode takes an equal
  share of the 356 px: 118.7 px with three, 89 px with four.
* Icons 24 px in `text`. **Under the thumb the same icons lie in `on-accent`, and the thumb is the window onto them**, so an
  icon changes colour exactly where the thumb's edge is. In GPUI: the thumb is a div with `overflow_hidden`, and in it the
  second row of icons at minus the thumb's x.
* Labels in `caption`, centred under their mode, `text-second`. The chosen one is `text` and bold.
* **The order is always Transparency, Off, Adaptive, Noise cancelling:** from most of the room to least. A model without
  one leaves it out. The Pro 3 has no Off, so it has three.
* **The thumb is where you put it on the next frame.** It does not wait for the headset. If the headset has not confirmed
  in 2 s the thumb goes back with the same spring, and the status line says "The headphones did not answer" until the next
  try.
* **Click** a mode and the thumb travels there. **Drag** the thumb, or press anywhere and drag: after 4 px it follows the
  pointer without smoothing. Past an end it moves 15 % of the way. On release it goes to the mode nearest to
  `position + speed * 0.12 s`, so a flick crosses the whole switch. The mode is sent on release, never while dragging.
* A new target in the middle of a travel starts from where the thumb is, with the speed it has.
* A change made on the bud itself moves the thumb the same way.
* **Not available:** no thumb, icons at 40 %, labels in `text-second`, out of the focus order, and one line of `caption` under
  it: "Put in an earbud to change noise control".
* **Small,** in the Bluetooth menu: 338 by 40, corners 20, track in `track`, icons 20 px, no labels. The row above it names
  the mode.

The icons are Material Symbols Rounded, filled, weight 600 (Apache-2.0): `hearing` for Transparency, `noise_control_off`,
`noise_aware` for Adaptive, `noise_control_on`, and `earbuds_2` for the device in the header and the bar.
Neither Adwaita nor Lucide has icons for noise control. All of the switch comes from one set, so nothing in it is mixed.

### Level

Only when the chosen mode has one. It is the shared slider without an icon, 364 px wide, with captions under it at 28 px.

* **Adaptive on AirPods:** free, "More noise" at the left, "Less noise" at the right. Sent at most every 100 ms while dragging.
* **Noise cancelling on Nothing and CMF:** three stops, "Low", "Mid", "High". Stops the bar has passed are `on-accent`.

Going to a mode without a level takes the row away and the panel gets shorter with `move`.

## States

| State | What is different |
| --- | --- |
| Two buds and a case | The panel as above |
| One battery | One thing in the middle, no caption |
| One bud in | The other says ", not worn" or ", charging". Noise control works |
| Both buds out | Switch not available, with its line |
| Low battery | `critical`, the number in the bar, one moment |
| Connecting | Things at 45 %, no numbers, switch not available, "Connecting…". After 300 ms, so a quick connect never shows it |
| Pairing lost | "The pairing was lost" in `title`, the two steps for that model in `text-second`, button "Pair again". It removes the old pairing and searches in one go, then the button reads "Searching…" |
| On another device | Battery from the advertisement, "Playing on another device", button "Connect" |
| Held by another app | Battery from the advertisement, "Another app controls these AirPods". No button: Dwerg tries again by itself |
| Few features | No switch, and the panel ends under the batteries |
| Unknown headset | Icon, name, one battery if BlueZ has it. No settings button |
| Several headsets | The name becomes the shared switcher. Rows say "Left 82%, right 79%", or "Not connected" with a Connect button |
| None | "No headphones", the icon at 50 %, button "Pair headphones", which opens the Bluetooth menu searching |

Buttons across the panel are 364 by 38, corners 19, `control`, text in `title`, 18 px under what is above.

## Settings, one page further

The second page of the shared header. Grouped rows of 48 px in `card` with 18 px corners, a switch, a value with
`pan-end`, or a plain value. A group's name takes one step of 48 px too, in `caption` bold `text-second`, 8 px above its
group. The first group has no name. So everything is a multiple of 48 px, and the list shows ten steps at most.

A group that runs past an edge gets its round corners from the first and last row still inside: while a row leaves, the
corners of its neighbour grow from 0 to 18 px by the same share as that row fades. No group ever ends in a straight cut.

**A row only exists when the headset has the feature.**

| Group | AirPods Pro 3 | CMF Headphone Pro |
| --- | --- | --- |
| (first) | Conversation awareness, Personalised volume, Noise cancelling with one AirPod, Equaliser | Equaliser, Spatial audio, Personal sound, Low latency |
| Wearing | Pause when taken out, Pause when you fall asleep, Heart rate | |
| Controls | Press and hold left and right, Swipe for volume, Nod or shake | Button, Slider, Hold the roller |
| AirPods, Headphones | Name, Version, Disconnect | Connected devices, Version, Disconnect |

* **Equaliser.** Nothing and CMF: the presets as rows with `object-select`, and with Custom three bands from -6 to +6.
  AirPods: one switch, "Custom sound", and three bands. A band is a 48 px row: name in 62 px, slider, value in 34 px. The
  headset plays each step while you drag.
* **Choices** (spatial audio, press and hold, button): a page of rows with `object-select`.
* **Heart rate.** The number in `heading`, "beats per minute" in `text-second`, and the last 15 minutes as a 2 px line in
  `text`, 64 px high, over a range of at least 16 beats. It measures only while this page is open. While the first
  value settles it reads "Measuring…". With no bud in: "Put in an earbud". The row is missing when the buds do not
  offer the service on this connection.
* **Colour**, in the last group, only for a headset that has several and does not say which it is in a way Dwerg knows
  (the newer AirPods Max): a page of rows, each with its picture. The choice is kept per headset.
* **Name** turns into a text field in its own row. `Enter` keeps, `Escape` drops.
* **Nod or shake** has a second line, "Open or dismiss a notification".

## Motion

| | Values |
| --- | --- |
| Panel opens and closes | `open` and `close`, by the compositor |
| Thumb | `settle`, k 1600, c 80: 165 ms for the whole way, from the current place and speed |
| Panel changes height | `move`, k 900, c 60 |
| Page change | New content 0 to 1 in 120 ms, ease-out. The old one is gone at once |
| Switch in a row | 100 ms, ease-out |
| Moment in | Opacity and 0.96 to 1 from the bottom middle, `open`. Out: `close` |
| Mode OSD | In at once, out with `close`. A second press changes it in place |

Batteries, the bar item, labels, a new device and the first drawing of anything do not move. With reduced motion the thumb
and the panel's height jump and the thumb fades in over 100 ms. The shell draws no frames once a spring is within 0.001 of
its end, and nothing in the panel repeats.

## Keys

| Key | |
| --- | --- |
| `Super+Shift+H` | Next mode, panel or not |
| `Left`, `Right` | On the switch: previous, next mode. On a slider: a step |
| `Home`, `End`, `1` to `4` | A mode |
| `Down`, `Up` | Rows |
| `Enter`, `Space` | Press |
| `Escape` | Back a page, then close |

**Focus order:** the switch gets the focus when the panel opens, then the level, the settings button, the switcher. The order
in the tree is the reading order: switcher, settings, switch, level. A second page focuses its first row, and going back
returns to the settings button.

## Names for assistive tools

| Part | Role | Name and value |
| --- | --- | --- |
| Panel | dialog | "AirPods Pro" |
| Bar item | button, expanded or collapsed | "AirPods Pro, 79%" |
| A battery | label | "Right, 41%, charging" as one. Pictures have no name |
| Switch | radio group | "Noise control". Each mode is a radio button with its label, the small one too |
| Level | slider | "Adaptive level, 50%", or "Strength, High" |
| Status line, moment, mode OSD | status, polite | The line itself: "AirPods Pro connected, left 82%, right 79%" |
| Low battery | status, polite | "Left earbud 9%" |

## Contrast

Computed from the roles. Text needs 4.5, icons and shapes 3.

| | Dark | Light | Flexoki |
| --- | --- | --- | --- |
| `text` on the surface | 12.0 | 15.2 | 10.8 |
| `text-second` on the surface | 6.1 | 5.8 | 6.3 |
| `text-second` on a card | 4.7 | 6.1 | 5.5 |
| `critical` on the surface | 5.6 | 6.3 | 5.7 |
| Icon on the track | 9.1 | 12.0 | 7.9 |
| Icon on the thumb | 3.8 | 3.8 | 3.8 |

The thumb against its track is 2.4 on dark and 2.9 on light, as every accent shape of GNOME is on a grey one. So the
thumb is never the only sign: the chosen label is bold and `text`, or the row above names the mode. A row under the
pointer turns its second text to `text`, since `text-second` would be 3.9 there. In the moment the second text has 7.6 and
`critical` 6.3.

## Why it is better

* **Than FormalShell's panel.** That one puts every control the headset reports in one long column, with a tile and a bar per
  bud. Here the first page answers two questions and has one control. The things are at true size, the thumb follows the
  hand, and a device that is away, held or unpaired says so with the button that solves it, where FormalShell has
  "No daemon".
* **Than GNOME's Bluetooth menu.** That one has the name and "Disconnect". No battery, no noise control.
* **Than Apple's.** On a Mac the modes are a list in a menu, one click deeper, with the batteries elsewhere. Here both are in
  one look, the switch can be dragged, and one key steps through it. CMF gets the same panel as AirPods.

## For the other packages

* **Bluetooth service (2F):** pair, connect and remove with their errors, `Modalias`, an advertisement monitor.
* **Quick settings (2F):** a slot under a device's row in the Bluetooth menu, for the small switch.
* **OSD:** the moment takes clicks and the mode OSD does not. The shell sets the input region of the surface for each.
* **Pictures:** `dev/earbuds-art/prepare.py` runs when the package is built. `art/` here is only for the mockup.
