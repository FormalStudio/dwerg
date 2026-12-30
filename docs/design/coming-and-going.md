# Coming and going

What is seen at login, unlock, lock, logout, restart and switching off. It is one motion for all of them, forwards for coming in and
backwards for leaving. Package 2U, with the greeter from 3A and the end of the session from 2E.

## In short

The large clock stays where it is and fades with the prompt. The panel brings its own time.
The hills of the wallpaper move back into focus as the windows open, back to front. On the way
out the front window leaves first. The session gets the keyboard on the first frame of an
unlock, and the lock gets it on the first frame of a lock.

## Coming in

After GDM the first frame shows the wallpaper out of focus. That frame tells systemd the session
is ready. The desktop comes in when the wallpaper and each bar have a picture, or one second
after that first frame, whichever comes first. A bar that arrives later fades in.

At unlock the first instant is the acceptance of the password or fingerprint. The lock fades out in place in
115 ms. The bar comes in from its own edge at 60 ms. Its text, dots and icons follow
46 ms later, as does a dock at its own edge.

Each window comes in from the left, right or bottom edge, starting at 54 percent of its size.
A window near the middle comes up from the bottom. The first starts at 56 ms, the next
55 ms later, with at most 155 ms between first and last. The bar widens from its middle.
The wallpaper pulls back towards the bottom of the display.

The scale of the wallpaper starts at 1.32. Each window has its own spring and moves with all
its content, corners and shadow. The compositor draws them in their usual order and applies
opacity to that result so an opaque window hides the one behind it throughout. No client has
to draw or change size.

## Leaving

The windows go back by the same paths in reverse order. The bar empties as it leaves and
the wallpaper comes forward. The desktop is gone in 320 ms. The lock fades in where it stands.

The large clock fades in over 220 ms starting at 100 ms. A lock by key or menu can turn
around at any moment and takes its place and speed along with it.

Logout, restart and power off end on the same wallpaper and clock, with no prompt.
The clock stands still and takes no input. A session that was already locked goes
straight there. Once every lit display has presented that picture, or after 600 ms,
the compositor asks the user's systemd to stop the graphical session for a logout,
or logind to restart or turn off the machine. Apps keep their display while they
finish. Nothing they do changes the picture.

The compositor keeps that picture until SIGTERM, at most ten seconds. A SIGTERM
on its own plays the way out and ends there. If logind refuses, the desktop comes
back with its input. A session that was locked or asked to lock stays locked.

## Where it is not played

| When | Instead |
| --- | --- |
| Sleep, the lid, `loginctl lock-session`, and a lock that another program asks for | The lock is there in the next frame. What holds up sleep is let go of when that is on every display, as [ARCHITECTURE](../ARCHITECTURE.md) has it, and no motion may lengthen that |
| A fullscreen game or film comes back | It is there at once at its full size, under a change-over of 150 ms, and goes back to the display's plane right after |
| Reduced motion | A change-over of 200 ms, nothing moves |
| The lock's or the greeter's process died | A change-over of 200 ms |

## The lock stays the lock

* The session gets no input from the first frame of leaving on.
* **The session is not shown as locked** while a window can still be seen. `LockedHint`, and the answer to whoever asks whether every display shows the lock, come with the last frame of the motion. While another session has the displays nothing can be shown, so `LockedHint` comes at once: what they get back first is a new picture, with the lock.
* From the last frame on nothing of the session is drawn, as now.
* On unlocking the session is drawn from the first frame after the inherited socket said yes, and never earlier, also not to prepare it on the screen.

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
  that is set, draws the same picture and goes on from there. Both draw it with the same code. The large clock is the lock's program with nothing but the time
  (`crates/dwerg-comp/src/lock/handover.rs`), and it fades as at an unlock.
* **GDM to session**, until our greeter is there: starts from the wallpaper out of focus, without a large clock.
* **Session to greeter:** the last picture of leaving stays on the display until the greeter has its first, which is the same.
* A driver that does not keep the picture shows black for that time. `dwerg-session report` says so with the driver's name.

## Several displays

The large clock is on every display, and fades there. A bar comes on each display that has one. All of them pull their focus at the same moment, with the windows they have.

## What has to be tested

* A film of each: login, unlock, lock, logout, switching off, dark and light, with `just film`. **The owner sees the films before it lands.**
* By the virtual clock: the first and the last frame are the lock's and the desktop's to the pixel; a turn at a quarter, a half and three quarters keeps place and speed; two displays with 120 and 60 each get all of theirs.
* Keys typed in the first frame of an unlock arrive in the window in use. Keys typed in the first frame of a lock never do.
* No frame after the end of a lock has a pixel of a window, and none during it counts as locked.
* Sleep in the middle of each motion lets go of the machine no later than without it.
* In the VM: GDM to Dwerg and back, and a kill of the compositor in the middle.
