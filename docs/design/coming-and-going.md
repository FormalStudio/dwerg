# Coming and going

What is seen at login, unlock, lock, logout, restart and switching off. It is one motion for all of them, forwards for coming in and
backwards for leaving. Package 2U, with the greeter from 3A and the end of the session from 2E.

## In short

The large clock stays where it is and fades with the prompt. The panel brings its own time.
The hills of the wallpaper move back into focus as the windows open, back to front. On the way
out the front window leaves first. The session gets the keyboard on the first frame of an
unlock, and the lock gets it on the first frame of a lock.

## Coming in

The first instant is the acceptance of the password or fingerprint. The lock fades in place in
115 ms. The bar drops from just above the top edge at 60 ms. Its text, dots and icons follow
46 ms later, as does a dock at its own edge.

Two versions are being tried. Run `just film arrival` to see both in `artifacts/film`.
The virtual display samples the unlock at 240 Hz so both normal and quarter speed have 60
different samples a second.

* **A.** Each window grows up from just below the middle of its lower edge. The first starts
  at 56 ms, the next 78 ms later, with at most 195 ms between first and last. The wallpaper
  pulls back from a crop near the top. The horizon rises with the windows.
* **B.** The windows come in from the left, right and bottom edges, each growing from just
  over half size. The first starts at 56 ms, the next 55 ms later, with at most 155 ms between
  first and last. The bar widens from the middle and the wallpaper pulls back towards the
  bottom of the display.

The scale of the wallpaper starts at 1.32. Each window has its own spring and moves with all
its content, corners and shadow. The compositor draws them in their usual order and applies
opacity to that result so an opaque window hides the one behind it throughout. No client has
to draw or change size.

## Leaving

The windows go back by the same paths in reverse order. The bar empties as it leaves and
the wallpaper comes forward. The desktop is gone in 320 ms. The lock fades in where it stands.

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
* Each clock stays on its own surface. The lock holds no picture of the session.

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
* **GDM to session**, until our greeter is there: starts from the wallpaper out of focus, without the large clock.
* **Session to greeter:** the last picture of leaving stays on the display until the greeter has its first, which is the same.
* A driver that does not keep the picture shows black for that time. `dwerg-session report` says so with the driver's name.

## Several displays

The prompt and the large clock leave together on their display. Every display brings in its own windows and bar and samples the same start time at its own refresh rate.

## What has to be tested

* A film of each: login, unlock, lock, logout, switching off, dark and light, with `just film`. **The owner sees the films before it lands.**
* By the virtual clock: the first and the last frame are the lock's and the desktop's to the pixel; a turn at a quarter, a half and three quarters keeps place and speed; two displays with 120 and 60 each get all of theirs.
* Keys typed in the first frame of an unlock arrive in the window in use. Keys typed in the first frame of a lock never do.
* No frame after the end of a lock has a pixel of a window, and none during it counts as locked.
* Sleep in the middle of each motion lets go of the machine no later than without it.
* In the VM: GDM to Dwerg and back, and a kill of the compositor in the middle.
