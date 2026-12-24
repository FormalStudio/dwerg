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
   Now Playing and an emoji picker are part of the desktop, on from the first login. Now Playing is
   his own GNOME extension (FormalSnake/gnome-now-playing) carried over as it is, not a new design.
   The emoji picker is new and has to be better than Smile opened by a key, which he has today. So is a panel for AirPods and for Nothing and CMF headphones: battery, noise control, and
   the settings their own apps have.
5. It has a plugin system, and a plugin cannot freeze or crash the desktop.
6. Its apps are NativeDesktop apps. Trove is the file manager. The shell and these apps draw GNOME's
   look with one shared package, which draws outlines, rings and corners better than GTK does.
   It follows GNOME's HIG and adds two things of its own: a selection that travels from one item to
   the next as one shape, and icons that change into each other part by part, each pair made by hand.
   Colours can follow the wallpaper, as in Material You: shell, NativeDesktop apps, GTK, Qt and the
   terminal change together and at once, without starting an app again. A fixed theme or GNOME's own
   colours stay possible.
   Drag and drop is part of the system and not of each app: what is dragged is lifted, carried and
   set down as one object, with the same look and motion in the shell, in NativeDesktop apps and,
   as far as they allow, in GTK, Qt, browsers and X11 apps. Everything that can sensibly take a drop does.

7. It is designed better than FormalShell, the owner's earlier shell. FormalShell's features and
   service code may be reused, its look and layout may not. GNOME's finish is the lowest bar.

8. It fixes what people commonly complain about in GNOME. Where nearly everyone agrees, the default
   changes. Where people disagree, GNOME's behaviour stays the default and there is a setting.
9. It can be configured. A behaviour someone reasonably wants different has a setting, in the
   Settings app and in the file. What has no setting can be changed by a plugin: plugins may read
   and set settings, and replace parts of the shell, not only add to it. None of this weakens
   requirement 5's promise: a plugin cannot freeze the desktop.
   There is one Settings app. Everything GNOME spreads over Settings, Tweaks, the Extensions app,
   Extension Manager and dconf-editor is in it: finding, installing, updating, configuring and
   removing plugins, fonts, themes, startup apps, title bar buttons, and a search over all of it.

10. Games and X11 apps work, without workarounds. Steam, Proton, Wine and Heroic, on the MacBook and
    on x86 machines with NVIDIA or AMD. In-game overlays appear over a fullscreen game, Discord's
    included, which GNOME cannot show because it does not offer layer-shell. Dwerg offers the Wayland
    protocols that apps use in practice, whether or not GNOME accepts them. Old X11 apps keep working:
    placement, menus, tray icons, drag and drop, global shortcuts, screen sharing.
    The owner's second machine is the reference for this: an ASUS laptop with an Intel and an NVIDIA
    GPU and an OLED monitor. Dwerg, a normal set of apps and a game run on it at the same time, and
    the game keeps the frame rate and frame pacing it has on that machine without the apps. Dwerg
    works with either GPU driving a screen, takes little video memory from the game, and lets the
    unused GPU sleep. On an OLED nothing stands still for hours: there is a screensaver, and the
    screen goes off after it.

11. It tiles for those who want it. Three layouts are part of the desktop: free windows as in GNOME, which stays the
    default, a dwindle layout as in Hyprland, where each new window halves the last one's space, and a scrolling strip of
    columns as in niri, made for laptops. The layout is chosen per workspace, with a default per monitor, and changes
    while windows are open, without an app losing its place in the order.
    A plugin can bring a window manager of its own: where windows go, how the focus moves between them, and the keys and
    commands for it. Requirement 5 holds for it too. If it hangs or dies, the windows stay usable and the built-in
    layout takes over.

12. Connecting and disconnecting a monitor is smooth, where GNOME's feels broken. Dwerg itself never blanks,
    freezes or moves the screens that stay, and an animation or a game on them goes on. Where a graphics driver switches
    one off by itself, Dwerg keeps that as rare and as short as it can, and says so in its report. A new monitor lights up with its wallpaper, panel and
    windows already in place, at the right scale. When one goes, its workspaces move to a screen that is left, and
    when it returns they are back where they were, each window with its size and place. The same holds for a dock with
    two monitors, a closed lid, and a monitor that drops out for a second or announces itself twice.

13. Four things that people know from other systems are part of the desktop. What is under way, a download, a build, a timer or a call, shows its
    progress in the bar and, as far as the user allows, on the lock screen, and an app made with NativeDesktop gets the same on every system
    with one call. Space shows a file large, out of its icon and back. A key over a running game shows how even its frames are and what it is set to.
    And while the screen is shared, notifications, password managers and what else the user chose stay out of the picture the others get.

## How we know

GNOME and Dwerg run side by side in the same virtual machine, driven by the same scripted input.
Their pictures, latency and memory are compared after every milestone.

Games are judged by how they feel and not by frames per second alone: the time between the frames that
reach the screen, how even it is, its worst moments, and the delay from input to picture. A higher
average with more stutter counts as worse.

## The baseline to beat

Read off the owner's GNOME Shell 51.2 session on 2026-12-24, 20 hours after login:

| | Memory (PSS + swapped) |
| --- | --- |
| `gnome-shell` | 694 MB |
| Session helpers (`gsd-*`, ibus, evolution-data-server, portals, gjs, Xwayland and so on) | 368 MB |

`gnome-shell` peaked at 1.29 GB resident a few minutes earlier in the same session.
