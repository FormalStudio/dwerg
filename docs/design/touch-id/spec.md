# A fingerprint in Dwerg

A small, still print sits under the password field. Touch the reader and the middle of the print brightens. If the finger matches, the desktop opens on that frame. In Settings the same ridges fill from the middle out, one accepted touch at a time.

## Placement

Logical pixels at the default interface scale. Use the interface face, normally Adwaita Sans. The print has no button, hit target, focus stop, disc or outline around it. Center it on the **field**, independent of how wide the words below it are. Change the words in place, once, on the event. Never animate the type.

| Place | Layout |
| --- | --- |
| Lock before typing | Keep the layout name and clock. Time starts at 14% of display height, 96/118 bold, then 29 and date 26.66/33. At 52% replace the existing key hint with the 24 × 24 print, 4 clear, then one centered line of body text. The first key still reaches the field. A touch alone need never reveal the field. |
| Lock while typing | Keep the name at 52%, title 14.667/19 bold, gap 12, 370 × 37 pill with the existing padlock, gap 12. Put the print and line in the existing 60-high note area, aligned to its top. They take 47. Text measures at most 500. The field stays still during every scan. |
| Password dialog | Preserve the 400-wide surface, 18 corners, 24 inset, 18 gaps, request, 96 avatar, name, 352 × 37 entry and two 43-high buttons with gap 12. Replace the single note line with the same 24 + 4 + 19 stack. Allow 47 minimum in both measurement and paint before opening. The 18 gaps either side remain. No second invitation in the request or placeholder. |
| Settings | Open the add step in the detail pane of **Touch ID & Password** or **Fingerprint & Password**. Use the usual 600 maximum column, 24 gutters, 18 narrow. Center the step on the bare `window` below the 47 header. Finger name 20/25 weight 800, gap 24, print 144 × 144, gap 16, instruction 14.667/20 regular with 40 reserved, gap 16, then a 34-high button, minimum width 100, radius 9. Two buttons use gap 12. Keep at least 24 above and 32 below. The pictures show a 480 × 468 narrow window. Below 740 use the existing single pane. |

Use `body` 14.667/19 regular for shell messages. Measure the longest relevant local line before opening. Grow the note reserve downward for wrapping, Caps Lock and password errors. In the dialog keep the existing scroller for a long request. Reserve separate lines for simultaneous messages so Caps Lock cannot hide a password requirement. The dialog has the one line only: a password requirement comes first until something is typed or a password was wrong, then Caps Lock, which is often why it was, then the wrong password, then the reader. Never displace the field for a change of state. On short outputs allow the content to scroll, fading over the last 16 where more follows. Keep the entry visible. At larger font sizes grow the small slot with body type and remeasure. The large illustration can shrink to 96 before scrolling. Center the text in either direction and keep the physical print unchanged.

Without a usable reader or enrolled finger, retain the original shell presentation. Hide the Settings page when no reader exists. With a reader and no prints, offer the first add. A **known password requirement** still has a place even when verification immediately returns unavailable. The login screen keeps its password-only behavior.

## One drawing

[ridges.svg](ridges.svg) is the source. Its 96 × 96 coordinate system contains eight open cubic paths, round caps and joins, no fill. The first ridge bends left at the heel. The short detached stroke on the upper right finishes the print. It is the same drawing for every person, finger and reader. Never derive it from a scan.

| Use | Stroke in source units | Painted stroke |
| --- | --- | --- |
| Lock and dialog | 6 | 1.5 at 24 |
| Their core during contact | 7 | 1.75 at 24 |
| Enrollment | 4 | 6 at 144 |
| High contrast | 7 small, 8 small core during contact, 5 large | 1.75, 2, 7.5 |

For the unavailable form subtract a round line from (5,5) to (91,91), width 17 small or 12 large, in source units. Over that gap draw (11,11) to (85,85) at the regular mark weight. Use a knockout, so the gap shows the actual wallpaper. Keep it still.

**Progress.** Draw a guide of all eight paths, then redraw their accepted length in order. Approximate centerline lengths in source units are 44.347, 89.818, 23.555, 76.353, 61.924, 30.096, 117.409 and 33.488. Measure once from the source if possible. Group r1–r3 as core, r4–r5 as middle and r6–r8 as edge. For progress p, spend p × total length across r1 through r8. Draw whole paths until the budget runs out, trim the next by arc length and skip the rest. Hide a zero-length segment completely. The last stroke finishes only on confirmed enrollment.

Use accepted stages divided by the reader’s reported total, including the final completion. Cap intermediate results at (total − 1) / total for a known total greater than one. If the total is unknown use an indeterminate accessible value and advance halfway through the remaining guide per accepted stage, reserving the last ridge for confirmation. A retry earns no ink and loses none. A new enrollment starts empty. A completed print remains until Done, which returns to its named row.

## Color and motion

Use the roles in Dwerg’s shared palette. Light and dark resolve from the theme. Only enrollment uses `accent`. No color carries a result alone.

| State | Lock | Password dialog | Settings |
| --- | --- | --- | --- |
| Rest | `on-osd` at 78% | `text-second` on `surface` | `text` at 22% on `window` for the empty guide, `accent` for accepted lengths |
| Reading | `on-osd` at 100% | `text` | Raise only the guide to 40%. Accepted lengths stay solid |
| Right | Existing lock fades with the sign | Existing dialog leaves with the sign | Last segment fills in `accent`, Done replaces Cancel |
| Wrong | Full `on-osd` | `text` | Preserve accepted ink and restore the 22% guide |
| Password required or blocked | Slashed rest mark | Slashed rest mark | Slashed `text` mark before capture |

All words use full `on-osd` on the lock, `text` elsewhere. Retain the shell’s lock wallpaper with 30 blur and 65% brightness. Where the background is too light, increase the existing `shadow` shade across the wallpaper until the words reach 4.5:1 and the sign 3:1. The light prototype uses 52% brightness. The dialog keeps its 50% `shadow` dim and 2 px `focus` ring. Default `accent` is #3584e4. Use the high-contrast progress treatment for a custom accent below 3:1 against `window`.

| Event | Track at normal speed |
| --- | --- |
| Waiting | Zero movement. Start a read only on actual contact or capture feedback. A request to place a finger is rest. A reader with no contact signal may go straight to the result. |
| Contact | Thicken the three core strokes immediately. Bring core, middle and edge to full ink beginning at 0, 22 and 44 ms respectively. Each takes 66 ms, EaseOutQuad, 1 − (1 − t)². On the dialog mix from `text-second` to `text`. Hold after 110 ms. No sweep loop. In Settings change the guide immediately. |
| Lift or retry hint | Drop contact emphasis immediately. Keep the specific instruction until the next meaningful event. |
| Stage accepted | Retarget the painted length from its current value and velocity with Dwerg’s `settle` spring, mass 1, k 1600, c 80. From rest, 1 − (1 + 40t) exp(−40t) with t in seconds. About 99% at 166 ms. Clamp to the accepted length. Allow another touch or Done immediately. |
| Actual mismatch | Sign alone follows the password dialog’s linear x offsets 0, −6, +6, −6, +6, 0 at 0, 65, 130, 195, 260, 325 ms. Keep the field, words and buttons still. One shake per rejected sample. A new read takes precedence immediately. |
| Password needed | Change the sign and words immediately. No shake. A later generic failure or end of the conversation cannot clear the explanation. Keep it until the requirement clears or the request ends. |

Apply the system motion speed once to visual tracks. Do not time out a reader based on these durations. Stop superseded tracks and ignore events from the previous request. Never hold a result to let the reading effect finish.

### Unlock B

At acceptance, signal unlock immediately. The compositor owns the transition in `crates/dwerg-comp/src/lock/passage.rs` and `docs/design/coming-and-going.md`. **No new frame from the lock is required.** Leave the last painted mark in the outgoing picture, even halfway through a read or a shake. No separate check, new words or pause. The session gets input on the first authorized frame. No desktop content appears earlier.

From that frame, the whole lock including the sign fades in place to zero over 115 ms with EaseOutQuad. The paper comes back from scale 1.32 about (50%, 88%), response 470 ms. Window stack starts at 36 ms, first window at 56 ms from 54%, subsequent starts 55 ms apart up to 155 ms total. Bar starts at 60 ms and its ink at 106 ms. Keep the compositor’s existing reversal, fullscreen and dark-display behavior. A finger on a dark locked screen wakes and unlocks in one action. Consume the associated power press once so it cannot put the display back to sleep.

For polkit, report success immediately and follow the existing withdrawal path. The ordinary dialog and dim fade is EaseOutQuad over 100 ms when applicable. Never wait for the fade, simulate a button press or extend the existing 500 ms guard on Enter, Escape and clicks to reader acceptance. Typing works from the first frame. Preserve the typed buffer across a reader miss. Use the supported password switch when available, otherwise submit the pending answer when the helper asks.

### Reduced motion and high contrast

Reduced motion changes ink, weight, words and accepted lengths in one frame. No stagger, shake, stroke travel or zoom. A mismatch still has its own instruction. Use the existing stationary 200 ms EaseOutQuad unlock crossfade with input on frame one. Fullscreen follows the compositor’s 150 ms exception when motion is enabled.

High contrast uses full `text` or `on-osd`, the heavier strokes above and opaque `osd` behind lock content. In Settings use dotted unfilled ridges in `text` with width 3, round caps and dash pattern 0.1 on, 8 off in source units. Accepted ridges are solid `text` at width 5. Keep the slash and instructions. Do not stagger opacity in high contrast. Respect both preferences together.

Expose one polite status for the current instruction. Announce a changed reason or retry once. Suppress stale reading announcements on success. Hide the decorative paths from the accessible tree. Give the Settings print a single progress role with the selected finger as its accessible name and the confirmed value independent of animation. Never announce typed content or an inferred identity.

## Words

Choose the reader name once from the device identity. Localize complete phrases. The word “fingerprint” still describes what is being saved on either kind of reader.

| Lock and password dialog | Apple | Other readers |
| --- | --- | --- |
| Ready | Use Touch ID or enter your password. | Use your fingerprint or enter your password. |
| Reading | Reading… | Reading… |
| Match | No new words | No new words |
| Mismatch, retry allowed | Finger not recognized. Try again. | Finger not recognized. Try again. |
| No retry available | Finger not recognized. Use your password. | Finger not recognized. Use your password. |
| After boot | Enter your password after restarting. | Enter your password after restarting. |
| Lockout | Too many tries. Enter your password. | Too many tries. Enter your password. |
| Password due after time away | It’s been a while. Enter your password. | It’s been a while. Enter your password. |
| Unavailable after being offered | Touch ID is unavailable. Use your password. | Fingerprint unavailable. Use your password. |

For a password requirement with no known reason, say “Enter your password to use Touch ID again.” or “Enter your password to use your fingerprint again.” Use the specific reason when known. A warning about policy, a disconnected reader, a lift hint or a short swipe counts as zero misses. Only an evaluated mismatch counts. If the fifth mismatch produces a lockout, show the password reason immediately.

| Adding a finger | Instruction | Actions |
| --- | --- | --- |
| Ready | Rest your finger on Touch ID. / Rest your finger on the fingerprint reader. | Cancel |
| Capture | Reading… | Cancel |
| Accepted stage, finger still down | Lift your finger. | Cancel |
| Ready for another | Rest the same finger again. | Cancel |
| Wrong finger, when known | Use the same finger and try again. | Cancel |
| Retry | Try again. | Cancel |
| Off center | Center your finger on the reader. | Cancel |
| Swipe too short | Move your finger more slowly. | Cancel |
| Remove and retry | Lift your finger, then try again. | Cancel |
| Duplicate | This fingerprint is already saved. | Done |
| Complete | Fingerprint added. | Done |
| Password requested | Enter your password to add a fingerprint. | Cancel, Continue |
| Administrator requested | An administrator needs to approve this fingerprint. | Cancel, Continue |
| No free slot | The reader is full. Remove a fingerprint first. | Cancel, Manage Fingerprints |

Use the actual fprintd hint. Show a swipe instruction only for a swipe device. For the power key use “rest”, never “press”. Continue opens the ordinary authentication dialog for the required identity. Only ask when the service requests it. On a shared full reader, show only this account’s fingerprints. If it has none to remove, say “The reader is full. Ask an administrator for help.” and offer Close. Never print another account’s names or promise a particular capacity.

## Prototype and pictures

Open [prototype.html](prototype.html) locally. Its toolbar lives outside the simulated desktop. Choose a surface and a state, or use **Next touch** and **Match**. Reset returns to rest. Clear **Password field** for the clock-only layout. Typing in the simulated scene counts dots only. The demonstration uses eight illustrative stages and simulated contact and lift events. These counts and delays have no bearing on the device. It uses an empty desktop for unlock B so the handoff is visible without application windows.

The [pictures](pictures/) are 1080 × 675. Names give surface, state, optional variant and theme. The right frames for lock and dialog are 16 ms into the real-time exit following Reading. Wrong is shown at 65 ms. For a held frame use `?place=lock&state=right&tone=dark&at=16&clean`. Use `reader=generic`, `hint`, `reduce` or `contrast` for the other variants.

The prototype embeds Dwerg’s Adwaita Sans subset and Adwaita symbolic controls with notices in the HTML. The fingerprint artwork stands alone. No reader, password service or device is accessed.
