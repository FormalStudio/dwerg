//! Every action there is, with its name in the file, where it works and GNOME's keys for it.
//!
//! The order is that of the list in the settings. Of two actions with one shortcut the first one has it.

use super::{
    Action::{self, *},
    Corner, Cycle, Scope, Side, Works,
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
}

const fn row(
    action: Action,
    name: &'static str,
    label: &'static str,
    works: Works,
    keys: &'static [&'static str],
) -> Row {
    Row { action, name, label, scope: Scope::Any, works, keys }
}

const fn free(action: Action, name: &'static str, label: &'static str, keys: &'static [&'static str]) -> Row {
    Row { action, name, label, scope: Scope::Free, works: Works::OnWindows, keys }
}

const fn tiled(action: Action, name: &'static str, label: &'static str, keys: &'static [&'static str]) -> Row {
    Row { action, name, label, scope: Scope::Tiled, works: Works::OnWindows, keys }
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
    row(Overview, "overview", "Overview", OverPopups, &[]),
    row(Apps, "apps", "App Grid", OverPopups, &["Super+a"]),
    row(OverviewNext, "overview-next", "From the Desktop to the Overview and the Apps", InOverview, &["Super+Alt+Up"]),
    row(
        OverviewPrevious,
        "overview-previous",
        "From the Apps to the Overview and the Desktop",
        InOverview,
        &["Super+Alt+Down"],
    ),
    popup("quick-settings", "Quick Settings", &["Super+s"]),
    popup("calendar", "Calendar", &["Super+v", "Super+m"]),
    popup("emoji", "Emoji Picker", &["Super+period"]),
    popup("clipboard", "Clipboard History", &[]),
    popup("run", "Run a Command", &["Alt+F2"]),
    popup("log-out", "Log Out", &["Ctrl+Alt+Delete"]),
    told("focus-notification", "Go to the Notification", OverPopups, &["Super+n"]),
    row(Lock, "lock", "Lock Screen", OverPopups, &["Super+l"]),
    told("screenshot", "Take a Screenshot", OverPopups, &["Print"]),
    told("screenshot-window", "Take a Screenshot of a Window", OverPopups, &["Alt+Print"]),
    told("screenshot-screen", "Take a Screenshot at Once", OverPopups, &["Shift+Print"]),
    told("record", "Record the Screen", OverPopups, &["Ctrl+Alt+Shift+r"]),
    told("help", "Help", InOverview, &["Super+F1"]),
    // Windows
    cycle(Cycle::AltTab, false, "alt-tab", "Switch with Alt+Tab", &["Alt+Tab"]),
    cycle(Cycle::AltTab, true, "alt-tab-back", "Switch with Alt+Tab, Backwards", &["Alt+Shift+Tab"]),
    cycle(Cycle::SuperTab, false, "super-tab", "Switch with Super+Tab", &["Super+Tab"]),
    cycle(Cycle::SuperTab, true, "super-tab-back", "Switch with Super+Tab, Backwards", &["Super+Shift+Tab"]),
    cycle(
        Cycle::OfApp,
        false,
        "switch-windows-of-app",
        "Switch Windows of an App",
        &["Super+AboveTab", "Alt+AboveTab"],
    ),
    cycle(
        Cycle::OfApp,
        true,
        "switch-windows-of-app-back",
        "Switch Windows of an App, Backwards",
        &["Super+Shift+AboveTab", "Alt+Shift+AboveTab"],
    ),
    cycle(Cycle::Windows, false, "cycle-windows", "Switch Windows at Once", &["Alt+Escape"]),
    cycle(Cycle::Windows, true, "cycle-windows-back", "Switch Windows at Once, Backwards", &["Alt+Shift+Escape"]),
    cycle(Cycle::WindowsOfApp, false, "cycle-windows-of-app", "Switch Windows of an App at Once", &["Alt+F6"]),
    cycle(
        Cycle::WindowsOfApp,
        true,
        "cycle-windows-of-app-back",
        "Switch Windows of an App at Once, Backwards",
        &["Alt+Shift+F6"],
    ),
    cycle(Cycle::Regions, false, "switch-regions", "Switch Between Bar, Dash and Desktop", &["Ctrl+Alt+Tab"]),
    cycle(
        Cycle::Regions,
        true,
        "switch-regions-back",
        "Switch Between Bar, Dash and Desktop, Backwards",
        &["Ctrl+Alt+Shift+Tab"],
    ),
    cycle(
        Cycle::RegionsAtOnce,
        false,
        "cycle-regions",
        "Switch Between Bar, Dash and Desktop at Once",
        &["Ctrl+Alt+Escape"],
    ),
    cycle(
        Cycle::RegionsAtOnce,
        true,
        "cycle-regions-back",
        "Switch Between Bar, Dash and Desktop at Once, Backwards",
        &["Ctrl+Alt+Shift+Escape"],
    ),
    row(Close, "close", "Close Window", OnWindows, &["Alt+F4"]),
    row(Minimise, "minimise", "Minimize Window", OnWindows, &["Super+h"]),
    free(Maximise, "maximise", "Maximize Window", &["Super+Up", "Super+KP_5"]),
    free(Restore, "restore", "Restore or Untile Window", &["Super+Down"]),
    row(Unmaximise, "unmaximise", "Restore Window", OnWindows, &["Alt+F5"]),
    row(ToggleMaximised, "toggle-maximised", "Maximize or Restore Window", OnWindows, &["Alt+F10"]),
    row(Fullscreen, "fullscreen", "Fullscreen", OnWindows, &[]),
    row(Move, "move", "Move Window with the Keyboard", OnWindows, &["Alt+F7"]),
    row(Resize, "resize", "Resize Window with the Keyboard", OnWindows, &["Alt+F8"]),
    row(WindowMenu, "window-menu", "Window Menu", OnWindows, &["Alt+space"]),
    free(Tile(Side::Left), "tile-left", "Tile Window at the Left", &["Super+Left", "Super+KP_4"]),
    free(Tile(Side::Right), "tile-right", "Tile Window at the Right", &["Super+Right", "Super+KP_6"]),
    free(Tile(Side::Up), "tile-top", "Tile Window at the Top", &["Super+KP_8"]),
    free(Tile(Side::Down), "tile-bottom", "Tile Window at the Bottom", &["Super+KP_2"]),
    free(TileCorner(Corner::TopLeft), "tile-top-left", "Tile Window at the Top Left", &["Super+KP_7"]),
    free(TileCorner(Corner::TopRight), "tile-top-right", "Tile Window at the Top Right", &["Super+KP_9"]),
    free(TileCorner(Corner::BottomLeft), "tile-bottom-left", "Tile Window at the Bottom Left", &["Super+KP_1"]),
    free(TileCorner(Corner::BottomRight), "tile-bottom-right", "Tile Window at the Bottom Right", &["Super+KP_3"]),
    // Tiling layouts
    row(ChooseLayout, "choose-layout", "Choose a Layout", InOverview, &["Super+t"]),
    row(Float, "float", "Take Window out of the Tiles", OnWindows, &["Super+Shift+t"]),
    tiled(Focus(Side::Left), "focus-left", "Focus Window at the Left", &["Super+Left"]),
    tiled(Focus(Side::Right), "focus-right", "Focus Window at the Right", &["Super+Right"]),
    tiled(Focus(Side::Up), "focus-up", "Focus Window Above", &["Super+Up"]),
    tiled(Focus(Side::Down), "focus-down", "Focus Window Below", &["Super+Down"]),
    tiled(IntoColumn(Side::Left), "into-column-left", "Into the Column at the Left", &["Super+Ctrl+Left"]),
    tiled(IntoColumn(Side::Right), "into-column-right", "Into the Column at the Right", &["Super+Ctrl+Right"]),
    tiled(NextSize, "next-size", "Next Window Size", &["Super+r"]),
    tiled(PreviousSize, "previous-size", "Previous Window Size", &["Super+Shift+r"]),
    row(MoveTo(Side::Left), "move-left", "Move Window Left", OnWindows, &["Super+Shift+Left"]),
    row(MoveTo(Side::Right), "move-right", "Move Window Right", OnWindows, &["Super+Shift+Right"]),
    row(MoveTo(Side::Up), "move-up", "Move Window Up", OnWindows, &["Super+Shift+Up"]),
    row(MoveTo(Side::Down), "move-down", "Move Window Down", OnWindows, &["Super+Shift+Down"]),
    row(
        ToDisplay(Side::Left),
        "to-display-left",
        "Move Window to the Display at the Left",
        OnWindows,
        &["Super+Ctrl+Shift+Left"],
    ),
    row(
        ToDisplay(Side::Right),
        "to-display-right",
        "Move Window to the Display at the Right",
        OnWindows,
        &["Super+Ctrl+Shift+Right"],
    ),
    row(ToDisplay(Side::Up), "to-display-up", "Move Window to the Display Above", OnWindows, &["Super+Ctrl+Shift+Up"]),
    row(
        ToDisplay(Side::Down),
        "to-display-down",
        "Move Window to the Display Below",
        OnWindows,
        &["Super+Ctrl+Shift+Down"],
    ),
    row(RotationLock, "rotation-lock", "Lock Rotation", OverPopups, &["Super+o", "XF86RotationLockToggle"]),
    row(Displays, "displays", "Switch Displays", OverPopups, &["Super+p", "XF86Display"]),
    // Workspaces
    row(Workspace(1), "workspace-1", "Workspace 1", InOverview, &["Super+1"]),
    row(Workspace(2), "workspace-2", "Workspace 2", InOverview, &["Super+2"]),
    row(Workspace(3), "workspace-3", "Workspace 3", InOverview, &["Super+3"]),
    row(Workspace(4), "workspace-4", "Workspace 4", InOverview, &["Super+4"]),
    row(Workspace(5), "workspace-5", "Workspace 5", InOverview, &["Super+5"]),
    row(Workspace(6), "workspace-6", "Workspace 6", InOverview, &["Super+6"]),
    row(Workspace(7), "workspace-7", "Workspace 7", InOverview, &["Super+7"]),
    row(Workspace(8), "workspace-8", "Workspace 8", InOverview, &["Super+8"]),
    row(Workspace(9), "workspace-9", "Workspace 9", InOverview, &["Super+9"]),
    row(ToWorkspace(1), "to-workspace-1", "Move Window to Workspace 1", InOverview, &["Super+Shift+1"]),
    row(ToWorkspace(2), "to-workspace-2", "Move Window to Workspace 2", InOverview, &["Super+Shift+2"]),
    row(ToWorkspace(3), "to-workspace-3", "Move Window to Workspace 3", InOverview, &["Super+Shift+3"]),
    row(ToWorkspace(4), "to-workspace-4", "Move Window to Workspace 4", InOverview, &["Super+Shift+4"]),
    row(ToWorkspace(5), "to-workspace-5", "Move Window to Workspace 5", InOverview, &["Super+Shift+5"]),
    row(ToWorkspace(6), "to-workspace-6", "Move Window to Workspace 6", InOverview, &["Super+Shift+6"]),
    row(ToWorkspace(7), "to-workspace-7", "Move Window to Workspace 7", InOverview, &["Super+Shift+7"]),
    row(ToWorkspace(8), "to-workspace-8", "Move Window to Workspace 8", InOverview, &["Super+Shift+8"]),
    row(ToWorkspace(9), "to-workspace-9", "Move Window to Workspace 9", InOverview, &["Super+Shift+9"]),
    row(
        WorkspaceNext,
        "workspace-next",
        "Next Workspace",
        InOverview,
        &["Super+Page_Down", "Super+Alt+Right", "Ctrl+Alt+Right"],
    ),
    row(
        WorkspacePrevious,
        "workspace-previous",
        "Previous Workspace",
        InOverview,
        &["Super+Page_Up", "Super+Alt+Left", "Ctrl+Alt+Left"],
    ),
    row(WorkspaceFirst, "workspace-first", "First Workspace", InOverview, &["Super+Home"]),
    row(WorkspaceLast, "workspace-last", "Last Workspace", InOverview, &["Super+End"]),
    row(
        ToWorkspaceNext,
        "to-workspace-next",
        "Move Window to the Next Workspace",
        InOverview,
        &["Super+Shift+Page_Down", "Super+Alt+Shift+Right", "Ctrl+Alt+Shift+Right"],
    ),
    row(
        ToWorkspacePrevious,
        "to-workspace-previous",
        "Move Window to the Previous Workspace",
        InOverview,
        &["Super+Shift+Page_Up", "Super+Alt+Shift+Left", "Ctrl+Alt+Shift+Left"],
    ),
    row(
        ToWorkspaceFirst,
        "to-workspace-first",
        "Move Window to the First Workspace",
        InOverview,
        &["Super+Shift+Home"],
    ),
    row(ToWorkspaceLast, "to-workspace-last", "Move Window to the Last Workspace", InOverview, &["Super+Shift+End"]),
    // Typing
    row(InputNext, "input-next", "Next Keyboard Layout", OverPopups, &["Super+space", "XF86Keyboard"]),
    row(
        InputPrevious,
        "input-previous",
        "Previous Keyboard Layout",
        OverPopups,
        &["Super+Shift+space", "Shift+XF86Keyboard"],
    ),
    row(RestoreShortcuts, "restore-shortcuts", "Take Shortcuts Back from an App", OnWindows, &["Super+Escape"]),
    row(StopInputCapture, "stop-input-capture", "Stop Input Capture", Always, &["Super+Shift+Escape"]),
    // Seeing
    row(Zoom, "zoom", "Zoom", Always, &["Super+Alt+8"]),
    row(ZoomIn, "zoom-in", "Zoom In", Always, &["Super+Alt+equal"]),
    row(ZoomOut, "zoom-out", "Zoom Out", Always, &["Super+Alt+minus"]),
    told("screen-reader", "Screen Reader", Always, &["Super+Alt+s"]),
    // Sound, films and light
    told("volume-up", "Volume Up", Always, &["XF86AudioRaiseVolume"]),
    told("volume-down", "Volume Down", Always, &["XF86AudioLowerVolume"]),
    told("volume-up-precise", "Volume Up a Little", Always, &["Shift+XF86AudioRaiseVolume"]),
    told("volume-down-precise", "Volume Down a Little", Always, &["Shift+XF86AudioLowerVolume"]),
    told("volume-mute", "Mute", Always, &["XF86AudioMute"]),
    told("microphone-mute", "Mute Microphone", Always, &["XF86AudioMicMute"]),
    told("media-play", "Play or Pause", Always, &["XF86AudioPlay"]),
    told("media-pause", "Pause", Always, &["XF86AudioPause"]),
    told("media-stop", "Stop Playback", Always, &["XF86AudioStop"]),
    told("media-next", "Next Track", Always, &["XF86AudioNext"]),
    told("media-previous", "Previous Track", Always, &["XF86AudioPrev"]),
    told("brightness-up", "Brightness Up", Always, &["XF86MonBrightnessUp"]),
    told("brightness-down", "Brightness Down", Always, &["XF86MonBrightnessDown"]),
    told("brightness-up-here", "Brightness Up on This Display", Always, &["Shift+XF86MonBrightnessUp"]),
    told("brightness-down-here", "Brightness Down on This Display", Always, &["Shift+XF86MonBrightnessDown"]),
    told("keyboard-light-up", "Keyboard Light Up", Always, &["XF86KbdBrightnessUp"]),
    told("keyboard-light-down", "Keyboard Light Down", Always, &["XF86KbdBrightnessDown"]),
    told("keyboard-light", "Keyboard Light On or Off", Always, &["XF86KbdLightOnOff"]),
];
