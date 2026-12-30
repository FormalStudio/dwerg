# Live activities

Something that is under way shows how far it is: a download, a copy, a build, a timer, a recording, a call, a delivery. It has a small place in the bar, a larger one behind a click, and a row on the lock screen.
Package 3K. NativeDesktop gets the same as one call for every system it runs on.

The feature is called **Live Activities** wherever the user reads it, because GNOME's button at the left end of the bar is called Activities. In code, files and settings it is `live`.

## In short

* **It is a notification that lasts.** A program sends the notification it sends today, with a few more hints, and replaces it as things go on. There is no new service and no new right to ask for. On other desktops the same call shows an ordinary notification.
* **Programs that know nothing of it appear as well,** if they already say how far they are: by the launcher's progress, by a notification with a `value`, or by KDE's job interface.
* **It sits right of the workspaces and only takes room that is free.** Clock, Now Playing and headphones keep their places and widths. With little room it becomes a ring, then a number.
* **One is in front, the others are small.** What waits for the user comes first, then the newest. An update never changes the order.
* **When the program dies, its activity leaves the bar,** and the message list says how far it had come.
* **No activity, no cost.** Nothing wakes up while there is none, and a timer sends its end and not each second.
* **On a Mac** an app starts its own from macOS 27.3 on. `nd package` can generate what the bundle needs for it.

## What was read

| Fact | Where |
| --- | --- |
| The notification specification 1.3 has `replaces_id`, `resident` and the categories `transfer.*`, and nothing about progress or something that goes on | [specification](https://specifications.freedesktop.org/notification/latest-single/) |
| The hint `value`, 0 to 100, is a convention of small notification servers. They also know `x-canonical-private-synchronous`, for volume and brightness | [mako](https://github.com/emersion/mako/blob/master/dbus/xdg.c), [dunst](https://github.com/dunst-project/dunst/blob/master/src/dbus.c) |
| `com.canonical.Unity.LauncherEntry.Update` carries a count and a progress from 0 to 1. Electron sends it. Chromium sends its downloads only where it finds Unity or KDE | [Electron](https://github.com/electron/electron/blob/main/shell/browser/linux/launcher_entry.cc), [Chromium](https://github.com/chromium/chromium/blob/main/chrome/browser/download/download_status_updater_linux.cc) |
| `org.kde.JobViewServerV2.requestView` gives a job with percent, amount, speed, text, and signals for cancel, pause and resume. KDE's programs call it, and Plasma ends a job whose owner has gone | [server](https://invent.kde.org/plasma/plasma-workspace/-/blob/master/libnotificationmanager/dbus/org.kde.JobViewServerV2.xml), [job](https://invent.kde.org/plasma/plasma-workspace/-/blob/master/libnotificationmanager/dbus/org.kde.JobViewV3.xml), [its end](https://invent.kde.org/plasma/plasma-workspace/-/blob/master/libnotificationmanager/jobsmodel_p.cpp) |
| The portals have no progress: neither Notification nor Background's status text | [Notification](https://github.com/flatpak/xdg-desktop-portal/blob/main/data/org.freedesktop.portal.Notification.xml), [Background](https://github.com/flatpak/xdg-desktop-portal/blob/main/data/org.freedesktop.portal.Background.xml) |
| Nautilus shows a long copy as a notification of category `transfer`, without a number | [source](https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-progress-persistence-handler.c) |
| systemd's jobs carry no percentage of their own | [org.freedesktop.systemd1](https://github.com/systemd/systemd/blob/main/man/org.freedesktop.systemd1.xml) |
| Terminals get progress as OSC 9;4, from cargo for one. It stays inside the terminal | [ConEmu's list](https://conemu.github.io/en/AnsiEscapeCodes.html), [cargo](https://doc.rust-lang.org/cargo/reference/config.html) |
| GNOME has an open request for a progress bar in notifications, and no plan was found for more | [gnome-shell 3708](https://gitlab.gnome.org/GNOME/gnome-shell/-/issues/3708) |

GPL sources were read for facts only. Apple's, Google's and Microsoft's pages are named [below](#on-each-system).

## What the user sees

### In the bar

Right of the workspace dots, in the left half of the bar:

```
[• ▬ • •]  [◔ Copying 43%] (◑)(◕)            (notch, with what Now Playing hangs on it)            [tray … clock]
```

| Room | The one in front | The others |
| --- | --- | --- |
| Enough | icon in a ring, and a short text | up to two rings, then a number for the rest |
| Less | the ring with its icon | one ring, then a number |
| Hardly any | the ring | the number, on the ring |
| None | nothing. The activities are in the message list, as always | |

* **Free room** is what lies between the workspace dots and the next thing: the notch with whatever Now Playing and the headphones hang on it, the clock where it is in the middle, or the right half of the bar. Those never move for an activity and never get narrower. If Now Playing grows, the activity gives way in the same frame.
* **The width does not jitter.** Digits have one width, the text has room for its longest form from the start ("100%", "59:59"), and the step from one row of the table to another happens at most once in two seconds, except to give way.
* **The short text** is one of: percent, time left, time since, a step ("3 of 7"), or what the program sent as its short text, eight characters at most.
* **The ring** fills with the progress. If the program does not know how far it is, a part of the ring stands still; it does not spin. A spinner in the bar would draw 120 frames a second for as long as a build runs.
* **Pointer:** a click opens the larger view. Resting on it shows the title as a tooltip. Dragging does nothing.
* **Keyboard:** the bar's own way of moving through its items reaches it. A key of its own, `keys.live`, has no default.

**Which one is in front:** first one that waits for the user, then a call, then a timer in its last minute, then the one that started last. Only a change of that rank or an end changes the order. The user can put one in front from the larger view, where it stays until it ends.

**The notch.** Apple has the same question on its notched Macs and does not use the notch either: activities are items in the menu bar there, and only the Mac with a Dynamic Island shows them around the camera ([Apple's talk](https://developer.apple.com/videos/play/tech-talks/111467/), [heise](https://www.heise.de/en/news/New-OLED-MacBook-Pro-How-the-Dynamic-Island-works-11513324.html)).
Its steps are the ones above under other names: *compact* when there is one, *minimal* when it shares the place, *expanded* on a click. On Dwerg the places at the notch are Now Playing's, which is finished and stays as it is.

### The larger view

A popup under the bar item, with the motion of all popups. The one in front is large, the others are rows below it. A press on a row makes it the large one, in place.

| Kind | Large |
| --- | --- |
| `task`: download, copy, build | icon, title, one line of detail, a bar, amount and time left. Buttons of the program: pause, cancel |
| the same, with steps | the bar in as many pieces as there are steps |
| `timer` | the time, large. Pause, stop |
| `recording` | the time since it began, large. Stop |
| `call` | who, the time since it began. Mute, hang up |
| `delivery` | the steps, the present one with its text, and when it is expected |

* **Fixed forms.** A program sends values and Dwerg draws them. So every one looks as if it belonged, none can imitate a system dialog, and the same data fits the bar, the view and the lock.
* **Two buttons at most,** with the program's own words. A press goes to the program as `ActionInvoked`. Pressing the rest of it opens the program, as pressing its notification does.
* **Hide** is in the menu of each: it leaves the bar and the lock, and goes on. The message list keeps it, and there it can be brought back.
* **More than fit:** the list scrolls, and its rows fade at the edge.
* **Time left** is the program's, if it sent one. Otherwise it is worked out from the last 20 s, shown after 5 s and only if it has settled. "About 3 minutes", never seconds.

### When it ends

| End | In the bar | Afterwards |
| --- | --- | --- |
| Done | the ring closes and becomes a tick, for 4 s | an ordinary notification, with a banner if the program is not in front and it ran for 5 s or more |
| Failed | the ring becomes a warning sign and stays until it was seen, 60 s at most | an ordinary notification with the reason |
| Cancelled by the user | it goes at once | nothing |
| Timer | rings, by the program's sound | the program's banner, which counts as urgent |

**The program dies.** Its activity goes from the bar with the program's connection. If it ran for 5 s or more, the message list keeps "Stopped at 43%". If 2F shows its notice about a crash, that text is in the notice, and there is one message and not two.
A few senders leave the bus after each message by design, `notify-send` above all. Theirs stay for 10 s after the last message, or as long as they asked for.
For the last 256 such activities to leave the bar, Dwerg remembers the number, app name, last percentage and time of the first value.
If the next value under that number and name has not fallen, the time between messages counts too. A final `value` of 100 follows the same banner rule as Done.

**The shell restarts.** The programs live on, and the next update brings each back under the id it had. Those written with `nd` send theirs as soon as the name is back on the bus. Dwerg's own recording never stopped, since it does not run in the shell.

### On the lock screen

Under the notifications, three rows at most, then "2 more". `live.lock-screen` decides, and starts at `"names"`:

| Value | Row |
| --- | --- |
| `"all"` | icon, title, detail, progress |
| `"names"` | icon, name of the app, progress or time |
| `"none"` | nothing |

* An activity that its program marked as private never shows more than `"names"`.
* No buttons there in this version. A stranger could hang up a call or cancel a copy.
* The shell sends the lock what the setting allows and nothing else, on the way 3A has for notifications. So a flaw in the lock cannot show more.
* An update never lights the screen. The end does, if `notifications.wake-screen` is on, as any notification.
* Those of plugins are never on the lock.

### Over a fullscreen app, and in a shared picture

* **Fullscreen:** the bar is gone, and so are the activities. The end comes as its notification does, which means after the game ([games.md](games.md#notifications-while-playing)). A call and a timer that rings come through.
* **Do not disturb** does not hide them: they are no interruption. The banner at the end is held back as any other.
* **While the screen is shared** they are not in the shared picture ([private-sharing.md](private-sharing.md)).

### The indicators are not activities

Camera, microphone, location and screen sharing stay where 2M and 3B have them, at the right, always visible, never folded into a number. They say that somebody can see or hear the user. A recording made with Dwerg's own tool has both: the indicator, and an activity with the time and Stop.

## Who may start one

**Whoever may send a notification.** That is every program in the session, and the switch for it is per app: `apps."<id>".live`. An activity that nobody asked for is answered like an unwanted notification, with two presses: the menu of the activity has "Turn off for Trove".

| Limit | Value | Past it |
| --- | --- | --- |
| Running, for one app | 8 | it becomes an ordinary notification |
| Running, in all | 32 | the same |
| Updates taken | 4 a second for each. The last one always counts | earlier ones are dropped |
| Title, detail | 200 and 400 characters | cut |
| Icon | 96 px | scaled once, when it comes |
| Without an update | 8 hours, and none for a timer | "No news since 14:05", and it goes to the end of the order |

Which app a sender belongs to is what 2F found out from its process. An activity with another app's `desktop-entry` is shown under the sender's own name.

## How a program sends one

### The hints

On `org.freedesktop.Notifications.Notify`. The server's capabilities have `x-dwerg-live-1`, so a program can ask first. A program that does not ask loses nothing: what it sends is a valid notification.

| Hint | Type | Meaning |
| --- | --- | --- |
| `x-dwerg-live` | s | the kind: `task`, `timer`, `recording`, `call`, `delivery`. This hint makes it an activity |
| `value` | i | 0 to 100, as others use it already |
| `x-dwerg-live-amount` | (tt) | done and total in bytes. Counts before `value` |
| `x-dwerg-live-step` | (uu) | the present step and how many there are |
| `x-dwerg-live-until`, `-since` | x | a time on the wall clock, in ms since 1970. The server counts |
| `x-dwerg-live-state` | s | `running`, `paused`, `waiting` (for the user), `done`, `failed`, `cancelled` |
| `x-dwerg-live-short` | s | the text for the bar, 8 characters |
| `x-dwerg-live-private` | b | on the lock never more than the name |

* **An update** is `Notify` with `replaces_id`. It has all hints again, not only what changed.
* **The end** is an update with `done`, `failed` or `cancelled`. Its summary and body are the notification that stays.
* `CloseNotification` takes it away without a trace.
* `expire_timeout` means nothing before the end, except for a sender that has left the bus.
* An unknown kind is a `task`. A wrong type is a hint that is not there. Neither is an error.
* **An id the server does not know,** after a restart, is taken as it is when there is room to reserve it. Dwerg keeps up to 64 reservations per bus connection and 256 in all ahead of its counter. A reservation lasts until the counter passes it, even if the notification closes. A further replay gets a fresh number. Use the number returned by `Notify` for the next update.

This is an extension of Dwerg's under a vendor name, as the specification provides for. If the desktops agree on one, the names change in one file.

### Who can replace or close a notification

Any client may close an ordinary notification or the final message of an activity by number. A helper can take a message back with `CloseNotification` even after `notify-send -p` has exited. While an activity runs, only its owner may close it. Dwerg ignores another client's request and sends no `NotificationClosed` for it.

For replacement by number or synchronous tag, Dwerg checks the sender's unique bus name, including for ordinary and final messages. A different sender gets a separate number. The exception is a one-shot sender that sent once under that number without buttons or a default action and left within a second. Its next invocation may replace the message or continue the activity under the same app name. Scripts choose this name themselves. The notification server can replace and close its own deliveries, and the shell can dismiss or expire them.

[GNOME Shell](https://raw.githubusercontent.com/GNOME/gnome-shell/main/js/dbusServices/notifications/notificationDaemon.js) checks the owner for both operations until the sender leaves, then forgets it. Dwerg allows helpers to close ordinary and final messages sooner and keeps the replacement rule after departure. The [Desktop Notifications Specification 1.3](https://specifications.freedesktop.org/notification/latest-single/) names no caller restriction for closing in section 9.1.3. Dwerg departs from section 9.1.2 when it gives a fresh number for another sender's message or when reservations are full. Always use the number returned by `Notify`.

The server tracks up to 64 running activities per connection and 288 in all. Further work arrives as ordinary notifications. The limits including ordinary messages and deliveries in flight are 512 per connection and 1,024 in all. At a limit the oldest ordinary or finished message expires, from that sender first if it reached its own limit. Running work keeps its place. An activity that ends in overflow keeps its notification number so that dismissal or expiry frees the record as usual.

### What programs send already

An adapter for each fills the same store:

| Source | Becomes an activity | What is missing |
| --- | --- | --- |
| Notification with `value` | from its second update under one id, if 2 s have passed since the first, the value has not fallen, it asked for 3 s or more, and it has no `x-canonical-private-synchronous`. So a script for the volume stays what it is | steps, amounts |
| Launcher progress | while `progress-visible` is true. Only if the app has no richer one running, else the same copy were there twice | a title: it is the app's name. No buttons |
| KDE's jobs | each one. Dwerg answers `org.kde.JobViewServer`, both versions, if nobody has the name | |
| Dwerg's own recording (3F) | always | |
| `dwerg-session live -- just build` | a `task` titled `just`, with elapsed time and the result. The command keeps its terminal, signals and exit code | a percentage |

`dwerg-session live [--title TEXT] -- <command>` shows only the program's base name by default.
The path and arguments stay out of the activity and the completion notice. To choose the text that appears
in the bar, notifications and, when enabled, on the lock screen, use `dwerg-session live --title "Build photos" -- just build`.
Connecting to the bus and sending the first notification share a 500 ms deadline. If either stalls, the command runs without an activity. If the shell handles the request after the sender has gone, it drops the running update. The final notification has its own 500 ms deadline. The command's exit status passes through in either case.

**What stays outside,** and is not guessed at:

* **Chromium's downloads,** because it looks for Unity or KDE by name. Pretending to be one of them turns on other things ([session-services.md](../research/session-services.md)). A change in Chromium is the right place, and is not ours to promise.
* **Nautilus's copies** show as the notification they are, since there is no number in it.
* **Firefox:** it has code for progress on the taskbar ([source](https://github.com/mozilla-firefox/firefox/blob/main/browser/components/downloads/DownloadsTaskbar.sys.mjs)). Whether that reaches the bus was not checked.
* **systemd, PackageKit, UDisks, fwupd:** the first has no number for a job. The others are the business of the app that asked, which can say what it is for.
* **Progress in a terminal** (OSC 9;4) belongs to the terminal, which can pass it on. A terminal made with `nd` can do it in one call.
* **Sandboxed apps** that only have the portal: it has no progress. Those that may talk to the notification service can use the hints.

### Plugins

The permission `live`, one of the loud ones, since it takes room in the bar. Two at a time for each plugin. The call has the same kinds and values as the hints:

```js
const run = live.start({ kind: "task", title: "Backup", progress: 0.1 });
run.update({ progress: 0.4, detail: "Photos" });
run.end("done", "Backup finished");
```

It ends with the plugin, as one of an app does. A plugin that wants to draw freely has its bar item for it.

## The parts

| Part | Where | Owner |
| --- | --- | --- |
| The store: every activity, its order, its limits, its end | `crates/dwerg-services/src/live` | 3K |
| Adapters: hints, `value`, launcher progress, KDE's jobs | the same, a file each | 3K. 2F hands on each `Notify` with one of the hints, 3H's reader of the launcher signal feeds both |
| Bar item, larger view | `crates/dwerg-shell/src/live` | 3K. The item's place is a word in 2M's lists, `live` |
| `dwerg-session live` | `crates/dwerg-session/src/live.rs` | 3K |
| Rows on the lock | `crates/dwerg-shell/src/lock` | 3A, from the store's data |
| Settings | records in `dwerg-settings`, the page in 3G | 2G, 3G |
| The plugin's call | `crates/dwerg-plugin-api` | 4A |

No change to the role protocol: the item is a `bar_item`, the view is a `popup` with the name `live` that is made when asked and not kept. The ring and the bar in it are parts on a `track`, so a step from 43 to 47% is one commit, and the compositor draws the way between.

```rust
/// crates/dwerg-services/src/live/mod.rs
pub struct Live { pub id: LiveId, pub app: AppId, pub kind: Kind, pub title: String, pub detail: Option<String>,
                  pub short: Option<String>, pub progress: Progress, pub state: State, pub actions: Vec<Action>,
                  pub private: bool, pub hidden: bool, pub began: Instant, pub source: Source }

pub enum Progress { Unknown, Fraction(f32), Amount { done: u64, total: u64 }, Step { at: u32, of: u32 },
                    Until(SystemTime), Since(SystemTime) }

impl Store {
    pub fn apply(&mut self, change: Change, now: Instant) -> Effects;   // Effects: what to draw, a notification to send, the next wake-up
    pub fn order(&self) -> impl Iterator<Item = &Live>;
    pub fn for_lock(&self, level: LockLevel) -> Vec<LockRow>;           // filtered here and nowhere else
}
```

The store has no clock, no bus and no picture, so every rule above is a test on it.

## Settings

| Key | Type | Default | Level | From | Plugin |
| --- | --- | --- | --- | --- | --- |
| `bar.left` | gets the item `live` | `["workspaces", "live"]` | s, by dragging | O | read |
| `live.lock-screen` | `"all"`, `"names"`, `"none"` | `"names"` | s | O | never |
| `apps."<id>".live` | switch | true | s, on the app's page and in the activity's menu | O | read |
| `keys.live` | opens the larger view | none | s | O | never |

To turn the feature off, the item is dragged out of the bar. What arrives then is in the message list.

## On each system

One call in `nd`, `system().activities()`. **Built for Linux** (Dwerg, KDE, GNOME and others) on NativeDesktop's branch `dwerg-activities`, tested against scripted servers and not yet on a running Plasma or Dwerg. Everywhere else `set` and `end` answer `Unsupported` until their row of the [work list](nativedesktop-apps.md#the-work-list-for-nativedesktop) is done. What it becomes:

| System | The activity is | It needs | When the app dies |
| --- | --- | --- | --- |
| **Dwerg** | the above | nothing | gone, with a line in the list |
| **iPhone, iPad**, 16.1 on | ActivityKit: lock screen, Dynamic Island | a widget extension with SwiftUI views, `NSSupportsLiveActivities` | it can stay. The app has to look for it at its next start |
| **Mac, from 27.3** | ActivityKit: the menu bar, and the Dynamic Island on the Mac that has one | the same extension, for macOS | the same |
| **Mac, before 27.3** | a progress bar on the Dock icon, an item in the menu bar if the app asks for it, and a notification at the end | nothing | the Dock icon goes with the app |
| **Android 16 on** | a notification with progress that asks to be promoted to a live update | the permission `POST_PROMOTED_NOTIFICATIONS`, a foreground service for work that goes on in the background | not checked |
| **Android before 16** | the ongoing notification with a progress bar | the same service | |
| **Windows** | progress on the taskbar button, and a toast with a progress bar that is updated in place | an identity, which `nd`'s notifications have already | the toast stays until it is closed |
| **KDE** | a job, by the interface above, and `nd`'s own notification at the end. The job is `transient`, or Plasma would leave a second message | nothing | Plasma ends it |
| **GNOME and others** | launcher progress, for the docks that show it, and a notification at the end | nothing | gone |

What each allows, read on 24 December 2026:

* **Android:** [live updates](https://developer.android.com/develop/ui/views/notifications/live-update) have to be started by the user and be about something with an end. The text in the status bar has room for about seven characters. The user can switch them off for an app, and one that was dismissed must not come again. `ProgressStyle` came with [API 36](https://developer.android.com/reference/android/app/Notification.ProgressStyle).
* **Windows:** [`ITaskbarList3`](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-itaskbarlist3), and a toast whose [progress bar](https://learn.microsoft.com/en-us/windows/apps/develop/notifications/app-notifications/app-notifications-progress-bar) is updated by tag and fails once it was dismissed. [`AppTaskInfo`](https://learn.microsoft.com/en-us/uwp/api/windows.ui.shell.tasks) for tasks in the taskbar is experimental and has no percentage, so it is not used yet.
* **GNOME** gets no notification for each percent. That would light the list all the time and show no bar.
* **KDE** has only buttons of its own. An action with the id `cancel` is its Cancel, `pause` or `resume` its Pause, if the activity has them when it starts. Others are not shown.
* **A dock** has one bar for an app: the mean of its activities that have a measure.

### macOS in detail

**From macOS 27.3 a Mac app starts its own.** ActivityKit, `ActivityConfiguration` and `DynamicIsland` name that version ([ActivityKit](https://developer.apple.com/documentation/activitykit), [`Activity`](https://developer.apple.com/documentation/activitykit/activity), [`ActivityConfiguration`](https://developer.apple.com/documentation/widgetkit/activityconfiguration)). 27.3 came out on 14 December 2026 ([releases](https://developer.apple.com/news/releases/)).

| | An iPhone's, on the Mac | The Mac app's own |
| --- | --- | --- |
| Since | macOS 26 | macOS 27.3 |
| Started by | the app on the iPhone or iPad | the app on the Mac |
| Place | the menu bar | on a Mac with a Dynamic Island that, on all others and on external displays the menu bar ([talk](https://developer.apple.com/videos/play/tech-talks/111467/)) |
| A click | opens iPhone Mirroring with the app ([guidelines](https://developer.apple.com/design/human-interface-guidelines/live-activities)) | expands it. Its buttons act in the Mac app |
| Needs | a paired iPhone nearby. Not offered in the EU ([heise](https://www.heise.de/en/news/New-OLED-MacBook-Pro-How-the-Dynamic-Island-works-11513324.html)) | the extension below |

**Which picture is where,** from the talk: *compact* (a leading and a trailing piece) while it is the only one, *minimal* when it shares the place, *expanded* after a click or an update that alerts. One can be expanded at a time.
Expanded in the menu bar is the view an iPhone shows on its lock screen, and in the Island it is the one with regions. So all of them have to be there, also for a Mac without an Island.

**Beside the notch** Apple keeps out of it: a place in the menu bar, not around the camera. What it does when the menu bar is full, where macOS has always hidden items behind the notch, is written nowhere that was found. **Not checked.**

**Limits** ([Apple](https://developer.apple.com/documentation/activitykit/displaying-live-data-with-live-activities)): 8 hours, then up to 4 more after its end, in the Mac's menu bar too. 4 KB for all data. No network in the extension. A start can fail because there are too many, and Apple gives no number. The user can turn them off for each app.
An app starts one while it is in the foreground, or by a [`LiveActivityIntent`](https://developer.apple.com/documentation/appintents/liveactivityintent). Updates and the end work from the background. The talk says that background tasks and user agents on the Mac work with it as well. Whether an app without a Dock icon may start one from its menu is **not checked**.

**What the bundle needs, and who makes it:**

| | | By `nd package` |
| --- | --- | --- |
| A widget extension, `Contents/PlugIns/<App>Activities.appex` | SwiftUI and WidgetKit, all pictures of an activity | **generated:** one template in Swift for the five kinds, compiled with the app's id, name, icon and accent. No Swift in the app's repository |
| The attributes, one Swift type in the app and in the extension | at most 4 KB as JSON | **fixed in the template,** the fields of `nd`'s `Activity` |
| The bridge: request, update, end, the list of what still runs | Swift, called from Rust | a Swift leaf in `nd-system`, as `nd-backend-appkit` has one |
| `NSSupportsLiveActivities` in the app's `Info.plist` | Apple's guide asks for it. Its [reference page](https://developer.apple.com/documentation/bundleresources/information-property-list/nssupportsliveactivities) names iOS and iPadOS only | written on both |
| Buttons | an App Intent in the extension and the app. Xcode's build extracts a description of it, which a build with `swiftc` alone does not do. **Unproven** whether `nd` can run that tool itself | first version without buttons: a press opens the app through its URL scheme |
| Signing | the extension is signed on its own, before the app, with its own entitlements and the App Sandbox. `nd package mac` has one file of entitlements for the whole bundle today | signs from the inside out. No App Group: ActivityKit carries the data, and the icon is in the extension |
| Developer ID, or a signature without a certificate | that a Mac outside the App Store shows the activities of such an app is **unproven** | the first thing to try, with an empty extension |
| The SDK of macOS 27.3 | `nd` asks for 26 today (`swift-toolchain.toml`) | only an app with `[activities]` in its `nativedesktop.toml` needs the newer one. `nd doctor` says so |

The iPhone's half is the same template. `nd`'s iOS and Android parts are on a branch of their own (`stack2b`) and not on its main branch, and `nd package` knows macOS, Linux and Windows, so that half waits for them.

**Before 27.3** the app will call the same thing, and `reach()` will answer `Progress`. The Dock's bar is drawn with [`NSDockTile`](https://developer.apple.com/documentation/appkit/nsdocktile). `nd` puts nothing into the menu bar by itself: an app that wants it there has a tray item already.

### The call

In `nd-system`, in the style of `tray()` and `notifications()`, as built:

```rust
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ActivityId(pub String);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityKind { #[default] Task, Timer, Recording, Call, Delivery }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ActivityProgress {
    /// Under way, without a measure.
    #[default] Working,
    Fraction(f32),
    Bytes { done: u64, total: u64 },
    Step { at: u32, of: u32 },
    /// The system counts. Send it once, not each second.
    Until(SystemTime),
    Since(SystemTime),
}
impl ActivityProgress {
    /// 0 to 1 where there is a measure. A step counts the finished ones: 3 of 7 is 2/7.
    pub fn fraction(&self) -> Option<f32>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityPhase { #[default] Running, Paused, NeedsUser }

/// What is shown now. Every update sends all of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub id: ActivityId,
    pub kind: ActivityKind,
    pub title: String,
    pub detail: Option<String>,
    /// For the smallest place. Up to 7 characters are shown everywhere.
    pub short: Option<String>,
    pub progress: ActivityProgress,
    pub phase: ActivityPhase,
    /// The first two are shown.
    pub actions: Vec<NotificationAction>,
    /// Locked screens show the app's name and the progress only. Known to `Live` systems alone.
    pub private: bool,
}

pub enum ActivityEnd { Done(Notification), Failed(Notification), Cancelled }

/// How much of it this system shows, for an app that wants to offer something else.
/// `Off`: the user turned it off, or the system has no place for it. On Linux that is a session
/// without a bus, or without a notification server that runs or can be started.
pub enum ActivityReach { Live, Progress, Notification, Off }

impl System { pub fn activities(&self) -> Activities<'_>; }

impl Activities<'_> {
    /// Starts the activity, or replaces what it shows. Unchanged values send nothing.
    pub fn set(&self, activity: Activity) -> Pending<()>;
    pub fn end(&self, id: ActivityId, end: ActivityEnd) -> Pending<()>;
    /// Asks the session, so it is awaited. Plasma is `Progress`, GNOME and others `Notification`.
    pub fn reach(&self) -> Pending<ActivityReach>;
}

// SystemEvent
Activity { id: ActivityId, action: Option<String> },   // None: the activity itself was pressed
```

* `Activity` has a builder for each field: `Activity::new(id, kind, title).detail(..).progress(..).action(id, title).private()`.
* `Feature::LiveActivities` is true where `reach()` can be `Live`: Linux today.
* `set` never fails because a system shows less. Where `reach()` is `Off`, `set` and `end` fail with `Unsupported`.
* **Turned off by the user:** on Dwerg the program does not hear of it. The hints have no answer for it, so the server takes the call and shows an ordinary notification at the end. `Denied` is for systems that say so (ActivityKit, Android).
* **A press on the notification that stays** is `SystemEvent::NotificationClicked` with the activity's id, not `Activity`.
* **`private` holds on `Live` systems only.** Elsewhere the app leaves out what a locked screen must not show, and the docs of `nd` say so.
* **A signal counts only from the owner of the name** the notification or the job went to, also when it was sent to the app alone. So another program on the bus cannot press Cancel.
* **When the server comes back** `nd` sends every running activity again. If Dwerg's shell takes KDE's name before the notifications' one, `nd` waits for the second, so nothing shows twice. After a restart of the bus itself they are back with the app's next call.
* **A server that is slow to answer** gets the newest state of each activity, not all of them, and an end takes the place of what waits.
* **The detail is text.** `nd` escapes it for Plasma's jobs, which draw it as rich text, and for a notification server that lists `body-markup`, so a file's name cannot bring a link or a picture.
* `nd` sends at most four updates a second and always the last one, so an app can call it for each block it has copied.
* An app that shows `app.dock().progress(..)` (not built yet) for the same work leaves that out: `set` does it where there is nothing better.
* On iOS and macOS an activity can outlive its app. At a start `nd` has to end those of an earlier run unless the app claims them within 5 s, or a dead copy would stay for hours. The call for it comes with the first system that needs it.
* `System::fake()` records the calls and keeps the running activities, as it does for the tray.

## Budgets and tests

In `budgets/3K.toml`:

| | Budget |
| --- | --- |
| Wakeups with no activity, or with one that stands still | 0 |
| Wakeups for a timer that can be seen | 1 a second, 1 a minute from one hour on. 0 while the bar is hidden or the screen is off |
| Commits of the bar for one visible change | 1 |
| Commits for changes that cannot be seen (43.2 to 43.4%) | 0 |
| From `Notify` to the frame that shows it | the next frame, if the last one was 250 ms ago |
| Memory for 32 activities with icons | 2 MB |
| Memory of the larger view while closed | 0 |

**The store,** without a bus: random starts, updates, ends and deaths of 40 senders on a virtual clock. Never more than the limits; the order changes only by the rules; every end gives one notification or none, by the table; the lock's rows never hold a title at `"names"`.

**The desktop,** `tests/desk/live.rs`, with a scripted bus:

* Each adapter with recorded traffic: a notification with `value`, a volume script (stays a banner), Electron's progress, a KDE job with cancel, and an app that sends two of them at once (one activity).
* Golden pictures of each step of room: with a notch and without, Now Playing on and off, clock in the middle, 1, 3 and 9 activities. In no frame does Now Playing or the clock move.
* A sender killed at 43%: gone from the bar in the next frame, one line in the list. The same with a crash that 2F reports: one message.
* The shell killed with three activities and started again: `nd`'s are back without the program doing anything.
* `dwerg-session live -- false` ends as failed and returns 1. Ctrl+C reaches the command.
* 1,000 updates in a second: 4 taken, the last one shown, no frame missed.

**In NativeDesktop,** done: on a bus of the test's own each kind arrives with the hints above, each way of Linux works, servers come and go, a burst of 1,000 updates ends with the last one, and a forged signal does nothing. Still to do: the same against Dwerg's shell; a packaged example on a Mac with 27.3 shows an activity, updates it from the background and ends it; the same package on 26 shows the Dock's bar and starts without an error.

## Who builds it

3K, after 2F and 2M. The bar item, the view and the adapters can start on the store alone. The rows on the lock come with 3A. NativeDesktop's part is in its own repository ([work list](nativedesktop-apps.md#the-work-list-for-nativedesktop)). Linux is built, so 3K has a sender to test with.

**For the design owner:** how the ring, the tick and the number look, sizes and distances in the bar, the five large forms, the change from ring to tick, the rows on the lock.

## Left out

| Idea | Why not |
| --- | --- |
| Free drawing by the program | every program would look different, and one could imitate the system |
| Activities around the notch | Now Playing has that place |
| An activity for each systemd job | no number, and a login starts dozens |
| Progress in a terminal, read from outside | it would need a second terminal between the two |
| Remote updates by push | Dwerg has no push service. On Apple's systems the app can add it beside `nd` |
| Activities of the phone on the desktop | no interface for it on Linux |
| Buttons on the lock | see above |
| A history of all that ran | the message list has the ends |

## Not proven

* A Mac activity from an app that was built without Xcode's project, signed with a Developer ID, and started from the background. No Mac was used for this document.
* Which of the owner's programs send launcher progress today. A recording of his session bus for a day would tell.
* That 2 s and "has not fallen" keep all volume scripts out.
