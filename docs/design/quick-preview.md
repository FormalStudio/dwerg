# Quick preview

Space on a file shows it large, and Space again puts it back. It grows out of its icon and returns into it. In Trove, in the overview's search, in file dialogs and in GTK's file manager.
Package 3L, with parts in Trove and NativeDesktop.

## In short

* **One viewer for everybody: Trove, started as `trove --preview`.** It is NativeDesktop's `nd::preview` in a window, with a bus name. It is started over D-Bus by the first Space and ends 30 s after the last one, so at rest it takes nothing.
* **What shows and reads files is NativeDesktop's:** `nd::preview` draws, `nd-preview` reads, `nd-helper` holds the reader in a sandbox. Trove and Dwerg have nothing of their own beside them.
* **`nd::system::quick_look` keeps its form** and reaches that viewer on Linux. An app that calls it on the Mac today gets it here without a change.
* **Nautilus finds it too,** because the viewer also answers under the name of GNOME's previewer. Only in a Dwerg session: under GNOME that name stays with GNOME's own.
* **The picture moves before the viewer is there.** The compositor lifts the icon in the frame after the key, out of the picture the app has already given it. The viewer's window grows out of it when it comes.
* **A file is read where it can do no harm:** in a process that has the one open file, no other files, no network and a limit on memory and time. Film and sound are the exception, [see below](#sound-and-film).

## What was read

| Fact | Where |
| --- | --- |
| Nautilus calls `org.gnome.NautilusPreviewer`, interface `org.gnome.NautilusPreviewer2`: `ShowFile(uri, window handle, close if already shown, activation token)`, `Close`, and hears `SelectionEvent` for the arrow keys | [interface](https://gitlab.gnome.org/GNOME/sushi/-/blob/master/data/org.gnome.NautilusPreviewer2.xml), [caller](https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-previewer.c) |
| GNOME's previewer is started over D-Bus and ends after 12 s without use | [source](https://gitlab.gnome.org/GNOME/sushi/-/blob/master/src/core/main.js) |
| GTK's file dialog never calls it | [source](https://gitlab.gnome.org/GNOME/gtk/-/blob/main/gtk/gtkfilechooserwidget.c) |
| `$XDG_RUNTIME_DIR/dbus-1/services` is looked in before all other folders for services of the session | `dbus-daemon(1)`, "Session bus", and [dbus-broker's launcher](https://github.com/bus1/dbus-broker/blob/main/src/launch/launcher.c) |
| glycin reads each picture in a process under `bwrap`, and can go on without the sandbox where `bwrap` is forbidden | [source](https://gitlab.gnome.org/GNOME/glycin/-/blob/main/glycin-core/src/sandbox.rs) |
| Ubuntu forbids user namespaces, which `bwrap` needs, to programs without a profile | [release notes](https://documentation.ubuntu.com/release-notes/24.04/) |
| NativeDesktop has the view, the readers and the sandboxed helper on its main branch, for Linux, macOS and Windows | its guide `docs/content/guides/preview.md`, `crates/nd/src/preview`, `nd-preview`, `nd-helper`, at `e294754f` |
| Trove reads pictures, text, folders and archives in its own process, and starts other programs' thumbnailers without a sandbox | `trove-preview`, at the commit in its checkout on 24 December 2026 |

## What the user does

| Key or gesture | |
| --- | --- |
| Space on a selected file | opens the preview; Space or Escape closes it |
| Arrow keys | the next file of the folder or of the selection. The selection in the window behind goes along |
| Enter | opens the file in its app, and the preview closes |
| Plus, minus, 0, 1; pinch; Ctrl and the wheel; double click | zoom, about the pointer |
| Page Up, Page Down, Home, End, wheel | pages of a document, lines of a text |
| P or K; Shift and the arrows; M | play and pause; 5 s back or forward, louder or quieter; mute |
| Two fingers to the side | the next file, as with an arrow |
| Drag from the preview | the file, as from its folder ([drag-and-drop.md](drag-and-drop.md)). `nd::preview` does not have this yet |
| F, F11 | the whole screen |
| Click elsewhere | the preview stays. It is a window, and can be put beside another to compare |

The keys are `nd::preview`'s, the same in every app that uses it. Each file replaces the last one in the same window. A second window opens only from the menu, "Keep This One Open".

**Along the lower edge:** name, kind, size, and for pictures the dimensions. "Open With" and the button to open it. Nothing else: this is for looking.

### Where it works

| Place | |
| --- | --- |
| Trove: list, grid, columns, search | yes. Its own window of today goes: the viewer comes with Trove, so it is there on every desktop |
| Trove's file dialog, which all apps with the portal get | yes, by the same call. The preview belongs to the dialog and closes with it |
| Overview, search results | Space, once a result has the focus (Down or Tab). While the entry has it, Space is a space. The preview lies over the overview; Enter opens the file and leaves the overview |
| Nautilus and what uses its previewer | yes, without the icon's motion |
| An app's own file dialog that does not use the portal | no. GTK's has no call for it |
| Trash | yes, from where the file lies now |
| A file on the desktop's dock, "recent files" of an app | no: those are menus |
| Clipboard history (4C), a screenshot's banner | they show the thing itself already |
| **During a drag** | no. Space opens the folder under the pointer then, which is what helps while carrying something |

### What is shown

| File | Shown | Read by |
| --- | --- | --- |
| Picture, SVG, the JPEG inside a raw file | scaled to the window, sharp again when zoomed. Moving pictures move | the helper |
| PDF | pages, one below another | the helper |
| Text, code | the first 512 KB, 10,000 lines, with colours | the helper |
| Markdown; CSV and TSV | set as a page; as a table. Both with a switch to the source | the helper |
| Audio | cover, title, a player | tags and cover the helper, [the sound not](#sound-and-film) |
| Film | plays, with sound, from the start | [the same](#sound-and-film) |
| Archive | the names in it | the helper |
| Folder | number of things and size, as facts, counted while it is open | the viewer. It opens no file |
| Font | its letters | the helper |
| Everything else | the icon, name, kind and size, large | nobody |

Formats and limits are `nd-preview`'s, and its guide has the full list. What is missing there is added there.

**Not there yet:** the window opens at the right size: the viewer gives `Item::pixels` where the size is known. The icon's own picture is the item's `stand_in`, large and soft, until the file is read.
**Cannot be read:** icon, facts and `nd`'s own words for the reason, such as "This file is damaged".
**Large or far away:** a file over 200 MB, or one on a network mount over 16 MB, shows icon and facts and a button, "Load Preview": the viewer leaves the item's content `Absent` and adds the action. Films are read as they play, at any size.
**Changed while open:** it is read again (`Preview::reload`). **Deleted:** the preview closes, to the place the file had.

## The motion

It uses what [drag-and-drop.md](drag-and-drop.md) has: a thing is lifted out of its place, carried, and set down. Here it is carried nowhere and grows instead.

| Time | On the screen |
| --- | --- |
| The frame after the key | the icon lifts from its place: the drag's lift, with its shadow. The place it leaves stays as it is and is not dimmed, for the file has not gone anywhere |
| Until the viewer's first picture | the lifted icon stays there |
| Then | it grows to the window's rectangle by the spring `move`, and its picture changes into the window's in the first third of the way |
| Space again | the window shrinks into the icon's place, wherever that is by now, and is set down |
| Space in the middle | it turns round from where it is, with its speed |
| No picture within 1.5 s | the icon is set down again. A window that comes later opens as any window does |
| Icon scrolled out of view, folder changed, window minimised | the preview closes as a dialog closes |
| The next file, by arrow | no flight. The new one slides in beside the old, as `nd::preview` does it, and the window keeps its size |
| Reduced motion | no travel. The window fades in and out |

The icon's picture is the app's own: the compositor cuts it out of the surface that is on the screen. So there is no wait, and it fits to the pixel.

## The parts

| Part | Where | Owner |
| --- | --- | --- |
| What is shown: window, keys, zoom, player, readers, sandbox | `nd::preview`, `nd-preview`, `nd-helper` | NativeDesktop |
| The viewer as a program: bus names, the list of files, the folder's facts, the end after 30 s | Trove, `trove --preview` | Trove's work list |
| The call and the origin | `nd::system::quick_look`, `nd-gpui` | NativeDesktop's work list |
| Lift, growth, return | `crates/dwerg-comp/src/preview` | 3L |
| The protocol for the origin | `protocol/dwerg-open-origin-v1.xml` | asked of the core owner by 3L |
| Space on a search result | `crates/dwerg-shell/src/results` | 3C calls, 3L has `preview.rs` in the shell |
| The name of GNOME's previewer, for this session | `crates/dwerg-session` writes the service file | 2E, asked by 3L |

**Why Trove, and not a program of Dwerg's:** little is left to do beside `nd::preview`, and what is left (folders, "Open With", the trash) Trove has. Without Trove installed `quick_look` opens `nd::preview` in the app itself, if the app has that feature, and answers `false` otherwise.

**Why a process of its own, and not the running Trove:** a dialog, the overview and Nautilus need it when no Trove window is open. A file that brings the viewer down takes no folder window with it.

### The bus

Name `org.dwerg.FilePreview`, path `/org/dwerg/FilePreview`, started by D-Bus. The service file comes with Trove's package.

```
org.dwerg.FilePreview1
  Show(as uris, u index, s parent, a{sv} options)   parent: "wayland:<handle>", as the portals have it
                                                    options: "activation-token" s, "from" s ("folder", "selection"),
                                                    "keep-open" b
  Close()
  signals to the caller only:
    Moved(u index)     the selection should follow
    Closed(s reason)   "user", "opened", "caller-gone", "replaced", "failed"
```

* `Show` while it is open shows the new files in the same window. The same file again closes it, which makes Space a switch for callers that do not follow its state. A caller that does says `keep-open`, and the same file changes nothing. `nd` does.
* Another caller's `Show` takes the viewer over. The one before hears `Closed("replaced")`, and its `Close` closes nothing any more.
* The caller leaves the bus: the preview closes. It was the caller's.
* At most 10,000 uris, only `file:`. Everything else is refused.
* It is no way to see a file one may not: the viewer runs as the user, shows it to the user, and says nothing about it to the caller.

**GNOME's interface,** by the same process: name `org.gnome.NautilusPreviewer`, `ShowFile` with its four arguments, `Close`, the properties `Visible` and `ParentHandle`, and `SelectionEvent` when an arrow is pressed. Nautilus then sends the next file.
Two programs cannot install a service file for one name. So `dwerg-session` writes one into `$XDG_RUNTIME_DIR/dbus-1/services` at the start, asks the bus to read its files again (`ReloadConfig`), and takes it away at the end. Sushi stays installed and works under GNOME.

### Where it grows from

`dwerg_open_origin_v1`, open to every app. The *caller* uses it, since only that knows where the icon is:

```xml
<request name="get_origin">            <!-- on the manager -->
  <arg name="id" type="new_id" interface="dwerg_open_origin_v1"/>
  <arg name="surface" type="object" interface="wl_surface"/>
  <arg name="token" type="string"/>     <!-- from xdg_activation_v1, which goes to the viewer too -->
</request>

<request name="set_rectangle"> x y width height radius </request>   <!-- in the surface; again when it moves -->
<request name="unset"/>                                              <!-- it cannot be seen now -->
<event name="done"/>                                                 <!-- the window has gone, or never came -->
```

* The window that is activated with that token is the one that grows out of it. The viewer needs nothing for it.
* The token has to come from a press or a key in that surface, or nothing is lifted. The rectangle is cut to what can be seen of the surface. So no app can let something appear out of another one.
* On other desktops the global is missing, and the window opens as windows do there.
* Closing asks for no answer: the last rectangle counts.

**In NativeDesktop** `quick_look` stays the call for "show these files as the system does", and `nd::preview` is the view for an app that wants it in its own window. On Linux the first asks the viewer, which is the second. `PreviewItem::source` is the id of an element, and `nd` keeps the rectangle up to date from its layout for as long as the preview is open:

```rust
// Unchanged. On Linux true if `org.dwerg.FilePreview` can be started, or the app has `nd::preview`.
pub fn quick_look(window: WindowId, items: Vec<PreviewItem>, index: usize, cx: &mut App) -> bool;

/// New, on all systems that have the panel. In the viewer these are `preview::Event::{Current, Close}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickLookEvent { Moved { index: usize }, Closed }
pub fn on_quick_look(cx: &mut App, f: impl FnMut(QuickLookEvent, &mut App) + 'static) -> Subscription;
```

Trove passes `source: None` today, so on the Mac it does not zoom out of the icon either. That is one line in Trove.

## Starting fast

The viewer is not kept running. A cold start has to fit under the lift of the icon, about 300 ms on the laptop, and has not been measured. What it rests on:

1. The bus call and the lift happen at the same time. The motion is there in any case.
2. `--preview` opens no folder, no index, no sidebar, and reads no plugin.
3. `nd::preview` reads one file on each side ahead while one is looked at. An arrow then shows the next frame. The viewer hands it only the files near the present one, and the place in the list (`set_place`).
4. The helper is the same executable, started again. Whether it can start before the window does, so that both work at once, is to be tried in NativeDesktop.
5. It ends 30 s after it was closed. People look at several files in a row, and only the first one pays.

If the first measurement is over 400 ms, the first thing to cut is what `nd` does before its first window. Staying in memory is not the answer: it would cost every session 40 MB or more for a key that is pressed now and then.

## Files that want to do harm

A preview opens files the user has not decided to trust. That is the point of it. All of this is `nd-helper`'s and `nd-preview`'s, built and tested there, and Trove gets it by calling `Application::run`:

| | |
| --- | --- |
| A process beside the viewer | the viewer's own executable, started with `--nd-helper`. It gets the file as an open descriptor and answers over a pipe. It ends when the file is no longer looked at |
| What it may do | read that descriptor, use its own memory, end. seccomp has a list of calls with none that opens a path, connects, starts a program or maps code. Landlock gives no rights on top of that. It has almost none of the app's environment |
| If the kernel lacks one | without seccomp it does not serve, so nothing is read. Without Landlock the list of calls holds alone, and it has no call that takes a path |
| Limits | 1 GB of memory, 15 s for a question. Then it is ended, and the preview shows icon, facts and the reason |
| What comes back | pixels in a size that was asked for, or text and lists with a limit. The app checks sizes before it uses them. A picture of more than 256 megapixels is refused |
| In the viewer's own process | the file's name and its first bytes, to tell what it is |
| Thumbnailers of other programs | none are started |
| No network | neither for a Markdown page's pictures nor for an SVG's |
| What is not written | names of files looked at. Not in a log, not in "recent files". This one is the viewer's own duty |

Pictures are read in Rust, SVG by `resvg`, PDF by [hayro](https://github.com/LaurenzV/hayro) (Apache or MIT). AVIF, JPEG XL, 7z and RAR go through the system's libraries, inside the helper. If hayro draws too many of the owner's files wrongly, [pdfium](https://github.com/ajrcarey/pdfium-render) can take its place in `nd-preview`, in the same process and with the same limits. Poppler is GPL and is not linked.

`dwerg-plugin-host` keeps its own sandbox: it runs scripts and has other calls. Nothing is shared between the two.

### Sound and film

**They are not in the sandbox.** The platform's player, GStreamer on Linux, runs in the process that shows the preview, with the user's rights, and a film opens as soon as it is shown. What `nd` does about it:

* A file plays only if it starts as a recording does. A playlist with a film's name does not play, and a local file cannot make the player go to the network.
* GStreamer gets only its plugins for common formats, and no picture larger than 8192 by 4352.

What the viewer adds: it is a process of its own, so a film that brings it down takes no folder window with it. That is no protection of the user's files.

A decoder in the helper, with one device of the GPU and one connection to PipeWire, is **unproven**. The spike belongs to NativeDesktop, since every app with a film gains by it. Until then a film in the preview is as safe as one in a video player, and no safer.

## Settings

None. Nobody asked for one, and the keys are the ones every Mac user knows. Trove's own list of keys has Space, for whoever wants another.

## Budgets and tests

In `budgets/3L.toml`:

| | Budget |
| --- | --- |
| Key to the frame in which the icon lifts | the next frame |
| Memory and wakeups with no preview open, from 30 s after the last | 0, no process |
| Commits of the calling app for the whole motion | 1, 0 if nothing in it changes |
| Frames missed during growth and return | 0 |
| Key to the picture, cold, for a photo of 24 MP | measured first; 500 ms is the aim |
| The next file, read ahead | the next frame |
| Memory of the viewer and its helper with that photo open | 150 MB |
| Copies the compositor makes of the icon | 1, of at most 512 px |

**The desktop,** `tests/desk/preview.rs`, with a scripted caller and a scripted viewer:

* Film strips: opening; closing after the list was scrolled; closing with the icon out of view; Space after 100 ms of opening; a viewer that comes after 50, 400 and 2,000 ms, and never.
* A token from another surface, a used one, a rectangle outside the surface: nothing is lifted, no error.
* The caller killed while it is open. The viewer killed while it grows: the icon is set down.
* Overview: Space in the entry is a letter; on a result it opens over the overview; Enter leaves both.
* Two outputs of scale 1 and 2, the window half on each.

**In Trove:**

* Its own part only: bus names, the caller that goes away, the folder's facts, the end after 30 s. The broken and hostile files, and a helper made to misbehave, are tests of `nd-preview` and `nd-helper`.
* One hostile file through `trove --preview`: the viewer lives, and shows icon and facts. It proves that `Application::run` came first and the helper is really used.
* `ShowFile` as Nautilus sends it, against a recording. In the VM Nautilus itself, with sushi installed beside it, under Dwerg and under GNOME.

**On hardware:** 50 cold starts on the laptop, median and worst.

## Who builds it

| | Waits for |
| --- | --- |
| NativeDesktop: `nd::preview`, `nd-preview`, `nd-helper` | nothing. On its main branch |
| Trove: `--preview` | the two gaps in the [work list](nativedesktop-apps.md#the-work-list-for-nativedesktop). Works on any desktop |
| NativeDesktop: the call on Linux, the event, the origin | the bus interface above |
| **3L:** protocol, motion, the shell's Space, the session's service file | 2Q for the lifted thing, 2C for windows, 3C for results that can have the focus |

**For the design owner:** the look of `nd::preview` is NativeDesktop's, so changes to the lower edge or to a file that cannot be shown are asked for there. Dwerg's own: whether the icon's place gets a sign while the preview is open.

## Left out

| Idea | Why not |
| --- | --- |
| Editing: turning, cropping, signing | an app does that, one Enter away |
| Office documents | no reader with a fitting licence that draws them well. The facts are shown, and a thumbnail if there is one |
| Web pages | a browser in the previewer, with everything that comes with it |
| Preview of an app, a window or a link | the overview shows windows. A link is not a file |
| Reading a file aloud, translating it | not asked for |
| Plugins that add a kind of file | a plugin runs in the shell's world and gets no files. A new kind is added to `nd-preview` |

## Not proven

* The time of a cold start, and with it the 30 s.
* Film and sound in the sandbox. Today they are outside it.
* `nd::preview` and `nd-helper` were read and not run for this page.
* The service file in the runtime folder was read in the sources of both buses and not tried.
