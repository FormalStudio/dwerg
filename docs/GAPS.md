# Gaps

What Dwerg lacked on 2026-12-29, and the mission that closes it. This file is the record of that mission: what was
found, who builds what, in which order, under which rules. Its last task moves every row into
[`ROADMAP.md`](ROADMAP.md) and [`COVERAGE.md`](COVERAGE.md). What comes after it is in [`DISTRO.md`](DISTRO.md).

## How it was found

The records of `crates/dwerg-settings` and the pages of `apps/dwerg-settings` were compared with GNOME's Settings and
with `docs/design/settings.md`, and each package of `ROADMAP.md` was looked up in the source by its service names and
its owned paths. Nothing was run for the survey. Only five packages said **done** then (2A, 2B, 2G, 2I, 2K), though
most others had code.

## A. Settings and services with no roadmap row

| Area | What is built | Talks to | Tasks |
| --- | --- | --- | --- |
| Time zone, date and time | A time zone picker with a world map and city search, automatic time zone, date and time by hand | `org.freedesktop.timedate1` | `kit-time`, `ui-region` |
| Language and formats | Language, formats with a live example, first day of the week, world clocks in the calendar menu | `org.freedesktop.locale1` | `kit-time`, `ui-region` |
| Users | Name, avatar, password, add and remove, administrator, switching to another user without logging out | AccountsService, logind | `kit-users`, `ui-users` |
| Network | Captive portal sign-in, hotspot, 802.1X, proxy, the Wi-Fi join view | NetworkManager | `connect`, `ui-network` |
| Bluetooth | The pairing agent for PIN and passkey, sending and receiving a file | BlueZ, obexd | `connect`, `dialogs` |
| Updates and device name | Firmware and system packages on About, the device name | fwupd, pacman through a polkit helper, `org.freedesktop.hostname1` | `system`, `ui-power` |
| Battery care | Charge limit, hibernate, the power mode row on the Power page | UPower, logind, power-profiles-daemon | `system`, `ui-power` |
| Printers | A Printers page, and the print notifications `COVERAGE.md` said "no at first" to | CUPS | `system`, `ui-printers` |
| Apps | Default apps for file types and links, start at login, the Plugins page in the sidebar | `mimeapps.list`, `session.autostart` | `system`, `ui-printers` |

Planned for Network: two networks of one name with different security get a row each. `fs-network` (FormalShell,
`crates/fs-network/src/manager.rs`, `wifi_networks`) makes one row for each name and device now, with the security of
the access point in use or else of the strongest one. A stronger open access point that takes the name of a secured
network hides that one, and the row says "Not Secure". Nobody is joined to it for the other: `dwerg-setup` compares the
security with what the user has chosen, and a press on the row of a secured network does nothing once that row is an
open one. The change is to group by name and security there and to mark as known only the row that a saved profile is
for, then to move the pin in `Cargo.toml` and to let the Settings page and the quick settings tell the two rows apart,
which both find by the name.

## B. Roadmap packages that had no code

| Package | What was missing | Task |
| --- | --- | --- |
| 3K live activities | All of it | `live` |
| 3L quick preview | The session side. NativeDesktop has a preview and Trove is the viewer | `preview` |
| 3M game panel | All of it, the frame limit spike included | `game` |
| 3I old tray icons | The XEmbed bridge | `tray` |
| 3D agents and dialogs | Keyring prompt, Wi-Fi secret agent, mount password, drive notices, run dialog. Only polkit and the end dialog existed | `agents`, `dialogs` |
| 3E power and colour | Night light, ICC, light sensor, location, time zone by location. DDC brightness existed. Three settings waited for it | `p3e` |
| 3B portal | Remote desktop, global shortcuts, inhibit, input capture, app chooser, access, account, dynamic launcher, notification | `portal` |
| 3C search | Search providers over D-Bus | `search` |
| 4D accessibility and input methods | All of it. The Accessibility page had one row | `a11y-comp`, `a11y-shell` |
| 4B first plugins | Weather, and calendar reminders with ICS and CalDAV. `plugins/` had `balanced` and `greeting` | `plugins` |
| 4F housekeeping | All of it | `house` |
| 4E session restore | `xdg-session-management-v1`. The path by app id existed | `restore` |
| 2P colours | The files for Qt and KDE apps | `qt` |

## C. Asked for while it ran

| What | Where it belongs | Task |
| --- | --- | --- |
| The moment when a headset connects, as FormalShell shows one | 2J, `docs/design/earbuds/spec.md`, "Moment" | `earbuds`, started beside the mission |
| Earbuds connect to this machine by themselves when their case opens nearby | 2J. The design had a "Connect" button there: the button stays for a headset that plays elsewhere | `earbuds` |
| An app store over the sources a machine already has, with FormalSpec and without it | New: `crates/dwerg-store`, `apps/dwerg-store`. Decisions in `DISTRO.md`, "The app store" | `store`, started beside the mission |

State of `earbuds` on 2026-12-29: built, reviewed twice by the other model family and approved after its fixes (80 tests,
16 golden pictures, clean lints on g815). It is not committed yet: fifteen of its files also hold changes of mission
tasks that are still running (`keyring.rs`, `sections.rs`, `shell.rs`, `stage.rs` and others), so it lands in the commit
of the group those files belong to. No real headset was used. Left for the owner's MacBook, after the package is updated
and Bluetooth restarted:

1. Connect the AirPods once with the keyring unlocked, sign in again, open the case with both buds charging: one
   automatic connection.
2. Disconnect in Dwerg, close the case out of range, wait eight seconds, open it nearby: it connects again.
3. Pause the phone with a bud in the ear: Dwerg offers Connect and leaves the phone its headset.
4. Connect a Nothing or CMF headset once: its picture shows, earbuds connect by themselves, a charging headband only
   gets the offer, and the microphone still works through PipeWire.
5. Both buds crossing 20 % together: one moment and one announcement naming both.

## The mission

It runs in CanaryCode from the chat "Map-based time zone setting", on branch `desktop-controls`, in one working tree.
31 tasks: 24 build, 6 review, 1 tests the whole on hardware. A task starts when the ones it depends on are finished,
which also keeps two agents out of one crate.

| Task | Builds | After | By |
| --- | --- | --- | --- |
| `kit-time` | `crates/dwerg-setup`: time, zones, map data, locale, host, keyboard | | Opus |
| `kit-users` | users in `dwerg-setup`, Switch User | `kit-time` | Opus |
| `connect` | network and Bluetooth services | `kit-time` | Opus |
| `system` | updates, battery care, printers, default apps | `connect` | Opus |
| `ui-region` | `crates/dwerg-setup-ui`, the Time & Region page, world clocks | `kit-time` | Codex |
| `ui-users` | the Users page, the user form | `kit-users`, `ui-region` | Codex |
| `ui-network` | hotspot, proxy, enterprise Wi-Fi, the join view | `connect`, `ui-users` | Codex |
| `ui-power` | Power and About | `system`, `ui-network` | Codex |
| `ui-printers` | Printers, default apps, start at login, Plugins | `system`, `ui-power` | Codex |
| `p3e` | package 3E | | Opus |
| `a11y-comp` | the compositor half of 4D | `p3e` | Opus |
| `restore` | package 4E | `a11y-comp` | Opus |
| `agents` | the services of 3D | | Opus |
| `portal` | the rest of 3B | `agents` | Opus |
| `search` | the rest of 3C | `portal` | Opus |
| `qt` | the Qt part of 2P | | Opus |
| `tray` | package 3I | `qt` | Opus |
| `house` | package 4F | `tray` | Opus |
| `plugins` | package 4B | `house`, `ui-region` | Opus |
| `live` | package 3K | | Codex |
| `preview` | package 3L | `live` | Codex |
| `game` | package 3M | `preview` | Codex |
| `dialogs` | the designed dialogs of 3D and of Bluetooth | `agents`, `connect` | Codex |
| `a11y-shell` | the shell half of 4D, the Accessibility page | `a11y-comp`, `dialogs` | Codex |
| `rev-kit` | review of `kit-time`, `kit-users`, `connect`, `system` | those | Codex |
| `rev-pages` | review of the five `ui-` tasks | those | Claude Pulse |
| `rev-core` | review of `p3e`, `a11y-comp`, `restore`, `agents`, `portal`, `search` | those | Codex |
| `rev-misc` | review of `qt`, `tray`, `house`, `plugins` | those | Codex |
| `rev-live` | review of `live`, `preview`, `game` | those | Claude Pulse |
| `rev-dialogs` | review of `dialogs`, `a11y-shell` | those | Claude Pulse |
| `final` | `just ci`, the pass on g815, `ROADMAP.md`, `COVERAGE.md`, the README's films | all six reviews | Opus |

Opus is Claude Opus 5.6, Codex is GPT-6.3 Astra, Claude Pulse is Opus 5.6 on the second account. Screens, motion and
pictures are Codex's, services and the compositor are Opus's, and each family reviews the other's work.

Since 2026-12-29 the lead runs the tasks itself. The mission run finished `kit-time`, `p3e`, `agents` and `qt` and then
stood still: CanaryCode never took the four results in, so nothing that waited on them started (the fault is being
fixed in CanaryCode). The run was stopped. The plan with every brief is kept in `artifacts/mission/plan.json`, and
`artifacts/mission/brief <task>` prints one. The lead starts each task as a delegated child when the tasks it depends on
have reported, up to four of Opus and two of Codex at once, and until Claude Pulse has usage again on 2027-01-01 its
three reviews go to Opus on the main account. `artifacts/` is not committed: if it is lost, the table above and
sections A to C say what each task builds, and the briefs are rewritten from them.

## Its rules

* Workers leave their edits uncommitted. The lead commits and pushes a group when its review approves.
* Nobody discards anything in the tree: no reset, restore, clean or stash, and no formatter over files that are not
  one's own. A dirty file someone else wrote is theirs.
* A task's file list says where its work lives. Wiring it in elsewhere is allowed: one's own lines only, read again
  before each edit, named in the report.
* Builds and suites go through `meshtop build --target linux`, which sends the tree as it is.
* g815 is the testbed, handed over by the owner for this mission: a real Dwerg session on its screens is allowed
  there, and nowhere else. It is not reinstalled or wiped, and its Windows side and `~/Developer/no-claims` are left
  alone.
* g815 builds around the clock for the owner's account since 2026-12-29 (`ANYTIME` in the dotfiles'
  `modules/meshtop/build.py`), and a build takes a free builder instead of one queue for the account. When the owner
  says so, building and testing move to the MacBook: `ANYTIME` names `mbp14` then, and the hardware pass runs there.
* While it is lent out g815 runs four builds at once with six jobs each (the number beside its name in `ANYTIME`),
  since thirteen builds stood in line behind one. Builds that wait get a slot in order of
  arrival (twelve waited for three slots, and whoever polled first took one). A latency budget that fails with other
  builds running is run
  again alone before anything is changed for it.
* On 2026-12-30 the owner said so: g815 is turned off when the builds running on it have ended, and the MacBook
  (`mbp14-linux`, aarch64, 15 GB) builds instead, two builds at once with four jobs each. The owner's session there
  was closed for the memory, and the unit `lent-awake` keeps it from sleeping (`sudo systemctl stop lent-awake` ends
  that). A real Dwerg session is allowed on its screen from then on. Pictures are per architecture: a task blesses
  the ones of the builder it ran on and names the other set in its report, and the lead collects the aarch64 set in
  one pass. The x86_64 pictures changed after g815 went off are run again when it is back.
* NativeDesktop may change. Its pin in `Cargo.toml` moves only when the lead has published the change: workers write
  it in the worktree `nativedesktop-wt/dwerg-mission` and name it in their report.

## Decisions made on the way

| Decision | Why |
| --- | --- |
| Two crates, `dwerg-setup` and `dwerg-setup-ui`, hold what an installer also needs | The distribution's installer asks for the same language, keyboard, time zone, network and account |
| A point becomes a time zone by its country first (Natural Earth outlines), then by the nearest zone in it | Nearest city alone gives Vigo Lisbon's time. The time zone boundary data that would be exact is under ODbL |
| A captive portal opens in the default browser from a notification | No web view of our own to keep safe |
| Packages update through a polkit helper that runs a whole `pacman -Syu` | Arch has no PackageKit by default, and a partial upgrade breaks a system |
| The compositor has no D-Bus: the shell tells it the location and "night light off until tomorrow" over `dwerg-shell-v1` | As the rest of the session works |
| The distribution, its installer and its site are the next mission | A mission holds 32 tasks in one repository, and the installer builds on the two crates above |

## State of other checkouts

NativeDesktop's main checkout stood on branch `stack2b` with uncommitted mobile work from 2026-12-07. It was committed
there as `e9c988ea` and pushed on 2026-12-29. Left untracked in it: 34 `*.actual.png` test outputs and `hd2.png`. 22
pictures under `docs/parity/windows-shots` are missing on disk and still in the branch and on `main`.
