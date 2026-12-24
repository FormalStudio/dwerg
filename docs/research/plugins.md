# Plugins

How Dwerg runs other people's code, and what that code can do. The spike behind it is `spikes/plugins`. One command
builds every candidate, runs the hostile-plugin tests and prints the tables below:

```
spikes/plugins/run.sh
```

## Recommendation

**Plugins are JavaScript or TypeScript, run by QuickJS, each in a sandboxed process of its own.** One runtime, one
API. A plugin returns a description of its interface, the shell draws it, and every request to the outside goes
through the shell, which checks it against the plugin's manifest.

What decided it:

* **Memory does not separate the candidates.** Ten QuickJS plugins in ten processes take 6.8 MB together. Ten Rust
  plugins compiled to WebAssembly take 5.7 MB. GNOME Shell takes 694 MB.
* **Neither does speed.** An update costs a QuickJS plugin 23 to 59 µs over two runs and a compiled WebAssembly one
  11 to 18 µs. Both happen once a second, outside the shell.
* **Writing one does.** The JavaScript plugin is a 25-line file that runs as saved. The WebAssembly one needs Rust, a
  target, an SDK and a build.
* **A process per plugin is needed with any engine, and is cheap.** It costs 2.6 MB more than sharing for ten plugins
  (0.44 MB of private memory each). It is the only thing that stops a loop the engine cannot interrupt, and it keeps
  an engine bug from reaching other plugins. With it in place, WebAssembly's stronger isolation has little left to
  add.

What it gives up: plugins cannot draw their own pixels, run shaders, or change parts of the shell nobody made an
extension point for. That is the price of the three promises: a plugin cannot drop a frame, crash the shell or read
what it was not given.

## Measurements

The same plugin was written once in JavaScript (`plugin-js/indicator.js`) and once in Rust
(`plugin-rs/src/indicator.rs`): a panel item whose label changes each second, a popup with a toggle and a list, and
one D-Bus request answered later. A fake shell (`shell/`) keeps the tree, applies the changes and answers the requests
over a socket. Everything below includes the sandbox.

Taken on the skaibox (x86-64, 4 KB pages, Linux 7.0) in the `dwerg-dev` container, on 2026-12-24. The host was busy
(load around 60 on 16 cores), so wall times are the tenth percentile of the runs and the per-event processor times are
high for this machine and move by a factor of two between runs. Sizes and memory stayed within 10 %.

### Size and start

| Candidate | Engine adds | Plugin file | First start | of which processor | Next plugin, same process |
| --- | --- | --- | --- | --- | --- |
| JS, QuickJS | 1.46 MB | 0.7 KB | 4.4 ms | 2.6 ms | 1.0 ms |
| Rust, Wasmtime, compiled ahead | 1.07 MB | 317.8 KB | 4.2 ms | 1.6 ms | 0.4 ms |
| Rust, Wasmtime, Pulley interpreter | 1.07 MB | 362.6 KB | 5.5 ms | 2.0 ms | 0.7 ms |
| Rust, Wasmtime, compiled at load | 10.89 MB | 98.1 KB | 121.5 ms | 96.9 ms | 96.3 ms |
| Rust, Wasmi | 1.24 MB | 94.5 KB | 3.9 ms | 2.8 ms | 2.0 ms |
| JS in a component, Wasmtime, compiled ahead | 1.07 MB | 3669.6 KB | 5.9 ms | 3.6 ms | 1.8 ms |
| JS in a component, Pulley | 1.07 MB | 3012.0 KB | 22.0 ms | 13.6 ms | 10.8 ms |
| Rust, own process | 0.00 MB | 380.9 KB | 1.4 ms | 1.0 ms | does not apply |

"Engine adds" is the stripped runner minus the same runner without an engine. The rows compiled ahead leave out the
compiler, which then has to exist somewhere on the machine: that is the 11 MB in the "compiled at load" row.

### Memory

`Pss + SwapPss`, as in `docs/VISION.md`, after a minute's worth of updates and one opened popup. "Each further" is
private memory per process, which is what a plugin really costs once the first one runs.

| Candidate | 1 plugin | 10 in one process | each further | 10 processes | each further | each further, 16 KB pages | page tables each |
| --- | --- | --- | --- | --- | --- | --- | --- |
| JS, QuickJS | 2.21 MB | 4.23 MB | 0.22 MB | 6.79 MB | 0.44 MB | 0.55 MB | 0.05 MB |
| Rust, Wasmtime, compiled ahead | 2.03 MB | 3.05 MB | 0.11 MB | 5.67 MB | 0.35 MB | 0.53 MB | 0.06 MB |
| Rust, Wasmtime, Pulley interpreter | 2.10 MB | 3.10 MB | 0.11 MB | 5.77 MB | 0.36 MB | 0.57 MB | 0.07 MB |
| Rust, Wasmtime, compiled at load | 13.34 MB | 17.77 MB | 0.49 MB | 61.20 MB | 5.24 MB | 5.52 MB | 0.09 MB |
| Rust, Wasmi | 2.25 MB | 5.37 MB | 0.35 MB | 8.58 MB | 0.66 MB | 0.82 MB | 0.06 MB |
| JS in a component, Wasmtime, compiled ahead | 4.93 MB | 9.44 MB | 0.50 MB | 12.66 MB | 0.81 MB | 0.99 MB | 0.07 MB |
| JS in a component, Pulley | 4.23 MB | 8.94 MB | 0.52 MB | 12.10 MB | 0.82 MB | 1.03 MB | 0.07 MB |
| Rust, own process | 0.50 MB | does not apply | does not apply | 2.21 MB | 0.14 MB | 0.24 MB | 0.05 MB |

"16 KB pages" counts the 16 KB blocks that hold at least one private page. It estimates the MacBook, whose kernel uses
16 KB pages. It was not measured there.

### An update and a click

Processor time per event, both sides of the socket.

| Candidate | Update: plugin | Update: shell | Update: round trip | Click: plugin | Click: shell | Click: round trip |
| --- | --- | --- | --- | --- | --- | --- |
| JS, QuickJS | 23 µs | 19 µs | 29 µs | 28 µs | 18 µs | 30 µs |
| Rust, Wasmtime, compiled ahead | 11 µs | 30 µs | 31 µs | 16 µs | 33 µs | 31 µs |
| Rust, Wasmtime, Pulley interpreter | 55 µs | 27 µs | 44 µs | 163 µs | 66 µs | 83 µs |
| Rust, Wasmtime, compiled at load | 12 µs | 28 µs | 29 µs | 13 µs | 25 µs | 22 µs |
| Rust, Wasmi | 19 µs | 15 µs | 31 µs | 55 µs | 27 µs | 35 µs |
| JS in a component, Wasmtime, compiled ahead | 123 µs | 42 µs | 78 µs | 127 µs | 33 µs | 82 µs |
| JS in a component, Pulley | 3082 µs | 73 µs | 2293 µs | 4245 µs | 79 µs | 2847 µs |
| Rust, own process | 7 µs | 19 µs | 18 µs | 9 µs | 23 µs | 21 µs |

### Hostile plugins

`shell/tests/hostile.rs`, 51 tests, all passing. In each one the hostile plugin sits beside the well-behaved one while
the shell runs at 120 frames a second, and no frame may cost the shell more than 4 ms of processor time.

| Attack | QuickJS | Wasmtime, Pulley | Wasmi | Native process |
| --- | --- | --- | --- | --- |
| Endless loop, at start or in a click | stopped after 100 ms of processor time | the same | stopped by fuel, which counts instructions and not time | killed after 1 s |
| Endless promise chain, catastrophic regular expression | stopped after 100 ms | does not apply | does not apply | does not apply |
| Endless loop inside a built-in function | **cannot be interrupted**: killed after 1 s | does not apply | does not apply | does not apply |
| 1 GB at once, or 64 MB again and again | stopped at 32 MB | the same | the same | killed by its limit |
| Exception, panic | stopped, with the message | the same | the same | process ends, no message |
| Endless recursion | stopped | the same | the same | process ends |
| 5,000 elements, 1,000 requests at once | refused | refused | refused | refused by the shell, killed |
| A D-Bus name outside the manifest | refused | refused | refused | refused |

Two results shaped the design:

* **QuickJS does not poll for interruption inside some built-ins.** `Array.prototype.reverse.call({length: 2 ** 53 -
  1})` ran until it was killed; so did a `join` and a substring search over large strings. In a shared process that
  takes every plugin down, so plugins do not share one.
* **A message is capped at 64 KB.** At 256 KB, decoding one cost the shell a frame of 8.8 ms on the busy host. The
  real shell should also decode off its main thread.

A third set of tests asks what code could do after taking over the engine itself. A QuickJS runner could not read a
file outside the plugin's folder, write one, open a TCP or Unix socket, start a program, or map writable code. The
compiled Wasmtime runner fails the last of these, since it has to map machine code.

An idle plugin uses no processor time: a test checks that for every candidate.

### What the author needs

| | JavaScript | Rust to WebAssembly | JavaScript to WebAssembly | Rust program |
| --- | --- | --- | --- | --- |
| The plugin's own code | 25 lines | 59 lines | 25 lines | 59 lines |
| Tools | a text editor | rustup, a wasm target, the SDK crate | componentize-qjs, the WIT files | rustup, one build per processor |
| From saving to seeing it | reload | compile, then compile ahead | snapshot, then compile ahead | compile |
| What a reviewer reads | the file that runs | source that may not match the binary | the same | the same |

## Why not the others

* **WebAssembly components, Wasmtime.** The closest second, and what Kopuz uses. It is a little smaller and faster
  than QuickJS and it can always be interrupted. Against it: authors need a toolchain; WIT has no recursive types, so
  a tree has to be flattened by hand; the compiled file belongs to one Wasmtime version and one processor, so every
  Dwerg update that moves Wasmtime recompiles every plugin with a compiler that adds 11 MB. Kopuz plugins do long
  downloads and binary protocols, where that pays. A panel item does not.
* **JavaScript inside a component.** Works, and each plugin then carries its own QuickJS: 1 MB per plugin for a 0.7 KB
  script, more memory, slower.
* **Wasmi.** An interpreter without the component model, so strings and trees need an ABI of our own. It takes more
  memory than Wasmtime's own interpreter, Pulley, and is no smaller.
* **Rust programs over a socket.** The least memory by far. But the user would run a stranger's machine code, built
  per processor, that nobody can review, and its limits are all or nothing.
* **Rust dynamic libraries.** Not measured, because they fail the requirements before any number: they run inside the
  shell, so a panic, a loop or a stray pointer is the shell's, and Rust has no stable ABI, so each release breaks them
  the way GNOME's do.

**Safety of the engine itself.** QuickJS is C and has had memory bugs: `quickjs-ng` lists one critical and five high
advisories for 2026. Wasmtime is Rust and lists seven critical and seven high for the same year (both from GitHub's
advisory lists, read on 2026-12-24). Neither can be the only wall. The process is the wall: taking over the engine
gives an attacker a process that holds one plugin's data and can only ask the shell for what that plugin was already
granted.

**What would change this.** An extension point that needs heavy computation on every frame. The first answer is a
built-in source for it (audio levels, for example), and only then a second runtime.

## Design

### Processes

```
dwerg-comp <- role protocol -> dwerg-shell <- socket, one per plugin -> dwerg-plugin-host (weather)
                                  |                                  -> dwerg-plugin-host (calendar-reminders)
                                  +- the only one with network, D-Bus, files
```

* `dwerg-plugin-host` is one small binary: QuickJS, the `dwerg` module and the sandbox. The shell starts one per
  enabled plugin and passes a socket as standard input. With no plugin on, nothing runs.
* The compositor never talks to a plugin. Whatever concerns windows and keys reaches it from the shell as data.
* `dwerg-plugin-api` holds the wire types, the tree, the diff and the manifest, for both sides. The TypeScript
  declarations are generated from it.
* The sandbox: Landlock leaves read access to the plugin's own folder and nothing else, seccomp leaves 34 system
  calls, none of which opens a socket or starts a program or thread. It closes before the plugin's first line runs.

### Manifest and permissions

`plugin.toml`, next to the script:

```toml
id = "dev.example.weather"
name = "Weather"
version = "1.2.0"
api = 1
main = "main.js"

[permissions]
network = ["api.open-meteo.com"]
location = "city"

[[panel]]
id = "now"
beside = "clock"

[[setting]]
id = "unit"
type = "choice"
label = "Unit"
options = { c = "Celsius", f = "Fahrenheit" }
default = "c"
```

Extension points are declared here and not in code, so the shell knows them before the plugin runs, and Settings can
list them for a plugin that is off. An unknown key is an error.

| Permission | Gives | Checked by |
| --- | --- | --- |
| `network = [hosts]` | `fetch` over HTTPS to these hosts, redirects included. Private addresses only when named | shell |
| `dbus = [name, path, members]` | calls and signals of exactly these | shell |
| `media` | players, their state and controls, audio levels | shell |
| `windows = "read"` or `"control"` | titles and app ids; also focus, move, close | shell, compositor |
| `notifications = "read"` | text of notifications | shell |
| `clipboard = "write"` | putting text there. Reading is not offered | shell |
| `location = "city"` or `"exact"` | rounded or exact position | shell |
| `inhibit` | keeping the machine awake, always visible in quick settings | shell |
| `search` | what the user types in the overview | shell |

A plugin always has its own storage (5 MB), its settings, the time, the locale and the theme's tokens.

**D-Bus is the hole to watch.** Calling `StartTransientUnit` on `org.freedesktop.systemd1` runs any program, and
`org.freedesktop.secrets` hands out passwords. The shell keeps a list of names no manifest can ask for, and a manifest
has to name members, not only services.

### Extension points

| | A plugin supplies | Kept safe by |
| --- | --- | --- |
| Panel item | a tree one line high | shell draws it, width capped, overflow goes to a menu |
| Quick settings tile | icon, label, state, an optional submenu tree | shell draws it |
| Popup | a tree | size from its content, up to a maximum; the compositor moves it |
| Search provider | results for a query | 150 ms to be in the first list, later ones are added below. Never waited for |
| Window rules | match and action, as data | evaluated by the compositor without calling the plugin |
| Zones for tiling | named rectangles, as data | the compositor snaps to them |
| Overview | badges and extra actions per window or app, as data | shell draws them |
| Key bindings | an id, a label and a default in the manifest | the compositor binds them. A taken key stays unbound, the user picks another |
| Notification filters | match and action (silence, hide, keep), as data | evaluated by the shell with a linear-time regex |
| Theme | colours, radius, icons, wallpaper, as data | no code, so no process |
| Background work | `every`, `at`, `when` online, unlocked or resumed | the shell owns the timers |

**Data instead of callbacks** is the rule wherever the answer is needed within a frame. A plugin that has to be asked
"where does this window go" can make a window late. A plugin that has said it beforehand cannot.

**Not extension points:**

* **Compositor effects and shaders.** A shader with an endless loop hangs the GPU, and the reset takes every app's
  graphics with it. No sandbox around the plugin helps. Materials are the compositor's; a theme picks their values.
* **Layouts as code.** The compositor would wait for the plugin or place the window twice. Zones cover the common
  case. Whole layouts are core.
* **Replacing parts of the shell.** The dock, the overview and the lock screen have settings, not hooks. The lock
  screen and the greeter load no plugins at all.

### The interface tree and GPUI

`panel()` and `popup()` return the whole tree. The host compares it with the last one and sends the difference. The
shell applies that to its copy and marks one GPUI entity as changed.

| Element | Becomes |
| --- | --- |
| `row`, `column`, `grid`, `scroll`, `separator` | `div` with the shell's spacing |
| `label`, `icon`, `image`, `badge`, `progress` | text, a themed icon, a picture from a file, response or icon name |
| `button`, `toggle`, `slider`, `choice`, `entry` | the shell's own controls with their focus, keys and motion |
| `list` | a virtual list, only visible rows are built |
| `levels`, `chart` | drawn by the shell. `levels` follows an audio source without calling the plugin |
| `menu` | the shell's menu |

* **Each surface of a plugin is a cached GPUI view of its own.** A changed label redraws that view and leaves the
  panel alone.
* **Meaning, not looks.** Elements take a role (`title`, `dim`, `accent`, `warning`) and never a colour, a font or a
  size in pixels. That is what keeps a plugin right in dark mode, in another theme and in the next release.
* **`entry` keeps its text in the shell** and reports changes, so typing never waits for a plugin and input methods
  work.
* **Motion belongs to the shell.** Rows that appear, a changed number, an opened submenu: the element decides.
* **Keys** in lists keep rows, focus and scroll position when the order changes.
* **Accessibility** comes with the element. A button with only an icon needs a label, and the shell refuses one
  without.
* **One event at a time.** The shell sends the next one after the answer to the last and drops extra timer ticks, so a
  slow plugin costs a short queue.
* **A click carries the version of the tree it was made on.** The host keeps the handlers of the last two versions.
  The spike does not do this: there, a click that crosses an update can reach the wrong handler.

### A plugin

The one that proves the API first: weather. A sketch of the final API, not run.

```js
import {panel, popup, fetch, location, settings, every, icon, label, row, list} from "dwerg";

let hours = [];

const refresh = async () => {
  const {lat, lon} = await location();
  const url = `https://api.open-meteo.com/v1/forecast?latitude=${lat}&longitude=${lon}` +
    `&hourly=temperature_2m,weather_code&forecast_hours=24&temperature_unit=${settings.unit === "f" ? "fahrenheit" : "celsius"}`;
  const {hourly} = await (await fetch(url)).json();
  hours = hourly.time.map((time, i) => ({time, degrees: hourly.temperature_2m[i], code: hourly.weather_code[i]}));
};

every("30 min", refresh, {now: true, online: true});

panel("now", () => hours[0] && row(icon(symbol(hours[0].code)), label(`${Math.round(hours[0].degrees)}°`)));
popup("now", () => list(hours, hour => row(label(hour.time.slice(11)), icon(symbol(hour.code)), label(`${hour.degrees}°`))));

const symbol = code => (code < 3 ? "weather-clear-symbolic" : code < 60 ? "weather-overcast-symbolic" : "weather-showers-symbolic");
```

It covers a bar item, a popup, a timer, the network, a setting and a permission. `calendar-reminders`, the next on
`docs/research/owner-setup.md`, adds D-Bus signals.

### Life of a plugin

1. **Enable.** The user sees the permissions in words and agrees. The shell starts a host, sends the script and
   settings.
2. **Run.** The first tree puts the item in the bar. Until then there is no gap and no spinner.
3. **Rest.** Timers stop while the screen is locked or off, unless the manifest says `background = true`. A plugin
   that is not doing anything sleeps in `read`.
4. **Reload.** A new process starts beside the old one, and takes its place at its first tree. A script that fails to
   start leaves the old one running. State that has to survive goes in `storage`. `dwerg plugin dev .` does this on
   every save and prints the log.
5. **Disable.** The process is killed. There is no clean-up code to get wrong, since everything the plugin had was the
   shell's: items, timers, rules, keys, inhibitors.

The shell holds the enabled list, so a shell crash restarts the plugins with it. After three crashes in a minute it
starts without them, as `docs/ARCHITECTURE.md` has it.

### Versions

* `api = 1` is a whole number. Within it things are only added. A plugin asks `"chart" in dwerg` for something newer.
* A script has no ABI. What ties it to Dwerg is the `dwerg` module, and that ships with Dwerg. When 2 comes, module 1
  stays as a translation in JavaScript, about 60 lines in the spike. Zed, whose extensions are components, keeps ten
  WIT versions side by side for the same promise.
* The wire between shell and host is private. Both come from one package.
* Every published plugin is started against a new release in CI, headless, and has to produce its first tree.

### Limits, and what the user sees

| Limit | Value | In the spike |
| --- | --- | --- |
| Processor time per event | 100 ms, measured as processor time so that a busy machine stops nobody | yes |
| Processor time per event, from outside | 1 s, or 10 s without any answer, then killed | yes |
| Memory | 32 MB in the engine | yes |
| Elements in a tree, bytes in a message, requests per answer | 1,000, 64 KB, 64 | yes |
| Memory of the process | 64 MB, a cgroup limit for what the engine does not count | no |
| Share of a processor over ten minutes | 1 %, shown in Settings with its battery use, not stopped | no |

A stopped plugin keeps its place in the bar with its icon dimmed. Clicking it shows one sentence and three buttons:
"Weather stopped. It used too much processor time." **Restart**, **Turn off**, **Details**. Details has the message,
the line in the script and a button that copies both. The shell restarts it by itself first, after 1, 5 and 25
seconds, and only then shows this. No notification: a broken plugin should not interrupt twice.

### What the spike leaves open

A security review of the spike found gaps that the 51 tests do not cover. The first four matter once a plugin has
taken over the engine or keeps within each single limit, and all of them are requirements for the real host. Each one
gets a hostile test.

* **The sandbox must fail closed.** Landlock's default is best effort: on a kernel that lacks a rule the spike starts
  anyway, with less protection and no error. The host requires every rule and refuses to run plugins otherwise.
* **`prlimit64` reaches other processes.** Landlock does not cover it, so a captured runner could lower the limits of
  the shell or the compositor. Seccomp allows it only for the caller itself and only to read. `tgkill` is allowed only
  within the runner's own process, and `openat` only for reading.
* **Replies are not bounded.** A plugin receives one reply per event but may answer it with 64 new requests, so the
  shell's queue grows without end. The shell counts requests in flight per plugin and stops the plugin over the limit.
  Names, paths and members have a maximum length.
* **The shell accepts an answer it did not ask for.** That resets the watchdog, also for a plugin that was stopped. An
  unasked message ends the runner, a stopped plugin's process ends with it, and the shell's outgoing buffer is capped.
* **The runner does not check the size of its answer.** The shell then kills it with a message that names no cause. The
  runner measures the encoded answer first and reports the limit, with the reason cut to a fixed length.
* **The tree has a depth limit** as well as an element limit, checked before anything recurses over it.

The review's note on Wasm memories does not apply: that runner was not chosen. The 64 MB limit on the process covers
the same case for QuickJS.

### Settings

A plugin declares settings in the manifest (`switch`, `choice`, `number`, `text`, `secret`, `key`, `list`) and never
draws a settings page. The Settings app builds one from the manifest, with the permissions, the resource use and the
off switch on the same page. Values live in `~/.config/dwerg/plugins/<id>.toml`, except secrets, which go to the
keyring. A change reaches the running plugin as an event.

### Install and distribution

* **The unit** is a folder with `plugin.toml`, scripts and icons, packed as a `.dwergplugin` archive. TypeScript is
  turned into JavaScript by `dwerg plugin pack`.
* **Source only.** QuickJS can load bytecode, and its bytecode reader has had overflows (CVE-2025-46687,
  CVE-2025-46688). The host refuses bytecode, and the archive has to be readable by a reviewer: no minified files.
* **The index** is a git repository with one file per plugin: address, version, SHA-256, permissions. A pull request
  adds or updates one, CI starts it headless and takes the screenshot. The Kopuz marketplace works this way.
* **Install** from Settings, from a file, or from a package in `/usr/share/dwerg/plugins`, so that fspec and
  distributions can ship them. From a file it is marked as not reviewed.
* **Updates** are automatic until one asks for a new permission. Then the old version keeps running until the user
  agrees.

## Tested against real extensions

What each one touches was read from its source on 2026-12-24.

| Extension | Verdict |
| --- | --- |
| weather | **Plugin**, the first one |
| caffeine | Could be a plugin. Core by the owner's decision |
| GSConnect | **A service plus a plugin** for its face |
| now-playing | Core. As a plugin: most of it, without the parts that make it special |
| clipboard-indicator | **Core.** Not possible as a plugin, on purpose |
| tiling-assistant | **Core.** Custom zones can come from a plugin |
| dash-to-dock | **Core** |
| blur-my-shell | **Core** |

**Weather indicator.** Above. Complete within the API.

**Caffeine.** It inhibits idle through the session manager, watches for fullscreen windows and chosen apps, and adds a
quick settings menu with timers and a shortcut. As a plugin: `inhibit`, `windows = "read"`, a tile with a submenu, a
key binding, `at` for the timer. Nothing is missing. It is core because everyone wants it and the inhibitor list lives
there anyway.

**GSConnect.** 40,000 lines, most of them a daemon with sockets, Bluetooth, TLS pairing, file transfer and SMS. The
daemon already runs outside GNOME Shell and offers itself over D-Bus. It stays a program, installed by the package
manager. The plugin is what is left: a tile per device with battery and actions, through `dbus`. Two parts need more.
Notification mirroring reads all notifications (`notifications = "read"`, a loud permission). Clipboard sync needs to
read the clipboard, which no plugin gets, so the daemon uses the compositor's data-control protocol like any other
program the user installed.

**Now Playing.** Built into the shell by the owner's decision, so this only asks what a third party could make. Cover,
title, controls, seek bar, the list of players and likes: `media`, `network` for covers, a popup. The spectrum works
as a `levels` element, which the shell draws from its own audio source. Sending it through the plugin at 30 Hz would
be affordable (0.1 to 0.3 % of a processor core at the costs above), but the plugin would have to hear all audio.
Missing: moving covers (a video decoder), the slot split around the notch with the title sliding out under it, the
colour taken from the cover, and Kopuz's gRPC stream, which would have to become D-Bus. The API takes two things from
this: `levels`, and an `accent` that a surface can take from one of its images.

**Clipboard Indicator.** A history means reading every copy, passwords included, and a paste into the focused window.
Any plugin that may do that can take everything the user copies and, with `network`, send it. There is no wording that
makes that a fair question in a dialog. The core has the history. A plugin can add actions on an entry the user picks:
that hands over one entry at a time.

**Tiling Assistant.** Grabs, snap previews, resizing neighbours together and the popup that fills the other half all
happen during a drag, on every frame, inside the compositor. A plugin would be asked where the window goes 120 times a
second. The core tiles. A plugin can supply zones and rules, and with `windows = "control"` arrange windows on a key
press.

**Dash to Dock.** It takes the overview's dash, reserves screen edge, hides from windows, reacts to drags and shows
previews. It is a second home for shell parts, not an addition to them. The core has a dock with settings for edge,
size and hiding. A plugin can give an app a badge or progress through the overview's data.

**Blur my Shell.** Shaders over other parts' actors. There is nothing to extend: the material behind each surface is
the compositor's, with a strength setting, and a theme can choose it.

## Risks

1. **Nothing was run on ARM.** The MacBook has 16 KB pages, a different system call list and another libc build. The
   16 KB column is an estimate from x86-64. Measure there (`build.sh` fetches an x86-64 tool) before the host is
   called done.
2. **The shell becomes the broker.** Its HTTP and D-Bus checks are now security code, and every plugin leans on them.
   The spike fakes both. They belong in one small module with tests of their own, redirects and private addresses
   first.
3. **The spike shares one plugin folder** between runners, so its file rule is wider than the design's.
4. **QuickJS updates matter.** Dwerg has to ship a fixed engine soon after an advisory, which `cargo audit` in CI has
   to say.
5. **People will ask for monkeypatching.** The answer is a new extension point or a core feature. If the answer is too
   often "no", plugins will not replace extensions.
