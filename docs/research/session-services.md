# What the GNOME session provides, and what Dwerg does with each part

Read off the MacBook on 2026-12-24 in the owner's running GNOME 51.2 session, read only.

**Memory** is `Pss + SwapPss` from `/proc/<pid>/smaps_rollup`, in MiB, for processes of the owner's
user. The swapped part is included because it is memory the desktop used and the machine had to move.
Root and `gdm` processes cannot be read that way without root; they are marked.

**Bus names** come from `busctl --user list` and `busctl --system list`, portals from
`/usr/share/xdg-desktop-portal/`, GDM's behaviour from its 51.2 source (`daemon/`), as facts.

Verdicts: **own** (Dwerg implements it), **keep** (the existing daemon stays), **drop** (nothing
needs it on this machine).

## The totals

| | MiB |
| --- | --- |
| `gnome-shell` | 641 (294 resident, 347 swapped) |
| Helpers, the processes in the tables below, without Smile and aurora-focus | 388 |
| `gnome-shell`'s systemd unit, peak (`systemctl --user show`, includes apps started from it) | about 2,500 |

More than half of `gnome-shell`'s memory is swapped out: it was allocated and is not being used.
`docs/VISION.md` gives 694 MB and 368 MB from a moment earlier; the helper set there differs slightly.

## The compositor and shell process

`gnome-shell` owns these names. Everything a third-party app uses has to be answered by Dwerg.

| Name | Used by | Dwerg |
| --- | --- | --- |
| `org.freedesktop.Notifications` (through a `gjs` helper, 12.5 MiB) | every app | own |
| `org.gtk.Notifications` | GTK apps using `GApplication` notifications | own; without it GTK falls back to the portal or the freedesktop name |
| `org.kde.StatusNotifierWatcher` (aurora-shell) | tray apps | own |
| `org.freedesktop.ScreenSaver` (through `gsd-screensaver-proxy`) | browsers, players, Steam: inhibit | own |
| `org.gnome.ScreenSaver` (`gjs`, 9.1 MiB) | GTK's portal, GNOME helpers, some lock scripts | own; started without GNOME's shell it can hang the next GNOME session |
| `org.gnome.keyring.SystemPrompter` | gnome-keyring, to ask for a password | own, see keyring |
| polkit agent (system bus registration) | any privileged action | own |
| `org.freedesktop.a11y.Manager` | Orca, for key grabs | own, later |
| `org.gtk.MountOperationHandler` | GTK file dialogs, disk passwords | own, small |
| `org.gnome.Mutter.DisplayConfig` | GNOME Settings, the owner's scripts | drop; own protocol and `wlr-output-management` |
| `org.gnome.Mutter.ScreenCast`, `RemoteDesktop`, `InputCapture` | only `xdg-desktop-portal-gnome` | drop; Dwerg's portal backend talks to the compositor directly |
| `org.gnome.Mutter.IdleMonitor` | gsd-power, some time trackers | drop; `ext-idle-notify-v1` |
| `org.gnome.Mutter.{ColorManager,X11,ServiceChannel,InputMapping}` | gsd-color, mutter's own helpers | drop |
| `org.gnome.Shell`, `.Introspect`, `.Screenshot`, `.Brightness`, `.AudioDeviceSelection`, `.ScreenShield`, `.Wacom.PadOsd` | gsd, portal-gnome, GNOME Settings | drop |
| `org.gnome.Shell.Extensions` (`gjs`, 26.7 MiB) | Extensions app | drop |

Other processes that belong to the shell:

| Process | MiB | What for | Dwerg |
| --- | --- | --- | --- |
| `Xwayland` | 49.8 | X11 apps: Steam, some games | keep, start on the first X11 client, stop when the last one leaves |
| `mutter-x11-frames` | 25.8 | title bars of X11 windows, a GTK program | drop; the compositor draws them |
| `gnome-shell-calendar-server` | 9.7 | events in the calendar popup | drop |
| `glycin-image-rs` | 4.8 | sandboxed image decoding | drop |

## Session management

| Item | MiB | If absent | Dwerg |
| --- | --- | --- | --- |
| `gnome-session-service`, `gnome-session-init-worker`, `gnome-session-ctl` | 5.4 | no session, and `org.gnome.SessionManager` is gone | own, as systemd units |
| `org.gnome.SessionManager` | | Chromium and Electron call `Inhibit` on it, among other names; apps with only this path would not block sleep | own, only `Inhibit`, `Uninhibit`, `IsInhibited` and `GetInhibitors` |
| Autostart | | apps in `~/.config/autostart` do not start | keep: systemd's `xdg-desktop-autostart.target` does it |
| `dbus-broker` and its launcher | 5.0 | nothing works | keep |

How it should be built: one `dwerg-session.target` bound to `graphical-session.target`, with the
compositor as `Type=notify` and the shell as its own unit. GNOME sets `Restart=no` on its shell, because
a crash loses every window. In Dwerg a shell crash does not, so the shell restarts and the compositor
does not. GNOME's shell unit also asks for
`OOMScoreAdjust=-1000`, so the compositor is the last thing the kernel kills. Keep that, and check the value
that is really applied, since lowering it takes privileges the user manager may not have.

Set the environment in the systemd user manager and on the bus before
`graphical-session.target`: `WAYLAND_DISPLAY`, `DISPLAY`, `XDG_CURRENT_DESKTOP`, `XDG_SESSION_TYPE`,
`XCURSOR_THEME`, `XCURSOR_SIZE`, and the input method variables if there is one.

**`XDG_CURRENT_DESKTOP` has side effects.** It selects:

* the portal configuration file (`gnome-portals.conf` today),
* the default-apps file (`gnome-mimeapps.list`, where Trove is the folder handler on this machine),
* `OnlyShowIn`/`NotShowIn` in desktop files: `OnlyShowIn=GNOME` covers GNOME Settings, and the autostart
  files of gnome-keyring, at-spi and localsearch,
* toolkit choices in Qt, Chromium (which password store to use) and Electron.

Proposal: `Dwerg`, with `dwerg-portals.conf` and `dwerg-mimeapps.list` shipped, and Chromium's password
store set to libsecret explicitly. `Dwerg:GNOME` gives more compatibility at the price of apps calling
GNOME-only names that are not there.

**The owner's own user services** hang on `graphical-session.target` and will also start under Dwerg.
Those that run `gnome-extensions enable …` or recolour the shell would fail. They need
`ConditionEnvironment=XDG_CURRENT_DESKTOP=GNOME` in his spec before the first Dwerg login.

## Settings daemons (`gsd-*`)

18 processes, 55 MiB together.

| Daemon | MiB | Does | If absent | Dwerg |
| --- | --- | --- | --- | --- |
| `gsd-datetime` | 13.0 | time zone from location | clock wrong after travel | own, small: GeoClue plus timedated |
| `gsd-power` | 4.6 | idle dim, blank, suspend, light sensor, keyboard light keys, low battery | no sleep on idle, no warnings | own, in the compositor and shell |
| `gsd-media-keys` | 4.1 | volume, play, screenshots, custom shortcuts | those keys do nothing | own, in the compositor |
| `gsd-xsettings` | 3.2 | theme, font, cursor and scale for X11 apps, and `org.gtk.Settings` | X11 apps look wrong | own, started with Xwayland |
| `gsd-housekeeping` | 3.1 | disk-full warning, cleaning old temp files and thumbnails | thumbnails grow | own, one timer; warning only |
| `gsd-sharing` | 2.8 | starts file and screen sharing per network | nothing, he shares nothing this way | drop |
| `gsd-print-notifications`, `gsd-printer` | 5.0 | printer job messages | no message when a job fails | drop at first |
| `gsd-color` | 2.5 | night light, colour profiles, ambient white point | no night light | own, in the compositor |
| `gsd-wwan` | 2.4 | mobile broadband PIN | nothing, no modem | drop |
| `gsd-a11y-settings` | 2.4 | links two accessibility switches | nothing | drop |
| `gsd-disk-utility-notify` | 2.2 | disk failure warning (SMART) | no warning | drop at first; internal storage only |
| `gsd-usb-protection` | 2.1 | blocks USB while locked, needs USBGuard | nothing | drop |
| `gsd-smartcard` | 2.0 | lock on card removal | nothing | drop |
| `gsd-sound` | 1.9 | sound theme cache | nothing | drop |
| `gsd-keyboard` | 1.5 | keyboard layout, repeat, Num Lock | no layout | own, in the compositor |
| `gsd-rfkill` | 1.5 | aeroplane mode | no toggle | own, `/dev/rfkill` |
| `gsd-screensaver-proxy` | 1.2 | `org.freedesktop.ScreenSaver` | videos get interrupted by the lock | own, same state as idle inhibit |

These daemons own `org.gnome.SettingsDaemon.<Name>`. Those names are for GNOME's own parts; the owner's
extensions that call them (caffeine for night light) go away with GNOME.

## Portals

`xdg-desktop-portal` (7.2 MiB) is the frontend and picks a backend per interface from
`<desktop>-portals.conf`. Today, for GNOME, that is `gnome;gtk` by default, `Secret` from
`oo7-portal;gnome-keyring`, and the owner's override giving `FileChooser` to Trove.

| Interface | Answered today by | Dwerg |
| --- | --- | --- |
| ScreenCast, RemoteDesktop, Screenshot, InputCapture, Clipboard | gnome (needs Mutter) | own |
| GlobalShortcuts | gnome (1Password uses it) | own |
| Settings (dark mode, accent, contrast) | gnome | own |
| Notification | gnome | own |
| Access, Account, AppChooser, DynamicLauncher | gnome | own, simple dialogs |
| Background | gnome (needs the shell's window list) | own |
| Inhibit | gtk (calls the session manager) | own |
| Usb, Wallpaper, Lockdown | gnome | own later, or drop |
| FileChooser | Trove | keep |
| Print, Email | gnome and gtk | keep `xdg-desktop-portal-gtk` for these two |
| Secret | gnome-keyring | keep |

`xdg-desktop-portal-gnome` (13.8 MiB) cannot run outside GNOME, since it depends on names only mutter and
GNOME Shell own. `xdg-desktop-portal-gtk` (10.9 MiB) can; with only Print and Email routed to it, it starts
on demand and is normally not there. A missing Settings portal is the quickest way to a bad first
impression: Flatpaks, Chromium and libadwaita apps all come up in light mode.

`xdg-document-portal` (1.7) and `xdg-permission-store` (0.9): keep, Flatpak needs them.
`flatpak-session-helper` (1.2): keep, starts on demand.

## polkit agent

The shell itself is the agent today, no separate process. Without one, installs, disk mounts and
network changes that need a password fail at once with "not authorized". **Own.** FormalShell's
`fs-auth` has it, using polkit's helper socket (`/run/polkit/agent-helper.socket`). Touch ID comes from the
PAM file and needs no code (`owner-setup.md`).

## Keyring and SSH

| Item | MiB | If absent | Dwerg |
| --- | --- | --- | --- |
| `gnome-keyring-daemon` (`org.freedesktop.secrets`) | 1.8 | browser logins, chat apps and tokens are lost or stored in plain text | keep |
| `gcr-ssh-agent` | 2.6 | `SSH_AUTH_SOCK` is empty, unless he points at 1Password | keep |

* gnome-keyring starts from PAM and has a systemd user socket, so its `OnlyShowIn=GNOME` autostart file does
  not matter.
* It asks for passwords through `org.gnome.keyring.SystemPrompter`. If nobody owns that name, D-Bus starts
  `gcr-prompter`, a GTK dialog. That is a working fallback for the first versions.
* After a fingerprint login the keyring is locked, so this prompt is common for the owner.

## Input method (ibus)

| Process | MiB |
| --- | --- |
| `ibus-extension-gtk3` | 17.5 |
| `ibus-portal` | 8.5 |
| `ibus-x11` | 6.3 |
| `ibus-daemon` | 5.3 |
| `ibus-engine-simple`, `ibus-dconf` | 2.7 |

40 MiB for a user with one Spanish layout. Compose and dead keys (á, ñ, ü) come from xkbcommon in the
toolkits, so nothing is lost without ibus. The 17.5 MiB process is a leftover of the emoji and panel UI, which
GNOME replaces anyway.

**Drop** by default. **Own** the protocol side (`text-input-v3` to `input-method-v2`), so that ibus or fcitx5
can be started by someone who types Chinese or Japanese, and so the emoji picker can commit text.
`QT_IM_MODULE=ibus` must not be set when ibus is not running.

**What ibus needs outside GNOME,** read in 1.5.35 (2026-12-25). It speaks `input-method-v2` and `virtual-keyboard-v1`, so nothing of our own
has to be built for it. `ibus start` looks for `zwp_input_method_manager_v2` itself, and then runs `/usr/lib/ibus/ibus-ui-gtk3 --enable-wayland-im`,
which holds the protocol and starts the daemon. Both programs have to see the global, so `privacy.allowed-programs` needs `/usr/bin/ibus` and
`/usr/lib/ibus/ibus-ui-gtk3`; without the first it says that there is no Wayland protocol. fcitx5 is one program, `/usr/bin/fcitx5`. Only fcitx5 is
tested with real apps (`just apps compose`): ibus would bring another 150 MB into the image.

## Calendar, contacts, accounts

| Process | MiB |
| --- | --- |
| `evolution-source-registry` | 15.0 |
| `evolution-calendar-factory` | 8.6 |
| `evolution-addressbook-factory` | 7.4 |
| `goa-daemon`, `goa-identity-service` | 9.7 |

With the calendar server, 50 MiB. The machine has no online accounts and only the three sources
that Evolution creates by itself, so all of this shows an empty calendar. **Drop** from the session. They are
D-Bus activated and still start if GNOME Calendar is opened. The calendar popup reads ICS and CalDAV
through a plugin (FormalShell's `fs-info` has an ICS parser).

## Files and search

| Process | MiB | If absent | Dwerg |
| --- | --- | --- | --- |
| `localsearch-3` | 43.0 | Nautilus search by content, GNOME overview file results | drop; Trove does not use it |
| `gvfsd`, `-fuse`, `-trash`, `-metadata` | 9.1 | trash and network shares in GTK apps and file dialogs | keep, on demand |
| `gvfs-udisks2-volume-monitor` | 4.1 | removable drives in GTK apps | keep, on demand |

The dock's drive list and automount should use UDisks2 directly. Nothing in Dwerg should call GVfs, then
these processes run only while a GTK app needs them. `org.freedesktop.FileManager1` ("show in folder") goes to
Trove.

## Accessibility

`at-spi-bus-launcher`, its own bus, and `at-spi2-registryd`: 3.6 MiB together. **Keep.** The owner's
`toolkit-accessibility` is on, and without the bus GTK apps have no accessibility tree and warn at start.
The shell should publish its own tree (AccessKit through GPUI).

## The rest

| Process | MiB | Dwerg |
| --- | --- | --- |
| `dconf-service` | 2.4 | keep: GTK apps store settings in it. Dwerg writes `org.gnome.desktop.interface` there for apps that read it directly |
| Smile, emoji picker | 52.9 | goes away with Dwerg's own picker |
| `aurora-focus`, efficiency cores | 20 | goes away, see `owner-setup.md` |

**System services Dwerg talks to, all kept:** logind, UPower, power-profiles, NetworkManager, BlueZ,
polkit, AccountsService, GeoClue, UDisks2, fprintd, iio-sensor-proxy, bolt. `colord` is only needed for ICC
profiles from calibration; Dwerg can read the profile file itself.

## What is saved

Of the 388 MiB of helpers, by verdict:

| | MiB |
| --- | --- |
| Dropped with nothing in return | 221 |
| Replaced by code inside Dwerg | 66 |
| Kept | 75, of which Xwayland is 50 and only runs with X11 apps |
| Kept, but no longer running all the time | 25 |

These are sums of the tables, not a measurement of Dwerg.

## GDM: starting Dwerg next to GNOME

**Listing it.** GDM's session menu reads `*.desktop` from `wayland-sessions/` in each system data
directory (`/usr/local/share` and `/usr/share` when `XDG_DATA_DIRS` is unset, as in its unit), then
`/usr/share/gdm/greeter/wayland-sessions` and `/usr/share/wayland-sessions` (`gdm-session.c`, lines 379 to
411). The spec's package links go to `/usr/local/share`, which works.

```ini
[Desktop Entry]
Name=Dwerg
Exec=/usr/local/bin/dwerg-session
TryExec=/usr/local/bin/dwerg-session
Type=Application
DesktopNames=Dwerg
```

`DesktopNames` becomes `XDG_CURRENT_DESKTOP`. `TryExec` hides the entry when the binary is missing.

**Registering.** Without the key `X-GDM-SessionRegisters=true`, GDM's `gdm-wayland-session` registers the
session itself after a fixed delay (`gdm-wayland-session.c`, line 576). That is enough to start. With the key,
the session calls `RegisterDisplay` and `RegisterSession` on `org.gnome.DisplayManager`, and the greeter
stays on screen until then. Dwerg should do that at its first frame, for a switch without a black gap.

**The environment.** `gdm-wayland-session` uses the user's systemd bus and runs `Exec` directly.
`dwerg-session` then imports its variables into the user manager and starts `dwerg-session.target`.

**Not at the same time for one user.** If the user already has a session on the seat, GDM unlocks and shows
that one and drops the new login (`gdm-manager.c`, `switch_to_compatible_user_session`, and line 1787). The
two would also share one user manager, one session bus and one `graphical-session.target`, so names such as
`org.freedesktop.Notifications` can have one owner. So:

* Daily use: log out of GNOME, choose Dwerg in the gear menu. GDM remembers the choice per user.
* Side by side: a second test user on another virtual terminal.
* Development: nested or headless, never on his session.

**Way back.** GNOME stays installed and stays in the menu. If Dwerg's compositor exits before its first
frame, `dwerg-session` ends with an error and GDM returns to the greeter.

**GDM needs GNOME Shell.** Its greeter is `gnome-shell --mode=gdm`, and the package depends on it. As long
as GDM is the login screen, GNOME cannot be removed. The greeter's memory does not count against the session:
it exits after login. A Dwerg greeter on greetd removes that dependency later. Touch ID at login then
needs its own PAM service.

## Order of work

1. Needed for a session that apps work in: systemd units and environment, Notifications, Settings portal,
   polkit agent, idle inhibit names, XSETTINGS, keyboard layout, keyring kept.
2. Needed to work a day in it: ScreenCast, Screenshot and GlobalShortcuts portals, tray, media keys, idle and
   suspend, night light, lock screen.
3. After that: RemoteDesktop, InputCapture, Background, automatic time zone, accessibility manager, own
   greeter.

## Proposed decisions

1. `XDG_CURRENT_DESKTOP=Dwerg`, with its own portal and default-apps files.
2. One portal backend process, `xdg-desktop-portal-dwerg`, started on demand, talking to the compositor.
3. No ibus, Evolution Data Server, Online Accounts or localsearch in the session.
4. Keep gnome-keyring and gcr's SSH agent.
5. Keep GDM until Dwerg has a lock screen, then build the greeter on greetd from the same code.
