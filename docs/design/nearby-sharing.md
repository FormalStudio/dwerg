# Nearby sharing

A file goes to a phone or a computer in the same room, and comes from one: AirDrop with Apple's devices, Quick Share with Android and Windows. Dwerg asks about what comes, Trove sends.
Package 3S, with a part in Trove. The work is done by [PolyDrop](https://github.com/v4sj4n/PolyDrop), a service of its own.

## In short

* **PolyDrop's service does the sharing.** Dwerg and Trove are two clients of `polydropd` over D-Bus. Neither has a line of AirDrop or Quick Share in it, and neither talks to the radio.
* **Receiving is Dwerg's:** a tile that makes the computer visible for ten minutes, the question whether to take a file, and how far it is.
* **Sending is Trove's:** "Send to Nearby Device" in the menu of a file, with a list of the devices that are there.
* **A file that comes looks like one over Bluetooth.** The same dialog and the same notification, from the code that 3Q has for them.
* **The computer is hidden unless the user shows it,** and hides by itself after ten minutes, on lock and on sleep.
* **Without PolyDrop none of it is there:** no tile, no row, no menu item. Nothing is started to find that out.

## What was read

PolyDrop at `cc867af`, which is its release v0.1.0 of 29 December 2026, in its source. On 2 January 2027 there was no later release, and the interface was as it is described here.

| Fact | Where |
| --- | --- |
| The service is `io.github.v4sj4n.PolyDrop` on the session bus, object `/io/github/v4sj4n/PolyDrop`, interface `io.github.v4sj4n.PolyDrop1`. The bus starts it on the first call. Its authors call the interface private until their milestone 9: it may change without notice | `crates/polydrop-dbus` |
| `SetVisibility(protocol, seconds)`, where 0 hides. AirDrop takes 600 s at most, and refuses a second call while it is visible, so the time cannot be made longer | `polydropd/src/service.rs`, `show_airdrop` |
| Hiding AirDrop, or the end of its time, ends an AirDrop transfer that is under way | its README, and seen on the MacBook |
| It does not hide on lock or sleep | its README, "Not done yet" |
| A request nobody answers is declined after 30 s. It is shown in PolyDrop's window and in `polydrop watch`, and in no notification | `polydropd/src/state.rs`, its README |
| `TransferRequested`, `TransferProgress` (done, total, speed) and `TransferFinished` (state, message, paths) are signals. The message is empty when it was cancelled. `Transfers` has the state and the bytes for a client that comes later, but not the speed | `crates/polydrop-dbus` |
| `StartDiscovery(protocol)` counts its callers and forgets one that leaves the bus. For AirDrop it fails until the computer is visible there | `service.rs`, `search` |
| `SendFiles(device, paths)` takes full paths of files. It refuses a folder and an empty file | `service.rs`, `inspect` |
| AirDrop is off until `AirdropEnabled` is set, and `SetVisibility` fails before that. Quick Share has the same switch, which is on from the start | `service.rs`, `check_airdrop`, `set_visibility` |
| `Visibility` has no deadline for AirDrop while its radio starts and while it waits for Quick Share, though it becomes visible afterwards. `AirdropStatus` is "starting", "stopping" or empty, and after a start that failed the sentence for it. A paused session looks like none. `SetVisibility("airdrop", 0)` ends both | `service.rs`, `show_airdrop` |
| Hiding Quick Share declines what nobody answered. A transfer that was accepted goes on | `service.rs`, `apply_visibility` |
| A second `SetVisibility` for Quick Share changes its time | `service.rs`, `set_visibility` |
| At most five requests wait at once | `polydropd/src/state.rs` |
| AirDrop does not start while a Quick Share transfer runs | `service.rs`, `check_airdrop` |
| Quick Share shows a code of four digits on both devices. AirDrop has none, and the name of the other device is not verified | its README |
| AirDrop needs `awdl0`, which `omdrop-awdl` makes from the Wi-Fi card, and Wi-Fi is slower while it is up. It takes about 10 s to start with the helper that PolyDrop installs, and 23 s without | its README, and seen on the MacBook |
| `Capabilities` says for each protocol whether it can run here, and if not, why, in a sentence for the user | `crates/polydrop-dbus` |

## What the user sees

### Receiving

| Place | |
| --- | --- |
| Quick settings, tile `nearby` | "Nearby", since the longer name is cut there, off or "Visible, 8 min". A click shows the computer for ten minutes by each protocol that is switched on, a second click hides it. While AirDrop starts, the tile says "Starting" |
| Its menu | a row each for AirDrop and Quick Share with its state, which a press shows or hides, PolyDrop's sentence where it failed, and "Sharing Settings" |
| A request | the dialog that Bluetooth has: "Receive a File from “FormalPhone”?", the file's name and size, Decline and Accept. For more than one file the first name and how many more. Quick Share's code stands under it, large. It goes after 30 s, when PolyDrop declines |
| Under way | a [live activity](activities.md) of kind `task` with the amount and Cancel |
| Done | "Received IMG_4352.jpg", with Open and Show in Folder. Open goes through the portal, which knows the app for it, and the second to the default file manager, which selects the file. For several files a click on the notification shows them in their folder, and Open opens each. A file that is not the received one any more is not opened |
| Failed, or ended by the other side | a notification with PolyDrop's sentence |

The message under an AirDrop request says "AirDrop does not verify this name", since the name is all the user has to go by.

**On the lock screen** no request is shown and none can be accepted. **In do not disturb** a request still comes: the user has made the computer visible a few minutes ago.

### Sending, in Trove

| Step | |
| --- | --- |
| "Send to Nearby Device" in the menu of a file, the app menu and the shortcuts sheet | for one or more files. It is not there when a folder is selected |
| A sheet over the window | the files on top, below them the devices as they are found, each with its kind and protocol. Quick Share is searched from the start |
| "Find Apple Devices" in the sheet | makes the computer visible on AirDrop, which its search needs, and says so: "Your computer is visible to everyone nearby for 10 minutes. Wi-Fi may be slower." If it is visible already, the search starts by itself and the button is not there. Where AirDrop is switched off in PolyDrop, the button reads "Turn On AirDrop" and does both |
| A click on a device | sends. The sheet shows the code or "Waiting for FormalPhone", then the progress, and can be closed: the transfer goes on |
| A device with a `problem` | is grey, with that sentence |

Trove sends the live activity for what it sends, by the notification every desktop understands, so sending works the same under GNOME.
Files dropped on a device in the sheet are sent as well.

### Settings

A group "Nearby Sharing" on Privacy and Lock, beside "Screen Sharing": a switch for each protocol, the computer's name, the folder for what comes. They are PolyDrop's own properties (`QuickShareEnabled`, `AirdropEnabled`, `DeviceName`, `DownloadDir`), read and written over the bus. Dwerg's settings keep no copy. A protocol that cannot run here has its reason in place of the switch.

## The parts

| Part | Where | Does |
| --- | --- | --- |
| Client | `crates/dwerg-services/src/nearby.rs` | the calls, the state for the tile, and each request as a `Question` with `About::File`, as `obex.rs` asks. Uses that file's notification for progress and end, and hides the computer on lock and before sleep |
| In the shell | `crates/dwerg-shell/src/nearby.rs` | starts the client, tells it of the lock, and has the state for the tile |
| Tile and menu | `crates/dwerg-shell/src/quick` | `nearby` in the list of [tiles](settings.md) |
| Dialog | `crates/dwerg-shell/src/dialogs/transfer.rs` | the one of Bluetooth, with the code and the number of files |
| Logout | `crates/dwerg-session/src/restore.rs` | hides the computer once the shell and the other services of the session have stopped, in the last step of `dwerg-leader.service`. The client of the shell is gone by then, so this has calls of its own. One that takes PolyDrop's place meanwhile is hidden as well |
| Settings | `apps/dwerg-settings/src/nearby.rs` | the group above |
| Against the release | `dev/polydrop` | fetches PolyDrop's released service, by version and checksum, and runs the client against it |
| Sending | Trove: an action, its menu entries, the sheet | its own small proxy. This is the row "Send with LocalSend and Taildrop" of its `docs/requests.md`, and the sheet is where those two would go as well |

**One owner for each notice.** Dwerg announces what has the direction `incoming`, Trove what it sent itself, known by the id that `SendFiles` returned. What PolyDrop's own window sends is announced by nobody here.

**Two clients may answer a request.** If PolyDrop's window took it first, the state changes and Dwerg's dialog goes.

### Not starting it

The service is called only when the user opens quick settings, that settings page or Trove's sheet. Before that Dwerg looks whether the name can be started (`ListActivatableNames`) and hears `NameOwnerChanged`. When the service runs, for whatever reason, Dwerg listens to its signals. Trove looks for the name when its menu is built, and stops the search when the sheet closes.

### Hiding

Dwerg hides both protocols on lock, before sleep and at logout, because PolyDrop does not. If a file is under way at the lock, it is finished first, new requests are declined, and then the computer hides. Sleep does not wait: Dwerg calls `CancelTransfer` for each that is under way, since hiding does not end one of Quick Share's, and the notification says so after waking.
For AirDrop Dwerg always calls `SetVisibility("airdrop", 0)` while the service runs, whatever its properties say: one that is starting or paused would appear on a locked computer. Nothing is shown again after unlocking.

Lock and sleep are a state, which everything reads right before it asks the user, accepts a file or shows the computer. They wait behind no call.

The client compares what has to be so with what PolyDrop says of itself, for the PolyDrop that has the name on the bus:

* **Hidden.** From a lock, a sleep or the user's press on, each protocol has to be hidden. That stands until PolyDrop has agreed, a state read after that says "hidden", and no call to show the computer is without its answer. While the screen is locked or the machine sleeps it stands in any case, and the first state read after that decides. Until then only a new press of the user ends it.
* **Ended by sleep.** All that is under way until PolyDrop has been read after waking is cancelled, also what nobody knew of before. A file that the user is asked about after waking is not.
* **Shown.** What the user wants holds for the PolyDrop whose state they saw, until the next lock or sleep. Only where they saw none that runs is it for the one that starts.

The first calls go out at once, whether PolyDrop can be read or not. One that is refused gets one more try each time that something happens here or PolyDrop says something new, and none while nothing does. If PolyDrop says nothing for a while, what was known of its files stays.

Where PolyDrop's own window shows the computer after the lock or the sleep is over, the user has pressed that there, and it stays until the next one.

### When the interface changes

It has no version to ask for. Dwerg reads `Capabilities` first, and if that or a later answer does not have the form it knows, the tile goes and the settings group says "This version of PolyDrop is not supported". A request it cannot read stays with PolyDrop's window. Until the interface is stable, `dev/polydrop` runs the client against the released service. It names one release, so for a new one its version and checksums are changed first.

## Tests

* A mock of the service on a bus of its own, as `tests/obex.rs` has for obexd: a request accepted, declined, answered elsewhere, and left for 30 s; progress; each way to end; a service that dies in the middle.
* Lock with nothing under way, with a request open and with a file half received. No request reaches the user while locked.
* Lock and sleep while PolyDrop owes an answer, refuses to hide, or is only just starting: with an answer that comes after the unlock, and a sleep that is over before anybody has seen it. Another PolyDrop in the place of the first, also before the user has seen that.
* Without the name on the bus: no tile, no group, no menu item, no row in the list of tiles, and no call that starts something.
* A device or file name with line breaks, control characters or 10,000 letters stays one line in the dialog.
* By hand on the MacBook, both ways, with an iPhone and with an Android phone: one picture, twenty pictures, a film of 2 GB, and one cancelled from each side.

## Who builds it

1. **3S**, `nearby.rs` with its mock, then the dialog, the tile and the settings group. 3Q's code for files and 3K's hints are there.
2. **Trove**, the action and the sheet. It needs nothing from Dwerg and can go first.

PolyDrop is an optional package for Dwerg and for Trove, named with what it is for. On the MacBook the spec installs it, with `omdrop-awdl` and the Wi-Fi driver that has the upstream fixes for AWDL.

## Left out

* **A share button in other apps.** They have no common call for it on Linux. Trove's sheet is for files.
* **Text and links.** PolyDrop declines them.
* **Folders.** PolyDrop refuses them. Trove can make an archive, and that is a file.
* **Always visible.** AirDrop cannot, and with Quick Share it would tell everyone near that the computer is there.
* **Accepting by itself from known devices.** AirDrop's names are not verified, so there is nothing to know a device by.

## Not proven

* **Large files over AirDrop.** On 31 December 2026 a picture of 3.2 MB went from the MacBook to an iPhone and a file of 36 KB came back. Its Wi-Fi is on channel 100, which AWDL does not visit, and [omdrop-awdl's issue 18](https://github.com/netmojo-systems/omdrop-awdl/issues/18) has uploads that stall there.
* **More than a few minutes of it.** The Mac has to follow the timing of an Apple device in the room. With PolyDrop's advice of `election-metric` 600 it followed nobody, and devices were lost after a request had come. The spec leaves it at 100, with `rssi-sync-threshold` at -60.
* **Quick Share on the MacBook.** Not tried.
