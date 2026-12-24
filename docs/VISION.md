# Vision

Dwerg replaces GNOME on the owner's MacBook (MacBook Pro 14 M4, Aurora Silicon on Arch Linux ARM),
then on any Linux machine.

## Requirements

1. It looks and works like GNOME 51: top bar, overview, dash, app grid, workspaces, quick settings,
   calendar and notifications, lock screen, greeter. Someone who uses GNOME needs no manual.
2. It is faster. Input reaches the screen on the next frame, and gestures follow the finger without
   a frame of lag. Animations keep the display's full rate (120 Hz on the built-in panel, 144 Hz on
   the external one) while the machine is busy, and can be interrupted and reversed at any point.
3. It uses far less memory than GNOME.
4. What people install extensions for is built in, starting with the owner's own set.
   Now Playing and an emoji picker are part of the desktop, on from the first login, and both have
   to be better than what he runs in GNOME today (his Now Playing extension, and Smile opened by a
   key).
5. It has a plugin system.
6. Its apps are NativeDesktop apps. Trove is the file manager.

## The baseline to beat

Read off the owner's GNOME Shell 51.2 session on 2026-12-24, 20 hours after login:

| | Memory (PSS + swapped) |
| --- | --- |
| `gnome-shell` | 694 MB |
| Session helpers (`gsd-*`, ibus, evolution-data-server, portals, gjs, Xwayland and so on) | 368 MB |

`gnome-shell` peaked at 1.29 GB resident a few minutes earlier in the same session.
