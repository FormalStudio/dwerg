//! Every action there is, with its name in the file, where it works and GNOME's keys for it.
//!
//! The order is that of the list in the settings. Of two actions with one shortcut the first one has it.

use super::{
    Action::{self, *},
    Corner, Cycle, Scope, Side, Works,
    gnome::Gnome,
};

/// A row of the table.
pub(super) struct Row {
    pub action: Action,
    pub name: &'static str,
    /// What the Settings app calls it.
    pub label: &'static str,
    pub scope: Scope,
    pub works: Works,
    pub keys: &'static [&'static str],
    /// GNOME's names for them.
    pub gnome: Gnome,
    /// The package without which nothing comes of it.
    pub waits: Option<&'static str>,
}

impl Row {
    const fn gnome(self, gnome: Gnome) -> Self {
        Self { gnome, ..self }
    }

    const fn waits(self, package: &'static str) -> Self {
        Self { waits: Some(package), ..self }
    }
}

macro_rules! wm {
    ($($key:literal),*) => { &[$(concat!("org.gnome.desktop.wm.keybindings ", $key)),*] };
}

macro_rules! shell {
    ($($key:literal),*) => { &[$(concat!("org.gnome.shell.keybindings ", $key)),*] };
}

macro_rules! mutter {
    ($($key:literal),*) => { &[$(concat!("org.gnome.mutter.keybindings ", $key)),*] };
}

macro_rules! media {
    ($($key:literal),*) => { &[$(concat!("org.gnome.settings-daemon.plugins.media-keys ", $key)),*] };
}

const fn row(
    action: Action,
    name: &'static str,
    label: &'static str,
    works: Works,
    keys: &'static [&'static str],
) -> Row {
    Row { action, name, label, scope: Scope::Any, works, keys, gnome: Gnome::NONE, waits: None }
}

const fn free(action: Action, name: &'static str, label: &'static str, keys: &'static [&'static str]) -> Row {
    Row { action, name, label, scope: Scope::Free, works: Works::OnWindows, keys, gnome: Gnome::NONE, waits: None }
}

const fn tiled(action: Action, name: &'static str, label: &'static str, keys: &'static [&'static str]) -> Row {
    Row { action, name, label, scope: Scope::Tiled, works: Works::OnWindows, keys, gnome: Gnome::NONE, waits: None }
}

const fn popup(name: &'static str, label: &'static str, keys: &'static [&'static str]) -> Row {
    row(Surface(name), name, label, Works::OverPopups, keys)
}

const fn told(name: &'static str, label: &'static str, works: Works, keys: &'static [&'static str]) -> Row {
    row(Tell(name), name, label, works, keys)
}

const fn cycle(
    which: Cycle,
    back: bool,
    name: &'static str,
    label: &'static str,
    keys: &'static [&'static str],
) -> Row {
    row(Switch { which, back }, name, label, Works::OnWindows, keys)
}

use Works::{Always, InOverview, OnWindows, OverPopups};

pub(super) static ROWS: &[Row] = &[
    row(Overview, "overview", "Overview", OverPopups, &[]).gnome(Gnome::whole(shell!("toggle-overview"))),
    row(Apps, "apps", "App Grid", OverPopups, &["Super+a"]).gnome(Gnome::whole(shell!("toggle-application-view"))),
    row(OverviewNext, "overview-next", "From the Desktop to the Overview and the Apps", InOverview, &["Super+Alt+Up"])
        .gnome(Gnome::whole(shell!("shift-overview-up"))),
    row(
        OverviewPrevious,
        "overview-previous",
        "From the Apps to the Overview and the Desktop",
        InOverview,
        &["Super+Alt+Down"],
    )
    .gnome(Gnome::whole(shell!("shift-overview-down"))),
    popup("quick-settings", "Quick Settings", &["Super+s"])
        .gnome(Gnome::whole(shell!("toggle-quick-settings")))
        .waits("2F"),
    popup("calendar", "Calendar", &["Super+v", "Super+m"])
        .gnome(Gnome::whole(shell!("toggle-message-tray")))
        .waits("2F"),
    popup("emoji", "Emoji Picker", &["Super+period"]).waits("2I"),
    popup("clipboard", "Clipboard History", &[]).waits("4C"),
    popup("run", "Run a Command", &["Alt+F2"]).gnome(Gnome::whole(wm!("panel-run-dialog"))).waits("3D"),
    popup("log-out", "Log Out", &["Ctrl+Alt+Delete"]).gnome(Gnome::whole(media!("logout"))).waits("2F"),
    told("focus-notification", "Go to the Notification", OverPopups, &["Super+n"])
        .gnome(Gnome::whole(shell!("focus-active-notification")))
        .waits("2F"),
    row(Lock, "lock", "Lock Screen", OverPopups, &["Super+l"]).gnome(Gnome::whole(media!("screensaver"))).waits("2K"),
    told("screenshot", "Take a Screenshot", OverPopups, &["Print"])
        .gnome(Gnome::whole(shell!("show-screenshot-ui")))
        .waits("3F"),
    told("screenshot-window", "Take a Screenshot of a Window", OverPopups, &["Alt+Print"])
        .gnome(Gnome::whole(shell!("screenshot-window")))
        .waits("3F"),
    told("screenshot-screen", "Take a Screenshot at Once", OverPopups, &["Shift+Print"])
        .gnome(Gnome::whole(shell!("screenshot")))
        .waits("3F"),
    told("record", "Record the Screen", OverPopups, &["Ctrl+Alt+Shift+r"])
        .gnome(Gnome::whole(shell!("show-screen-recording-ui")))
        .waits("3F"),
    told("help", "Help", InOverview, &["Super+F1"]).gnome(Gnome::whole(media!("help"))).waits("2F"),
    // Windows
    cycle(Cycle::AltTab, false, "alt-tab", "Switch with Alt+Tab", &["Alt+Tab"])
        .gnome(Gnome::apart(wm!("switch-applications", "switch-windows")))
        .waits("2C"),
    cycle(Cycle::AltTab, true, "alt-tab-back", "Switch with Alt+Tab, Backwards", &["Alt+Shift+Tab"])
        .gnome(Gnome::apart(wm!("switch-applications-backward", "switch-windows-backward")))
        .waits("2C"),
    cycle(Cycle::SuperTab, false, "super-tab", "Switch with Super+Tab", &["Super+Tab"])
        .gnome(Gnome::apart(wm!("switch-applications", "switch-windows")))
        .waits("2C"),
    cycle(Cycle::SuperTab, true, "super-tab-back", "Switch with Super+Tab, Backwards", &["Super+Shift+Tab"])
        .gnome(Gnome::apart(wm!("switch-applications-backward", "switch-windows-backward")))
        .waits("2C"),
    cycle(
        Cycle::OfApp,
        false,
        "switch-windows-of-app",
        "Switch Windows of an App",
        &["Super+AboveTab", "Alt+AboveTab"],
    )
    .gnome(Gnome::whole(wm!("switch-group")))
    .waits("2C"),
    cycle(
        Cycle::OfApp,
        true,
        "switch-windows-of-app-back",
        "Switch Windows of an App, Backwards",
        &["Super+Shift+AboveTab", "Alt+Shift+AboveTab"],
    )
    .gnome(Gnome::whole(wm!("switch-group-backward")))
    .waits("2C"),
    cycle(Cycle::Windows, false, "cycle-windows", "Switch Windows at Once", &["Alt+Escape"])
        .gnome(Gnome::whole(wm!("cycle-windows")))
        .waits("2C"),
    cycle(Cycle::Windows, true, "cycle-windows-back", "Switch Windows at Once, Backwards", &["Alt+Shift+Escape"])
        .gnome(Gnome::whole(wm!("cycle-windows-backward")))
        .waits("2C"),
    cycle(Cycle::WindowsOfApp, false, "cycle-windows-of-app", "Switch Windows of an App at Once", &["Alt+F6"])
        .gnome(Gnome::whole(wm!("cycle-group")))
        .waits("2C"),
    cycle(
        Cycle::WindowsOfApp,
        true,
        "cycle-windows-of-app-back",
        "Switch Windows of an App at Once, Backwards",
        &["Alt+Shift+F6"],
    )
    .gnome(Gnome::whole(wm!("cycle-group-backward")))
    .waits("2C"),
    cycle(Cycle::Regions, false, "switch-regions", "Switch Between Bar, Dash and Desktop", &["Ctrl+Alt+Tab"])
        .gnome(Gnome::whole(wm!("switch-panels")))
        .waits("2C"),
    cycle(
        Cycle::Regions,
        true,
        "switch-regions-back",
        "Switch Between Bar, Dash and Desktop, Backwards",
        &["Ctrl+Alt+Shift+Tab"],
    )
    .gnome(Gnome::whole(wm!("switch-panels-backward")))
    .waits("2C"),
    cycle(
        Cycle::RegionsAtOnce,
        false,
        "cycle-regions",
        "Switch Between Bar, Dash and Desktop at Once",
        &["Ctrl+Alt+Escape"],
    )
    .gnome(Gnome::whole(wm!("cycle-panels")))
    .waits("2C"),
    cycle(
        Cycle::RegionsAtOnce,
        true,
        "cycle-regions-back",
        "Switch Between Bar, Dash and Desktop at Once, Backwards",
        &["Ctrl+Alt+Shift+Escape"],
    )
    .gnome(Gnome::whole(wm!("cycle-panels-backward")))
    .waits("2C"),
    row(Close, "close", "Close Window", OnWindows, &["Alt+F4"]).gnome(Gnome::whole(wm!("close"))),
    row(Minimise, "minimise", "Minimize Window", OnWindows, &["Super+h"]).gnome(Gnome::whole(wm!("minimize"))),
    free(Maximise, "maximise", "Maximize Window", &["Super+Up", "Super+KP_5"])
        .gnome(Gnome::beside(wm!("maximize"), &["Super+KP_5"])),
    free(Restore, "restore", "Restore or Untile Window", &["Super+Down"])
        .gnome(Gnome::without(wm!("unmaximize"), "Alt+F5")),
    row(Unmaximise, "unmaximise", "Restore Window", OnWindows, &["Alt+F5"])
        .gnome(Gnome::only(wm!("unmaximize"), "Alt+F5")),
    row(ToggleMaximised, "toggle-maximised", "Maximize or Restore Window", OnWindows, &["Alt+F10"])
        .gnome(Gnome::whole(wm!("toggle-maximized"))),
    row(Fullscreen, "fullscreen", "Fullscreen", OnWindows, &[]).gnome(Gnome::whole(wm!("toggle-fullscreen"))),
    row(Move, "move", "Move Window with the Keyboard", OnWindows, &["Alt+F7"])
        .gnome(Gnome::whole(wm!("begin-move")))
        .waits("2C"),
    row(Resize, "resize", "Resize Window with the Keyboard", OnWindows, &["Alt+F8"])
        .gnome(Gnome::whole(wm!("begin-resize")))
        .waits("2C"),
    row(WindowMenu, "window-menu", "Window Menu", OnWindows, &["Alt+space"])
        .gnome(Gnome::whole(wm!("activate-window-menu")))
        .waits("2C"),
    free(Tile(Side::Left), "tile-left", "Tile Window at the Left", &["Super+Left", "Super+KP_4"])
        .gnome(Gnome::beside(mutter!("toggle-tiled-left"), &["Super+KP_4"])),
    free(Tile(Side::Right), "tile-right", "Tile Window at the Right", &["Super+Right", "Super+KP_6"])
        .gnome(Gnome::beside(mutter!("toggle-tiled-right"), &["Super+KP_6"])),
    free(Tile(Side::Up), "tile-top", "Tile Window at the Top", &["Super+KP_8"]).waits("2C"),
    free(Tile(Side::Down), "tile-bottom", "Tile Window at the Bottom", &["Super+KP_2"]).waits("2C"),
    free(TileCorner(Corner::TopLeft), "tile-top-left", "Tile Window at the Top Left", &["Super+KP_7"]).waits("2C"),
    free(TileCorner(Corner::TopRight), "tile-top-right", "Tile Window at the Top Right", &["Super+KP_9"]).waits("2C"),
    free(TileCorner(Corner::BottomLeft), "tile-bottom-left", "Tile Window at the Bottom Left", &["Super+KP_1"])
        .waits("2C"),
    free(TileCorner(Corner::BottomRight), "tile-bottom-right", "Tile Window at the Bottom Right", &["Super+KP_3"])
        .waits("2C"),
    // Tiling layouts
    row(ChooseLayout, "choose-layout", "Choose a Layout", InOverview, &["Super+t"]).waits("2S"),
    row(Float, "float", "Take Window out of the Tiles", OnWindows, &["Super+Shift+t"]).waits("2S"),
    tiled(Focus(Side::Left), "focus-left", "Focus Window at the Left", &["Super+Left"]).waits("2S"),
    tiled(Focus(Side::Right), "focus-right", "Focus Window at the Right", &["Super+Right"]).waits("2S"),
    tiled(Focus(Side::Up), "focus-up", "Focus Window Above", &["Super+Up"]).waits("2S"),
    tiled(Focus(Side::Down), "focus-down", "Focus Window Below", &["Super+Down"]).waits("2S"),
    tiled(IntoColumn(Side::Left), "into-column-left", "Into the Column at the Left", &["Super+Ctrl+Left"]).waits("2S"),
    tiled(IntoColumn(Side::Right), "into-column-right", "Into the Column at the Right", &["Super+Ctrl+Right"])
        .waits("2S"),
    tiled(NextSize, "next-size", "Next Window Size", &["Super+r"]).waits("2S"),
    tiled(PreviousSize, "previous-size", "Previous Window Size", &["Super+Shift+r"]).waits("2S"),
    row(MoveTo(Side::Left), "move-left", "Move Window Left", OnWindows, &["Super+Shift+Left"]).waits("2S"),
    row(MoveTo(Side::Right), "move-right", "Move Window Right", OnWindows, &["Super+Shift+Right"]).waits("2S"),
    row(MoveTo(Side::Up), "move-up", "Move Window Up", OnWindows, &["Super+Shift+Up"]).waits("2S"),
    row(MoveTo(Side::Down), "move-down", "Move Window Down", OnWindows, &["Super+Shift+Down"]).waits("2S"),
    row(
        ToDisplay(Side::Left),
        "to-display-left",
        "Move Window to the Display at the Left",
        OnWindows,
        &["Super+Ctrl+Shift+Left"],
    )
    .gnome(Gnome::whole(wm!("move-to-monitor-left")))
    .waits("2C"),
    row(
        ToDisplay(Side::Right),
        "to-display-right",
        "Move Window to the Display at the Right",
        OnWindows,
        &["Super+Ctrl+Shift+Right"],
    )
    .gnome(Gnome::whole(wm!("move-to-monitor-right")))
    .waits("2C"),
    row(ToDisplay(Side::Up), "to-display-up", "Move Window to the Display Above", OnWindows, &["Super+Ctrl+Shift+Up"])
        .gnome(Gnome::whole(wm!("move-to-monitor-up")))
        .waits("2C"),
    row(
        ToDisplay(Side::Down),
        "to-display-down",
        "Move Window to the Display Below",
        OnWindows,
        &["Super+Ctrl+Shift+Down"],
    )
    .gnome(Gnome::whole(wm!("move-to-monitor-down")))
    .waits("2C"),
    row(RotationLock, "rotation-lock", "Lock Rotation", OverPopups, &["Super+o", "XF86RotationLockToggle"])
        .gnome(Gnome::fixed(media!("rotate-video-lock", "rotate-video-lock-static")))
        .waits("2C"),
    row(Displays, "displays", "Switch Displays", OverPopups, &["Super+p", "XF86Display"])
        .gnome(Gnome::whole(mutter!("switch-monitor")))
        .waits("2C"),
    // Workspaces
    row(Workspace(1), "workspace-1", "Workspace 1", InOverview, &["Super+1"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-1"))),
    row(Workspace(2), "workspace-2", "Workspace 2", InOverview, &["Super+2"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-2"))),
    row(Workspace(3), "workspace-3", "Workspace 3", InOverview, &["Super+3"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-3"))),
    row(Workspace(4), "workspace-4", "Workspace 4", InOverview, &["Super+4"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-4"))),
    row(Workspace(5), "workspace-5", "Workspace 5", InOverview, &["Super+5"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-5"))),
    row(Workspace(6), "workspace-6", "Workspace 6", InOverview, &["Super+6"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-6"))),
    row(Workspace(7), "workspace-7", "Workspace 7", InOverview, &["Super+7"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-7"))),
    row(Workspace(8), "workspace-8", "Workspace 8", InOverview, &["Super+8"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-8"))),
    row(Workspace(9), "workspace-9", "Workspace 9", InOverview, &["Super+9"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-9"))),
    row(ToWorkspace(1), "to-workspace-1", "Move Window to Workspace 1", InOverview, &["Super+Shift+1"])
        .gnome(Gnome::whole(wm!("move-to-workspace-1"))),
    row(ToWorkspace(2), "to-workspace-2", "Move Window to Workspace 2", InOverview, &["Super+Shift+2"])
        .gnome(Gnome::whole(wm!("move-to-workspace-2"))),
    row(ToWorkspace(3), "to-workspace-3", "Move Window to Workspace 3", InOverview, &["Super+Shift+3"])
        .gnome(Gnome::whole(wm!("move-to-workspace-3"))),
    row(ToWorkspace(4), "to-workspace-4", "Move Window to Workspace 4", InOverview, &["Super+Shift+4"])
        .gnome(Gnome::whole(wm!("move-to-workspace-4"))),
    row(ToWorkspace(5), "to-workspace-5", "Move Window to Workspace 5", InOverview, &["Super+Shift+5"])
        .gnome(Gnome::whole(wm!("move-to-workspace-5"))),
    row(ToWorkspace(6), "to-workspace-6", "Move Window to Workspace 6", InOverview, &["Super+Shift+6"])
        .gnome(Gnome::whole(wm!("move-to-workspace-6"))),
    row(ToWorkspace(7), "to-workspace-7", "Move Window to Workspace 7", InOverview, &["Super+Shift+7"])
        .gnome(Gnome::whole(wm!("move-to-workspace-7"))),
    row(ToWorkspace(8), "to-workspace-8", "Move Window to Workspace 8", InOverview, &["Super+Shift+8"])
        .gnome(Gnome::whole(wm!("move-to-workspace-8"))),
    row(ToWorkspace(9), "to-workspace-9", "Move Window to Workspace 9", InOverview, &["Super+Shift+9"])
        .gnome(Gnome::whole(wm!("move-to-workspace-9"))),
    row(
        WorkspaceNext,
        "workspace-next",
        "Next Workspace",
        InOverview,
        &["Super+Page_Down", "Super+Alt+Right", "Ctrl+Alt+Right"],
    )
    .gnome(Gnome::whole(wm!("switch-to-workspace-right"))),
    row(
        WorkspacePrevious,
        "workspace-previous",
        "Previous Workspace",
        InOverview,
        &["Super+Page_Up", "Super+Alt+Left", "Ctrl+Alt+Left"],
    )
    .gnome(Gnome::whole(wm!("switch-to-workspace-left"))),
    row(WorkspaceFirst, "workspace-first", "First Workspace", InOverview, &["Super+Home"]),
    row(WorkspaceLast, "workspace-last", "Last Workspace", InOverview, &["Super+End"])
        .gnome(Gnome::whole(wm!("switch-to-workspace-last"))),
    row(
        ToWorkspaceNext,
        "to-workspace-next",
        "Move Window to the Next Workspace",
        InOverview,
        &["Super+Shift+Page_Down", "Super+Alt+Shift+Right", "Ctrl+Alt+Shift+Right"],
    )
    .gnome(Gnome::whole(wm!("move-to-workspace-right"))),
    row(
        ToWorkspacePrevious,
        "to-workspace-previous",
        "Move Window to the Previous Workspace",
        InOverview,
        &["Super+Shift+Page_Up", "Super+Alt+Shift+Left", "Ctrl+Alt+Shift+Left"],
    )
    .gnome(Gnome::whole(wm!("move-to-workspace-left"))),
    row(
        ToWorkspaceFirst,
        "to-workspace-first",
        "Move Window to the First Workspace",
        InOverview,
        &["Super+Shift+Home"],
    ),
    row(ToWorkspaceLast, "to-workspace-last", "Move Window to the Last Workspace", InOverview, &["Super+Shift+End"])
        .gnome(Gnome::whole(wm!("move-to-workspace-last"))),
    // Typing
    row(InputNext, "input-next", "Next Keyboard Layout", OverPopups, &["Super+space", "XF86Keyboard"])
        .gnome(Gnome::whole(wm!("switch-input-source"))),
    row(
        InputPrevious,
        "input-previous",
        "Previous Keyboard Layout",
        OverPopups,
        &["Super+Shift+space", "Shift+XF86Keyboard"],
    )
    .gnome(Gnome::whole(wm!("switch-input-source-backward"))),
    row(RestoreShortcuts, "restore-shortcuts", "Take Shortcuts Back from an App", OnWindows, &["Super+Escape"])
        .gnome(Gnome::whole(&["org.gnome.mutter.wayland.keybindings restore-shortcuts"]))
        .waits("2B"),
    row(StopInputCapture, "stop-input-capture", "Stop Input Capture", Always, &["Super+Shift+Escape"])
        .gnome(Gnome::whole(mutter!("cancel-input-capture")))
        .waits("3B"),
    // Seeing
    row(Zoom, "zoom", "Zoom", Always, &["Super+Alt+8"]).gnome(Gnome::whole(media!("magnifier"))).waits("4D"),
    row(ZoomIn, "zoom-in", "Zoom In", Always, &["Super+Alt+equal"])
        .gnome(Gnome::whole(media!("magnifier-zoom-in")))
        .waits("4D"),
    row(ZoomOut, "zoom-out", "Zoom Out", Always, &["Super+Alt+minus"])
        .gnome(Gnome::whole(media!("magnifier-zoom-out")))
        .waits("4D"),
    told("screen-reader", "Screen Reader", Always, &["Super+Alt+s"])
        .gnome(Gnome::whole(media!("screenreader")))
        .waits("4D"),
    // Sound, films and light
    told("volume-up", "Volume Up", Always, &["XF86AudioRaiseVolume"])
        .gnome(Gnome::fixed(media!("volume-up", "volume-up-static")))
        .waits("2F"),
    told("volume-down", "Volume Down", Always, &["XF86AudioLowerVolume"])
        .gnome(Gnome::fixed(media!("volume-down", "volume-down-static")))
        .waits("2F"),
    told("volume-up-precise", "Volume Up a Little", Always, &["Shift+XF86AudioRaiseVolume"])
        .gnome(Gnome::fixed(media!("volume-up-precise", "volume-up-precise-static")))
        .waits("2F"),
    told("volume-down-precise", "Volume Down a Little", Always, &["Shift+XF86AudioLowerVolume"])
        .gnome(Gnome::fixed(media!("volume-down-precise", "volume-down-precise-static")))
        .waits("2F"),
    told("volume-mute", "Mute", Always, &["XF86AudioMute"])
        .gnome(Gnome::fixed(media!("volume-mute", "volume-mute-static")))
        .waits("2F"),
    told("microphone-mute", "Mute Microphone", Always, &["XF86AudioMicMute"])
        .gnome(Gnome::fixed(media!("mic-mute", "mic-mute-static")))
        .waits("2F"),
    told("media-play", "Play or Pause", Always, &["XF86AudioPlay"])
        .gnome(Gnome::fixed(media!("play", "play-static")))
        .waits("2H"),
    told("media-pause", "Pause", Always, &["XF86AudioPause"])
        .gnome(Gnome::fixed(media!("pause", "pause-static")))
        .waits("2H"),
    told("media-stop", "Stop Playback", Always, &["XF86AudioStop"])
        .gnome(Gnome::fixed(media!("stop", "stop-static")))
        .waits("2H"),
    told("media-next", "Next Track", Always, &["XF86AudioNext"])
        .gnome(Gnome::fixed(media!("next", "next-static")))
        .waits("2H"),
    told("media-previous", "Previous Track", Always, &["XF86AudioPrev"])
        .gnome(Gnome::fixed(media!("previous", "previous-static")))
        .waits("2H"),
    told("brightness-up", "Brightness Up", Always, &["XF86MonBrightnessUp"])
        .gnome(Gnome::whole(shell!("screen-brightness-up")))
        .waits("2F"),
    told("brightness-down", "Brightness Down", Always, &["XF86MonBrightnessDown"])
        .gnome(Gnome::whole(shell!("screen-brightness-down")))
        .waits("2F"),
    told("brightness-up-here", "Brightness Up on This Display", Always, &["Shift+XF86MonBrightnessUp"])
        .gnome(Gnome::whole(shell!("screen-brightness-up-monitor")))
        .waits("2F"),
    told("brightness-down-here", "Brightness Down on This Display", Always, &["Shift+XF86MonBrightnessDown"])
        .gnome(Gnome::whole(shell!("screen-brightness-down-monitor")))
        .waits("2F"),
    told("keyboard-light-up", "Keyboard Light Up", Always, &["XF86KbdBrightnessUp"])
        .gnome(Gnome::fixed(media!("keyboard-brightness-up", "keyboard-brightness-up-static")))
        .waits("3E"),
    told("keyboard-light-down", "Keyboard Light Down", Always, &["XF86KbdBrightnessDown"])
        .gnome(Gnome::fixed(media!("keyboard-brightness-down", "keyboard-brightness-down-static")))
        .waits("3E"),
    told("keyboard-light", "Keyboard Light On or Off", Always, &["XF86KbdLightOnOff"])
        .gnome(Gnome::fixed(media!("keyboard-brightness-toggle", "keyboard-brightness-toggle-static")))
        .waits("3E"),
];
