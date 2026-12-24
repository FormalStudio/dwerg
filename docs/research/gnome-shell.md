# GNOME Shell 51 reference

What stock GNOME Shell and Mutter 51.2 do, as facts: sizes, colours, times, curves and rules. No code, style sheets or
shaders are copied here (GNOME is GPL, Dwerg is MIT).

| File | Holds |
| --- | --- |
| [gnome/foundation.md](gnome/foundation.md) | units, scale, type, radii, colours, motion |
| [gnome/panel.md](gnome/panel.md) | top bar, hot corner, menus, quick settings, calendar, notifications, OSD |
| [gnome/overview.md](gnome/overview.md) | overview, workspaces, dash, app grid, search, gestures |
| [gnome/windows.md](gnome/windows.md) | window effects, placement, tiling, switchers, window menu, keys |
| [gnome/system.md](gnome/system.md) | dialogs, lock screen, greeter, screenshots, on-screen keyboard, accessibility |
| [gnome/features.md](gnome/features.md) | every feature with must, should or skip, and its parity test |
| [gnome/geometry.json](gnome/geometry.json) | position, size, text and font of each named actor per scene, dark, scale 1 |
| `gnome/shots/` | 40 pictures, `<scene>-<dark or light>-<scale>.png` |

## How to read the numbers

* Logical pixels and milliseconds, unless a unit is given.
* Each number names its source: a file and symbol (`js/ui/` unless said otherwise), a selector in the compiled theme
  (`css:`), or "measured" with the scene in geometry.json. Inside a bullet or row, the named source covers the
  numbers around it. A heading that names a file covers its section.
* Where the source and the picture disagree on size or place, the picture wins and the text says so.

## Taking the pictures again

`dev/gnome-shots` starts a real `gnome-shell --headless` 51.2 in a throwaway container, one per variant, at 1920 x 1080
logical pixels. No GPU, no display and no network are needed.

The PNGs are reduced to 255 colours, which moves some by a few levels. Take colours from the tables, not from the pictures.

These things in the pictures are arranged, not stock:

* Hardware and services are mocks: Wi-Fi networks, Bluetooth, battery at 76%, power profiles, the user.
* The apps and their icons are placeholders, the windows are plain GTK windows, and the wallpaper is drawn.
* The brightness slider and night light tile are forced on, because a virtual monitor has neither.
* The notification is critical, so that its buttons show and it stays. The lock screen hint is shown at once.
* The windows use the GTK 3 Adwaita theme, so title bars in the pictures are not evidence for libadwaita apps.

## What is easy to get wrong

* **The default colour scheme is a dark shell with light apps.** The light shell needs `prefer-light`, which the Dark
  Style tile never sets. The light pictures use it. In light, the overview, OSD, switcher and lock screen stay dark.
* Animations have fixed times and curves. There are no springs. Only gestures carry velocity.
* A window effect that is interrupted jumps to its end. The overview and menus continue from where they are.
* In a workspace switch outside the overview each workspace carries its own copy of the wallpaper, and the 100 px
  gap between them is a plain colour.
* Tiling is halves only, and a shared edge between two monitors has a tile zone.
* Most of the theme is in `em`, so large text grows icons and paddings too.
* An idle user does not miss a banner: its 4 seconds start at their next input.

## Not covered by a picture

Greeter, polkit, keyring and network dialogs, on-screen keyboard, input source switcher, window menu, a second monitor and
the frames inside an animation. Their numbers come from the source. The side by side runs in the test machine are the
place to measure them.
