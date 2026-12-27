# Dwerg plugins

Open **Settings → Apps → Plugins → Choose Folder…**. The Dwerg package includes two
folders under `/usr/share/dwerg/examples`. Choose `greeting` for a menu bar label or
`balanced` for a Split layout. Turn on the installed copy, then select **Balanced**
as the layout provider if you chose that example. Changes take effect without logging out.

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
together, including local edits. The plugin keeps its on/off setting. The new folder must have
the same plugin ID and kind. A folder with extra files in the installed copy is left alone.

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
