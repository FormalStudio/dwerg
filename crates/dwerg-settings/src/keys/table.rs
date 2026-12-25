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
    pub scope: Scope,
    pub works: Works,
    pub keys: &'static [&'static str],
}

const fn row(action: Action, name: &'static str, works: Works, keys: &'static [&'static str]) -> Row {
    Row { action, name, scope: Scope::Any, works, keys }
}

const fn free(action: Action, name: &'static str, keys: &'static [&'static str]) -> Row {
    Row { action, name, scope: Scope::Free, works: Works::OnWindows, keys }
}

const fn tiled(action: Action, name: &'static str, keys: &'static [&'static str]) -> Row {
    Row { action, name, scope: Scope::Tiled, works: Works::OnWindows, keys }
}

const fn popup(name: &'static str, keys: &'static [&'static str]) -> Row {
    row(Surface(name), name, Works::OverPopups, keys)
}

const fn told(name: &'static str, works: Works, keys: &'static [&'static str]) -> Row {
    row(Tell(name), name, works, keys)
}

const fn cycle(which: Cycle, back: bool, name: &'static str, keys: &'static [&'static str]) -> Row {
    row(Switch { which, back }, name, Works::OnWindows, keys)
}

use Works::{Always, InOverview, OnWindows, OverPopups};

pub(super) static ROWS: &[Row] = &[
    row(Overview, "overview", OverPopups, &[]),
    row(Apps, "apps", OverPopups, &["Super+a"]),
    row(OverviewNext, "overview-next", InOverview, &["Super+Alt+Up"]),
    row(OverviewPrevious, "overview-previous", InOverview, &["Super+Alt+Down"]),
    popup("quick-settings", &["Super+s"]),
    popup("calendar", &["Super+v", "Super+m"]),
    popup("emoji", &["Super+period"]),
    popup("clipboard", &[]),
    popup("run", &["Alt+F2"]),
    popup("log-out", &["Ctrl+Alt+Delete"]),
    told("focus-notification", OverPopups, &["Super+n"]),
    row(Lock, "lock", OverPopups, &["Super+l"]),
    told("screenshot", OverPopups, &["Print"]),
    told("screenshot-window", OverPopups, &["Alt+Print"]),
    told("screenshot-screen", OverPopups, &["Shift+Print"]),
    told("record", OverPopups, &["Ctrl+Alt+Shift+r"]),
    told("help", InOverview, &["Super+F1"]),
    // Windows
    cycle(Cycle::AltTab, false, "alt-tab", &["Alt+Tab"]),
    cycle(Cycle::AltTab, true, "alt-tab-back", &["Alt+Shift+Tab"]),
    cycle(Cycle::SuperTab, false, "super-tab", &["Super+Tab"]),
    cycle(Cycle::SuperTab, true, "super-tab-back", &["Super+Shift+Tab"]),
    cycle(Cycle::OfApp, false, "switch-windows-of-app", &["Super+AboveTab", "Alt+AboveTab"]),
    cycle(Cycle::OfApp, true, "switch-windows-of-app-back", &["Super+Shift+AboveTab", "Alt+Shift+AboveTab"]),
    cycle(Cycle::Windows, false, "cycle-windows", &["Alt+Escape"]),
    cycle(Cycle::Windows, true, "cycle-windows-back", &["Alt+Shift+Escape"]),
    cycle(Cycle::WindowsOfApp, false, "cycle-windows-of-app", &["Alt+F6"]),
    cycle(Cycle::WindowsOfApp, true, "cycle-windows-of-app-back", &["Alt+Shift+F6"]),
    cycle(Cycle::Regions, false, "switch-regions", &["Ctrl+Alt+Tab"]),
    cycle(Cycle::Regions, true, "switch-regions-back", &["Ctrl+Alt+Shift+Tab"]),
    cycle(Cycle::RegionsAtOnce, false, "cycle-regions", &["Ctrl+Alt+Escape"]),
    cycle(Cycle::RegionsAtOnce, true, "cycle-regions-back", &["Ctrl+Alt+Shift+Escape"]),
    row(Close, "close", OnWindows, &["Alt+F4"]),
    row(Minimise, "minimise", OnWindows, &["Super+h"]),
    free(Maximise, "maximise", &["Super+Up", "Super+KP_5"]),
    free(Restore, "restore", &["Super+Down"]),
    row(Unmaximise, "unmaximise", OnWindows, &["Alt+F5"]),
    row(ToggleMaximised, "toggle-maximised", OnWindows, &["Alt+F10"]),
    row(Fullscreen, "fullscreen", OnWindows, &[]),
    row(Move, "move", OnWindows, &["Alt+F7"]),
    row(Resize, "resize", OnWindows, &["Alt+F8"]),
    row(WindowMenu, "window-menu", OnWindows, &["Alt+space"]),
    free(Tile(Side::Left), "tile-left", &["Super+Left", "Super+KP_4"]),
    free(Tile(Side::Right), "tile-right", &["Super+Right", "Super+KP_6"]),
    free(Tile(Side::Up), "tile-top", &["Super+KP_8"]),
    free(Tile(Side::Down), "tile-bottom", &["Super+KP_2"]),
    free(TileCorner(Corner::TopLeft), "tile-top-left", &["Super+KP_7"]),
    free(TileCorner(Corner::TopRight), "tile-top-right", &["Super+KP_9"]),
    free(TileCorner(Corner::BottomLeft), "tile-bottom-left", &["Super+KP_1"]),
    free(TileCorner(Corner::BottomRight), "tile-bottom-right", &["Super+KP_3"]),
    // Tiling layouts
    row(ChooseLayout, "choose-layout", InOverview, &["Super+t"]),
    row(Float, "float", OnWindows, &["Super+Shift+t"]),
    tiled(Focus(Side::Left), "focus-left", &["Super+Left"]),
    tiled(Focus(Side::Right), "focus-right", &["Super+Right"]),
    tiled(Focus(Side::Up), "focus-up", &["Super+Up"]),
    tiled(Focus(Side::Down), "focus-down", &["Super+Down"]),
    tiled(IntoColumn(Side::Left), "into-column-left", &["Super+Ctrl+Left"]),
    tiled(IntoColumn(Side::Right), "into-column-right", &["Super+Ctrl+Right"]),
    tiled(NextSize, "next-size", &["Super+r"]),
    tiled(PreviousSize, "previous-size", &["Super+Shift+r"]),
    row(MoveTo(Side::Left), "move-left", OnWindows, &["Super+Shift+Left"]),
    row(MoveTo(Side::Right), "move-right", OnWindows, &["Super+Shift+Right"]),
    row(MoveTo(Side::Up), "move-up", OnWindows, &["Super+Shift+Up"]),
    row(MoveTo(Side::Down), "move-down", OnWindows, &["Super+Shift+Down"]),
    row(ToDisplay(Side::Left), "to-display-left", OnWindows, &["Super+Ctrl+Shift+Left"]),
    row(ToDisplay(Side::Right), "to-display-right", OnWindows, &["Super+Ctrl+Shift+Right"]),
    row(ToDisplay(Side::Up), "to-display-up", OnWindows, &["Super+Ctrl+Shift+Up"]),
    row(ToDisplay(Side::Down), "to-display-down", OnWindows, &["Super+Ctrl+Shift+Down"]),
    row(RotationLock, "rotation-lock", OverPopups, &["Super+o", "XF86RotationLockToggle"]),
    row(Displays, "displays", OverPopups, &["Super+p", "XF86Display"]),
    // Workspaces
    row(Workspace(1), "workspace-1", InOverview, &["Super+1"]),
    row(Workspace(2), "workspace-2", InOverview, &["Super+2"]),
    row(Workspace(3), "workspace-3", InOverview, &["Super+3"]),
    row(Workspace(4), "workspace-4", InOverview, &["Super+4"]),
    row(Workspace(5), "workspace-5", InOverview, &["Super+5"]),
    row(Workspace(6), "workspace-6", InOverview, &["Super+6"]),
    row(Workspace(7), "workspace-7", InOverview, &["Super+7"]),
    row(Workspace(8), "workspace-8", InOverview, &["Super+8"]),
    row(Workspace(9), "workspace-9", InOverview, &["Super+9"]),
    row(ToWorkspace(1), "to-workspace-1", InOverview, &["Super+Shift+1"]),
    row(ToWorkspace(2), "to-workspace-2", InOverview, &["Super+Shift+2"]),
    row(ToWorkspace(3), "to-workspace-3", InOverview, &["Super+Shift+3"]),
    row(ToWorkspace(4), "to-workspace-4", InOverview, &["Super+Shift+4"]),
    row(ToWorkspace(5), "to-workspace-5", InOverview, &["Super+Shift+5"]),
    row(ToWorkspace(6), "to-workspace-6", InOverview, &["Super+Shift+6"]),
    row(ToWorkspace(7), "to-workspace-7", InOverview, &["Super+Shift+7"]),
    row(ToWorkspace(8), "to-workspace-8", InOverview, &["Super+Shift+8"]),
    row(ToWorkspace(9), "to-workspace-9", InOverview, &["Super+Shift+9"]),
    row(WorkspaceNext, "workspace-next", InOverview, &["Super+Page_Down", "Super+Alt+Right", "Ctrl+Alt+Right"]),
    row(WorkspacePrevious, "workspace-previous", InOverview, &["Super+Page_Up", "Super+Alt+Left", "Ctrl+Alt+Left"]),
    row(WorkspaceFirst, "workspace-first", InOverview, &["Super+Home"]),
    row(WorkspaceLast, "workspace-last", InOverview, &["Super+End"]),
    row(
        ToWorkspaceNext,
        "to-workspace-next",
        InOverview,
        &["Super+Shift+Page_Down", "Super+Alt+Shift+Right", "Ctrl+Alt+Shift+Right"],
    ),
    row(
        ToWorkspacePrevious,
        "to-workspace-previous",
        InOverview,
        &["Super+Shift+Page_Up", "Super+Alt+Shift+Left", "Ctrl+Alt+Shift+Left"],
    ),
    row(ToWorkspaceFirst, "to-workspace-first", InOverview, &["Super+Shift+Home"]),
    row(ToWorkspaceLast, "to-workspace-last", InOverview, &["Super+Shift+End"]),
    // Typing
    row(InputNext, "input-next", OverPopups, &["Super+space", "XF86Keyboard"]),
    row(InputPrevious, "input-previous", OverPopups, &["Super+Shift+space", "Shift+XF86Keyboard"]),
    row(RestoreShortcuts, "restore-shortcuts", OnWindows, &["Super+Escape"]),
    row(StopInputCapture, "stop-input-capture", Always, &["Super+Shift+Escape"]),
    // Seeing
    row(Zoom, "zoom", Always, &["Super+Alt+8"]),
    row(ZoomIn, "zoom-in", Always, &["Super+Alt+equal"]),
    row(ZoomOut, "zoom-out", Always, &["Super+Alt+minus"]),
    told("screen-reader", Always, &["Super+Alt+s"]),
    // Sound, films and light
    told("volume-up", Always, &["XF86AudioRaiseVolume"]),
    told("volume-down", Always, &["XF86AudioLowerVolume"]),
    told("volume-up-precise", Always, &["Shift+XF86AudioRaiseVolume"]),
    told("volume-down-precise", Always, &["Shift+XF86AudioLowerVolume"]),
    told("volume-mute", Always, &["XF86AudioMute"]),
    told("microphone-mute", Always, &["XF86AudioMicMute"]),
    told("media-play", Always, &["XF86AudioPlay"]),
    told("media-pause", Always, &["XF86AudioPause"]),
    told("media-stop", Always, &["XF86AudioStop"]),
    told("media-next", Always, &["XF86AudioNext"]),
    told("media-previous", Always, &["XF86AudioPrev"]),
    told("brightness-up", Always, &["XF86MonBrightnessUp"]),
    told("brightness-down", Always, &["XF86MonBrightnessDown"]),
    told("brightness-up-here", Always, &["Shift+XF86MonBrightnessUp"]),
    told("brightness-down-here", Always, &["Shift+XF86MonBrightnessDown"]),
    told("keyboard-light-up", Always, &["XF86KbdBrightnessUp"]),
    told("keyboard-light-down", Always, &["XF86KbdBrightnessDown"]),
    told("keyboard-light", Always, &["XF86KbdLightOnOff"]),
];
