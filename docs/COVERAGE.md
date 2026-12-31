# Coverage

Which package of [`ROADMAP.md`](ROADMAP.md) has each feature of GNOME, each part of the owner's setup and each service of the
session. **no** is a decision, with its reason where the row does not say it. A row without a package is a mistake in this file.

## GNOME Shell

The rows of [`research/gnome/features.md`](research/gnome/features.md), where each has its parity test, and the wallpaper and window frames,
which that list does not have.

### Bar and menus

| Feature | Need | Package |
| --- | --- | --- |
| Top bar with clock and status icons | must | 1D, his layout 2M |
| Workspace indicator in Activities | must | 1D |
| Desktop wallpaper, light and dark | must | 1B draws it, 1F loads it, 2G has the setting |
| Bar at the bottom, on every display, hiding |  | 2M |
| Hot corner | must | 2B |
| Menu open, close, switch by sliding | must | 2F |
| Quick settings grid and submenus | must | 2F |
| Volume, output and input choice | must | 2F |
| Brightness | must | 2F, per output and DDC/CI 3E |
| Wi-Fi with password and list | must | 2F, asking for the password outside the menu 3D |
| VPN, wired, mobile, tether | should | 2F. Mobile: **no**, the laptop has no modem |
| Bluetooth | must | 2F |
| Power mode | must | 2F |
| Night light, dark style, do not disturb, airplane | must | 2F, the colour of night light 3E |
| Background apps | should | 3B |
| Keyboard backlight, auto rotate | should | 2B for the keys, 2F for the slider. Auto rotate: **no**, nothing he has turns |
| Thunderbolt | skip | **no** |
| Camera, microphone, location, sharing indicators | must | 2M, sharing 3B |
| Power menu | must | 2F |

### Calendar, notifications, OSD

| Feature | Need | Package |
| --- | --- | --- |
| Calendar month and message list | must | 2F |
| Events from accounts | should | 4B, calendar reminders with ICS and CalDAV. No online accounts |
| World clocks, weather | should | 2F for clocks, 4B for weather |
| Banner with actions, hover, idle rule | must | 2F |
| Urgency, do not disturb, full screen rules | must | 2F |
| Grouping and stacks | must | 2F |
| Media controls | must | 2H |
| Notification replies in place | skip | **no** |
| OSD for volume and brightness | must | 2F |

### Overview

| Feature | Need | Package |
| --- | --- | --- |
| One progress value for all states | must | 1A, drawn by 1B |
| Window picker layout | must | 1A |
| Close, activate, drag windows there | must | 1D for the buttons, 2C |
| Drag a window to a workspace or monitor | must | 2C |
| Dynamic workspaces | must | 1A, as a setting: he uses nine fixed ones |
| Workspaces on the primary monitor only | must | 1A, as a setting: together, or separate per output as he uses them |
| Dash with pin, reorder, running dots | must | 1D, one part with the dock in 3H |
| App grid with pages | must | 3C |
| Folders | must | 3C |
| Drag reorder over pages | must | 3C |
| Search for apps | must | 3C, the entry 1D |
| Search providers over D-Bus | must | 3C |
| System actions in search | should | 3C |

### Input and gestures

| Feature | Need | Package |
| --- | --- | --- |
| Three-finger overview and workspace swipes | must | 2B, the rules 1A |
| Interrupt any animation with a swipe | must | 1A |
| Scroll speed for touchpad and mouse, per device and per app |  | 2B |
| Touch screen gestures | should | M5; touch itself 2B |
| Pens and drawing tablets | should | 2B: an app that knows none takes the pen for a mouse. Buttons, rings and strips of the tablet itself: **no** |
| All default keybindings | must | 2B |
| User changes to keybindings | must | 2B |
| Super tap | must | 2B |

### Windows

| Feature | Need | Package |
| --- | --- | --- |
| Open, close, minimise, size change effects | must | 2C |
| Half tiling, preview, pairs | must | 2C |
| Quarter tiling | should | 2C |
| Drag loose from maximised | must | 2C |
| Placement rules | must | 2C |
| Alt+Tab apps and same-app windows | must | 2C |
| Window switcher, cyclers | should | 2C |
| Shell region switcher | should | 4D |
| Window menu | must | 2C |
| Attached modal dialogs | must | 2C |
| Not responding dialog | must | 2C |
| Round corners and shadow for square windows | must | 2N, clipped by 1B |
| Title bar for windows that ask for one | must | 2N |
| Several monitors, mixed scale, hotplug | must | 2A lights them, 2T has the rest ([its design](design/displays.md)) |
| Monitor switcher | must | 2C, mirroring by 2T |
| Shortcut inhibition | must | 2B |

### Session

| Feature | Need | Package |
| --- | --- | --- |
| Lock on key, idle, suspend | must | 2K |
| Switch user | | 3P, on the lock screen 2K |
| Clock, prompt, typed character counts | must | 2K, GNOME's look 3A |
| Fingerprint and smart card | should | 2K. Smart card: **no** |
| Notifications on the lock screen | should | 3A |
| Greeter | must | 3A, for whoever chooses it. GDM stays the default and the fallback |
| Enterprise login, web login | skip | **no** |
| End session dialog and inhibitors | must | 2F, the end itself 2U |
| Polkit agent | must | 2L |
| Keyring prompt | must | 3D, in the place of `gcr-prompter` |
| Network secret agent | must | 3D |
| Mount password, busy drive | should | 3D |
| Removable drive notification | should | 3D |
| Run dialog | should | 3D |
| Screenshot UI, three modes | must | 3F |
| Screen recording | must | 3F |
| Screen sharing through the portal | must | 3B |

### Input methods and accessibility

| Feature | Need | Package |
| --- | --- | --- |
| Input source switcher | must | 2B, shown by 2M |
| Input methods with candidates | should | 2B for the protocol, 4D for the popup, which is there |
| Programs that type (`wtype`, an input method that hands keys on) | should | 2B |
| On-screen keyboard | should | 4D |
| Text scale and reduced motion | must | 1D |
| High contrast | should | 4D, `accessibility.high-contrast` for the shell, GTK and the portal |
| Screen reader | should | 4D. Its keys, and names, roles and states for the bar, quick settings and dialogs |
| Magnifier | should | 4D, by Super+Alt+8 and Super+Alt+scroll, for each output on its own |
| Sticky, slow, bounce keys | should | 4D, the compositor's half |
| Dwell click, mouse keys | skip | **no** |

### Left out on purpose

| Feature | Need | Package |
| --- | --- | --- |
| GNOME Shell extension compatibility | skip | **no**, [Dwerg panel plugins](../plugins/README.md) use their own API |
| Looking Glass | skip | **no** |
| Welcome tour | skip | **no** |
| Parental controls | skip | **no** |
| Legacy tray icons |  | 3I, as StatusNotifier items |

## The owner's extensions

| Extension | Package |
| --- | --- |
| caffeine | 2K for the state, 2F for the tile and timers |
| tiling-assistant | 2C, groups included. Layouts that tile by themselves are 2S |
| blur-my-shell | 1B, off on power saver |
| even-scroll | 2B |
| notch-strip | 1A for the safe area, read by 2A |
| active-brightness | 2F for the keys, 3E for DDC/CI |
| session-resume | 1A for workspaces per output, 2C for window rules, 4E for restore |
| steady-logout | 2F, as a rule for the dialog |
| emoji-paste | 2I |
| touchid-ready | 2K, as a rule for the lock |
| extra-brightness | 3E |
| aurora-shell | the table below |
| now-playing | 2H |
| aurora-topbar | 2M |
| user-theme | 2P, tokens 1D |
| dash-to-dock | 3H |
| clipboard-indicator | 4C |
| appindicatorsupport | 2M |
| aurora-focus | 4F |

## aurora-shell, by module

| Module | Package |
| --- | --- |
| dock | 3H |
| tray-icons | 2M |
| clipboard-history | 4C |
| volume-mixer | 2F |
| bluetooth-menu | 2F |
| low-battery-percentage | 2M |
| lock-key-indicators | 2M |
| pip-on-top | 2C |
| no-overview | 2E |
| privacy | 3B, 3N |
| power-menu-avatar | 2F |
| xwayland-indicator | 2C, told by 2O |
| capture-tools | 3F for drawing, 4B for text. Image search: **no**, it sends the screen to a stranger |
| weather-clock | 4B |
| calendar-reminders | 4B |
| theme-changer | 2F, the dark style tile |
| icon-weave | 1D, the order of matching |
| app-search-tooltip | 3C, names are not cut |
| aurora-menu, focus-launched-windows, auto-theme-switcher, vela-vpn | **no**, he has them off |

## The owner's keys and settings

| Setting | Package |
| --- | --- |
| Super+Q, Alt+F4 | 2B, 2C |
| Super+1 to 9 | 2B, 1A |
| Super+Shift+1 to 9 | 2B, 1A |
| Super+arrows, Super+keypad | 2C, among tiles 2S |
| Super+Shift+arrows | 2C, among tiles 2S; Super+Ctrl+Shift+arrows to the next display everywhere |
| Super+. | 2I |
| Super+ñ | 4C |
| Brightness keys, with Shift | 2F, 3E |
| Ctrl+Shift+Space | 3B, and 2B for the binding |
| Nine fixed workspaces with names | 1A, 2G |
| Dark, accent, 24 hour clock, date hidden, battery percentage | 2G, 2M |
| Night light by location, automatic time zone | 3E |
| Screen off after 300 s, suspend after 900 s, lock with the screen | 2K |
| Automatic brightness, white point, keyboard light | 3E, the keyboard's keys 2B |
| Mouse speed, touchpad | 2B |
| World clocks, weather | 2F, 4B |
| Accessibility tree on | 2E keeps the bus, 4D for the shell |
| Dock favourites | 1D for the dash, 3H |
| Fonts, icons, cursor | 2G, to apps through 2L and 2D |
| Flexoki theme | 2P, to every app; tokens 1D |
| Colours from the wallpaper, as he had them in FormalShell | 2P |
| Displays: mixed scale and rate, reference white, removable card | 2A |
| Backlight in perceived steps | 3E |
| H.264 encoder for recordings | 3F |
| Touch ID in lock and greeter | 2K, 3A |
| Touch ID for polkit | 2L |

## Games, overlays and X11

From requirement 10 of [`VISION.md`](VISION.md) and [`research/gaming-x11.md`](research/gaming-x11.md), whose list of problems names a package for each.

| Part | Package |
| --- | --- |
| Discord's overlay | 1H for layer-shell, fifo and the list, 2B makes the list a narrow view of the game |
| Push to talk while another app has the focus | 2B, before the first login; for old X11 programs 2O, through the portal 3B |
| Steam's notifications in their corner | 2O, its exit check |
| Old X11 apps: places, menus, drag and drop | 2O, drags with 2Q |
| X11 apps sharp and of one size on screens with different scales | 2O, its first step |
| X11 games on the screen's own GPU, at its own pixels | 2O, scanned out by 2R |
| Global keys of old X11 programs | 2O, off until switched on for an app |
| An Xwayland that crashes or hangs | 2O: costs the X11 apps |
| Scanout and tearing for games | 2A, with the list of what may end scanout; on NVIDIA 2R |
| VRR for games, on external monitors too | 2R, with a setting per output |
| Focus, size and fullscreen of a game | 2C, for an X11 one 2O |
| The pointer stays on a game's screen | 2B |
| A smaller mode a game asks for | 2O |
| Games of Steam and Heroic in the search, with their pictures | 3C |
| A game while the screen is shared | 3B |
| Notifications while playing, and afterwards | 2F ([its design](design/games.md#notifications-while-playing)) |
| Frame times, input delay and a profile over a running game | 3M |
| A frame limit from outside the game | 3M, if its spike allows |
| Two GPUs: each screen drawn by its own | 2R, on types 0 has laid down |
| Two GPUs: apps on the integrated one, games on the discrete one | 2D, and 2C tells what is a game |
| Two GPUs: little video memory, and the unused one asleep | 2R counts, frees, opens and closes, 2E keeps the shell off it |
| On time while a game uses every core | 2A, 2E for the right to it, 2R measures what it costs the game |
| Emoji into X11 apps | 2I |
| Screensaver and screen off for an OLED, also with a paused game | 2K |

## Apps that feel at home

From [`design/nativedesktop-apps.md`](design/nativedesktop-apps.md). Nothing here is for our own apps only.

| Part | Package |
| --- | --- |
| Colours, fonts and motion in an app's first frame | 2P writes the file |
| Shadow, corners and resize border for an app that draws none | 2N |
| Blur behind an app's sidebar | 2D, its edge 2N |
| Actions of an app in its menu | 1D; recent files 3H |
| Badge, progress and attention on the icon | 3H, whose it is 2F |
| A window out of its icon in the dock | 3H |
| The emoji picker and the clipboard from an app's button | 2I, 4C |
| Notice after a crash | 2F |
| An app's settings in Settings | 3G |
| Each window of an app back in its place | 4E |

## What GNOME does not have

| Part | Package |
| --- | --- |
| Progress of a download, copy, build, timer, recording or call in the bar and on the lock ([design](design/activities.md)) | 3K, on the lock 3A, for plugins 4A |
| The same from programs that send it already: launcher progress, a notification's `value`, KDE's jobs | 3K |
| Live activities of an `nd` app on iPhone, Mac, Android and Windows | NativeDesktop's repository |
| Space on a file, in Trove, its dialogs and the search ([design](design/quick-preview.md)) | 3L, the viewer Trove, the call NativeDesktop |
| Password managers and chosen windows hidden from a share or a recording ([design](design/private-sharing.md)) | 3N |
| Banners hidden from others and shown to the user | 3N |
| What others see, Stop and Pause in the sharing indicator | 3N, its place 2M |
| A desktop used from another machine that shows and unlocks its own lock screen | 3B, the lock 2K |
| A window that asks whether something covers it | 2D |

## GNOME's apps for settings

| App | Package |
| --- | --- |
| Settings | 3G |
| Tweaks | 3G, switch by switch in [`design/settings.md`](design/settings.md) |
| Extensions, Extension Manager | 4A, as the Plugins page of Settings |

## GNOME's pages for settings

The pages of GNOME's Settings that have a package of their own. 3G has the rest.

| Page | Package |
| --- | --- |
| Time zone, date and time, language and formats | 3O |
| Users | 3P |
| Network: captive portal, hotspot, 802.1X, proxy, joining and details | 3Q |
| Bluetooth: pairing, device details, sending and receiving files | 3Q |
| Sharing: AirDrop and Quick Share, which GNOME does not have | 3S |
| Updates and device name on About, charge limit, hibernation, power mode | 3R |
| Printers | 3R |
| Default apps, start at login | 3R |

## Session services

| Part | Package |
| --- | --- |
| `org.freedesktop.Notifications`, `org.gtk.Notifications` | 2F, the hints for something under way 3K |
| `org.kde.JobViewServer` | 3K |
| `org.gnome.NautilusPreviewer` | Trove answers it, 3L brings it into the session |
| `org.kde.StatusNotifierWatcher` | 2M |
| `org.freedesktop.ScreenSaver`, `gsd-screensaver-proxy` | 2K |
| `org.gnome.ScreenSaver` | yes, by the lock and the screensaver. GTK's portal asks for it, and GNOME's own service, which ends without GNOME's shell, would leave a start pending on the user's bus that hangs the next GNOME session, 2E |
| `org.gnome.keyring.SystemPrompter`, `PrivatePrompter` | 3D. The login's process has both before and after the shell, so the bus never starts `gcr-prompter` |
| polkit agent | 2L |
| `org.freedesktop.a11y.Manager` | yes, by the compositor, for the program with Orca's name. What is typed at the lock or into a password is told to nobody |
| `org.gtk.MountOperationHandler` | 3D |
| `org.gnome.Mutter.*` | **no**. `ext-idle-notify-v1` is 2K, output management 2C, casts 3B |
| `org.gnome.Shell` and its other names, `org.gnome.Shell.Extensions` | **no** |
| `Xwayland` | 2O |
| `mutter-x11-frames` | **no**, 2N draws them |
| `gnome-shell-calendar-server`, `glycin-image-rs` | **no** |
| `gnome-session-*` | 2E; the shell's process is started by the compositor, 1F |
| `org.gnome.SessionManager` | 2K, the four inhibit calls |
| Autostart | 2E |
| `dbus-broker` | 2E keeps it |
| `gsd-datetime` | 3E |
| `gsd-power` | 2K for idle and sleep, 3E for the rest |
| `gsd-media-keys` | 2B, 2F |
| `gsd-xsettings` | 2O |
| `gsd-housekeeping` | 4F |
| `gsd-color` | 3E |
| `gsd-keyboard` | 2B |
| `gsd-rfkill` | 2F |
| `gsd-print-notifications` | `printers` of `dwerg-services` |
| `gsd-printer` | **no**: CUPS finds and adds printers without it |
| `gsd-disk-utility-notify` | **no** at first |
| `gsd-sharing`, `gsd-wwan`, `gsd-a11y-settings`, `gsd-usb-protection`, `gsd-smartcard`, `gsd-sound` | **no** |
| Portal: Settings | 2L |
| Portal: ScreenCast, RemoteDesktop, Screenshot, InputCapture, Clipboard | 3B |
| Portal: GlobalShortcuts | 3B |
| Portal: Notification | 3B |
| Portal: Access, Account, AppChooser, DynamicLauncher | 3B |
| Portal: Background | 2E for `RequestBackground`; `SetStatus` and which apps run without a window, 3B |
| Portal: Inhibit | 3B, into the list of 2K. Apps hear of the screensaver, and are asked before the session ends |
| Portal: Usb, Wallpaper, Lockdown | **no** at first |
| Portal: FileChooser | 2L routes it to Trove |
| Portal: Print, Email | 2L routes them to the GTK backend |
| Portal: Secret | 2L routes it to the keyring |
| `gnome-keyring-daemon`, `gcr-ssh-agent` | 2E keeps them |
| `ibus-*` | **no** by default; 2B for those who start it |
| `evolution-*`, `goa-*` | **no**, 4B for events |
| `localsearch-3` | **no** |
| `gvfsd`, `gvfs-udisks2-volume-monitor` | kept, started by apps that need them |
| `org.freedesktop.FileManager1` | Trove |
| `at-spi-*` | 2E keeps them |
| `dconf-service` | 2E keeps it, 2G writes to it |
| Smile | 2I |
| `aurora-focus` | 4F |
| Listing and registering with GDM | 2E |

From `docs/VISION.md`, without a row above: drag and drop across the desktop is 2Q ([its design](design/drag-and-drop.md)) with NativeDesktop's part in its own repository, the headphones panel is 2J, plugins are 4A and 4B, the Settings app is 3G. Tiling ([its design](design/tiling.md)): the model with the free layout is 2C, dwindle, scrolling and the choice per workspace and display are 2S, a window manager as a plugin is 4A.
