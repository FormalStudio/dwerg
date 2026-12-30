# Dwerg plugins

Open **Settings → Apps → Plugins → Choose Folder…**. The Dwerg package includes four
folders under `/usr/share/dwerg/examples`. Choose `weather` or `calendar` for the menu under the clock,
`greeting` for a menu bar label or `balanced` for a Split layout. Turn on the installed copy, then
select **Balanced** as the layout provider if you chose that example. Changes take effect without logging out.

## Menu bar

Install the sample from the root of this checkout. Installation leaves it off until you enable it.

```sh
dwerg-plugin install plugins/greeting
dwerg-plugin enable greeting
dwerg-plugin list
```

The greeting appears in the menu bar. A custom bar needs the `"plugins"` item in one of its three lists.
Edit the installed `main.js` in `$XDG_DATA_HOME/dwerg/plugins/greeting` (normally
`~/.local/share/dwerg/plugins/greeting`). Saving the file updates the label without a logout.
The installer copies the two files, so editing the original checkout has no effect.

Choose **Update…** beside an installed plugin and select its new folder, or run
`dwerg-plugin update greeting plugins/greeting`. This replaces the installed script and manifest
together, including local edits. The plugin keeps its on/off setting and what you chose for it, but one that asks for more permissions
than before is turned off. The new folder must have the same plugin ID and kind. A folder with extra files in the installed copy is left alone.

```sh
dwerg-plugin disable greeting
dwerg-plugin remove greeting
```

Each folder contains [manifest.toml](greeting/manifest.toml) with a unique ID, a name and a version,
and [main.js](greeting/main.js) with a synchronous `panel()` function. Return a single line of up to
32 characters. An empty string hides the label. The source must be UTF-8 and at most 64 KiB.

Dwerg starts a separate QuickJS process on load and on changes. The process exits after returning
its answer. It has no network, file or desktop access. The host requires Landlock ABI 6 and seccomp.
A failed or timed-out plugin leaves its place empty. The shell's `--no-plugins` option starts without
reading plugins.

## Split layouts

Open **Settings → Apps → Plugins**, install the [Balanced folder](balanced), turn it on and
select Balanced under **Layout Plugin**. Use **Windows and Tiling → Window Layout → Split**.
Balanced divides space equally across windows by alternating columns and rows.
Choosing the built-in layout leaves your windows where they are and gives subsequent changes
back to Dwerg. Free and Scrolling workspaces are unaffected.

For a text configuration, install and enable the sample with the same commands as Greeting,
substituting `balanced` for `greeting`. Set these keys in your Dwerg settings.

```toml
[tiling]
layout = "dwindle"
plugin = "balanced"
```

Set `layout = true` in the [plugin manifest](balanced/manifest.toml). The host calls
`layout(count)` instead of `panel()`. A fresh process receives only the number of tiled windows.
Return each slot from 1 through `count` exactly once, either as a single number for one window or
in a tree of `[axis, share, first, second]` splits. Axis 0 puts the first child on the left,
axis 1 above. The first child's share must be between 0.05 and 0.95 inclusive.

```js
function layout(count) {
    if (count === 1) return 1;
    if (count === 2) return [0, 0.6, 1, 2];
    // See balanced/main.js for a recursive split supporting larger workspaces.
    throw new Error("This example handles one or two windows");
}
```

Dwerg continues placing windows without waiting. A proposal has 100 ms to arrive, at most
3,500 UTF-8 bytes, 32 levels and 64 windows. Dwerg discards obsolete replies and keeps
control during gestures. After three failed attempts on a workspace, edit the installed script
or turn the plugin off and on to try again.

## Weather

The [weather](weather) shows the current conditions of your world clock cities under the clocks in the calendar menu,
with the days to come for the first of them. Its page in Settings can add your current location, choose Celsius or
Fahrenheit and put the first place in the bar. The temperatures are in the unit of your region until you choose one.

## Calendar

The [calendar](calendar) puts dots on the days of the month that have events and lists those of the chosen day.
Click a day, or move with the arrow keys once a day has the keyboard. Its page takes ICS files, addresses of
subscriptions (`https` or `webcal`) and CalDAV accounts. For an account the server's name is enough where the server
has the well-known CalDAV address. Dwerg sends the password to that server only, with the same port. If your provider keeps
the calendars on another host, the row of the account names it. Add the account again with that one. The password goes to your keyring and never to a file. A reminder is a notification with
**Snooze**, at the time of the event's own alarm or, when it has none, as long before the start as you choose.

## Permissions

A script has no network, files or bus. With `[permissions]` in its manifest the shell does the work and the script
says what is wanted and what is shown. Such a plugin has `view(input)` in place of `panel()` and cannot be a layout.
Its page in Settings lists the permissions under **Uses**.

| Permission | What the shell does |
| --- | --- |
| `network = ["api.example.org"]` | Fetches JSON over HTTPS from these hosts, by their whole names |
| `places = true` | Gives the cities of the world clocks |
| `location = true` | Gives the location to a tenth of a degree. The manifest needs a toggle with `grants = "location"`, which begins off, and the user has to turn it on |
| `events = true` | Reads the user's calendars and shows the reminders |

Each function gets one object and returns something that JSON can hold, in a new process each time.

```js
// Up to 4 addresses. Needs `network`.
function requests(input) {
    return ["https://api.example.org/now"];
}

// Each part can be left out.
function view(input) {
    const answer = input.answers[0]; // { at, body }, or null when nothing has come yet
    return {
        bar: { icon: "weather-clear-symbolic", text: "21°", label: "Teguise, Clear, 21°" },
        section: { title: "Weather", rows: [{ title: "Teguise", detail: "Clear", value: "21°" }] },
        agenda: false, // true shows the user's events. Needs `events`.
    };
}

// When to remind of which event. Needs `events`.
function reminders(input) {
    return input.events.map((event, index) => ({ event: index, at: event.starts - 600 }));
}
```

`input` has `now` in seconds of the Unix time, `locale.measurement` (like `es_ES.UTF-8`), `settings`, `places` (a list
of `{ name, latitude, longitude }`) and `location` (`{ latitude, longitude }` or null). `view` also has `answers`, one for each
address in their order. `reminders` has `events` with `starts`, `allDay` and `alarms`, and no titles.

A row can also have an `icon`, and `minor: true` when it belongs to the row above it. The icons are those named in
[labels.rs](../crates/dwerg-shell/src/panel/plugins/labels.rs). The shell keeps each answer in
`$XDG_CACHE_HOME/dwerg/plugins`, asks for it again after 30 minutes at the earliest, and asks only while
NetworkManager says that the machine is online and the connection is not metered. The input is at most 256 KiB, a server's answer 128 KiB and the script's answer 32 KiB. A section has up
to 16 rows, and there are up to 200 reminders.

## Settings

Each `[[setting]]` of a manifest is a control on the plugin's page. The script reads the values as `input.settings`.

```toml
credits = "Data by Example"

[[setting]]
id = "units"
label = "Temperature"
help = "A line under the name"
type = "choice"
default = "auto"
options = [{ id = "auto", label = "Automatic" }, { id = "celsius", label = "Celsius" }]
```

| `type` | Control | Value |
| --- | --- | --- |
| `toggle` | a switch | true or false |
| `choice` | a list of `options` | the `id` of one |
| `files` | files that the user picks | a list of paths |
| `links` | addresses | a list of addresses |
| `accounts` | a server, a user name and a password | a list of `{ url, user }`, without the password |

What the user chose is in `$XDG_CONFIG_HOME/dwerg/plugins/<id>.toml`. It goes when the plugin is removed, and the
passwords of its accounts with it. `credits` is a line on the page, for whoever made the data.
