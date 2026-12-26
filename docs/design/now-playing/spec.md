# Now Playing

The owner's GNOME extension, written down so that the port in Rust and GPUI can be built and tested against it. The port looks and
works like the extension. It adds nothing: no lyrics, no larger cover, no other layout.

* **Source:** `FormalSnake/gnome-now-playing` at `f623c40`, version 1.2.0 with an even ring around a checked button. A fact names its file and function as `file:function`, below
  `extension/`; `css` is `stylesheet.css`. What comes from GNOME Shell 51.2 and not from the extension says "GNOME".
* **Measured:** the extension running in a headless GNOME Shell 51.2 on 1512 x 982 (the size of his MacBook's screen), Adwaita Sans
  11 pt, blue accent. Sizes are logical pixels at scale 1 in dark unless a line says otherwise. Every rectangle is in
  [`geometry.json`](geometry.json), one scene per key, in the format of `docs/research/gnome/geometry.json`.
* **Pictures:** [`shots/`](shots), made by `dev/gnome-shots now-playing`. The players, the song and the cover are made up.

## Licence

The owner is the only author of the extension, so its behaviour, values and logic may be carried over to Dwerg under MIT, although the
extension itself is GPL-2.0-or-later.

Two parts were MIT before they came to the extension: the Apple Music cover lookup (`applemusic.js`) and the loudness curve
(`spectrum.js`). The extension's `NOTICE` carries this for them: "Copyright (c) 2025 Avenge Media LLC, Copyright (c) 2026 Kyan de Sutter",
followed by the MIT text. **The port has to keep that notice** with both lines and the full text.

GNOME Shell and Aurora Top Bar are GPL. What is said about them here is measured or observed. Their code is not to be copied.

## Bar item

Shots: every one. Scenes: `bar`, `bar-without-title`, `long-title`.

It is the first item of the right box, so left of all other indicators (`extension.js:enable`, index 0). From left to right: cover, title,
spectrum, 8 apart (`css:.np-bar`).

| Part | Rule | Measured |
| --- | --- | --- |
| Button | GNOME's panel button: 3 px transparent border, 12 at the sides | 241 x 32 at 1117, 0 |
| Row | spacing 8 | 217 wide at 1129 |
| Cover | 20 x 20, radius 4, centred (`panel.js:Cover`) | 1129, 6 |
| Title | as wide as its text, at most 168 (`css:.np-track`), bold 14.67 (GNOME's panel font) | 159 x 19 at 1157, 6 |
| Spectrum | 22 x 18, centred (`css:.np-wave`) | 1324, 7 |

* Without the title the row is 50 wide and the button 74. A long title takes 168 and the row 226.
* **Colours of the button** are GNOME's: pill of radius 999, an inner fill of the text colour at 17% on hover, 28% while the panel is open
  and 32% for both, in 150 ms.
* **Shown** only while the current player has a title. Otherwise it is hidden without an animation, and an open panel closes
  (`extension.js:_update`).
* **Accessible name:** "title, artist", or the title alone (`extension.js:_update`).
* Click, `Space`, `Enter` or `Down` opens the panel (GNOME's panel button).

### Cover

One picture shown twice, in the bar and in the panel (`artwork.js:Artwork`, `panel.js:Cover`).

* Square, cut from the middle, corners smoothed over one device pixel. An inner edge one device pixel wide is lightened by 9% white.
* Behind it is white at 10%. In the panel on a light surface it is black at 10% (`css:.np-thumb`, `.np-cover`).
* **No cover:** that same square with the icon `audio-x-generic-symbolic`, 13 in the bar and 40 in the panel (`css`). Shots `no-cover-*`.
* Scaled down with mipmaps, scaled up bilinear.

### Title that is too long

`title.js:Title`. Used for the title in the bar and for the one under the notch.

1. It rests for **2000 ms** with its start in view (`HOLD`).
2. It moves left at **30 px a second**, linear (`SPEED`). A second copy follows after a gap of 2.5em, 36.67 px (`css:.np-track`), so
   the round is the width of the text plus the gap.
3. At the end of the round it is back where it began, and rests again.

* The cut end always fades out over **24 px** (`FADE`). The start fades the same way, with a strength of the distance to the nearest end of
  the round divided by 24, held to 0 to 1. So it comes in over the first 24 px and goes over the last 24 (`title.js:_scroll`).
* A round that has begun is finished after a pause, and then it stays (`title.js:sync`).
* Without motion (see [When it holds still](#when-it-holds-still)) it jumps to its start. New text does too.
* A title that fits has no fade and does not move.

### Spectrum

Six bars, `visualizer.js:Visualizer`.

* A bar is a line with round ends, 2 wide (the width divided by 11). Centres at x 1, 5, 9, 13, 17 and 21. Its height is 2 plus 16 times
  its level, centred. In silence it is a dot of 2 (`_paint`).
* **Colour:** the cover's accent. On a bar with dark text it is 27% accent and 73% text colour (`_paint`; the test for light is in
  [Colours](#colours)).
* A step every **33 ms**, with the time that really passed. It is drawn only when a level is more than 0.002 from its target. After the
  music stops the steps go on until all bars are down, then the timer ends (`sync`, `spectrum.js:step`). Without motion the levels go to
  0 at once.
* Measured in the container, on a loaded host: 33 to 35 ms between two drawings.

* **A mistake not to carry over:** a block of sound read just before a pause can still arrive after it. `spectrum.js:_capture` then sets the
  bars again, and they stay up for the whole pause (measured in the container: no player any more, and targets up to 0.29). Dwerg drops every block that arrives after the capture
  was ended, so that the bars always fall to dots.

**What it hears** (`spectrum.js`):

| Step | Value |
| --- | --- |
| Source | the player's own output stream. It takes `Stream/Output/Audio` nodes, running ones first: one whose `application.process.id` is the player's, else one whose `node.name`, `application.name` or `application.process.binary` contains the 4th part of the bus name or the player's name, in any case (`streamOf`) |
| No stream found | tried again every 1 s; from the third try on, the default output's monitor (`_run`, `MAX_MISSES` 2) |
| Stream ends | the bars fall, and it looks again after 1 s |
| Capture | mono, 16 bit, 24,000 Hz, 20 ms latency, node `now-playing-spectrum`, class `Stream/Input/Audio/Internal` so that no microphone indicator lights, `node.dont-fallback` so that it never moves to the microphone (`_capture`) |
| Window | the last 1024 samples, Hann, FFT, for every block that arrives |
| Bands | 6 from 50 to 10,000 Hz, equal steps in pitch: borders at 50, 121, 292, 707, 1710, 4135 and 10,000 (`bandsOf`) |
| Level of a band | its loudest bin times 4 / 1024, then times the square root of (its lower border / 50), which is 3 dB an octave |

**The loudness curve** (`_capture`, `heightOf`, `step`), with `peak` the loudest band and `t` the time a block lasts:

1. Gain: the first block sets it to `peak`. After that it rises by `(peak - gain) * (1 - e^(-t / 0.12))`, and falls to
   `gain * 10^(-t / 4)`, not below `peak`. Never below 0.01.
2. Height: `h = (level / gain)^0.7 * 0.8`. Above 0.6 it bends: `0.6 + 0.4 * (1 - e^(-(h - 0.6) / 0.4))`.
3. On screen: a level moves by `gap * (1 - e^(-dt / tau))`, tau 0.03 s up and 0.09 s down.

## Panel

Shots: `panel-*`. Scenes: `panel`, `sources`, `paused`, `no-cover`, `live`, `connect`, `long-title`.

It is GNOME's panel popup, centred under the button, 6 below the bar, kept on the screen. It opens and closes as GNOME's do: 150 ms ease-out-quad,
opacity, scale 0.96 to 1 and 6 px from above, from the middle of its top edge.

| Part | Rule | Measured |
| --- | --- | --- |
| Surface | 364 wide and a border of 1, radius 36 (`css:.np-panel`) | 366 x 268 at 1054, 38 |
| Content | padding 18, radius 35 (`css:.np-content`) | 364 x 266 at 1055, 39 |
| Header | spacing 16 (`css:.np-header`) | 328 x 116 at 1073, 57 |
| Cover | 112, radius 12, in a button with 2 px of border and radius 14 | button 116 x 116, cover at 1075, 59 |
| Title | 1.2em bold (17.6), wraps, at most 2.7em high (two lines), then "…" | 140 x 46 at 1205, 71 |
| Artist | 3 below, 14.67 | 140 x 19 at y 120 |
| Album | 2 below, 0.93em (13.64), 225 of 255 opaque | 140 x 18 at y 141 |
| Like | 36 and 2 px of border | 40 x 40 at 1361, 95 |
| Seek row | 6 below, 2 px of border, radius 14 | 328 x 28 at 1073, 179 |
| Slider | 24 high; track 4 and handle radius 8 are GNOME's | 324 x 24 at 1075, 181 |
| Times | 24 high, 0.84em (12.32), figures of equal width, 225 of 255 opaque | 328 x 24 at 1073, 207 |
| Source button | centred on that row, at least 20 high, 6 at the sides, radius 12 | 84 x 24 at 1195, 207 |
| Controls | 4 below, centred, 12 apart (`css:.np-controls`) | 260 x 52 at 1107, 235 |
| Shuffle, repeat | in boxes of 40, which keep their place when the button is absent | 40 at x 1107 and 1327 |
| Previous, next | 36 and 2 px of border, icon 16 | 40 at x 1159 and 1275 |
| Play | 48 and 2 px of border, icon 24, round | 52 at 1211 |

The three labels are one block, centred next to the cover.

**Where the stylesheet and the screen differ.** The numbers on the right are what the port has to match.

| Stylesheet | On screen | Why |
| --- | --- | --- |
| panel 364 | 366 | the popup's border of 1 comes on top |
| controls 36, play 48 | 40, 52 | the border of 2 comes on top, for the focus ring |
| cover 112 | 116 | the same, on its button |
| title at most 2.7em = 47.5 | 46 for two lines, 48 when it is cut off | the lines are 23 high; the limit rounds up |
| source button at least 20 | 24 | its border of 2 |

**Scale 2** differs by the rounding of text only, by 2 px at most: title in the bar 158 wide, title in the panel 44 high at y 72, artist at y 119,
album 17 high at y 140, source button 83 wide. **Light** has the same rectangles as dark.

### Header

* **Cover:** closes the panel and brings the player's window forward (`panel.js:Panel`, `players.js:raise`). Accessible name "Open Cider", or
  "Open player" without a name. Hover: a ring of 2 px in the desktop's accent around it.
* **Artist** is absent when it is empty. **Album** is absent when it is empty or equal to the title or the artist. The rest stays centred
  (`panel.js:_sync`).
* **Another track** while the panel is open: the labels start at 130 of 255 and reach full in 150 ms, ease-out-quad. Not with reduced motion.
* **Like:** `starred-symbolic` when liked, else `non-starred-symbolic` with a copy of itself behind it in the text colour at 45%, because Adwaita
  draws that star at 35% (`_colors`). Absent when the player cannot say; the labels then get its room and are 196 wide.

### Seek row and times

* On the left the time played, on the right "−" (U+2212) and what is left, rounded up to a second. `m:ss`, from an hour on `h:mm:ss` (`clock`, `updateTime`).
* Renewed every **250 ms** while the panel is open and music plays (`_sync`).
* **Dragging** moves the handle and both times. The player is told once, on release, and only when it is still the same track. A click, a
  key and the wheel seek at once (`panel.js:Panel`, `_seek`).
* Steps are GNOME's slider's: arrow keys 10% of the length, the wheel 2%. A step counts from the shown position (`updateTime`).
* **Cannot seek:** no handle, no focus, and the role of a level bar instead of a slider.
* **No length (a live stream):** the seek row is gone and the times are hidden, while their row stays 24 high for the source button. The panel is
  234 high. Shot `live-dark-2`.

### Controls

From left to right: shuffle, previous, play or pause, next, repeat.

| Button | Icon | Name |
| --- | --- | --- |
| Shuffle | `media-playlist-shuffle-symbolic` | Shuffle on, Shuffle off |
| Previous | `media-skip-backward-symbolic` | Previous track |
| Play | `media-playback-start-symbolic`, playing `media-playback-pause-symbolic` | Play, Pause |
| Next | `media-skip-forward-symbolic` | Next track |
| Repeat | `media-playlist-repeat-symbolic`, for one track `media-playlist-repeat-song-symbolic` | Repeat off, Repeat playlist, Repeat track |
| Like | `starred-symbolic`, `non-starred-symbolic` | Liked, remove like; Not liked, like track |

* Shuffle, repeat and like are absent when the player does not offer them (`panel.js:mode`). Previous, play and next are dimmed to 160 of
  255 and do nothing when the player cannot (`sensitive`).
* Repeat goes off, playlist, track, off (`players.js:NEXT_REPEAT`, `kopuz.js:NEXT_REPEAT`), and for Cider off, track, playlist, off, as Cider itself does
  (`cider.js:REPEAT`).
* **Pressed:** scale 0.96 around its middle in 100 ms, ease-out-quad, and back the same way. Not with reduced motion (`panel.js:button`). The cover's
  button does not do this.

### Sources

Shots: `sources-*`. `panel.js:Sources`.

* The button shows the current player: app icon 16, name, arrow 12 (`pan-down-symbolic`, open `pan-up-symbolic`), 4 apart. It is
  absent with fewer than two players that have a title. 6em (73.9) are kept free on both sides of it for a time of an hour, so a long name is cut
  with "…".
* It opens a list under the controls, without an animation. The panel grows to 463 with four rows.
* **List:** 4 below, at most 240 high, then it scrolls with a fade of 18 at a cut edge. First "Automatic", then each player in the order it appeared.
  "Automatic" is 35 high, a player 52. Padding 6 and 10, radius 14, parts 8 apart.
* **Row:** a check of 16 (`object-select-symbolic`; the place stays empty when not selected), app icon 24, name, below it the track at 0.9em and
  225 of 255, and `media-playback-start-symbolic` 16 on the right while it plays.
* A click selects, folds the list and leaves the panel open. Closing the panel folds it too. Opened again, it is scrolled to the top.
* Accessible names: "Source, Cider, collapsed" and "Web, Coastal Radio, playing, selected".

### Connect to Cider

Shot: `connect-dark-2`. A button over the full width, 10 below the controls, 328 x 35, radius 20. The panel is 313 high. Shown only while Cider
refuses (`panel.js:_syncConnect`). See [Cider](#cider).

## Colours

| Colour | Value | Source |
| --- | --- | --- |
| Text and icons | the popup's text colour | GNOME: white, in light `#222226` |
| Surface | GNOME's popup: `#36363a` with border `#424247`, light `#fafafb` with `#e6e6eb`; shadow 0 2 4, black 20%, light 5% | GNOME, measured |
| Light or dark | light when `0.2126 r + 0.7152 g + 0.0722 b` of the text colour is below 128 | `panel.js:_colors` |
| Play button | filled with the text colour, icon black, in light white | `_colors` |
| Slider track | text colour at 24% | `_colors` |
| Slider fill | 48% cover accent and 52% text colour; in light 27% and 73% | `_colors` |
| Slider handle | text colour | `_colors` |
| Checked button (liked, shuffle, repeat) | a circle of 36 in the middle of the button's 40: a ring of 1 px, text side (white, in light black) at 55%, and inside it a fill at 14% | `css:.np-control:checked StIcon` |
| Connect | the same fill at 14%, no ring | `css:.np-connect` |
| Hover | the same side at 10% over the whole button; a checked button keeps its ring, and its fill goes to 10% | `css` |
| Hover on play | a ring of 4 px, `rgba(128, 128, 128, 0.35)` | `css` |
| Focus | a ring of 2 px at the edge of the button (its border), white 80%, in light black 80%, and nothing else; on play a ring of 3 px in the desktop's accent instead of a shadow | `css` |

* **When the popup's own background is fully transparent** (Blur my Shell makes it so), the content gets a tint of its own: black at 40%, in light
  white at 22%, and 65% for Blur my Shell's "liquid glass" (`_colors`). This is what the owner sees. Dwerg draws the blur itself, so its
  popup material has to come to the same picture: blur, then black at 40%.
* The test cover gives the accent `#eb663c`, the slider fill `rgb(245, 182, 161)` in dark and `rgb(88, 52, 44)` in light.
* **Rule for the port: rings and outlines are equally thick all around, at every scale.** Draw a ring as the area between two circles, or two rounded
  rectangles whose radii differ by its width, never as an inset shadow. St draws an inset shadow ring up to 1.8 times as thick on the
  diagonals, which is why the extension draws the ring of a checked button as a border. This goes for the ring of a checked button, the
  focus rings, the hover rings and the panel's border.
* A focused button does not get the blue inner ring of GNOME's icon button (`css:.np-content .np-button:focus`).

### The cover's accent

`artwork.js:accentOf`, from the still picture only. A moving cover does not change it.

1. Scale to 24 x 24, bilinear.
2. Skip every pixel whose largest channel is less than 28 above its smallest.
3. Put the rest in 12 buckets of 30° of hue, each weighing its chroma squared.
4. Take the heaviest bucket. Below a weight of 60,000 the accent is `#ffffff`.
5. Take its weighted mean and scale it until the largest channel is 235.
6. When its luminance (weights as above, 0 to 1) is under 0.5, mix in white by `(0.5 - l) / (1 - l)`.

Without a cover the accent is `#ffffff`. For the slider that means the text colour (`panel.js:_colors`).

## Around the notch

Shots: `notch-*`. Scenes: the same names, and `notch-no-player`, `notch-hint-long`, `notch-not-wrapped`.

`notch.js:Notch`. It needs a notch in the bar of the primary monitor and `wrap-notch`. In GNOME the notch comes from the Aurora Top Bar extension. An
output without a notch, and a cutout that needs no height of the bar (the privacy dot alone), has the plain bar item.

* **The title leaves the bar** and a gap takes its place: cover, gap, spectrum (`extension.js:_syncTitle`). The gap is the notch and its
  clearance on both sides, rounded outwards.
* **Place:** the spectrum stands 8 right of the gap, the cover left of it. The button starts at
  `gap's right edge + 8 + 22 + (button - row) / 2 - button` (`notch.js:sync`). Because the cover is 20 and the spectrum 22, it is not symmetric.
* **Right to left:** mirrored.

Measured with his MacBook Pro 14: notch from 664 to 848, clearance 5, bar 37 high.

| Part | Measured |
| --- | --- |
| Button | 276 wide at 619 |
| Row | 252 at 631 |
| Cover | 631, 8 |
| Gap | 194, from 659 to 853 |
| Spectrum | 861, 9 |
| Panel | 366 x 268 at 573, 43: its middle is the notch's, 756 |

**The clock moves over.** Aurora Top Bar puts the date left of the notch and the time right of it. While the item is shown it reports a
wider notch, from the start of the button to its end, so the date ends at 619 and the time begins at 895. Without a player
the date ends at 659 and the time begins at 853, the edges of the gap.
Neither step is animated.

**The clock on the right** (his setting, shot `notch-clock-right-dark-2`): nothing is beside the notch, so the item keeps its place in the bar's
centre by reserving twice the longer distance from the middle to one of its ends, 278 (`notch.js:sync`).

Changing between plain and wrapped closes the panel (`notch.js:_move`).

### The title under the notch

`hint.js:Hint`. Shot `notch-hint-dark-2`.

* Shown while the pointer is over the item, the item is wrapped and the panel is closed. Turning off "Show the song title" does not stop it.
* GNOME's dash label: black at 90%, border of 1 px white at 10%, padding 6 and 12, a pill. 6 below the bar, centred on the gap, kept on the
  screen. The text is at most 420 wide and scrolls as in the bar, playing or not (`hint.js:_sync`, `css:.np-hint-title`).
* It slides out from behind the bar: 16 px down and from 0 to full opacity in **200 ms**, back in **150 ms**, both ease-out-quad.
  With reduced motion it only fades. It starts at once, with no hover delay, and a reversed slide goes on from where it is.
* Measured: 183 x 33 at 665, 43 with the text at 678, 50. A long title: 446 x 33 at 533, 43.

## Moving covers

`artwork.js:Artwork` and `applemusic.js:AppleMusic`. The panel and the bar show the same frame.

**The still picture** comes from `mpris:artUrl`: `http`, `https` or `file`, at most 20 MiB and 40 million pixels, scaled to at most 640
(`_read`, `_decode`, `_loadStill`). It stays until the first frame of the moving one. When it fails, the accent is white and the note icon
shows, unless a moving cover does.

**Lookup,** for a track with an artist and an album, 1500 ms after it began, so skipping past costs nothing (`LOOKUP_DELAY`):

1. The file `~/.cache/now-playing/motion/<key>.mp4`, where the key is the SHA-1 of artist, line feed and album in lower case (`cacheKey`).
2. If the player knows the album at Apple Music (Kopuz, Cider), that id in its storefront.
3. Else, or when that has none: the iTunes search for the artist (5 results, equal after `normalizeName`), then up to 200 of the artist's albums: first the
   exact name, then the normalised one. Storefront `us` (`_album`).
4. `amp-api.music.apple.com` with `extend=editorialVideo`: `motionDetailSquare`, else `motionSquareVideo1x1` (`_editorialVideo`). It
   wants the web player's token, read from the script of the album's page and kept until a 401 (`_webToken`).
5. From the playlist the H.264 version up to 768 wide with the highest average bandwidth, and from that the mp4 its `EXT-X-MAP` names (`pickVariant`, `_find`).

* `normalizeName` drops endings in brackets, "- Single" and "- EP", folds case, and turns all but letters and digits of any script into a space.
* An album without one is remembered until the extension restarts. A failed lookup is not, and is tried again with the next track.
* Requests time out after 20 s, with the user agent `Mozilla/5.0`. At start, files older than 30 days go (`_prune`).

**Playing** (`_restart`):

| | Bar only | Panel open |
| --- | --- | --- |
| Size | 96 | 640 |
| Frames a second | the video's, at most 15 | the video's, at most 30 |
| Decoded from | a copy of 96 px made once, `<key>-96.mkv`, motion JPEG | the mp4 |

* It plays only while the music does, and loops. Paused, it keeps its frame. Opening or closing the panel goes on at the same moment of the video.
* Opened while paused, the panel decodes one frame at 640, so that it is not the bar's small one.
* Another track of the same album does not interrupt it (`setTrack`).
* If decoding fails, the last frame stays.

## When it holds still

`extension.js:_syncMotion`. All motion needs all of these: the item is on screen, no window is fullscreen on the primary monitor, animations are on,
reduced motion is off, and a track with a title plays.

| | Spectrum | Moving cover | Long title |
| --- | --- | --- | --- |
| Paused | bars fall to dots, capture ends at once | stops on its frame | finishes its round |
| Fullscreen, animations off, reduced motion | dots at once, no capture | stops on its frame | at its start |

It does nothing on the power-saver profile. The position in the panel goes on in all these cases, since it only depends on the panel being open
and music playing.

## Players

`players.js`. Every `org.mpris.MediaPlayer2.*` name on the session bus, read without waiting, so that a player that hangs stops nothing.

* **Automatic:** the one that began to play last among those playing. With none playing, the one shown before, else the first (`Players._pick`).
* **Selected:** that player as long as it has a title, playing or not. Without one the automatic choice applies, and the selection comes back with its title.
  It is not saved: after a restart it is Automatic.
* A player without a title is neither shown nor listed. A browser keeps an empty player after its tab is closed.
* **Video** has no state of its own. A video player or a browser tab is a player like any other.
* Title, artist and album are cut at 512 characters. Several artists are joined with ", " (`Player._update`).
* **Name and icon** are the desktop file's, found by `DesktopEntry`, then by window class, then by process. Without one: `Identity`, and
  `audio-x-generic-symbolic`.
* **Position:** asked for after every change, then counted on at normal speed; `Rate` is not used. A new title sets it to 0 until the player answers. `Seeked` sets it.
* **Can seek** needs `CanSeek`, a length and a track id. Seeking is `SetPosition`, and the new place shows at once.
* **Bring forward:** the window whose class is the `DesktopEntry` or `Identity` (whole or its last part), else the app, else `Raise` (`Player.raise`, `_window`).

Kopuz and Cider give more than MPRIS over a direct link. What they say replaces MPRIS for shuffle and repeat, and adds the like. The like is used only
when the link's title is the one on show (`Player._inStep`). A press shows at once, before the answer.

### Kopuz

`kopuz.js:Kopuz`, for bus names that begin with `org.mpris.MediaPlayer2.kopuz`. gRPC over a Unix socket (`grpc.js`).

* Of four sockets below `$XDG_RUNTIME_DIR` it takes the first whose track has the player's title, since a nightly can run beside it:
  `kopuz/kopuzd.sock`, `kopuz-nightly/kopuzd.sock`, `app/moe.kopuz.kopuz/kopuzd.sock`, `app/moe.kopuz.kopuz.nightly/kopuzd-nightly.sock`.
* `Subscribe` gives events: player state (field 1), resync (12, fetch all), and a changed table (6), where table 4 is the favourites. Then
  `GetPlayerState`, `GetFavorites`, `SetFavorite`, `SetMode` (1 shuffle, 2 repeat with 1 off, 2 playlist, 3 track).
* In a crossfade the track is still the one that fades out (state field 10, 4), else field 14 (`readState`).
* Only an ordinary track (kind 1) can be liked. An album id `applemusic:<digits>` goes to the cover lookup.
* A lost link is tried again after 3 s, or with the player's next change. A call times out after 20 s. Until then MPRIS is used.

### Cider

`cider.js:Cider`, for a player with the word "cider" in its bus name, desktop entry, name or app. HTTP on `127.0.0.1:10767`.

* Before every request it checks in `/proc/net/tcp` and `tcp6` that the port belongs to the same user. No proxy, no redirect, no connection used twice, because
  the token must not reach someone else (`servedByUser`, `_send`).
* `GET /api/v1/playback/now-playing` for title, like, shuffle, repeat and the album's address. `POST /set-rating`, `/toggle-shuffle`, `/toggle-repeat` to change them.
* Read after each change of the player, and 600 ms after a command. While its title is behind the player's it is read again every 600 ms, at most 5 times. An answer from before the last command is
  dropped (`refresh`).
* With the API off there is no like, shuffle or repeat. MPRIS is not used for them, as Cider's shuffle there does nothing.
* **403:** the saved token is tried, and if that fails "Connect to Cider" shows.
* **Connect** (`panel.js:_authorize`): the panel closes, Cider comes forward and asks. The button says "Waiting for Cider…" and does nothing meanwhile, for up to 130 s. A
  Cider too old for that (404) opens the preferences, where a token can be pasted.
* The token is kept in the keyring, schema `dev.formalsnake.NowPlaying`, `app: cider` (`token.js`).

## Keyboard

Pressed in the running extension with a virtual keyboard.

| Key | What it does |
| --- | --- |
| `Space`, `Enter` or `Down` on the bar item | opens the panel and goes to the cover |
| `Tab` | cover, like, slider, source, shuffle, previous, play, next, repeat, then round again. Connect and the open list follow repeat. Absent and dimmed ones are skipped |
| Arrows | the nearest control in that direction. `Down` from the cover: slider, source, play, then the cover again |
| `Left`, `Right` on the slider | 10% of the length |
| `Enter`, `Space` | press. On the source button it opens the list and goes to "Automatic" |
| `Escape` | closes and goes back to the bar item |

* A row that gets the focus is scrolled into view. Choosing one, or folding the list, gives the focus back to the source button
  (`panel.js:Sources`).
* When the control with the focus disappears, the focus goes to the cover (`panel.js:_keepFocus`).

## States

| State | Bar | Panel | Shot |
| --- | --- | --- | --- |
| No player, or none with a title | no item; around the notch the clock closes in | closed | none, scene `notch-no-player` |
| Playing | all moves | all moves | `panel-*` |
| Paused | dots, cover still | play icon, time still | `paused-dark-2` |
| No cover | note icon, white bars | note icon, fill in the text colour | `no-cover-*` |
| Live stream | the same | no seek row, no times | `live-dark-2` |
| Video | the same as music, mostly without artist and album | the same | none |
| Long title | scrolls | two lines, then "…" | `long-title-dark-2` |
| Several players | the current one | source button and list | `sources-*` |
| Cider refuses | the same | no like, shuffle and repeat; Connect | `connect-dark-2` |

## Settings

`schemas/org.gnome.shell.extensions.now-playing.gschema.xml` and `prefs.js`. There are two, and both work at once.

| Key | Default | His | Label | Below it |
| --- | --- | --- | --- | --- |
| `wrap-notch` | on | on | Wrap around the notch | When off, the song looks the same on every screen |
| `show-title` | on | on | Show the song title | Around the notch, it appears below the bar when you hover over the song |

Both are in the group "Top Bar". The group "Cider" has a password field "App token" with an apply button, which writes to the keyring, and the message "The keyring did not
take the token". Its text: "Cider 4 asks for permission when you press Connect in the panel. For an older one, make a token in Cider under
Settings, Connectivity, Manage External Application Access, and paste it here."

### What his desktop changes

Read on his MacBook (`mbp14-linux`), 2026-12-24. The extension has its defaults there; what surrounds it does not.

| | In the pictures | His |
| --- | --- | --- |
| Clock beside the notch | split, Aurora Top Bar's default | on the right, so nothing moves over for the song |
| Clock | date and time | time only, 24 h |
| Popup | GNOME's opaque one | blurred (Blur my Shell, radius 30, brightness 0.6), with black at 40% over it |
| Theme | Adwaita | Flexoki: text `#cecdc3`, popup `#272625`, border `#302f2e`, bar black |
| Font | Adwaita Sans 11 | Geist 11 |
| Screens | 1512 x 982 at scale 1 and 2 | the MacBook at scale 2, 120 Hz; with the ASUS 2560 x 1440 as primary at scale 1, 144 Hz, there is no notch and the plain item shows |

## Every duration

| What | Time | Curve | Source |
| --- | --- | --- | --- |
| Panel opens, closes | 150 | ease-out-quad | GNOME |
| Bar item's fill | 150 | GNOME's | GNOME |
| Button pressed, released | 100 | ease-out-quad | `panel.js:button` |
| Labels on another track | 150, from 130 of 255 | ease-out-quad | `panel.js:_sync` |
| Title under the notch in, out | 200, 150 | ease-out-quad | `hint.js:_sync` |
| Long title rests | 2000 | | `title.js:HOLD` |
| Long title moves | 30 px a second | linear | `title.js:SPEED` |
| Spectrum's step | 33 | up 30, down 90, exponential | `visualizer.js:sync`, `spectrum.js:step` |
| Position in the panel | every 250 | | `panel.js:_sync` |
| Moving cover | 15 or 30 frames a second at most | | `artwork.js:SMALL`, `LARGE` |
| Cover lookup | after 1500 | | `artwork.js:LOOKUP_DELAY` |
| Look for the audio stream again | 1000 | | `spectrum.js:RETRY_SECONDS` |
| Kopuz again, Cider again | 3000, 600 | | `kopuz.js:RETRY_SECONDS`, `cider.js:SETTLE_MS` |

Measured: the moving cover came to 11.8 to 13.5 frames a second in the bar and 0.3 to 7 in the panel. That is the container, drawing and decoding
in software on a loaded host, below the limits above. It says nothing about the extension on his Mac.

## Where the architecture says something else

`docs/ARCHITECTURE.md` describes the same extension. These two are the port's choice and must not be seen:

* Steps that are due less often share the spectrum's wakeup, at most 17 ms off. In the extension each has a timer of its own.
* Decoding and analysis are in the process instead of in `ffmpeg` and `pw-record`.

## The port

Where a crate of FormalShell differs from the extension, the extension wins. The third column says what has to change.

| Part | In GNOME | In Dwerg |
| --- | --- | --- |
| Bar item, wrapped or not | `PanelMenu.Button` in the right box, moved into the centre box by `notch.js` with Aurora Top Bar's private methods | one `bar-item` surface in a left and a right part; the compositor places them at the output's safe area |
| Clock that moves over | Aurora Top Bar's split clock, given a wider notch | the panel's own clock, laid out from the item's edges |
| Panel | the button's `PopupMenu` with GNOME's surface | a `popup` with `dwerg-ui`'s popup surface |
| Title under the notch | an `St.Bin` behind the bar | a further part of the `bar-item`, below the bar in the stack |
| Rounded cover, fades | GLSL snippets on `Clutter.ShaderEffect` | GPUI's rounded image and a gradient mask |
| Long title | `Clutter.Timeline` | the compositor moves the part |
| Spectrum's bars | cairo in an `St.DrawingArea` every 33 ms | quads on a surface of 22 x 18, same step |
| Audio stream | `pw-dump` to find, `pw-record` to read | PipeWire in the process: registry and one capture stream with the same properties. Not `fs-media`'s visualizer, which runs `cava` on the output's monitor |
| Analysis | `spectrum.js` | written new from [Spectrum](#spectrum). `fs-media`'s curve has the same constants but 24 bands to 12,000 Hz, a gain floor of 0.04 and a noise floor; take 6, 10,000, 0.01 and none |
| Players | `players.js` over `Gio.DBusProxy` | `media/mpris.rs`, written new, as `fs-mpris` reads one player after the other and one that hangs holds up the rest. From it: the types that players take for a time and an artist |
| Choice of player | `players.js:_pick` | written new. `fs-media` takes the first that plays and falls back to players without a title |
| Audio of a player | process id, then names | the same; `fs-media:stream_owner` only knows names |
| Kopuz | `kopuz.js` and `grpc.js` | `media/kopuz.rs` over `fs-kopuz`' HTTP/2 and protobuf. While its player is paused, a link that was lost is looked for with the player's next change only, so that nothing wakes up for it |
| Cider | `cider.js` with libsoup | written new; FormalShell has none. Keep the check of the port's owner |
| Cider's token | libsecret | the Secret Service, same schema, so an existing token stays valid |
| Moving covers, lookup | `applemusic.js` with libsoup | `fs-media:applemusic`, the same origin and the **MIT notice**. Change: key as in `cacheKey`, `normalizeName` for all scripts, the player's own album id and storefront first |
| Moving covers, frames | `ffmpeg` to raw frames, `ffprobe` | decoded in the process, 96 or 640 |
| Moving covers, off | no such setting | `now-playing.moving-covers`, on as here. Off, nothing is asked and no video is opened |
| Moving cover on battery with the power saver on | moves | holds still on its frame. The bars go on. It costs the shell several times the processor time of the bars |
| Still cover | glycin and GdkPixbuf | `media/cover.rs` with `image`, on one of the shell's workers, with the same limits. PNG, JPEG and WebP |
| Accent | `artwork.js:accentOf` | written new, step for step; test with the generated cover: `#eb663c` |
| Name and icon of an app | `Shell.AppSystem`, `WindowTracker` | `dwerg-services`' desktop files; window class from the compositor, and the systemd unit of its process |
| Bring forward | `Main.activateWindow` | the compositor's request to activate a window |
| Fullscreen, animations, reduced motion | `global.display`, `St.Settings` | the output's state from the compositor, `dwerg-settings` |
| Settings | GSettings, libadwaita | `dwerg-settings`, a page in the settings app with the same labels |
| Tint over a blurred popup | Blur my Shell's classes on the menu | the popup material |

## Test against it

* **Pause:** a block that arrives after the pause leaves all six bars at 0.
* **Rings:** along eight directions from the middle of a checked and of a focused button, the ring's width differs by less than half a device pixel at
  scale 1, 1.25, 1.5 and 2.
* **Geometry:** the scenes of `geometry.json` at scale 1, within 1 px. The state behind each scene is in `dev/gnome-shots.d/now-playing.js`, the players in
  `player.py`.
* **Pictures:** side by side with `shots/`.
* **Spectrum:** 1024 samples of a sine at 200 Hz light the second band (121 to 292 Hz) at `0.6 + 0.4 * (1 - e^-0.5)` = 0.757,
  the first at 0.01 and the third at 0.04. At 1000 Hz the fourth has 0.757 and the others nothing. Taken from `bandsOf` and `heightOf` run on those samples.
* **Make them again:** `dev/gnome-shots now-playing`, or `dev/gnome-shots now-playing dark-1` for one variant.
