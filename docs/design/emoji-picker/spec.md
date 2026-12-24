# Emoji picker

`Super+.` opens it at the caret. Type, `Enter`, done. The app never loses its text focus and the clipboard is not touched.

Colours, type, springs, lists and focus ring: [`../shared/spec.md`](../shared/spec.md). Sizes are logical pixels, positions
count from the picker's outer edge.

Try it: `mockup.html` in a browser. `Ctrl+.` there stands for `Super+.`; search is real, over all 1,906 emoji in three
languages. Only written here, not in the mockup: "Copied" without a window, and the count that halves.

## What it has to beat

Smile, a GTK Flatpak kept hidden in the background, opened and pasted by the owner's `emoji-paste` extension
(`docs/research/owner-setup.md`).

| Today | Dwerg |
| --- | --- |
| A window of its own takes the keyboard from the app | The app keeps its focus, its selection and its caret |
| The emoji goes through the clipboard, and what was copied is gone | Committed as text by the compositor. The clipboard is not used |
| A made-up `Ctrl+V`, another one for terminals | No made-up keys, except for apps that have no text input at all |
| 52 MiB for a hidden process | One picture of 386 x 386 in a shell that runs anyway, and a table of 1,906 entries |
| An app's window has to be mapped and placed | The picture is there already: on screen with the next frame |
| Emoji only | Emoji and characters (€, →, °, ≠, «) in one search |

Better on top: English, Spanish and Dutch at once with no setting; several in a row; a tone remembered for each emoji; the
first nine on `Alt+1` to `Alt+9`.

## Layout

A square, 386 x 386: GNOME's popup surface, 1 px border, 20 px corners, 8 px of padding.

| y | Height | What |
| --- | --- | --- |
| 9 | 36 | Search row, 368 wide, corners 12, `control` |
| 49 | 280 | Grid: 9 columns and 7 rows of 40, starting at x 13 |
| 341 | 36 | Eleven sections, 32 wide, corners 12 |

**Search row.** `edit-find` 16 at 11 px, what was typed in `body` with a 1 px caret that does not blink (the app's does),
"Search" in `text-second` when it is empty. On the right the name of the selected emoji in `caption` and `text-second`, then the
pin, 28. The name is in the language that matched: "cora" gives "corazón rojo", "vuur" gives "vuur".

**Grid.** Cells of 40, corners 12, emoji at 26 px. Characters are the interface font at 20 px. The selected cell has
`control` and the focus ring, always, since the keyboard is always live. A 4 px dot in its corner says it has skin tones.
Headings take one step of 40 with the label at the bottom, so seven whole rows are in view wherever the list rests.

**Order.** First 18 most used, without a heading: the section icon says it. Then smileys, people, nature, food, travel,
activities, objects, symbols, flags, characters.

**Section icons** are Adwaita's `emoji-*`, and `accessories-character-map` for characters. The one in view is filled with
`control`.

## Where it opens

1. **Under the caret,** 8 px below it, the first column's left edge at 20 px left of it.
2. **Above it** when there is no room below. The order inside does not turn round: search stays on top.
3. Pushed sideways to stay 8 px inside the output that has the caret, and under the bar.
4. **No caret known:** the middle of the focused window.
5. **No window either:** the middle of the output. The choice is copied, and the name's place says "Copied" for 1 s before it
   closes.

The place is fixed while it is open. When inserted text moves the caret, the picker does not follow: what is under the pointer
stays there.

## Search

* Typing searches at once. There is no field to go to first, and nothing to wait for.
* All three languages are always searched, whatever the desktop's language is. Accents and capitals do not count: "corazon"
  is "corazón".
* Every word typed has to match a name or a search word, at least at its beginning.
* Order: a whole name, a word in the name, a search word, a beginning. Use adds up to 3 points, which is what puts ❤️ ("rood
  hart") above the anatomical heart ("hart") for "hart".
* The first use ships with a common ranking, so the order is good before he has used it.
* Results are one flat grid. The square keeps its size when there are few.
* **Nothing found:** "Nothing found for “qwzx”", in the middle, in `text-second`. The sections stay, a click on one clears the
  text.

Emoji names and words are CLDR's; the 58 characters have their own three names. All of it is folded into one table at build
time, 278 KB as text for the mockup, and searched in full for each
letter in 2 to 9 ms in a browser. In Rust it has to be under 1 ms.

**Most used** is a count that halves every 30 days, so an old habit fades. Stored with the tones in the shell's state
directory, never sent anywhere. In a password field the picker works, for a € as much as for an
emoji, but does not count what was used.

## Several in a row

* `Enter` or a click inserts and closes. **With `Shift` it stays open.**
* The **pin** does the same for the mouse, and lights up while `Shift` is held, which is how one finds out about the other. It
  is off again the next time.
* After an insert the text and the selection stay, so `Shift+Enter` three times gives three hearts.
* `Backspace` with an empty search takes back the last one inserted since it opened.

## Skin tone

Remembered for each emoji. An emoji without a choice of its own takes the last tone picked anywhere. The grid shows the
emoji as it will be inserted.

* `Alt+Down`, a right click or a 400 ms press opens a strip under the cell: six cells of 40 in a `card` with 18 px corners and
  6 px of padding, 252 x 52. Above the cell in the last rows. 7 px inside the picker's edge.
* `Left` and `Right` move, `1` to `6` pick a tone, `Enter` inserts and remembers.
* **Two people** get two rows, 252 x 92: the upper for the person on the left, the lower for the one on the right. Each cell
  shows the pair as it would be. `Up` and `Down` change the person.

## Clipboard history stays separate

Own key (`Super+ñ`), own popup, the same frame, place, key handling and way of inserting.

* **The content differs in shape.** Copied text needs wide rows and pictures need height; emoji need a dense grid.
* **It is private.** Opening it for a smile while the screen is shared must not show the last thing copied.
* **One key, one answer.** A tab would add a step to both, or a choice about which one opens first.

What they share is one component in `dwerg-ui`, the popup at the caret, so the second one is mostly its list.

## Keyboard

| Key | |
| --- | --- |
| `Super+.` | opens; again closes |
| letters, digits, space | search |
| arrows | move; `Left` and `Right` go on to the next row |
| `Page Up`, `Page Down` | six rows |
| `Tab`, `Shift+Tab` | next and previous section |
| `Enter` | insert and close |
| `Shift+Enter` | insert and stay |
| `Ctrl+P` | pin |
| `Alt+1` to `Alt+9` | insert from the first row in view. The numbers show while `Alt` is held |
| `Alt+Down` | skin tone |
| `Backspace` | last letter; with none, the last inserted emoji |
| `Ctrl+Backspace` | clears the search |
| `Escape` | closes the strip, clears the search, closes |

## Mouse and touchpad

* A click inserts and closes, with `Shift` or the pin it stays.
* The selection follows the pointer once the pointer **moves**. A picker that opens under a resting pointer keeps the first
  emoji selected.
* A touchpad scroll follows the fingers, then settles on a whole row (`settle`, at most 20 px). A wheel click is three rows.
* A click outside closes it and does nothing else. So does a change of the focused window.

## Motion

| What | How |
| --- | --- |
| Section jump | `move` on the scroll offset, can be turned round by another key at any point |
| End of a touchpad scroll | `settle` |
| Skin tone strip | `quick`, opacity and scale 0.96 to 1 from the cell |

**Does not animate:** opening, closing, search results, the selection, arrow keys, the name, the pin, the numbers. All of these
follow a key and happen many times a day.

Reduced motion: section jumps and settling are immediate, the strip only fades.

## Accessibility

| Element | Role | Name |
| --- | --- | --- |
| Picker | dialog | Emoji |
| Search | search field | Search |
| Grid | grid with rows, 9 columns | Emoji |
| Cell | grid cell, selected | its name in the desktop's language; with a tone "waving hand, medium" |
| Name in the search row | status, polite | announces the selected emoji 150 ms after the last key |
| Section | tab, selected | Food and drink |
| Pin | toggle button | Keep open |
| Tone strip | menu of radio items | Skin tone; for two people "Left person", "Right person" |

There is no focus to move with `Tab`: the picker is one widget, and everything in it has a key. Assistive technology gets the
selected cell as the active descendant. Targets are 40 px in the grid, 32 x 36 for sections, 28 for the pin.

## How it works, and what it needs

* **Role `popup`, placed at the caret,** kept mapped like the other small popups. 386 x 386 at 2x is 2.4 MB per buffer. After each
  close the shell draws the opening view again, so the next `Super+.` shows a picture that is already right.
* **Needed from the compositor:**
  1. A popup anchored to the focused text input's cursor rectangle (`zwp_text_input_v3`), with the rules in "Where it opens".
  2. The borrowed keyboard of `dwerg_input_method_v1`: keys go to the popup while the app keeps its focus and its caret.
  3. Its `commit` for inserting, and a message for taking back the last insert, sent on as `delete_surrounding_text`.
* **Apps without a text input** (many through Xwayland): the clipboard with a paste key, `Ctrl+Shift+V` in terminals, and then
  the earlier clipboard is put back. The caret is not known there either, so the window's middle it is.
* **GPUI draws** cells as glyphs from its colour atlas. Only the 63 in view and one row above and below exist.
* **Fading at the edge** is opacity per row while it scrolls. No mask is needed.
* Characters have no colour glyph. ❤ and ☺ are asked for in their emoji form (U+FE0F).

## Pictures

| File | |
| --- | --- |
| `emoji-picker-caret-dark-2x.png` | opened in a chat |
| `emoji-picker-edge-light-1x.png` | near the bottom edge, "playa" |
| `emoji-picker-no-caret-flexoki-2x.png` | no caret known, in the owner's theme |
| `emoji-picker-characters-light-2x.png` | "grado" gives ° |
| `emoji-picker-blur-light-2x.png` | with the compositor's blur |
| `emoji-picker-states-dark-1x.png`, `emoji-picker-states-light-1x.png` | search, nothing found, tones, characters, held keys |
