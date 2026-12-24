# Now Playing

What plays, in the bar, in a panel, and on the lock screen. Built in, on from the first login.

Panel frame, header, switcher, slider, icon buttons, colours, type and springs: [`../shared/spec.md`](../shared/spec.md).
Only what is special here is below. Sizes are logical pixels, positions count from the panel's outer edge.

Try it: `mockup.html` in a browser (state, screen, theme, blur and speed are in the strip at the bottom). Only written here,
not in the mockup: the smaller cover on a low output and the 10 minutes after a pause.

## What it has to beat

The owner's GNOME extension, `~/Developer/gnome-now-playing` 1.2.0, read for behaviour only.

| Today | Dwerg |
| --- | --- |
| Moving covers are its best part, shown at 112 px | 364 px, the width of the panel: ten times the area |
| Pausing from the bar means opening the panel first | The spectrum is the pause button. One click, no panel |
| Around the notch the title only shows on hover | Title and artist sit left of the notch |
| The date and time move when a song starts and when it stops | Nothing in the bar moves. The clock has a fixed place |
| A long title scrolls round for as long as it plays | It ends in `…`. The panel shows two lines |
| Source is a small label between the two times. "Automatic" is a mode, and picking a player turns it off without a sign | A switcher in the header. No mode: the latest act wins |
| Another player can be picked, but only paused after switching to it | Each row has its own pause |
| No lyrics | Synced lyrics, a click on a line goes there |
| A live stream loses its times and slider, and the panel gets shorter | The row stays and says Live |
| A video gets a square crop and no way to go back 10 seconds | 16:9, with 10 seconds back and forward |
| Nothing on the lock screen of its own | A card with the three controls |
| Runs on in power saver | Still picture, no spectrum, no audio capture |
| `pw-dump`, `pw-record` and `ffmpeg` as child processes | In the shell, and only while something is seen |

Kept from it: moving covers, the wrap around the notch, the spectrum in the cover's colour, like, a click on the cover
to go to the app.

**Left out on purpose.** Volume and output device: quick settings has both, per app. A queue: MPRIS players rarely offer
one, and the app is a click away. A choice of spectrum styles: one good one. Automatic colouring of the controls by the
cover: sliders and buttons are the theme's accent, as everywhere else in the shell.

## Which player

The panel and the bar show one player. The rule has no settings:

1. The player that **started last** is shown.
2. Picking one in the switcher counts as the latest act, so it stays until another one starts.
3. When the shown player quits, the next most recent one takes its place.

A player counts as started after 2 s of sound, and not at all when the track is shorter than 10 s. A message sound or a
muted advert in a browser tab therefore never takes over. A player without a title is not listed.

## In the bar

One item with two buttons: the song (opens the panel) and the slot (pauses).

```
external, bar 32          [cover 20] 8 [Title  Artist        ] 6 [slot 28] 4 |  wifi  sound  battery
built-in, bar 37   [cover 24] 8 [Title  Artist ] 10 |  notch 184 x 31.5  | 10 [slot 28] 4    21:14
```

| | External 2560x1440 | Built-in 1512x982, notch at x 664 to 848 |
| --- | --- | --- |
| Place | First in the right group, so it grows to the left and moves nothing | Around the notch: the song ends 10 px before it, the slot starts 10 px after it |
| Item | 26 high, 3 px from the bar's edges, fully round | 31 high, the same |
| Cover | 20, corners 5, 6 px from the item's edge | 24, corners 5 |
| Song | at most 260 wide | at most 230 wide |
| Clock | centre, not touched | its button starts at x 900, whether something plays or not |
| Bar colour | theme | black in both modes, so the notch disappears in it |

* **Song:** the title in `title`, 7 px, the artist in `body` and `text-second`. The title comes first: the artist is left
  out when it would get less than 56 px. `…` at the end.
* **Slot:** five bars, 3 px wide, 2 px apart, 3 to 16 px high, in the cover's colour. When the pointer is on the item, the
  bars are replaced by the pause icon in the same place. Both are there at once, no fade.
* **Hover** fills the whole item, around the notch as well: it is one thing. **Open** is GNOME's stronger fill. On either
  fill the artist takes the colour of the title.
* **Paused:** the title in `text-second`, the slot shows the play icon. After 10 minutes the item leaves the bar. The key
  still opens the panel.
* **Middle click** anywhere on the item pauses. The scroll wheel does nothing: that is volume's place in the bar.
* When the title is cut, a tooltip under the item gives title and artist in full after 500 ms.

The spectrum's colour is the cover's strongest tone, as `fs-media` finds it, made light enough for 3:1 on a black bar. On a
light bar it is mixed 45 to 55 with the text colour. Without a cover it is the text colour.

## The panel

402 wide, 36 px corners, 6 px under the bar. Under the item's centre; on the built-in panel that is exactly under the
notch, at x 555.

### Cover view

| y | Height | What |
| --- | --- | --- |
| 19 | 38 | Header: player on the left, lyrics button on the right |
| 69 | 364 | Cover, 364 wide, corners 18, a 1 px inner line in the text colour at 10 % |
| 449 | 54 | Title and artist, 314 wide. Like, 38, on the right, centred on them |
| 511 | 28 | Elapsed, slider, remaining |
| 547 | 48 | Controls |
| 595 | 19 | Padding and border. **Total 614** |

* **Title block.** A title that fits is `heading`, over `artist · album` in `body` and `text-second`. A longer one is
  `title` on two lines over a `caption`. Both fill the same 54 px, so a new song never changes the panel's height.
* **Slider row.** Times in `caption`, tabular, 44 px on each side (60 px when the track is an hour or longer). The slider
  takes the 276 px between them.
* **Controls.** Shuffle at the left edge, repeat at the right edge, previous, play and next in the middle: 38, 48 and
  38, 18 px apart. Play is the only one with a fill.
* **Cover and title** go to the app. A like, shuffle or repeat the player does not offer is left out. Previous and next
  stay when they are unavailable, at 40 %.
* On an output lower than 680 px the cover gets smaller to fit, down to 200 px, centred.

### Lyrics view

Same frame, same height. The cover moves up to 54 px at the left of the title block (y 69, corners 12), title and artist sit
right of it at x 87, and the lyrics fill y 135 to 499. The slider and the controls do not move.

* Lines are `heading`, 4 px apart, at most 364 wide, all of them in `text-second` and the current one in `text`.
* The current line stays 100 px from the top, so one or two lines before it are in view. The list moves one line at a time
  with the `move` spring.
* Lines fade over the last 32 px at both ends.
* A click on a line, or `Enter` on it, plays from there. Scrolling by hand holds the list for 3 s, then it follows again.
* The view is remembered. A song without lyrics shows its cover, with the lyrics button off; the next song with lyrics
  shows them again.
* Lyrics come from `fs-media`. A song whose lines have no times is a still text that scrolls.

### States

| State | What changes | Height |
| --- | --- | --- |
| Music | as above | 614 |
| Long title | two lines, see above | 614 |
| No cover | no empty square: the title block follows the header | 234 |
| Video | picture 364 x 205, no lyrics button. Shuffle and repeat give way to 10 seconds back and forward | 455 |
| Live stream | a red dot and "Live" on the left of the slider row, time listened on the right, no slider. Previous and next off | 614 |
| Paused | the play icon, a moving cover stops at its picture | same |
| Several players | the player's name becomes the switcher. Row: app, title, tick on the shown one, pause for that player | same |
| Nothing playing | "Nothing playing" in `heading`, under it a card with the last two things played. A click plays | 183 |
| Power saver | still cover, the slot shows the pause icon, no blur, no audio capture | same |

All of them are in `now-playing-states-dark-1x.png` and `now-playing-states-light-1x.png`.

## Lock screen

A card at the bottom centre, 64 px from the edge, 480 x 102, corners 36. It stays there while the password or the finger is
asked for, so it never competes with it.

* 19 px, cover 64 (corners 18), 14 px, title in `title` over the artist in `body`, 216 wide. Two lines for a long title, then
  the artist in `caption`. Previous 38, play 48, next 38, 4 px apart.
* Material: black at 32 % over the lock screen's wallpaper, which is blurred and at 65 % brightness as in GNOME. Text and
  icons are `#fafafb` in both modes; that is 4.7:1 over a white wallpaper. Button fill `#fafafb` at 13 %.
* The cover does not move, there is no spectrum, no like, no lyrics and no way into the app.
* Follows the setting for notifications on the lock screen: with content hidden, the card shows the app's name and the
  three controls.
* Shown while playing and for 10 minutes after a pause.

## Motion

| What | How | Who |
| --- | --- | --- |
| Panel opens and closes | `open` and `close`, scale from the item's centre | compositor |
| Cover between 364 and 54 px | its own surface, x, y, width, height and corners with `move` | compositor |
| Panel changes height (music to video) | `move`, content drawn once at its new place | compositor |
| Lyrics follow | `move` on one offset | shell |
| Switcher menu | `quick`, scale 0.96 from the pill | shell |
| New cover | cross-fade 120 ms, linear | compositor |
| Spectrum | not a spring: rise 30 ms, fall 90 ms, exponential, drawn at 30 Hz | shell, own surface |

**Does not animate:** play and pause, title and artist, the slot's change from bars to icon, hover, like, shuffle, repeat,
the slider's knob, times, the item's width, its coming and going.

Previous and next show the new title at once when the player's list is known, before the player answers.

Reduced motion: moving covers and the spectrum stand still (the slot shows the pause icon), lyrics jump, the cover changes
place with a 100 ms fade.

## Keyboard

`Super+Alt+M` opens and closes the panel from anywhere, also with nothing in the bar. The media keys work as always and
open nothing.

| Key | In the panel |
| --- | --- |
| `Space`, `Enter` | the focused control. Play has the focus when the panel opens |
| `Left`, `Right` | next control in the row. On the slider 5 s, and 30 s with `Page Up` and `Page Down` |
| `Up`, `Down` | nearest control in the next row |
| `N`, `P` | next, previous |
| `L` | lyrics |
| `Tab` | in order |
| `Escape` | closes the menu, then the panel |

**Focus order:** player, lyrics, title and artist, like, position, shuffle, previous, play, next, repeat. In the lyrics
view the lines are one stop after like: `Up` and `Down` move between them.

## Accessibility

| Element | Role | Name |
| --- | --- | --- |
| Bar item | group | Now playing |
| Song | button, expanded or not | Slow Harbour, Marea Alta |
| Slot | button | Pause, or Play |
| Panel | dialog | Now playing |
| Switcher | button with menu | Player, Kopuz |
| Title block | button | Slow Harbour, Marea Alta, Low Season. Open Kopuz |
| Lyrics, like, shuffle | toggle button | Lyrics; Like; Shuffle |
| Repeat | button | Repeat, off; Repeat, all; Repeat, this song |
| Slider | slider | Position, 0:48 of 3:34 |
| Row in the menu | radio menu item | Firefox, Walking the north coast of Tenerife, paused |
| Lyrics | list, current line marked | the line |

The cover and the spectrum are decoration and hidden. A new song is not announced: that would talk over it. Every target is
at least 28 px high in the panel and 26 in the bar.

## What it costs, and what it needs

* **Three small surfaces.** The panel (402 x 614) redraws once a second while open, for the time and the
  knob, which moves about a pixel in that time. The cover
  (364 x 364) and the slot (28 x 26) are child surfaces. In the bar the slot redraws 728 logical pixels on the 30 Hz clock of `docs/ARCHITECTURE.md`.
* **Order of drawing in the panel:** material, cover, the panel's own picture. The cover is *under* the picture, so the
  switcher's menu lies over it without a surface of its own.
* **Moving cover:** decoded by the shell at 30 frames a second into a dmabuf, only while the panel is open. The small one in the
  bar plays from one decoded loop at 96 x 96, a new frame on every second tick of the same clock (an 8 s loop is 4.4 MB), so no decoder runs while the
  panel is closed.
* **Nothing runs** when nothing plays, when the output is off or a window is fullscreen on it, in power saver, or when
  locked: no audio capture, no decoder, no timer.
* **Needed from the role protocol:** child surfaces with a rectangle and corners that the compositor animates; the notch as a
  rectangle in the `panel` role's configure; `opened` and `closed`, to start and stop the decoder.

## Pictures

| File | |
| --- | --- |
| `now-playing-external-dark-1x.png`, `now-playing-external-light-2x.png` | bar and panel on the external monitor |
| `now-playing-notch-bar-dark-2x.png`, `now-playing-notch-panel-dark-2x.png` | around the notch; the notch is drawn a little lighter than it is |
| `now-playing-notch-lyrics-flexoki-2x.png` | lyrics, in the owner's theme |
| `now-playing-lock-1x.png` | lock screen |
| `now-playing-states-dark-1x.png`, `now-playing-states-light-1x.png` | every state |
