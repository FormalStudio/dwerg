# Coming and going

What is seen at login, unlock, lock, logout, restart and switching off. It is one motion for all of them, forwards for coming in and
backwards for leaving. Package 2U, with the greeter from 3A and the end of the session from 2E.

## In short

* **The desktop is always there, only out of focus.** Lock screen, greeter and desktop have the same wallpaper. Coming in pulls it into
  focus, and leaving lets it go.
* **The clock is one thing.** The large clock of the lock flies into its place in the bar and becomes the one there. On leaving it grows out of the bar again.
* **The windows come from the depth,** the furthest first and the one in use last, and settle with a little weight.
* **It never makes anybody wait.** The keyboard is the session's from the first frame of an unlock, and the lock's from the first frame of a lock.
* **Every display runs it at its own full rate,** 120 on the laptop's panel while the monitor beside it does 60.
* **No black in between.** The last picture of the greeter is the first of the session, and the other way round.

## Coming in

Begins when the password or the finger is accepted.

| What | From | To | How |
| --- | --- | --- | --- |
| Prompt (picture, name, field) | as it is | 1.06 times as large, gone | 140 ms, eased out, at once |
| Wallpaper | out of focus, 1.08 times as large | sharp, 1 | spring, response 0.55 s, no overshoot |
| Clock and date | their place on the lock | the clock in the bar | spring, response 0.50 s, no overshoot; it is one picture, the large one, until the bar's own takes its place at 0.98 of the way, and both have the same letters; it is white, and takes the ink of a light bar while the windows fade in, between 0.25 and 0.55 of their way, since light windows are under it by then; the date in the bar comes with the bar |
| Bar | its height above the edge | its place | spring, response 0.42 s, from 80 ms on; its clock is the one that arrives |
| Dock, where there is one | its size beyond its edge | its place | the same |
| Windows | 0.90 times as large, 48 px lower, clear | their place | spring, response 0.45 s, no overshoot; 30 ms between two, 150 ms for all of them at most; they fade as one picture, since those behind would shine through |

The scale of everything is about the middle of its display, so it moves towards the user as one picture. All is at rest after about 650 ms.

## Leaving

The same the other way, in 320 ms and without overshoot: who leaves has decided already. The window in use goes first.

* **Lock by key or menu, and logout:** ends as the lock or the greeter, without the prompt, which comes with the first key as always.
* **Restart and switching off:** leaves in the same way. Then the clock fades and the wallpaper sinks into the dark in 400 ms, so the display goes black by itself before the machine does it.
* **After a start of the machine** the wallpaper comes up out of the dark, out of focus, with the clock.

A motion can turn round at any moment and takes its place and speed along: a lock during an unlock, a key during a lock on idle's warning.

## Where it is not played

| When | Instead |
| --- | --- |
| Sleep, the lid, `loginctl lock-session`, and a lock that another program asks for | The lock is there in the next frame. What holds up sleep is let go of when that is on every display, as [ARCHITECTURE](../ARCHITECTURE.md) has it, and no motion may lengthen that |
| A fullscreen game or film comes back | It is there at once at its full size, under a change-over of 150 ms, and goes back to the display's plane right after |
| Reduced motion | A change-over of 200 ms, nothing moves |
| The lock's or the greeter's process died | A change-over of 200 ms |

## The lock stays the lock

* The session gets no input from the first frame of leaving on.
* **The session is not shown as locked** while a window can still be seen. `LockedHint`, and the answer to whoever asks whether every display shows the lock, come with the last frame of the motion.
* From the last frame on nothing of the session is drawn, as now.
* On unlocking the session is drawn from the first frame after the inherited socket said yes, and never earlier, also not to prepare it on the screen.
* The clock that flies is the compositor's own node with the pictures of both clocks. It is no window and carries nothing private.

## Why it does not stutter

* **Focus is no blur that is worked out each frame.** Two pictures of the wallpaper are kept: sharp, and out of focus by 30 px, which is the one the overview has.
  A frame mixes the two.
* **It begins only when everything is there.** At login the last picture stays until the wallpaper, the bar and its clock are drawn and the pipelines have run once, 1 s at most. The apps that start with the
  session open with their own motion afterwards.
* **An unlock has nothing to load.** The windows' last pictures are there. An app gets its frames again with the first frame, and what it draws anew comes into the running motion.
* **Each display is sampled for the moment its picture is shown,** through the same loop as the overview. A display with a variable rate runs at its highest during the motion.
* Budget, in `budgets/arrival.toml`: no late frame on two displays with five windows each by the lab's numbers; not more passes a frame than the overview has; no allocation of a picture during the motion.

## From one process to the next

* **Greeter to session** (3A and greetd): the greeter plays "accepted" for the prompt and stops on wallpaper and clock. It leaves its picture on the display when it gives the display away. The session takes the mode
  that is set, draws the same picture and goes on from there. Both have the wallpaper from the same file and draw it with the same code.
* **GDM to session**, until our greeter is there: starts from the wallpaper out of focus, without a clock that flies.
* **Session to greeter:** the last picture of leaving stays on the display until the greeter has its first, which is the same.
* A driver that does not keep the picture shows black for that time. `dwerg-session report` says so with the driver's name.

## Several displays

The prompt and the large clock are on one display, and the clock flies into the bar of that one. If the bar is on another, the clock leaves with the prompt and the bar comes with its own. The others pull their focus at the same moment, with the windows they have.

## What has to be tested

* A film of each: login, unlock, lock, logout, switching off, dark and light, with `just film`. **The owner sees the films before it lands.**
* By the virtual clock: the first and the last frame are the lock's and the desktop's to the pixel; a turn at a quarter, a half and three quarters keeps place and speed; two displays with 120 and 60 each get all of theirs.
* Keys typed in the first frame of an unlock arrive in the window in use. Keys typed in the first frame of a lock never do.
* No frame after the end of a lock has a pixel of a window, and none during it counts as locked.
* Sleep in the middle of each motion lets go of the machine no later than without it.
* In the VM: GDM to Dwerg and back, and a kill of the compositor in the middle.
