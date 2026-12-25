//! The sections of the file whose settings need no more than a line each.

use std::{collections::BTreeMap, path::PathBuf};

use crate::{
    keys::{HotCorner, SCROLL},
    record::{Colour, Plugin, choices, table},
};

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

table! {
    /// How things look.
    pub struct Appearance {
        /// Whether the desktop and its apps are light or dark.
        pub style: Scheme = Scheme::Light => Appearance / Shown: "Style" {
            words: "dark night light theme mode", gnome: &["org.gnome.desktop.interface color-scheme"],
        },
        /// How much what is behind a popup or a see-through part of a window is blurred, from 0 for not at all to 1.
        pub blur: f64 = 1. => Appearance / Shown: "Blur" { range: Some((0., 1.)), words: "transparency glass" },
        /// The cursor theme by its name, or the system's own.
        pub cursor: Option<String> = None => Appearance / Shown: "Cursor" {
            words: "mouse pointer theme", gnome: &["org.gnome.desktop.interface cursor-theme"],
        },
        /// The size of the pointer, in logical pixels.
        pub cursor_size: u32 = 24 => Appearance / Shown: "Cursor Size" {
            range: Some((1., 256.)), unit: "px", words: "mouse pointer large", gnome: &["org.gnome.desktop.interface cursor-size"],
        },
        /// Colours in place of the theme's, by the names of `docs/design/shared/spec.md`, each like `#36363a`.
        pub colours: BTreeMap<String, Colour> = BTreeMap::new() => Appearance / File: "Colours" {
            words: "tokens theme colors",
        },
        /// The icon theme, by the name of its folder.
        pub icons: String = "Adwaita".into() => Appearance / Shown: "Icons" {
            words: "theme", gnome: &["org.gnome.desktop.interface icon-theme"],
        },
    }

    /// How things move.
    pub struct Motion {
        /// No motion that is only for show.
        pub reduced: bool = false => Accessibility / Shown: "Reduce Motion" {
            words: "animations effects", gnome: &["org.gnome.desktop.interface enable-animations"], plugin: Plugin::Read,
        },
    }

    /// How windows share a workspace.
    pub struct Tiling {
        /// Whether windows lie where they are put, fill the screen, or are columns side by side that go past it.
        pub layout: TilingLayout = TilingLayout::Free => Windows / Shown: "Layout" {
            words: "tiling tiles dwindle hyprland scrolling niri columns strip floating",
        },
        /// Between two windows side by side.
        pub gap: f64 = 0. => Windows / Shown: "Gap" {
            range: Some((0., 64.)), unit: "px", words: "tiling space between windows",
        },
        /// Between windows and the edges of the screen.
        pub outer_gap: f64 = 0. => Windows / Shown: "Gap at the Edges" {
            range: Some((0., 64.)), unit: "px", words: "tiling space around windows margin",
        },
        /// The sizes that the shortcut for the next size goes through, as shares of the screen.
        pub widths: Vec<f64> = vec![1. / 3., 0.5, 2. / 3., 1.] => Windows / Advanced: "Sizes" {
            range: Some((0.1, 1.)), words: "tiling preset column width next",
        },
        /// How wide a new column is, as a share of the screen.
        pub column_width: f64 = 0.5 => Windows / Shown: "Width of a New Column" {
            range: Some((0.1, 1.)), words: "tiling scrolling strip",
        },
        /// Where columns go when one of them gets the focus.
        pub follow: Follow = Follow::Least => Windows / Advanced: "Show the Focused Column" {
            words: "tiling scrolling strip centre center",
        },
    }

    /// Text.
    pub struct Fonts {
        /// How much larger than its set size all text is.
        pub scale: f64 = 1. => Appearance / Shown: "Text Size" {
            range: Some((0.5, 3.)), words: "large scaling factor",
            gnome: &["org.gnome.desktop.interface text-scaling-factor"],
        },
    }

    /// The top bar.
    pub struct Bar {
        /// Its items from the edge where a line of text begins.
        pub left: Vec<String> = list(&["workspaces"]) => Bar / Shown: "Start" {
            words: "top panel items left", plugin: Plugin::Read,
        },
        /// Its items in the middle.
        pub center: Vec<String> = list(&["clock"]) => Bar / Shown: "Middle" {
            words: "top panel items centre", plugin: Plugin::Read,
        },
        /// Its items up to the edge where a line of text ends.
        pub right: Vec<String> = list(&["plugins", "tray", "indicators", "input", "status"]) => Bar / Shown: "End" {
            words: "top panel items right", plugin: Plugin::Read,
        },
    }

    /// The clock in the bar.
    pub struct Clock {
        /// Its hours, or the region's.
        pub format: Option<Hours> = None => Region / Shown: "Time Format" {
            words: "am pm hours", gnome: &["org.gnome.desktop.interface clock-format"],
        },
        /// The day and the month.
        pub date: bool = true => Region / Shown: "Date in the Bar" {
            words: "clock day month", gnome: &["org.gnome.desktop.interface clock-show-date"],
        },
        /// The day of the week.
        pub weekday: bool = false => Region / Shown: "Day of the Week in the Bar" {
            words: "clock", gnome: &["org.gnome.desktop.interface clock-show-weekday"],
        },
        /// The seconds.
        pub seconds: bool = false => Region / Shown: "Seconds in the Bar" {
            words: "clock", gnome: &["org.gnome.desktop.interface clock-show-seconds"],
        },
    }

    /// The dash of the overview, and the dock it becomes on the desktop.
    pub struct Dock {
        /// The apps that are always in it, by the names of their desktop files.
        pub pinned: Vec<String> = ["Epiphany", "Calendar", "Music", "Nautilus", "Software", "TextEditor"]
            .map(|app| format!("org.gnome.{app}")).into() => Bar / Shown: "Pinned Apps" {
            words: "dash favourites favorites launcher", gnome: &["org.gnome.shell favorite-apps"], plugin: Plugin::Read,
        },
        /// What a click on an app does.
        pub click: Click = Click::Focus => Bar / Shown: "Click on an App" { words: "dash launch new instance" },
        /// Whether running apps that are not pinned are in it.
        pub running: bool = true => Bar / Advanced: "Running Apps" { words: "dash open" },
        /// The largest size of an icon in pixels, or GNOME's.
        pub icon_size: Option<u32> = None => Bar / Shown: "Icon Size" { range: Some((24., 96.)), unit: "px", words: "dash" },
    }

    /// The overview.
    pub struct Overview {
        /// The corner of a display that opens it when the pointer is pushed into it.
        pub hot_corner: HotCorner = HotCorner::TopLeft => Workspaces / Shown: "Hot Corner" {
            words: "activities pointer edge", gnome: &["org.gnome.desktop.interface enable-hot-corners"],
        },
    }

    /// Who may do what others may not.
    pub struct Privacy {
        /// Programs that may record the screen, type and read the clipboard, by the full path of their file.
        pub allowed_programs: Vec<PathBuf> = Vec::new() => Privacy / Shown: "Allowed Programs" {
            words: "record screen type clipboard permission", plugin: Plugin::Never, opens: true,
        },
        /// Sandboxed apps that may draw over others, by app id.
        pub allowed_overlays: Vec<String> = Vec::new() => Privacy / Advanced: "Allowed Overlays" {
            words: "game flatpak permission", plugin: Plugin::Never, opens: true,
        },
    }

    /// What differs for one app: `[apps."steam_app_620"]`.
    pub struct App {
        /// Whether its windows are games. Without it that is told from what is known of them.
        pub game: Option<bool> = None => Apps / Advanced: "Is a Game" { words: "gaming fullscreen" },
        /// Whether the pointer stays on its screen while it is fullscreen and in use. Without it that is so for a game.
        pub hold_pointer: Option<bool> = None => Apps / Advanced: "Keep the Pointer on Its Screen" {
            words: "game mouse confine fullscreen",
        },
        /// How far it scrolls, as a factor on what others do.
        pub scroll_speed: Option<f64> = None => Apps / Advanced: "Scroll Speed" { range: SCROLL, words: "wheel touchpad" },
    }
}

choices! {
    /// Light or dark.
    pub enum Scheme {
        /// Dark text on light.
        Light = "light": "Light",
        /// Light text on dark.
        Dark = "dark": "Dark",
    }

    /// How windows are laid out.
    pub enum TilingLayout {
        /// Where the user puts them.
        Free = "free": "Free",
        /// Each new one halves the one in use.
        Dwindle = "dwindle": "Split",
        /// In columns, of which the screen shows a part.
        Scrolling = "scrolling": "Scrolling",
    }

    /// Where columns go when one of them gets the focus.
    pub enum Follow {
        /// No further than until all of it is seen.
        Least = "least": "Move Least",
        /// Until it is in the middle.
        Centre = "centre": "In the Middle",
    }

    /// How many hours the clock counts to.
    pub enum Hours {
        /// 0 to 23.
        Day = "24h": "24-hour",
        /// Twice 1 to 12.
        HalfDay = "12h": "AM/PM",
    }

    /// What a click on an app in the dock does.
    pub enum Click {
        /// Goes to the app's window, or starts it.
        Focus = "focus": "Go to Its Window",
        /// The same, and out of sight when it is there already.
        FocusOrMinimise = "focus-or-minimise": "Go to Its Window or Minimize It",
        /// Opens another window.
        NewWindow = "new-window": "Open a New Window",
    }
}
