# The greeter (3A): plan

Read for this: greetd at `9cba565` (0.10.3 and 29 commits), logind and `pam_systemd` of systemd's main, the kernel's
`vt_ioctl.c`, `drm_file.c` and `drm_framebuffer.c` of main and `drm_fb_helper.c` of 6.18. Steps 1 to 4 are built.

## The problem that shapes it

greetd starts the session only after the greeter's process has ended, on the same terminal, so the two never overlap. In
between the picture is lost in three ways:

1. When a compositor's session ends, logind sets its terminal to text (`session_restore_vt`), and greetd does so again before each
   session (`KD_TEXT` in `worker.rs`). On the terminal that is seen, the kernel then draws its console over everything, also when
   another program is DRM master (`drm_fb_helper_set_par`, `FB_ACTIVATE_KD_TEXT`).
2. A framebuffer goes with the file it was made on, and the display with it.
3. When the last file of a card is closed, the kernel restores its console (`drm_lastclose`).

So "the last frame stays" needs a third party that lives through the change. GDM has it, since its greeter stays on another terminal.

## Parts

| Part | Runs as | What it does |
| --- | --- | --- |
| greetd | root | PAM and the start of both sessions. Its own release with the patches in `packaging/greetd`. `vt = "none"`, so it touches no terminal |
| `dwerg-session greet` | `dwerg-greeter` | what greetd starts. Starts the compositor, starts it again when it dies, ends once a login is accepted |
| `dwerg --greeter` | `dwerg-greeter` | the compositor without X11, portal, apps, control socket, settings file or plugins. One client: the greeter |
| `dwerg-shell --greeter` | `dwerg-greeter` | the look of `--lock`, with a choice of user and session |
| `dwerg-shell --login` | `dwerg-greeter` | the only one that speaks to greetd's socket. Not dumpable, as 2K's PAM processes. One for each try |
| `dwerg-curtain` (new, small) | a user of its own without any capability | holds the last picture and a terminal in graphics mode, changes the terminal, keeps what the sessions leave for the greeter |

**The curtain.** Greeter on terminal 7, session on 8, the curtain on 9 (logind starts a getty on the first 6 only). Who leaves
sends it a copy of its DRM file with its last frame on the display. The curtain changes to its own terminal, where nothing is drawn. The one
who leaves ends, unseen. The next one takes its own terminal, which is in graphics mode by then, asks to be shown, and the curtain lets go of
the file once the first frame was seen. It holds one file for 10 s at most, draws nothing and never reads the picture. Without
it everything works with a black moment, so its crash costs only that.

**The number of the terminal** comes from `XDG_VTNR`, which `pam_systemd` reads from PAM's environment: for the greeter from its
PAM service, for the session from the greeter through greetd's `start_session`.

## Who trusts whom

* **The greeter's user is the boundary.** Its processes can reach greetd's socket, so nothing inside it protects a password from
  the rest of it. What keeps it small is that no program and no file of a user's is loaded there.
* **Services:** `dwerg-login` for the user (the distribution's `system-local-login`, and the keyring as `gdm-password` has it) and
  `dwerg-greeter` for the greeter, which has no password. Wrong tries count as at any login of the system, `pam_faillock` included.
* **Touch ID:** after a boot Apple's reader takes no finger until a password was right, and hears of it from `pam_aurora_touchid`
  only. So that module belongs in `dwerg-login` as well as in the lock's `dwerg`, after the lines that a wrong password does not
  get past, and may be absent. The first login then arms the reader for the first lock. For an account that has no finger yet,
  Aurora's service (`aurora-touchid-rearm` 1-10) takes that first password only from `gdm-password`, `sddm`, `plasmalogin` and
  `login`: after its first finger such an account writes its password at the lock once more.
* **What the greeter knows of a user** is written by the session and sent to the curtain, which takes the uid from the socket and
  not from the message, and keeps it in `/var/lib/dwerg/greeter/<uid>`: picture (256 x 256), region and hours of the clock, its font and
  size, what the settings say of displays, and the wallpaper as large as each display, 3 at most. It is sent 5 s after the last change of any of it, and not when the curtain has it already. Pictures are bare pixels with a fixed head, so the greeter decodes no file format and only compares a
  length. A record that is too large, damaged or of another version is as if there were none.
  Only the curtain can read the folder, and it answers only the greeter's user.
* **It leaves the user's home,** and others can see the wallpaper on the login screen. `privacy.show-at-login` turns that off, and the greeter and the
  hand-over then have the default wallpaper, so the motion stays whole. It is off by default for a home that is encrypted by itself
  (systemd-homed, fscrypt), and the setting says why.
* **Nothing is handed over from the greeter to the session.** Both draw the same picture from the same things: the greeter has them from
  the session before, in that record, and the session has them itself. So the greeter's compositor starts with the displays as whoever
  logged in last has them (scale, turn, mode), and the time is in the font and size of whoever logs in. The session's first picture is the
  wallpaper out of focus with the time, which the lock's program draws (`DWERG_LOCK_PICTURE`) without a lock. The last picture of
  before stays until that is there, 1 s at most. Large text at the greeter does not change the time. Where a user keeps their wallpaper to
  themselves the session begins with the usual one, and theirs comes over it.
* **Two that differ:** somebody else than last time, with other displays in the settings, and a name typed by hand, whose record the
  greeter does not look for.
* **Who may say what to the curtain:** the greeter's user says who is let in, asks for records, and leaves and takes the displays. A session
  does the latter only as the user who was let in last, once for each login, and only while one of the three terminals of a login is seen.
  One user has 8 of its 16 places at most, so nobody keeps the greeter from being heard.
* **The held file** has the last frame, which is wallpaper and clock, or the wallpaper alone where the clock took too long. The compositor sends it only after such a frame was seen, and
  otherwise not at all, so a crash with windows on the display never leaves them there.

## When something ends

| What | What follows |
| --- | --- |
| the greeter's shell or `--login` | the compositor starts it again, as the lock. A try that was under way is cancelled. |
| the greeter's compositor | `dwerg-session greet` starts it again, after half a second from the second time on |
| the greeter's compositor 3 times in a row within 30 s of its start | `dwerg-session greet` gives up, so that GDM comes |
| the greeter's shell 3 times within a minute, or 3 times in a row without having been on every display, or not to be started | the compositor ends with 69, on which `dwerg-session greet` gives up at once. A shell that hangs before it shows anything is ended after 10, 20 and 40 s, which no time limit on the outside would count together |
| `dwerg-session greet` or greetd | greetd ends with it, and systemd starts greetd after 1 s. What is left of the login screen is ended by the unit's `ExecStopPost`, since greetd's worker can outlive it |
| greetd 3 times in 5 min | systemd gives up on it, and the unit's `OnFailure=gdm.service` starts GDM. Three compositors can take a minute and a half to die, so greetd's own 30 s would never count to it |
| the session before its first frame | its end starts the greeter, which says that the desktop did not start and offers the other sessions |
| the curtain | black in place of the picture. systemd starts it again. A session that asks in vain to be seen for 3 s ends, and with the greeter that cannot be seen either GDM comes |

A session begins by one way only, greetd's `start_session` after PAM's yes. No end of a process is one. GDM stays installed, and
`systemctl enable --force gdm` is the way back.

**The unit is our own,** `dwerg-greeter.service`, which runs greetd with `/etc/dwerg/greetd.toml`: greetd's own unit and settings can be in
use for another greeter. Both PAM services are named there by the key `service`, which greetd 0.10.3 reads and its manual does not mention.
A greetd that is not installed is a failure too, so GDM comes. Without GDM three failures leave the machine with
no login screen, so GDM stays installed.

**What greetd needs of us.** 0.10.3 waits for a PAM module with the lock that all else needs too, so one that hangs blocked the
next try, the end of the login screen and a new one until somebody ended the module as root, which `dev/vm/login` showed. It also panicked when a client left just
after PAM's no, and never let anybody change a password that had expired. It has its terminal be seen for each login screen, also
after a session that ended while somebody else was at work. `packaging/greetd` has a patch for the first two together, one for the third and
one for the fourth, under greetd's licence (`packaging/greetd/COPYING`). None is upstream yet, and with greetd's own package the login
screen works, without these.

## A second user

"Switch User" is the action `switch-user` of the shell on the user's bus (`org.freedesktop.Application.ActivateAction` at
`org.dwerg.Shell`, no token), and `switch_user` in `dwerg-services`. It answers once the login screen is seen, or says why there is none.
The lock calls the same service in its own process. The shell and lock take an exclusive file lock for the system bus
and seat in the user's runtime directory (or private cache when there is no runtime directory). The kernel releases
the lock when the descriptor closes, including on process exit. A caller that waited looks up the greeter again and
activates it after locking the session. If the first request failed, the waiter reports failure without starting a second unit.
`dwerg-setup` (`Sessions`) does it, in this order:

1. It finds the login screen: one that is there already, or a new one by whatever started this session, which its PAM service
   says (`dwerg-login`, or GDM's, if GDM is still on the bus). With neither it stops here.
2. It locks the session through logind, and goes on once `LockedHint` is set. A session that has not locked after 5 s stays where it is.
3. An existing login screen is activated. Dwerg's own new one is `dwerg-switch@1` to `@4.service`, and GDM's is `CreateTransientDisplay`.
   Both only say that they have begun, so it waits up to 12 s until logind has the login screen as the active session.

**One greetd has one session,** so the second user has a greetd of their own, with `/etc/dwerg/switch.toml`. It has `vt = "next"`: greetd finds a
free terminal, has it be seen, and names it to both of its sessions. `packaging/polkit` lets whoever is at the displays start these four units.

**Who has a session gets back to it.** With any session open the login screen begins with the list. Somebody whose session is
locked is taken there without a password, since its lock asks for one. If it is not locked, PAM asks here first, greetd is told to
forget the login (`cancel_session`), and then the session comes. No second one is started. If logind does
not say who has a session, it is asked three times, and after that nobody is let in: a second session would be refused. The login screen for a second user ends after
either, and greetd's exit code 1 is no failure for that unit.

**A login screen takes the displays from nobody.** When a session ends while another user's is seen, `dwerg-session greet` waits
until no desktop is seen before it starts the compositor. When the second user's session ends and the first login screen is there, that one is
activated, unless a desktop is seen, and the second greetd ends. greetd without our patch has taken the displays before `greet` runs. A
desktop that is neither seen nor locked was in use then, since a switch locks first, so `greet` asks it to lock and goes back to it
once logind says that it is locked. One that does not say so within 5 s stays where it is, and the login screen comes. Its user sees
black for a moment and then their lock. GDM takes the displays in the same case, and nothing of ours runs there.

**The picture does not stay** on the way to a second user: the curtain knows the terminals 7 to 9 only, so there is a black moment.

## What I need

* **From 2E:** the package `greetd` as optional, both PAM services, the two users (`sysusers.d`), both units with
  `greetd.toml`, and the curtain's terminal opened by systemd (`TTYPath=`). Agreed, and built after step 1. In `leader.rs`: the record is read before the compositor starts, and at a logout the
  compositor stays until the curtain has its file. `docs/LAB.md`: an image with `greetd` and a second user.
* **From 2U:** one function that draws the picture at rest from the record, used by greeter, session and logout, and the three moments
  that end on it: prompt accepted, logout, and after boot. B's motion starts from it.
* **From Codex, to draw:** the choice of a user and of a session, which the lock does not have, the message after a desktop that did
  not start, and the greeter without any known user.

## The first build

One known account, several, the choice of a session, a wrong and an expired password, a desktop that did not start, a name typed by hand,
and power. The accessibility menu has large text, high contrast and reduced motion. The screen keyboard and the screen reader have no row
until they work (4D). The portrait is the greeter's alone, the lock has none. The way into the desktop is 2U's, one implementation for
unlock and login; the fade of the prompt, the held frame and who owns the input are the greeter's. Of two wallpapers that change over, the last
wish counts, unless mixing three costs nothing.

## Steps

1. **The curtain alone.** Done, see below.
2. The greeter with one user: right and wrong password, a password that has expired, the crash of each part.
3. Records of users, several users, the choice of a session.
4. The hand-over both ways with 2U's motion. In `dwerg-tty`, agreed with 2A, who reads it:
   * a lit display is taken over in the first commit when its mode and format fit. That commit also sets what the one before may have left:
     another CRTC, gamma, colour matrix, rotation, VRR, and planes that are not ours. If the kernel refuses it, the display is cleared as today;
   * a display that gets no first frame is still cleared, and so is a card that comes back in the middle of a session;
   * the curtain keeps its file until every display has had its first commit, since the old framebuffer goes with it;
   * a start in a session that is not active yet waits for the activation, and lists the cards after it.
     `dev/vm/run two:: hotplug:: session::` has to stay green.

## What step 1 showed

`dev/vm/curtain/run` has two bare compositors change over under greetd 0.10.3 with `vt = "none"`, each in a session of its own and with
its card from logind's `TakeDevice`. It reads the CRC of every frame of a vkms display.

| Case | What was on the display |
| --- | --- |
| with the curtain, six changes | one picture, 589 frames in a row |
| the same with a cursor plane left on | one picture with its cursor. The next one replaces the cursor |
| without the curtain | the kernel's console for 7 to 10 frames at each change, longer with a real shell |
| without it, with the framebuffer kept by `DRM_IOCTL_MODE_CLOSEFB` | the same: the console is drawn over it |

* The held file is in nobody's way. The next one becomes master when logind makes its session the active one, and sets its mode 5 to 20 ms
  later.
* **No capability.** `TTYPath=` with `StandardInput=tty` makes the terminal the curtain's controlling one, which is all the kernel asks for
  `VT_ACTIVATE` and `KDSETMODE`.
* **The fd store of an existing service is not enough.** It would keep the picture's file, but what loses the picture first is the console, and
  against that a process has to keep a terminal in graphics mode and change to it. The curtain can use the store for itself, so that its own
  crash does not cost the picture.
* Dwerg's own compositor (case `dwerg`) leaves its last frame there until the greeter's first one.
* **When it comes it spoils it so far,** in two places that step 4 needs changed. `DrmDevice::new(fd, true)` and `activate(true)` switch every display off
  as soon as the session is active, and it stays dark until the first frame (1.4 s with a debug build in the VM). The first commit has to
  take the display over instead, with every plane that is not ours switched off in it. And started in a session that is not active yet,
  `open` fails with "Failed to disable connectors", so it has to wait for the seat before it opens a card.
**Tests** (`dev/vm/session` beside GDM's): login with a right and a wrong password; a second user, whose session gets nothing of the first
one's; each part killed before, during and after the password, each ending at a prompt; greetd killed 3 times, ending at GDM; a hanging
module; damaged, foreign and too large records; the greeter's user reads nothing in a home; the frame log of login and logout without
a frame that is neither picture; and Dwerg to GNOME and back through the greeter.

**Where the colours can jump:** the first commit after GDM or another compositor first takes away its gamma, colour matrix and HDR, in a
commit of its own just before ours. With a night light in GNOME that is one frame without it.

**For the first run on a real machine,** since the VM cannot show it: whether the driver keeps the picture through the change (NVIDIA above
all), and the same with VRR left on. `dwerg-session report` will say it for each machine.
