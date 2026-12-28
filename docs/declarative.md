# Declarative settings

Install Dwerg on the system first, including its session and login services. Settings shows the source of each managed value.
Changing one writes a local override. Choose **Remove My Override** to follow the manager again.
A list replaces the whole list. An empty list hides inherited entries.

## fspec

Copy [dwerg.star](../packaging/fspec/dwerg.star) to your spec. Load it with
`load("//dwerg.star", "dwerg")` and include the following file resource in the user's module.

```python
dwerg({
    "windows.pointer-follows-focus": True,
    "keys.focus-right": ["Super+Right", "Super+l"],
    "keys.lock": ["Super+Ctrl+l"],
    "windows.rule": [{"app": "firefox", "workspace": 1}],
})
```

Use `extra_config` for additional TOML sections. The module owns only `~/.config/dwerg/fspec.toml`.

## Nix Home Manager

Import `inputs.dwerg.homeManagerModules.default` from the flake or import
[home-manager.nix](../packaging/nix/home-manager.nix) directly.

```nix
programs.dwerg = {
  enable = true;
  settings = {
    windows.pointer-follows-focus = true;
    keys.focus-right = [ "Super+Right" "Super+l" ];
    keys.lock = [ "Super+Ctrl+l" ];
    windows.rule = [ { app = "firefox"; workspace = 1; } ];
  };
};
```

An optional `programs.dwerg.package` adds a package to the user profile. The module generates
`dwerg/home-manager.toml` under the XDG configuration directory. Its values take precedence over fspec.
Local `dwerg/settings.toml` has the final say. Run `dwerg-import --check` to validate all three files.

## Keyboard focus and capture

**Windows → Focus and Movement → Move Pointer with Keyboard Focus** follows directional focus.
It defaults to off. Reduce Motion makes the move instant.

Install FFmpeg with libx264 to record. Open the screenshot picker, toggle **Record** (R), then select
a screen, a region or a window. Use **System Audio** (S) and **Microphone** (M) independently.
Both start off for each recording. System audio captures the entire default output, even in window mode.
The microphone uses the default input. Enabling both mixes them into one AAC track. Audio requires
`pactl` and FFmpeg with PulseAudio support, including on PipeWire systems using pipewire-pulse.

Press Print again or use the stop button in the bar. MP4 files
go in Screencasts under the XDG Videos directory. Locking the desktop or losing the source ends capture.
