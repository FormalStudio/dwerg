# What Dwerg can reuse, and which apps are missing

Read on 2026-12-24. FormalShell at `59cbedb4` (MIT, public, workspace in `crates/`, edition 2024).
NativeDesktop at `b284f5c5`.

Lines are all Rust in `src` and `tests`, tests are counted by `#[test]`-style attributes.

## Result

Ten FormalShell crates can be used now, through a git dependency. A scratch crate that depends on all ten
by revision passed `cargo check` in an Arch container: 129 packages in the tree, one async stack (async-io,
zbus 5.19), no tokio. Test results are below the table; the command was
`dbus-run-session -- cargo test --locked -p <crate>`, with `--features pipewire` for `fs-audio`.

## FormalShell's service crates

| Crate | Lines | Tests | Main dependencies | State |
| --- | --- | --- | --- | --- |
| `fs-types` | 868 | 10 | serde | usable; contains a Hyprland-shaped window and workspace model (`compositor.rs`) Dwerg ignores |
| `fs-dbus` | 637 | 6 | zbus, async-io | usable as is |
| `fs-audio` | 2,465 | 28 | pipewire 0.10 (feature), async-channel | usable as is; own PipeWire thread |
| `fs-bluez` | 2,309 | 33 | zbus, async-channel | usable; fixed agent path `/org/formalshell/bluez/agent` |
| `fs-network` | 2,035 | 20 | zbus | usable as is; the caller owns the connection |
| `fs-upower` | 885 | 10 | zbus | usable as is; includes power profiles |
| `fs-notifd` | 987 | 12 | zbus | needs one change: the server's name and vendor are fixed (`lib.rs:57`) |
| `fs-tray` | 2,763 | 11 | zbus | usable as is; tray watcher, host and menus |
| `fs-mpris` | 1,110 | 9 | zbus | usable as is |
| `fs-auth` | 1,796 | 22 | pam-sys2, zeroize, zbus | needs one change: fixed PAM service name and polkit agent path |

**Test run:** 156 of the 161 tests passed, none failed. The other 5 were not run, because they need a real
`bluetoothd` (2), NetworkManager (1), `upowerd` (1) and `power-profiles-daemon` (1). FormalShell's
`dev/check.sh` runs those in a virtual machine. The tests marked `#[ignore]` that need only a message bus were
run with `--ignored`; the ones for BlueZ also need `FS_BLUEZ_DBUS_DAEMON=/usr/bin/dbus-daemon`.

**Runtime.** They use async-io and async-executor (the smol family), and most do not spawn anything: the
caller polls a future or reads a channel. That fits GPUI's executor, and a calloop executor in the
compositor. No second runtime is needed.

**One trap,** written down in `fs-dbus`: zbus stops reading the whole connection once a message stream holds
64 unread messages. Streams must be drained with `drain_while`.

### What they lack for Dwerg

* `fs-notifd` speaks only the freedesktop protocol. `org.gtk.Notifications` and the portal's notification
  interface are new work.
* `fs-auth`'s keyring prompter (`prompter.rs`) answers exactly one prompt at login with the password already
  typed. It is not a `SystemPrompter` for general use. The owner logs in by fingerprint, so he meets that
  prompt often. New work; `gcr-prompter` is the fallback until then.
* `fs-auth`'s PAM conversation takes any service name, so the lock screen can run password and fingerprint
  side by side with two of them.
* `fs-audio` covers devices, streams and volume. The spectrum is in `fs-media`.
* No crate covers GeoClue, `/dev/rfkill`, the light sensor, DDC/CI brightness or XSETTINGS.

## The larger crates

| Crate | Lines | Tests | Verdict |
| --- | --- | --- | --- |
| `fs-theme` | 7,163 | 186 | copy `flexoki.rs` and the role mapping; the rest is FormalShell's look |
| `fs-media` | 5,341 | 267 | usable for the now-playing plugin: artwork, lyrics, spectrum, picking a player. Brings `fs-js` |
| `fs-kopuz` | 1,573 | 20 | usable for the now-playing plugin |
| `fs-system` | about 9,770 | 427 | needs splitting: display and HDR logic, monitor layout, power, icon matching and screenshot editing are useful; key bindings and output code assume Hyprland |
| `fs-info` | 6,647 | 353 | needs splitting: take the notification model, ICS parsing and weather; leave the agent and usage parts |
| `fs-menu` | 11,239 | 334 | too tied (`fs-chrome`, `fs-devices`, `fs-theme`). Copy `search.rs`, `calc.rs`, `frecency.rs` (665 lines) and the emoji data |
| `fs-devices` | 6,584 | 204 | too tied; Wi-Fi QR codes are worth copying later |
| `fs-activity` | 1,297 | 27 | not needed at first |

`fs-system`'s count leaves out an untracked `src/capture.rs` in the working tree that collides with the tracked
`src/capture/mod.rs`. It is someone's work in progress and was not touched.

### Lock screen and greeter

They live inside the main binary, `formalshell-rs` (129,174 lines).

* **Lock** (`wayland/lock.rs`, 1,910 lines, and `surfaces/lock.rs`, 609): too tied. It is an
  `ext-session-lock-v1` client drawn with FormalShell's renderer. Dwerg's compositor locks by itself. Use
  it as a reference for behaviour.
* **Greeter** (`greeter/mod.rs`, 925): too tied, same renderer.
* **`greeter/greetd.rs`** (310) **and `greeter/sessions.rs`** (229): copy. The first is the greetd protocol with
  only serde and zeroize, the second reads the session list with only the standard library.

## Git dependency or copy

**Git dependency, pinned to a revision,** for the ten service crates. Reasons:

* FormalShell still runs on another machine and gets fixes. A copy would have to be fixed twice.
* They have no user interface, so the two desktops have no reason to pull them apart.
* The repository is public, so CI and other machines need no credentials.
* The last tag, v0.2.0, is from October, so pin a revision, not a tag.

The cost is that Cargo clones the whole FormalShell repository. If that starts to hurt, move the ten crates to
a repository of their own; the crate names do not have to change.

**Change upstream first,** in FormalShell, with its current values as the defaults it passes in: notification
server identity, PAM service, polkit agent path, BlueZ agent path.

**Copy, with the MIT notice,** for the pieces from `fs-menu`, `fs-system`, `fs-info`, `fs-theme` and the greeter.
They are small, and Dwerg will change them to fit its own window model.

**Do not start from** now-playing's JavaScript or any extension. now-playing is the owner's own, but it is
GPL, and `fs-media` has the same function in Rust under MIT.

## NativeDesktop

No overlap with the crates above: NativeDesktop is the client side. `nd-system` shows a tray icon, sends
notifications, publishes MPRIS and stores secrets; Dwerg is what answers. `nd-os-linux` draws window
controls. `nd-settings` is a base for the Settings app, and `nd-plugin` is a plugin host to compare with Dwerg's.

NativeDesktop apps are therefore also the first compatibility test for Dwerg's bus names.

## Apps

### Have a replacement

| Today | NativeDesktop app |
| --- | --- |
| Nautilus | Trove, already the folder and file dialog handler |
| File Roller | Trove packs zip, and unpacks zip, tar and more (`trove-ops/src/archive.rs`). Missing: looking inside and taking out one file |
| music | Kopuz, FormalMusic |
| messages | Messages |
| notes, Markdown | FormalNotes; not a general text editor |
| emoji picker (Smile) | Dwerg plugin |

Ghostty (terminal), the Chromium-based browser, CanaryCode, Discord client, Steam and 1Password are not GNOME
apps and work anywhere.

### Missing, most needed first

"Used" is GNOME Shell's own score in `~/.local/share/gnome-shell/application_state`; the browser has 2,338 and
CanaryCode 13,886. Default apps come from `mimeapps.list`. The order weighs how badly a day without it goes, not
only the score.

| | App | Used | Why here |
| --- | --- | --- | --- |
| 1 | Settings (`gnome-control-center`) | 85 | Its display, keyboard, power, sound and notification pages talk to mutter and gsd, and do nothing under Dwerg. Wi-Fi passwords, Bluetooth pairing and monitor layout have no other window. Must ship with the first daily version |
| 2 | Image viewer (Loupe) | 0 | Only handler for HEIC photos from his phone; PNG and JPEG open in Firefox today |
| 3 | PDF viewer (Papers) | 0 | PDFs open in Firefox today, so it is comfort, not a blocker |
| 4 | Video player (Celluloid) | 0 | Default for all video |
| 5 | Calculator | 0 | The launcher's calculator covers most of it (`fs-menu/src/calc.rs`) |
| 6 | System monitor | 0 | btop covers it; force quit belongs in Dwerg |
| 7 | Clocks | 2 | Starts at login; world clocks and timers could be in the calendar popup |
| 8 | Weather | 5 | A plugin covers it |
| 9 | Text editor | 0 | Zed and FormalNotes cover it |
| 10 | Disks | 0 | Rare; ISO mounting could go to Trove |
| 11 | Camera (Snapshot) | 3 | Rare |
| 12 | Calendar | 0 | Default handler, but no accounts are set up |

GNOME Terminal scores 149, but Ghostty is his terminal now (1,188). Extensions (14) and Tweaks (1) have
no meaning outside GNOME.

Everything from 2 down runs unchanged under Dwerg as a GTK app. **Only Settings blocks leaving GNOME.**

## Proposed decisions

1. Git dependency on the ten crates, pinned; four fixed names become parameters in FormalShell first.
2. Copy the small pieces with their notice; no dependency on `fs-system`, `fs-menu` or `fs-info`.
3. async-io only, in both the shell and the compositor.
4. Settings is the first new NativeDesktop app. The image viewer is second.
