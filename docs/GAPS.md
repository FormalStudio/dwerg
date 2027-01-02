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

Left in Smithay: its X11 window manager waits for Xwayland's answers on the main thread while it starts and while it handles an event such as a new window, and the longest a frame was held in the measurement of 2026-12-30 was 253 ms for an Xwayland that is stopped, which is then ended with all X11 apps, and 6.2 s for one that sixteen clients kept busy with copies of 4000 by 4000 pixels while another opened five windows.

## C. Asked for while it ran

| What | Where it belongs | Task |
| --- | --- | --- |
| The moment when a headset connects, as FormalShell shows one | 2J, `docs/design/earbuds/spec.md`, "Moment" | `earbuds`, started beside the mission |
| Earbuds connect to this machine by themselves when their case opens nearby | 2J. The design had a "Connect" button there: the button stays for a headset that plays elsewhere | `earbuds` |
| An app store over the sources a machine already has, with FormalSpec and without it | New: `crates/dwerg-store`, `apps/dwerg-store`. Decisions in `DISTRO.md`, "The app store" | `store`, started beside the mission |
| The Store in a repository of its own, as other desktops keep theirs (2026-12-30) | `FormalStudio/store`: the app, the backend, the root helper and an Arch package `dwerg-store`. It depends on nothing in Dwerg, and Dwerg pins its backend by rev for the Updates page | `store-split`: phase 1 done (branch `scaffold` `c53807d`, 224 of 224 tests, both packages). The app (`03b2eec3b`) and the backend (`6b3ff03bc`) are committed in Dwerg since 2026-12-30 11:47 UTC and the split agent has its go for phase 2 (history import, main, first prerelease). Not done: the cut in Dwerg (held by the lead until the app agent's fix runs are in), the spec's second package, the merge of `arch-support`, `explore-picks` and `app-page` |
| The work so far installed on the owner's MacBook (2026-12-30) | A prerelease built from the whole tree, pinned in the spec's `fspec.lock` | Shipped: `0.1.0.r2110.g92278624` is installed there. The session that was running keeps the older compositor until its next login |
| g815 used fully as the testbed again, and neither it nor the MacBook asleep while lent (2026-12-30) | `g815-test begin dwerg-mission` on g815, the units `lent-awake` and `lent-wifi` on the MacBook, four build slots for g815 in the spec's `modules/meshtop/build.py` | Holds. No suspend on either since the blocks were set |
| A hardware pass of everything in a real session on g815 (2026-12-30) | `artifacts/g815-pass/report.md` | Running. Its first two faults (a window drawn on one card and shown on the other ends the session, HDMI dark at the login screen after a cold boot) have an agent of their own |
| Switch User on the lock screen, where a second person at a locked machine looks for it (the lead's call after the lab runs, 2026-12-30) | `crates/dwerg-shell`, the lock | Committed as `9456212e6` after the second re-check approved it (2026-12-30, 146 lock and 43 setup tests on both architectures). Not tried on real hardware with greetd and a second real session. Four remarks of the re-check go into the next fix round: a held key can ask twice, `async-lock` is unused in `dwerg-setup`, a waiter can outlast the 25 s a bus caller waits, and all notes together overflow at 640x420 with the screen keyboard |
| A proper README with real screenshots for the Store, written by an agent with the README skill (2026-12-30) | `FormalStudio/store`: `README.md`, `docs/readme/` | In the mission run of 2026-12-30 10:33 UTC: tasks `readme-store` and `readme-review` |
| Follow-up work goes through the missions system, not loose delegates (2026-12-30) | `artifacts/mission/threads.md` | The open reviews, the README and the lock control are one mission run since 10:33 UTC; the fix rounds that were already running finish as they are |
| No test cuts a machine's own network: an agent switched g815's Wi-Fi off through Airplane Mode and the owner had to switch it on by hand (2026-12-30) | `artifacts/mission/builds.md` (the rule), the pass's guard on g815, the spec's `wifi-reconnect` for g815 | Shipped: rule and guard since 10:44 UTC; the spec fix (`e75f693f`) reaches g815 with the first apply after the hardware pass |
| The dock is on every display: the second monitor had none (2026-12-30, on the MacBook's session from before r2110) | `crates/dwerg-shell`, the dock and the per-display surfaces | Started 10:50 UTC: delegate `dwerg-dock-second-display-1`, report `artifacts/mission/dock-displays-report.md` |
| The screenshot tool works from the overview on the first try and its copy always reaches the clipboard (2026-12-30) | `crates/dwerg-shell/src/capture`, the overview, the clipboard | Started 10:50 UTC: delegate `dwerg-capture-overview-clipboard-1`, report `artifacts/mission/capture-overview-report.md` |
| The Store's README shows real apps with their real icons, not test fixtures (2026-12-30) | `FormalStudio/store`: `README.md`, `docs/readme/` | Round 2 of mission task `readme-store` since 10:52 UTC: captures of the real Store on g815 against Flathub, the Arch repositories and the AUR |
| The Store says whether an app runs natively on ARM (Apple silicon when that is the machine) or is x86 only and goes through FEX (2026-12-30) | `FormalStudio/store`, worktree `../store-wt/arch`, branch `arch-support` | Started 10:55 UTC: delegate `store-arch-support-1` (Codex). Aurora Silicon's own FEX port is the first-class case (the owner, 11:10 UTC): detection and the install plan follow its packages |
| The Store's front page shows apps people recognise, from real signals of the sources, not the start of the alphabet, and the package brings the repositories' AppStream data (the lead's call after the README captures with real data, 2026-12-30) | `FormalStudio/store`, worktree `../store-wt/explore`, branch `explore-picks` | Started 11:05 UTC: delegate `store-explore-picks-1` (Codex) |
| The Store on a machine whose lists were never fetched shows three installed apps with placeholder icons in an empty window (the owner's MacBook, 2026-12-30 11:11 UTC, "this is not good"): it fetches its lists by itself at the first start and when they are stale, has a designed state while it does and when it cannot, and an installed app always has its own icon | `FormalStudio/store`, branch `explore-picks`; cause: `apps/dwerg-store/src/lib.rs:223` loads without a refresh, `sources/flatpak.rs:137` takes icons only from the remote's catalogue | Sent 11:12 UTC to `store-explore-picks-1`; Flathub's catalogue fetched by hand on the MacBook at about 11:12 (3016 apps); ships when the Store package with it is installed on the MacBook |
| About opens with what it is about, not with a block of update rows: the mark and version first, updates in one calm place, no raw program output, no arrow between two equal versions (the owner, 2026-12-30, "why is there a bunch of stuff here at the top? it must look way cleaner") | `apps/dwerg-settings/src/{about,updates}.rs` | Sent 11:14 UTC to the pages polish agent (Codex) as its next round; the error text came from the MacBook's fspec `b6a009b`, which has no `managed`: spec pin bumped to `75429a1` (`70cae01d`) and applied on the MacBook at 11:38 UTC (`fspec app managed` and `fspec app where` answer there now) |
| The picture chooser on Users draws no file name over a face and has a designed grid, with a test that opens it with real faces (the owner, 2026-12-30, "this clearly wasnt tested properly") | `crates/dwerg-setup-ui/src/user_form.rs:310` | Sent 11:14 UTC to the pages polish agent |
| Battery shows the charge card first and the graph card second, then the settings; everything added to Settings since the evening of 2026-12-29 is checked for a logical place instead of the top of its page (the owner, 2026-12-30) | `apps/dwerg-settings`, table in `artifacts/mission/placement.md` | Sent 11:14 UTC to the pages polish agent |
| A paired Bluetooth device and a Wi-Fi network have details that can be opened and edited: trust, connect automatically, addresses, forget (the owner, 2026-12-30, "i cant edit the bluetooth device to enable autoconnect, trust, or see any details about it. same goes for wifi") | `apps/dwerg-settings/src/{bluetooth,network}.rs`, `network/details.rs`, `crates/dwerg-services` | Started 11:18 UTC: delegate `settings-device-details-1` (Codex) |
| NativeDesktop has a carousel, and the Store's app page uses it and feels like a store page instead of bare text (the owner, 2026-12-30, "why is this not a proper carousel? i want that added to nativedesktop. it also just feels very empty and bare compared to the ubuntu app store, and bazaar") | `FormalStudio/NativeDesktop` branch `carousel` (worktree `../nativedesktop-wt/carousel`), `FormalStudio/store` branch `app-page` (worktree `../store-wt/app-page`) | Started 11:20 UTC: delegate `store-app-page-carousel-1` (Codex); the front page half sent to `store-explore-picks-1` |
| The Store's Install question cannot be answered by a click or key that was meant for something lying over it (look 3, 2026-12-30: a double click that dismisses a shell dialog, banner, overview or on-top window installs; a swallowed release lets a later drag install and loses a first Cancel; the unlocking Enter says yes) | `apps/dwerg-store/src/review_input.rs:40`, `:182`, `:139`; review `artifacts/store-runs/rev-built-dialog-3.md` | Open. Sent to the Store app agent as patch work (`artifacts/store-runs/look3-fix.patch`); the lead's call: the app is committed with these open so the move to `FormalStudio/store` can go on, and no package with the Store goes to a machine before they are closed and looked at again |
| A catalogue cannot make the Store open a local file as a picture (commit scan of `03b2eec3b`, confirmed in the code, 2026-12-30): a screenshot or remote icon is kept only with an http(s) address | `crates/dwerg-store/src/appstream.rs:253` and `:335`, `apps/dwerg-store/src/layout.rs:144`, the kit's `media/pipeline.rs:257` | Open. Sent to the Store backend agent with the test cases and the need for an explicit way to give tests their pictures |
| The Store shows no raw program output and says when the machine's FormalSpec is too old for it (seen on the MacBook: "unrecognized subcommand 'where'", fspec `b6a009b`) | Store branch `app-page`; spec pin `70cae01d` | In `store-app-page-carousel-1`; the MacBook has fspec `75429a1` since 11:38 UTC |
| The moment a headset connects is a small chip, not a card with three large pictures (the owner, 2026-12-30, "the airpods connected chip is massive, which makes it ugly") | `crates/dwerg-shell/src/headphones/draw.rs` (356 by 150 px today), `docs/design/earbuds/spec.md` | Delegate `dwerg-headphones-chip-1` (Codex) started 12:10 UTC |
| Builds never starve the MacBook while its owner works at it (the owner, 2026-12-30, "my helium keeps crashing on the macbook. when u decide to use the macbook for builds dont starve it please") | Cause: `modules/meshtop/build.py` in the spec still listed the MacBook as lent out, so other sessions' heavy builds ran there (8 to 9 GB plus 9 GB of swap each) and systemd-oomd ended Helium at 11:03 and 11:45 UTC | Shipped 12:09 UTC: spec `479bfc08`, applied on the skaibox. The MacBook takes `--light` builds only, inside a scope capped at a quarter of its memory with no swap; `dev/box` passes the cap to its container (uncommitted in Dwerg with the `CLAUDE.md` line) |
| Helium has square corners again on the MacBook (the owner, 2026-12-30, "btw helium once again became square on my macbook"; Dwerg `0.1.0.r2110.g92278624`, Helium with ANGLE on Vulkan) | `crates/dwerg-comp/src/frames/read.rs`: the corners are judged from pixels read back, and that judgement was patched three times on 2026-12-28 (`cbdd56e95`, `97d61e8ad`, `2adc6814b`). The fix belongs there for every app that draws its own frame, not as a rule for one browser | `helium-corners`, started 2026-12-30 13:20 UTC |
| The Store's carousels run to the window edge (the owner, 2026-12-30, "i dont like how these carousels dont go to the window edge"): the track is full bleed, slides leave at the window's edge, and at rest the first slide starts on the page's content margin | NativeDesktop's carousel gets a bleed option (branch `carousel`), used by every scrolling row of `FormalStudio/store` (branch `app-page`), with pictures at rest, mid scroll and at the end | With the app page's agent since 13:30 UTC, as commits on top of `21d329f` |
| A remote desktop viewer can see and unlock a locked machine, as an explicit grant (asked through the remote desktop work, 2026-12-30): a list of programs in the privacy settings, empty by default, that get the lock screen's picture and may send input to it while the session is locked. Nobody else gets a locked picture, no window under the lock is ever in a frame, and the lock screen shows the sharing indicator meanwhile | `crates/dwerg-comp/src/protocols/capture`, the lock, Privacy in Settings, `docs/ARCHITECTURE.md`; the spec adds meshtop's stream binary for both machines | Written by the remote desktop stream's agent on a branch of its own, landed by the lead after review, in the same package as the other compositor fixes |
| A program allowed to capture keeps its permission when an update replaces the file its link names (2026-12-30), only while the link and its folders are writable by root alone | The capture grants in `crates/dwerg-comp` | Same agent and same package |
| AirDrop between his iPhone and the MacBook as a part of Dwerg and Trove (the owner, 2026-12-31) | 3S, [`design/nearby-sharing.md`](design/nearby-sharing.md) | Both halves are built and tested against PolyDrop 0.1.0 without a radio. No file has come from a phone yet. PolyDrop and its Wi-Fi driver are installed on the MacBook by the spec |
| The whole desktop on a TV as easily as AirPlay does it on a Mac (the owner, 2026-12-31, "i want an easy airplay style way to stream to my tv. supporting airplay would be good and chromecast too. for the whole desktop"): pick a TV on the network and the desktop is on it, over AirPlay and Google Cast | No package yet. Next to it: the cast in 3B, the sharing indicator and private windows in 3N, mirroring in [`design/displays.md`](design/displays.md). His Sony BRAVIA XR-55A80L takes both protocols | Open, no design and no code |
| Now Playing in the bar is hidden in recordings, by default and with a switch (the owner, 2026-12-31) | `crates/dwerg-comp/src/protocols/capture`, `crates/dwerg-shell/src/now_playing`, Settings | In the source with tests, in package 3. The switch is in Settings, Privacy |
| Helium's corners are round and its own square shadow still shows behind them (the owner, 2026-12-31) | `crates/dwerg-comp/src/frames` | In package 3, seen on the MacBook at 100% and 125% |
| The Store's carousel feels buggy in use, and an install stands at 50% for long (the owner, 2026-12-31) | NativeDesktop `dwerg-kit`, `FormalStudio/store`, the progress of `fspec app` | The kit is at `d36bd09a`, FormalSpec is on main (`1637383`), the Store waits on branch `ui-r7` for its next release |
| NativeDesktop apps feel like web pages because everything can be selected and gets an outline (the owner, 2026-12-31) | NativeDesktop `dwerg-kit`: an outline only while moving by keyboard | In the kit (`d36bd09a`), which Settings and the Store use |
| A game on the workspace of a rule is heard and not seen (BeamNG on workspace 9, the owner, 2027-01-01) | `crates/dwerg-comp/src/wm` | In package 3, seen with the game on the MacBook |
| Variable refresh rate for BeamNG (the owner, 2027-01-01) | `crates/dwerg-tty/src/vrr.rs`, `screen.rs`, `repeat.rs` | It reaches the panel. At about 25 frames a second, below the panel's 48 Hz, frames came unevenly: they met refreshes that the display had begun itself. Dwerg now repeats the picture at even parts of the game's frame time. In the source with tests, to be measured on DP-2. That the game is slower with it is not certain (below) |
| What the virtual g815 found (`dev/vm/like-g815`, 2027-01-01): a selected search result was not spoken, Ctrl+Alt+Shift+R did nothing, the login screen's account had expired, and FormalBoot held the login screen for 30 s | `dwerg-shell/src/results`, `capture`, `packaging/system/sysusers.conf`, the spec's `boot.star` | In the source with tests, in package 3. The drop-in for FormalBoot is in the spec (`005a7e76`) |
| Under Wine, the keyboard does not reach the menu of a tray icon (a click does), and Wine's own tip stays 2 to 4 s after the pointer has left the icon (`dev/vm/like-g815`, 2027-01-01) | `crates/dwerg-comp/src/x11/tray.rs`, `crates/dwerg-services/src/xembed.rs` (`send_click` leaves X's pointer on the icon) | Open, for run 8 |

### What package 3 showed on the MacBook, 2027-01-01

`0.1.0.r2161.ge9a8f6dd` with the Store `0.1.0.r42`, on the real session with the PA278CGV at scale 1.

| Asked for | Seen | Left |
| --- | --- | --- |
| Now Playing stays out of recordings | The bar of a recording has no Now Playing, a screenshot of the same minute has it | Nothing |
| Helium without its own square shadow | An app window, and a window with Helium's own title bar at 100% and 125%, have round corners and only Dwerg's shadow | Nothing |
| The Store's carousel | A scroll of any length tried ended on a whole page | A touchpad swipe by hand |
| No outlines as in a web page | A click leaves none, Tab shows one | Nothing |
| A game on a rule's workspace is seen, and gets the variable rate by itself | BeamNG is seen on workspace 9. The switch was refused once, and package 3 then tried it no more until the next mode. In a traced run after that, 1770 of 1934 frames had it | Why it was refused, which nothing recorded. Since `b440e8133` a refused switch is tried again and the report says why |

A recording of the whole display costs more than it should: 2560 by 1440 came out at 20 frames a second, with about 66% of a
core for `ffmpeg` and 32% for the shell, which copies each frame through memory (`dwerg-shell/src/capture/record.rs`).
Turning the variable rate on or off takes 265 to 380 ms without a picture on Apple's controller, so a game that leaves for a
moment keeps it for 3 s. BeamNG at 25 frames a second ran 8 to 11% slower with it than without in two pairs on package 2. One
of them had the processor held back, and runs without it on package 3 were as slow as the slow one of the other (23.7 and 23.9
against 23.7), so a loss is not shown yet. No buffer, callback or feedback comes back to the game later with it. With package 3
under Proton it ran at 23 frames a second: 1,042 frames in 45 s, all scanned out, and each of the 208 intervals that were looked
at was above the 20.8 ms of 48 Hz.

`cast::asks::an_app_hears_what_is_done_with_its_notification` failed once on aarch64 and then passed 100 times. The cause is
not known, and the test now says which side lost the message.

### Where each request stood at the end of 2026-12-30

The run was stopped at 15:20 UTC on the owner's order, packaged as `7ce05e3ec`, and resumed the same hour on his
order to let the fix rounds finish. All of them did and are committed on `desktop-controls`. The package of
`e3e5a00a8` holds everything in this table. A row above that says "started", "sent" or "running" ended as this
table says. "Left" is what nobody did yet. No round of this day was reviewed by the other model family after its
last change, and nothing was tried on real screens.

| Request | Commit | Left |
| --- | --- | --- |
| Dock on every display | `2fc8b3bd0` (round 2) | In a vertical column a display that is not the primary one no longer shows the next workspace; the primary one's next card still shows behind the dock |
| Screenshot tool in the overview, copy to the clipboard | `7ce05e3ec`, `810487a98` | A try on real screens |
| About opens with the mark and version | `7ce05e3ec`, `5cf0ab8c0` | Nothing known |
| Picture chooser without names over faces | `7ce05e3ec`, `5cf0ab8c0`, `fe82f8d0a` | Nothing known |
| Battery: charge card and graph first, new things in logical places | `7ce05e3ec`, `5cf0ab8c0` | Nothing known |
| Details for a Bluetooth device and a Wi-Fi network | `7ce05e3ec` | A pairing removed and made again while Settings is closed; the pairing test failed in two runs for a reason not looked at |
| The headset chip is small | `28e21d234`, `fe82f8d0a` | Nothing known |
| Helium's corners | `7ce05e3ec` | A look at its upper corners on the external monitor at scale 1 |
| Switch User on the lock screen | `9456212e6` and after | A try with greetd and a second real session |
| A viewer may see and unlock a locked machine; grants follow links | `b45a4a566` | A real session on an installed package; a monitor going dark while a stream follows the lock |
| Old tray icons | `ec453e7d6` (round 3) | Xwayland lets other clients go on during a GrabServer, so one short moment stays in two findings |
| The Users page and its admin grant | `612d6f608` | A run against real polkit |
| The notification server under a burst | `a11a0ce13` (round 4) | Nothing known |
| Polkit agent missing after 2 of 10 logins on g815 | `b84ac4c91` (a time limit and a new start) | The cause is not proven. Ten real logins on g815 |
| The screen saver's text effect grows graphics memory | `a01872baf` | A real switch to another session; the same Mesa fault for clients that draw in ordinary memory, in the Smithay fork |
| A layout that is slow to compile can freeze the desktop | `6a12afea0` | Three remarks of the portal review, with reasons |
| The compositor's memory budget on aarch64 | `e3e5a00a8` | A measurement on a real GPU driver |
| Hardware pass on g815 | Stopped: 26 passed, 5 failed, 1 not tried, 20 open | The rest, on this package |
| GPU faults on g815 | `7ce05e3ec` | Three boots with the final code |
| Store: its own repository | `b1bec794c` here, `FormalStudio/store` there, a second package in the spec | Nothing |
| Store: ARM, Apple silicon, FEX | Store `v0.1.0.r35` | Nobody installed an app through FEX |
| Store: front page with apps people know, lists fetched by itself | Store `v0.1.0.r35` | A look on the MacBook and g815 |
| Store: app page with a carousel, carousels to the window edge | Store `v0.1.0.r35`, kit `f31aec6a` | The same |
| Store: the Install question and what lies over it | Store `v0.1.0.r35`, `ee8ea3bb5` here | On other desktops a cover that keeps visibility and focus is not seen |
| Store: README with real apps | On GitHub, Store `a5f6868` | Nothing |
| Builds never starve the MacBook | Spec `479bfc08` | Nothing |

Faults seen in test runs and given to nobody: `dwerg-layout::random nor_an_eighth` breaks its rule on seeds 7012,
20508 and 51082; `settings_app::maintenance::maintenance_pictures` failed once in three runs on aarch64.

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
