//! The sections of the file whose settings need no more than a line each.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use toml::Value;

use crate::record::{Colour, Either, Plugin, choices, table};

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

table! {
    /// How things look.
    pub struct Appearance {
        /// Whether the desktop and its apps are light or dark.
        pub style: Scheme = Scheme::Light => Appearance / Shown: "Style" {
            words: "dark night light theme mode", gnome: &["org.gnome.desktop.interface color-scheme"],
            import: Some(|said| Some(if said[0]?.as_str()? == "prefer-dark" { "dark" } else { "light" }.into())),
        },
        /// The colour of what is chosen, turned on or suggested: one of GNOME's, one like `#4385be`, the wallpaper's or
        /// the theme's.
        pub accent: Either<Accent, Colour> = Either::This(Accent::Blue) => Appearance / Shown: "Accent Color" {
            words: "highlight colour", gnome: &["org.gnome.desktop.interface accent-color"],
        },
        /// The picture behind the windows, or Dwerg's own.
        pub wallpaper: Option<PathBuf> = None => Appearance / Shown: "Wallpaper" {
            words: "background picture desktop image", gnome: &["org.gnome.desktop.background picture-uri"],
        },
        /// The one in the dark style, or the same.
        pub wallpaper_dark: Option<PathBuf> = None => Appearance / Shown: "Wallpaper in the Dark Style" {
            words: "background picture desktop image night", gnome: &["org.gnome.desktop.background picture-uri-dark"],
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
        /// The theme of the sounds that apps play, by the name of its folder.
        pub sounds: String = "freedesktop".into() => Sound / Shown: "Sound Theme" {
            words: "alert event", gnome: &["org.gnome.desktop.sound theme-name"],
        },
        /// Whether apps play a sound when something happens.
        pub event_sounds: bool = true => Sound / Shown: "Event Sounds" {
            words: "alert beep", gnome: &["org.gnome.desktop.sound event-sounds"],
        },
        /// The theme of GTK 3's apps, by the name of its folder. The dark style takes the one of this name and `-dark`.
        pub gtk3_theme: String = "adw-gtk3".into() => Appearance / Advanced: "GTK 3 Theme" {
            words: "legacy applications", gnome: &["org.gnome.desktop.interface gtk-theme"],
            import: Some(|said| Some(said[0]?.as_str()?.trim_end_matches("-dark").into())),
        },
    }

    /// How things move.
    pub struct Motion {
        /// No motion that is only for show.
        pub reduced: bool = false => Accessibility / Shown: "Reduce Motion" {
            words: "animations effects", gnome: &["org.gnome.desktop.interface enable-animations"], plugin: Plugin::Read,
            import: Some(|said| Some((!said[0]?.as_bool()?).into())),
        },
    }

    /// Text.
    pub struct Fonts {
        /// The font of windows and of the desktop, and its size in points.
        pub interface: String = "Adwaita Sans 11".into() => Appearance / Shown: "Interface Text" {
            words: "font typeface", gnome: &["org.gnome.desktop.interface font-name"],
        },
        /// The font of documents.
        pub document: String = "Adwaita Sans 12".into() => Appearance / Shown: "Document Text" {
            words: "font typeface", gnome: &["org.gnome.desktop.interface document-font-name"],
        },
        /// The font of terminals and code, whose letters are all as wide.
        pub monospace: String = "Adwaita Mono 11".into() => Appearance / Shown: "Monospace Text" {
            words: "font typeface terminal code", gnome: &["org.gnome.desktop.interface monospace-font-name"],
        },
        /// How much larger than its set size all text is.
        pub scale: f64 = 1. => Appearance / Shown: "Text Size" {
            range: Some((0.5, 3.)), words: "large scaling factor",
            gnome: &["org.gnome.desktop.interface text-scaling-factor"],
        },
        /// How much letters are moved onto the pixels.
        pub hinting: Hinting = Hinting::Slight => Appearance / Advanced: "Hinting" {
            words: "font sharp", gnome: &["org.gnome.desktop.interface font-hinting"],
        },
        /// How the edges of letters are smoothed.
        pub antialiasing: Antialiasing = Antialiasing::Greyscale => Appearance / Advanced: "Antialiasing" {
            words: "font smooth subpixel rgba", gnome: &["org.gnome.desktop.interface font-antialiasing"],
            import: Some(|said| Some(match said[0]?.as_str()? {
                "none" => "none",
                "grayscale" => "greyscale",
                "rgba" => "subpixel",
                _ => return None,
            }.into())),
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
        /// How full the battery is, as a number.
        pub battery_percentage: bool = false => Power / Shown: "Show Battery Percentage" {
            words: "bar top panel", gnome: &["org.gnome.desktop.interface show-battery-percentage"],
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
        /// The number of the week in the calendar.
        pub week_numbers: bool = false => Region / Shown: "Week Numbers" {
            words: "calendar", gnome: &["org.gnome.desktop.calendar show-weekdate"],
        },
    }

    /// The dash of the overview, and the dock it becomes on the desktop.
    pub struct Dock {
        /// The apps that are always in it, by the names of their desktop files.
        pub pinned: Vec<String> = ["Epiphany", "Calendar", "Music", "Nautilus", "Software", "TextEditor"]
            .map(|app| format!("org.gnome.{app}")).into() => Bar / Shown: "Pinned Apps" {
            words: "dash favourites favorites launcher", gnome: &["org.gnome.shell favorite-apps"], plugin: Plugin::Read,
            import: Some(|said| {
                let app = |app: &Value| Some(app.as_str()?.trim_end_matches(".desktop").into());
                said[0]?.as_array()?.iter().map(app).collect::<Option<Vec<Value>>>().map(Value::from)
            }),
        },
        /// What a click on an app does.
        pub click: Click = Click::Focus => Bar / Shown: "Click on an App" { words: "dash launch new instance" },
        /// Whether running apps that are not pinned are in it.
        pub running: bool = true => Bar / Advanced: "Running Apps" { words: "dash open" },
        /// The largest size of an icon in pixels, or GNOME's.
        pub icon_size: Option<u32> = None => Bar / Shown: "Icon Size" { range: Some((24., 96.)), unit: "px", words: "dash" },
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
        /// Whether its windows get round corners where they draw square ones. Without it, as all windows.
        pub round_corners: Option<bool> = None => Apps / Advanced: "Round Corners" { words: "shadow frame" },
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

    /// A colour for what is chosen, by its name.
    pub enum Accent {
        /// GNOME's.
        Blue = "blue": "Blue",
        /// GNOME's.
        Teal = "teal": "Teal",
        /// GNOME's.
        Green = "green": "Green",
        /// GNOME's.
        Yellow = "yellow": "Yellow",
        /// GNOME's.
        Orange = "orange": "Orange",
        /// GNOME's.
        Red = "red": "Red",
        /// GNOME's.
        Pink = "pink": "Pink",
        /// GNOME's.
        Purple = "purple": "Purple",
        /// GNOME's.
        Slate = "slate": "Slate",
        /// The strongest colour of the picture.
        Wallpaper = "wallpaper": "From the Wallpaper",
        /// The theme's own.
        Theme = "theme": "From the Theme",
    }

    /// How much letters are moved onto the pixels.
    pub enum Hinting {
        /// Not at all.
        None = "none": "None",
        /// Up and down only.
        Slight = "slight": "Slight",
        /// Between the two others.
        Medium = "medium": "Medium",
        /// Both ways.
        Full = "full": "Full",
    }

    /// How the edges of letters are smoothed.
    pub enum Antialiasing {
        /// Not at all.
        None = "none": "None",
        /// In greys.
        Greyscale = "greyscale": "Standard",
        /// With the three colours of a pixel.
        Subpixel = "subpixel": "Subpixel",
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

impl Appearance {
    /// The picture behind the windows in the style that there is now, or nothing for Dwerg's own.
    pub fn picture(&self) -> Option<&Path> {
        let dark = self.wallpaper_dark.as_ref().filter(|_| self.style == Scheme::Dark);
        dark.or(self.wallpaper.as_ref()).map(PathBuf::as_path)
    }
}
