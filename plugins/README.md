# Panel plugins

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

```sh
dwerg-plugin disable greeting
dwerg-plugin remove greeting
```

Each folder contains [manifest.toml](greeting/manifest.toml) with a unique ID, a name and a version,
and [main.js](greeting/main.js) with a synchronous `panel()` function. Return a single line of up to
32 characters. An empty string hides the label. The source must be UTF-8 and at most 64 KiB.

Dwerg starts a separate QuickJS process on load and on changes. The process exits after returning
its label. It has no network, file or desktop access. The host requires Landlock ABI 6 and seccomp.
A failed or timed-out plugin leaves its place empty. The shell's `--no-plugins` option starts without
reading plugins. This first API supports text labels only.
