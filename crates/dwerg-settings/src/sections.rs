//! The sections of the file whose settings need no more than a line each.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use toml::Value;

choices! {
    /// Variable refresh while a game fills a display.
    pub enum GameRefresh {
        /// Use the display setting.
        Display = "display": "As Usual",
        /// Enable variable refresh.
        On = "on": "On",
        /// Keep the refresh fixed.
        Off = "off": "Off",
    }
    /// When a game may tear.
    pub enum Tearing {
        /// Follow the game's hint.
        Asked = "asked": "When Requested",
        /// Allow every flip to tear.
        Always = "always": "Always",
        /// Synchronise every flip.
        Never = "never": "Never",
    }
    /// Temporary power profile.
    pub enum GamePower {
        /// Keep the user's choice.
        Unchanged = "unchanged": "As Usual",
        /// Prefer speed.
        Performance = "performance": "Performance",
        /// Prefer battery life.
        Saver = "power-saver": "Power Saver",
    }
    /// Hardware composition over a game.
    pub enum OverlayPlane {
        /// Try the plane when available.
        Auto = "auto": "Automatic",
        /// Compose overlays with the game.
        Off = "off": "Off",
    }
}

use crate::{
    font::Font,
    gnome,
    keys::{CornerAction, HotCorner, SCROLL},
    record::{Applies, Colour, Either, Plugin, choices, table},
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
            import: Some(|said| Some(if said[0]?.as_str()? == "prefer-dark" { "dark" } else { "light" }.into())),
        },
        /// The colour of what is chosen, turned on or suggested: one of GNOME's, one like `#4385be`, the wallpaper's or
        /// the theme's.
        pub accent: Either<Accent, Colour> = Either::This(Accent::Blue) => Appearance / Shown: "Accent Color" {
            words: "highlight colour", gnome: &["org.gnome.desktop.interface accent-color"],
            // The names that only Dwerg has are none of GNOME's.
            import: Some(|said| said[0].filter(|name| !["wallpaper", "theme"].map(Some).contains(&name.as_str())).cloned()),
        },
        /// The Material palette for the shell, NativeDesktop and GTK 3 apps, generated from the accent color.
        pub matugen_style: MatugenStyle = MatugenStyle::Off => Appearance / Shown: "Matugen Style" {
            note: "Use the accent color for the shell, NativeDesktop and GTK 3 apps.", words: "material colours colors scheme palette dynamic",
        },
        /// The picture behind the windows, or a colour like `#36363a`, or Dwerg's own.
        pub wallpaper: Option<Picture> = None => Appearance / Shown: "Wallpaper" {
            words: "background picture desktop image colour",
            gnome: &[
                "org.gnome.desktop.background picture-uri",
                "org.gnome.desktop.background picture-options",
                "org.gnome.desktop.background primary-color",
            ],
            import: Some(background),
        },
        /// The one in the dark style, or the same.
        pub wallpaper_dark: Option<Picture> = None => Appearance / Shown: "Dark Wallpaper" {
            words: "background picture desktop image night style",
            gnome: &[
                "org.gnome.desktop.background picture-uri-dark",
                "org.gnome.desktop.background picture-options",
            ],
            // A colour is that of both styles.
            import: Some(|said| if gnome::is_plain(said[1]) { None } else { picture(said[0]?) }),
        },
        /// Where Settings looks for pictures for either style.
        pub wallpaper_folder: Option<PathBuf> = None => Appearance / Shown: "Wallpaper Folder" {
            words: "background pictures directory gallery",
        },
        /// How the picture goes on a display.
        pub wallpaper_fit: Fit = Fit::Fill => Appearance / Advanced: "Picture Fit" {
            words: "background picture zoom scale stretch size wallpaper adjustment", gnome: &["org.gnome.desktop.background picture-options"],
            import: Some(|said| Some(match said[0]?.as_str()? {
                "zoom" => "fill",
                "scaled" => "fit",
                "centered" => "centre",
                "wallpaper" => "tile",
                "spanned" => "span",
                _ => return None,
            }.into())),
        },
        /// The colour around and behind the picture, and where there is none.
        pub background_colour: Colour = Colour::of([0x24, 0x24, 0x29]) => Appearance / Advanced: "Background Color" {
            note: "Fills the space around the picture.", words: "wallpaper picture desktop colour behind empty",
            gnome: &[
                "org.gnome.desktop.background primary-color",
                "org.gnome.desktop.background picture-options",
                "org.gnome.desktop.background picture-uri",
            ],
            import: Some(|said| if gnome::shows_colour(said[1], said[2]) { colour(said[0]) } else { None }),
        },
        /// How much what is behind a popup or a see-through part of a window is blurred, from 0 for not at all to 1.
        pub blur: f64 = 1. => Appearance / Shown: "Background Blur" { note: "Affects what you see through menus and windows.", range: Some((0., 1.)), words: "transparency glass" },
        /// The cursor theme by its name, or the system's own.
        pub cursor: Option<String> = None => Appearance / Shown: "Cursor Theme" {
            words: "mouse pointer theme", gnome: &["org.gnome.desktop.interface cursor-theme"],
        },
        /// The size of the pointer, in logical pixels.
        pub cursor_size: u32 = 24 => Appearance / Shown: "Cursor Size" {
            range: Some((1., 256.)), unit: "px", words: "mouse pointer large", gnome: &["org.gnome.desktop.interface cursor-size"],
        },
        /// Colours in place of the theme's, by the names of `docs/design/shared/spec.md`, each like `#36363a`.
        pub colours: BTreeMap<String, Colour> = BTreeMap::new() => Appearance / File: "Custom Theme Colors" {
            words: "tokens theme colors colours",
        },
        /// The icon theme, by the name of its folder.
        pub icons: String = "Adwaita".into() => Appearance / Shown: "Icon Theme" {
            words: "theme icons", gnome: &["org.gnome.desktop.interface icon-theme"],
        },
        /// The theme of the sounds that apps play, by the name of its folder.
        pub sounds: String = "freedesktop".into() => Sound / Shown: "Sound Theme" {
            words: "alert event", gnome: &["org.gnome.desktop.sound theme-name"],
        },
        /// Whether apps play a sound when something happens.
        pub event_sounds: bool = true => Sound / Shown: "Play Event Sounds" {
            words: "alert beep", gnome: &["org.gnome.desktop.sound event-sounds"],
        },
        /// The theme of GTK 3's apps, by the name of its folder. The dark style takes the one of this name and `-dark`.
        pub gtk3_theme: String = "adw-gtk3".into() => Appearance / Shown: "GTK Theme" {
            note: "GTK 3 apps use the dark variant when available in dark mode.", words: "legacy older applications gtk 3", gnome: &["org.gnome.desktop.interface gtk-theme"],
            import: Some(|said| Some(said[0]?.as_str()?.trim_end_matches("-dark").into())),
        },
    }

    /// Connections initiated when the adapter becomes ready.
    pub struct Bluetooth {
        /// Paired devices to connect at sign-in or when Bluetooth turns on.
        pub auto_connect: Vec<String> = Vec::new() => Bluetooth / File: "Connect Bluetooth Devices Automatically" {
            words: "paired device", plugin: Plugin::Never,
        },
    }

    /// Connections to paired headphones.
    pub struct Headphones {
        /// Connect nearby trusted earbuds when the case opens.
        pub auto_connect: bool = true => Headphones / Shown: "Connect Automatically" {
            note: "Connect trusted earbuds when you open the case with both earbuds charging.",
            words: "automatic bluetooth earbuds airpods case",
        },
    }

    /// What is under way.
    pub struct Live {
        /// How much of an activity is visible before unlocking.
        pub lock_screen: LiveLock = LiveLock::Names => Notifications / Shown: "Live Activities on the Lock Screen" {
            words: "privacy progress timer downloads", plugin: Plugin::Never,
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

    /// How windows share a workspace.
    pub struct Tiling {
        /// Whether windows lie where they are put, fill the screen, or are columns side by side that go past it.
        pub layout: TilingLayout = TilingLayout::Free => Windows / Shown: "Window Layout" {
            words: "tiling tiles dwindle hyprland scrolling niri columns strip floating",
        },
        /// The enabled plugin that proposes splits for Dwindle. Empty keeps the built-in layout.
        pub plugin: String = String::new() => Windows / Shown: "Layout Plugin" {
            words: "tiling dwindle split layout plugin", plugin: Plugin::Never,
        },
        /// What becomes of a window that is dragged to an edge of the screen and let go there.
        pub edges: ScreenEdges = ScreenEdges::Quarters => Windows / Shown: "Tile at Screen Edges" {
            words: "edge tiling snap halves quarters corners maximise maximize drag",
        },
        /// Whether windows that were put beside each other at the edges come to the front together, and a border between
        /// two of them resizes both.
        pub together: bool = true => Windows / Shown: "Resize Tiled Windows Together" {
            note: "The windows also come to the front together.", words: "tiling group snap border pair neighbours",
        },
        /// Whether the other windows are offered for the space beside one that was just tiled.
        pub offer: bool = true => Windows / Shown: "Suggest Windows for Empty Space" {
            words: "tiling popup assistant suggest half offer left",
        },
        /// Between two windows side by side.
        pub gap: f64 = 0. => Windows / Shown: "Space Between Windows" {
            range: Some((0., 64.)), unit: "px", words: "tiling space between windows gap",
        },
        /// Between windows and the edges of the screen.
        pub outer_gap: f64 = 0. => Windows / Shown: "Space at Screen Edges" {
            range: Some((0., 64.)), unit: "px", words: "tiling space around windows margin gap",
        },
        /// The sizes that the shortcut for the next size goes through, as shares of the screen.
        pub widths: Vec<f64> = vec![1. / 3., 0.5, 2. / 3., 1.] => Windows / Advanced: "Window Sizes" {
            note: "The Next Size shortcut cycles through these sizes.", range: Some((0.1, 1.)), words: "tiling preset column width next",
        },
        /// How wide a new column is, as a share of the screen.
        pub column_width: f64 = 0.5 => Windows / Shown: "New Column Width" {
            range: Some((0.1, 1.)), words: "tiling scrolling strip",
        },
        /// Where columns go when one of them gets the focus.
        pub follow: Follow = Follow::Least => Windows / Advanced: "Focused Column Position" {
            words: "tiling scrolling strip centre center show",
        },
    }

    /// Text.
    pub struct Fonts {
        /// The font of windows and of the desktop, and its size in points.
        pub interface: String = "Adwaita Sans 11".into() => Appearance / Shown: "Interface Font" {
            words: "font typeface text", gnome: &["org.gnome.desktop.interface font-name"],
        },
        /// The font of documents.
        pub document: String = "Adwaita Sans 12".into() => Appearance / Shown: "Document Font" {
            words: "font typeface text", gnome: &["org.gnome.desktop.interface document-font-name"],
        },
        /// The font of terminals and code, whose letters are all as wide.
        pub monospace: String = "Adwaita Mono 11".into() => Appearance / Shown: "Monospace Font" {
            words: "font typeface terminal code text", gnome: &["org.gnome.desktop.interface monospace-font-name"],
        },
        /// How much larger than its set size all text is.
        pub scale: f64 = 1. => Appearance / Shown: "Text Size" {
            range: Some((0.5, 3.)), words: "large scaling factor",
            gnome: &["org.gnome.desktop.interface text-scaling-factor"],
        },
        /// How much letters are moved onto the pixels.
        pub hinting: Hinting = Hinting::Slight => Appearance / Advanced: "Font Hinting" {
            note: "Aligns letters with the pixel grid for sharper text.", words: "font sharp", gnome: &["org.gnome.desktop.interface font-hinting"],
        },
        /// How the edges of letters are smoothed.
        pub antialiasing: Antialiasing = Antialiasing::Greyscale => Appearance / Advanced: "Font Smoothing" {
            words: "font smooth subpixel rgba antialiasing", gnome: &["org.gnome.desktop.interface font-antialiasing"],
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
        pub left: Vec<String> = list(&["workspaces", "live"]) => Bar / Shown: "Start of the Bar" {
            words: "top panel items left", plugin: Plugin::Read,
        },
        /// Its items in the middle.
        pub center: Vec<String> = list(&["clock"]) => Bar / Shown: "Middle of the Bar" {
            words: "top panel items centre", plugin: Plugin::Read,
        },
        /// Its items up to the edge where a line of text ends.
        pub right: Vec<String> = list(&["now-playing", "plugins", "tray", "indicators", "input", "status"]) => Bar / Shown: "End of the Bar" {
            words: "top panel items right", plugin: Plugin::Read,
        },
        /// How high it is, in logical pixels, and never too low for its text. As the notch it is as high as that on a
        /// display that has one, and as GNOME's elsewhere.
        pub height: Either<Notch, u32> = Either::This(Notch::Notch) => Bar / Advanced: "Height" {
            range: Some((24., 48.)), unit: "px", words: "top panel size notch",
        },
        /// The displays that have one.
        pub displays: BarDisplays = BarDisplays::Primary => Bar / Shown: "Displays" {
            words: "top panel monitor screen all multiple",
        },
        /// When it is out of the picture. The pointer brings it back when it is pushed against the edge, and so does the
        /// overview.
        pub hide: BarHide = BarHide::Never => Bar / Shown: "Hide Bar" {
            words: "top panel autohide automatically intellihide",
        },
        /// The edge of the display that it is at.
        pub edge: BarEdge = BarEdge::Top => Bar / Shown: "Bar Position" {
            words: "top bottom panel taskbar edge",
        },
        /// What is seen of the icons that apps have in it.
        pub tray: BarTray = BarTray::Shown => Bar / Shown: "App Icons" {
            words: "top panel tray status notifier indicator background",
        },
        /// How many of them are in it. The others are in a menu.
        pub tray_max: u32 = 5 => Bar / Advanced: "Most App Icons" {
            range: Some((0., 20.)), words: "top panel tray overflow",
        },
        /// Which keys that lock it shows while they are on.
        pub lock_keys: BarLockKeys = BarLockKeys::CapsLock => Bar / Shown: "Caps Lock and Num Lock" {
            words: "top panel keyboard indicator capitals",
        },
        /// How full the battery is, as a number.
        pub battery_percentage: bool = false => Power / Shown: "Show Battery Percentage" {
            words: "bar top panel", gnome: &["org.gnome.desktop.interface show-battery-percentage"],
        },
    }

    /// The song in the bar.
    pub struct NowPlaying {
        /// Whether its title is beside the cover.
        pub show_title: bool = true => Bar / Shown: "Show the Song Title" { words: "music media player now playing track" },
        /// Whether it lies around the notch of a display that has one, or looks the same on every display.
        pub wrap_notch: bool = true => Bar / Shown: "Wrap the Song Around the Notch" {
            words: "music media player now playing island",
        },
        /// Whether the cover moves, for an album that has such a cover at Apple Music. For that, the artist and the album of
        /// what plays are looked up there, whichever player it is. On battery it holds still while the power saver is on.
        pub moving_covers: bool = true => Bar / Shown: "Moving Covers" {
            words: "music media player now playing animated artwork album apple privacy",
        },
    }

    /// What opens from the icons at the end of the bar.
    pub struct QuickSettings {
        /// Its tiles in their order. One that is not in here is hidden, and so is one for something that the machine lacks.
        pub tiles: Vec<String> = list(&[
            "wired", "wi-fi", "vpn", "bluetooth", "power-mode", "night-light", "dark-style", "do-not-disturb",
            "keep-awake", "keyboard-light", "airplane-mode", "window-layout",
        ]) => Bar / Shown: "Quick Settings" {
            words: "tiles toggles buttons system menu caffeine", plugin: Plugin::Read,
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
        /// Whether the time zone is that of where the machine is.
        pub automatic_zone: bool = false => Region / Shown: "Automatic Time Zone" {
            words: "clock location travel timezone", plugin: Plugin::Never,
            gnome: &["org.gnome.desktop.datetime automatic-timezone"],
        },
        /// The number of the week in the calendar.
        pub week_numbers: bool = false => Region / Shown: "Week Numbers" {
            words: "calendar", gnome: &["org.gnome.desktop.calendar show-weekdate"],
        },
        /// The first column of the calendar.
        pub first_day: FirstDay = FirstDay::Region => Region / Shown: "First Day of the Week" {
            words: "calendar start monday sunday",
        },
        /// The time zones to show under the month, in order.
        pub world_clocks: Vec<String> = Vec::new() => Region / Shown: "World Clocks" {
            words: "calendar city country timezone time zone",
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

    /// The overview: all windows at once, with the dash and the search.
    pub struct Overview {
        /// Whether a login begins in it, and not on the desktop.
        pub at_login: bool = false => Workspaces / Shown: "Show the Overview at Login" {
            words: "activities startup log in", applies: Applies::NextLogin,
        },
        /// Overrides the default overview corner at the top left.
        pub top_left: Option<CornerAction> = None => Workspaces / Shown: "Top Left" {
            words: "hot corners pointer edge screensaver lock overview", plugin: Plugin::Never,
        },
        /// Overrides the default overview corner at the top right.
        pub top_right: Option<CornerAction> = None => Workspaces / Shown: "Top Right" {
            words: "hot corners pointer edge screensaver lock overview", plugin: Plugin::Never,
        },
        /// Overrides the default overview corner at the bottom left.
        pub bottom_left: Option<CornerAction> = None => Workspaces / Shown: "Bottom Left" {
            words: "hot corners pointer edge screensaver lock overview", plugin: Plugin::Never,
        },
        /// Overrides the default overview corner at the bottom right.
        pub bottom_right: Option<CornerAction> = None => Workspaces / Shown: "Bottom Right" {
            words: "hot corners pointer edge screensaver lock overview", plugin: Plugin::Never,
        },
        /// What finds something for its search beside the desktop itself, by the ids of the apps, with `files` for the user's
        /// files. The order is that of their results, and one with a `-` in front is not asked. The others come after these.
        pub providers: Vec<String> = Vec::new() => Workspaces / Shown: "Search Results" {
            words: "providers find apps files order", plugin: Plugin::Read,
            gnome: &[
                "org.gnome.desktop.search-providers sort-order",
                "org.gnome.desktop.search-providers disabled",
                "org.gnome.desktop.search-providers enabled",
            ],
            import: Some(crate::providers::of_gnome),
        },
        /// The corner of a display that opens it when the pointer is pushed into it.
        pub hot_corner: HotCorner = HotCorner::TopLeft => Workspaces / Advanced: "Default Overview Corner" {
            words: "activities pointer edge", gnome: &["org.gnome.desktop.interface enable-hot-corners"],
            import: Some(|said| Some(if said[0]?.as_bool()? { "top-left" } else { "off" }.into())),
        },
    }

    /// What a hand does that rests with something in it.
    pub struct Drag {
        /// How long until a folder, an icon, a preview or a workspace opens.
        pub spring_delay: Either<Never, u32> = Either::That(500) => Pointing / Shown: "Open Folders While Dragging" {
            range: Some((300., 1000.)), unit: "ms", words: "spring loaded rest hover delay drop workspace overview",
        },
        /// How long until a window that is covered comes to the front.
        pub raise_delay: Either<Never, u32> = Either::That(500) => Pointing / Advanced: "Raise Windows While Dragging" {
            range: Some((300., 1000.)), unit: "ms", words: "rest hover delay drop front covered",
        },
    }

    /// Who may do what others may not.
    pub struct Privacy {
        /// Programs that may record the screen, type and read the clipboard, by the full path of their file.
        pub allowed_programs: Vec<PathBuf> = Vec::new() => Privacy / Shown: "Allowed Programs" {
            note: "These programs can record the screen, type and read the clipboard.",
            words: "record screen type clipboard permission", plugin: Plugin::Never, opens: true,
        },
        /// Those of the allowed programs that are given pictures of the lock too, so that somebody at another machine can
        /// unlock this one. Without it nobody is given any while the session is locked.
        pub allowed_at_lock: Vec<PathBuf> = Vec::new() => Privacy / Shown: "Allowed at the Lock Screen" {
            note: "These of the allowed programs can also show the lock screen, to unlock from elsewhere.",
            words: "record screen remote desktop unlock permission", plugin: Plugin::Never, opens: true,
        },
        /// Whether the login screen shows the user's wallpaper, and their picture from the home folder, to whoever stands in
        /// front of it. Without it that is so unless the home folder is encrypted by itself: nothing may leave it then.
        pub show_at_login: Option<bool> = None => Privacy / Shown: "Wallpaper on the Login Screen" {
            words: "greeter picture background encrypted home",
        },
    }

    /// What differs for one app: `[apps."steam_app_620"]`.
    pub struct App {
        /// Whether its ongoing work appears in the bar and on the lock screen.
        pub live: Option<bool> = None => Apps / Shown: "Live Activities" {
            words: "progress timer download", plugin: Plugin::Read,
        },
        /// Hide this app in shared pictures. Without a choice, hide password managers and apps that ask for it.
        pub private: Option<bool> = None => Apps / Shown: "Hide While Sharing" {
            words: "private screen capture recording", plugin: Plugin::Never,
        },
        /// Whether its windows are games. Without it that is told from what is known of them.
        pub game: Option<bool> = None => Apps / Advanced: "Is a Game" { words: "gaming fullscreen" },
        /// Whether the display adapts its refresh rate to this game.
        pub vrr: Option<GameRefresh> = None => Apps / Advanced: "Variable Refresh" { plugin: Plugin::Never },
        /// Whether the game can change its picture in the middle of a refresh.
        pub tearing: Option<Tearing> = None => Apps / Advanced: "Tearing" { plugin: Plugin::Never },
        /// The power profile held while this game is in front.
        pub power_profile: Option<GamePower> = None => Apps / Advanced: "Power Mode" { plugin: Plugin::Never },
        /// Whether the display can show other surfaces on a plane over this game.
        pub overlay_plane: Option<OverlayPlane> = None => Apps / Advanced: "Overlay Plane" { plugin: Plugin::Never },
        /// Let this Wayland app draw its own title bar even when it asks the desktop for one.
        pub own_title_bar: Option<bool> = None => Apps / Shown: "Use App’s Own Title Bar" {
            words: "double duplicate titlebar header decorations wayland",
            note: "For Wayland apps that show two title bars.",
        },
        /// Match desktop decorations to the top of the window.
        pub match_title_bar: Option<bool> = None => Apps / Shown: "Match Title Bar to Window" {
            words: "automatic color colour titlebar background content",
            note: "Uses the app’s background color when Dwerg draws the title bar.",
        },
        /// Whether its windows get round corners where they draw square ones. Without it, as all windows.
        pub round_corners: Option<bool> = None => Apps / Advanced: "Round Window Corners" { words: "shadow frame" },
        /// Whether the pointer stays on its screen while it is fullscreen and in use. Without it that is so for a game.
        pub hold_pointer: Option<bool> = None => Apps / Advanced: "Keep the Pointer on Its Screen" {
            words: "game mouse confine fullscreen",
        },
        /// Whether it gets all keys, those of the desktop too, when it wants them. Without it the user is asked.
        pub all_keys: Option<bool> = None => Apps / Advanced: "Use All Keys" {
            words: "shortcuts inhibit virtual machine remote desktop permission", plugin: Plugin::Never, opens: true,
        },
        /// Whether it may draw over others and see which game runs, when it is in a sandbox. Without it the user is asked.
        pub overlays: Option<bool> = None => Apps / Advanced: "Show Overlays" {
            words: "game flatpak discord permission", plugin: Plugin::Never, opens: true,
        },
        /// How far it scrolls, as a factor on what others do.
        pub scroll_speed: Option<f64> = None => Apps / Advanced: "Shared Scroll Speed" {
            range: SCROLL, words: "wheel touchpad", note: "Used when a device has no speed set for this app.",
        },
        /// A correction for clients that apply their own multiplier to finger motion.
        pub touchpad_scroll_speed: Option<f64> = None => Apps / Advanced: "Touchpad Scroll Speed" {
            range: SCROLL, words: "trackpad sensitivity", note: "Relative to the touchpad speed in Touchpad and Mouse.",
        },
        /// How far one wheel step goes in this app, independently of touchpad motion.
        pub mouse_scroll_speed: Option<f64> = None => Apps / Advanced: "Mouse Scroll Speed" {
            range: SCROLL, words: "wheel sensitivity", note: "Relative to the wheel speed in Touchpad and Mouse.",
        },
        /// What becomes of its notifications. Without it they have a banner, as with `banner`.
        pub notifications: Option<AppNotices> = None => Notifications / Shown: "Notifications of an App" {
            words: "banner silent block mute", plugin: Plugin::Read,
        },
    }
}

table! {
    /// The app store: where it writes down what it installs.
    pub struct Store {
        /// What installs and removes apps. FormalSpec writes them into the spec of the machine as well, where there is one.
        pub engine: StoreEngine = StoreEngine::Automatic => Apps / File: "Install Apps With" {
            words: "store software fspec formalspec spec declarative flatpak packages", plugin: Plugin::Never,
        },
        /// The file of the spec that lists the apps, from the folder of the spec on, like `hosts/laptop/apps.star`.
        pub spec_file: Option<String> = None => Apps / File: "File for Installed Apps" {
            words: "store fspec formalspec spec apps.star", plugin: Plugin::Never,
        },
        /// Whose list an app goes in.
        pub spec_list: StoreList = StoreList::Automatic => Apps / File: "Add Installed Apps To" {
            words: "store fspec formalspec spec host user machine", plugin: Plugin::Never,
        },
    }
}

choices! {
    /// What is shown of a live activity before unlocking.
    pub enum LiveLock {
        /// Include titles and details unless private.
        All = "all": "Show Details",
        /// App name and progress only.
        Names = "names": "App Names Only",
        /// No activities.
        None = "none": "Hide",
    }

    /// What installs the apps of the store.
    pub enum StoreEngine {
        /// FormalSpec where the machine has a spec.
        Automatic = "automatic": "Automatic",
        /// FormalSpec.
        FormalSpec = "formalspec": "FormalSpec",
        /// The package managers.
        Direct = "direct": "Package Managers",
    }

    /// The list of a spec that has the apps of the store.
    pub enum StoreList {
        /// The user's where the spec gives them one, else the machine's.
        Automatic = "automatic": "Automatic",
        /// The machine's.
        Machine = "machine": "This Computer",
        /// The user's.
        User = "user": "This User",
    }

    /// What becomes of the notifications of an app.
    pub enum AppNotices {
        /// They have a banner whatever the user is doing.
        Always = "always": "Always a Banner",
        /// They have a banner, but not over a game or with Do Not Disturb.
        Banner = "banner": "Banner",
        /// They are only in the list.
        List = "list": "Only in the List",
        /// They are nowhere.
        Off = "off": "Off",
    }

    /// No time at which something happens.
    pub enum Never {
        /// It does not.
        Off = "off": "Off",
    }

    /// Which displays have the bar.
    pub enum BarDisplays {
        /// Only the primary one.
        Primary = "primary": "Primary Display",
        /// Each one.
        All = "all": "All Displays",
    }

    /// Which keys the bar shows while they are on.
    pub enum BarLockKeys {
        /// Caps Lock alone, as Num Lock is on all day on most keyboards that have it.
        CapsLock = "caps-lock": "Caps Lock",
        /// Num Lock too.
        Both = "both": "Both",
        /// Neither.
        Off = "off": "Off",
    }

    /// When the bar hides.
    pub enum BarHide {
        /// It is always there.
        Never = "never": "Never",
        /// While a window is where it would be.
        Windows = "windows": "Under Windows",
        /// Until it is called.
        Always = "always": "Always",
    }

    /// The edge that the bar is at.
    pub enum BarEdge {
        /// Where GNOME has it.
        Top = "top": "Top",
        /// Under the windows.
        Bottom = "bottom": "Bottom",
    }

    /// Where the icons are that apps have in the bar.
    pub enum BarTray {
        /// In the bar, as many as it is to have.
        Shown = "shown": "In the Bar",
        /// All in a menu.
        Menu = "menu": "In a Menu",
        /// Nowhere, and apps are told so.
        Off = "off": "Off",
    }

    /// The part of a display that is not there.
    pub enum Notch {
        /// As high as that is, where there is one.
        Notch = "notch": "Like the Notch",
    }

    /// Light or dark.
    pub enum Scheme {
        /// Dark text on light.
        Light = "light": "Light",
        /// Light text on dark.
        Dark = "dark": "Dark",
    }

    /// Material color schemes available for the shell.
    pub enum MatugenStyle {
        /// Keep the usual shell colors.
        Off = "off": "Off",
        /// A balanced palette with a muted accent.
        TonalSpot = "tonal-spot": "Tonal Spot",
        /// A bright, saturated palette.
        Vibrant = "vibrant": "Vibrant",
        /// An accent with a shifted hue.
        Expressive = "expressive": "Expressive",
        /// Preserve the source color.
        Fidelity = "fidelity": "Fidelity",
        /// Follow the source hue closely.
        Content = "content": "Content",
        /// Low saturation.
        Neutral = "neutral": "Neutral",
        /// Grayscale.
        Monochrome = "monochrome": "Monochrome",
        /// Bright accents on gray surfaces.
        Rainbow = "rainbow": "Rainbow",
        /// Shift the accent toward a neighboring hue.
        FruitSalad = "fruit-salad": "Fruit Salad",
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

    /// What the edges of a screen do to a window.
    pub enum ScreenEdges {
        /// It gets the left or right half, or the whole screen at the upper edge.
        Halves = "halves": "Halves",
        /// The same, and in a corner a quarter.
        Quarters = "quarters": "Halves and Quarters",
        /// Nothing.
        Off = "off": "Off",
    }

    /// Where columns go when one of them gets the focus.
    pub enum Follow {
        /// No further than until all of it is seen.
        Least = "least": "Move Least",
        /// Until it is in the middle.
        Centre = "centre": "In the Middle",
    }

    /// How a picture goes on a display.
    pub enum Fit {
        /// As large as needed to cover it. What is too much is cut off on both sides.
        Fill = "fill": "Fill",
        /// As large as it can be and still be seen whole.
        Fit = "fit": "Fit",
        /// In the middle, one pixel of it for each of the display.
        Centre = "centre": "Center",
        /// Again and again, from the middle of all displays.
        Tile = "tile": "Tile",
        /// Stretched over all displays together.
        Span = "span": "Span",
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
        Wallpaper = "wallpaper": "From Wallpaper",
        /// The theme's own.
        Theme = "theme": "From Theme",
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

    /// What a week starts with.
    pub enum FirstDay {
        /// Follow the region's formats.
        Region = "region": "Region Default",
        /// Monday.
        Monday = "monday": "Monday",
        /// Tuesday.
        Tuesday = "tuesday": "Tuesday",
        /// Wednesday.
        Wednesday = "wednesday": "Wednesday",
        /// Thursday.
        Thursday = "thursday": "Thursday",
        /// Friday.
        Friday = "friday": "Friday",
        /// Saturday.
        Saturday = "saturday": "Saturday",
        /// Sunday.
        Sunday = "sunday": "Sunday",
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

impl Accent {
    /// Its colour, which is libadwaita's.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            // The fallback before the shell has read a picture or applied a theme.
            Self::Blue | Self::Wallpaper | Self::Theme => [0x35, 0x84, 0xe4],
            Self::Teal => [0x21, 0x90, 0xa4],
            Self::Green => [0x3a, 0x94, 0x4a],
            Self::Yellow => [0xc8, 0x88, 0x00],
            Self::Orange => [0xed, 0x5b, 0x00],
            Self::Red => [0xe6, 0x2d, 0x42],
            Self::Pink => [0xd5, 0x61, 0x99],
            Self::Purple => [0x91, 0x41, 0xac],
            Self::Slate => [0x6f, 0x83, 0x96],
        }
    }
}

impl Fonts {
    /// The family of the interface font.
    pub fn family(&self) -> Option<String> {
        Some(Font::read(&self.interface).family().to_owned()).filter(|family| !family.is_empty())
    }

    /// How large the text of the interface is beside GNOME's 11 points.
    pub fn text_scale(&self) -> f64 {
        self.scale * Font::read(&self.interface).size.unwrap_or(11.) / 11.
    }
}

/// Where the package installs the two pictures.
pub const BACKGROUNDS: &str = "/usr/share/backgrounds/dwerg";

impl Scheme {
    /// The picture of this style, or none for the plain background.
    pub fn wallpaper_in(self, folder: &Path) -> Option<PathBuf> {
        let name = match self {
            Self::Light => "loom-light.webp",
            Self::Dark => "loom-dark.webp",
        };
        let file = folder.join(name);
        file.is_file().then_some(file)
    }
}

impl Appearance {
    /// Red, green and blue of the accent.
    pub fn accent_rgb(&self) -> [u8; 3] {
        match &self.accent {
            Either::This(accent) => accent.rgb(),
            Either::That(colour) => {
                let [red, green, blue, _] = colour.rgba();
                [red, green, blue]
            }
        }
    }

    /// What is behind the windows in the style that there is now, or nothing for Dwerg's own.
    pub fn picture(&self) -> Option<&Picture> {
        let dark = self.wallpaper_dark.as_ref().filter(|_| self.style == Scheme::Dark);
        dark.or(self.wallpaper.as_ref())
    }
}

/// What can be behind the windows: one colour, or a picture.
pub type Picture = Either<Colour, PathBuf>;

/// The endings of the files that the compositor reads. GNOME has others too, such as a list of pictures in XML.
pub const PICTURES: [&str; 5] = ["jpg", "jpeg", "png", "webp", "jxl"];

/// The file of an address, if it can be shown.
fn picture(address: &Value) -> Option<Value> {
    let path = gnome::address(address.as_str()?)?;
    let ending = Path::new(&path).extension()?.to_str()?.to_lowercase();
    PICTURES.contains(&&*ending).then(|| path.into())
}

/// GNOME's wallpaper: its address, how it fills the display, and the colour that is there without one.
fn background(said: &[Option<&Value>]) -> Option<Value> {
    if gnome::is_plain(said[1]) || said[0].is_some_and(gnome::is_empty) { colour(said[2]) } else { picture(said[0]?) }
}

/// The colour that GNOME has for the background.
fn colour(said: Option<&Value>) -> Option<Value> {
    // GNOME's own, where the user has set none.
    let colour = said.map_or(Some("#023c88"), Value::as_str)?;
    // Each part can be written with four digits as well.
    let digits = colour.strip_prefix('#').filter(|digits| digits.is_ascii())?;
    match digits.len() {
        6 => Some(colour.into()),
        12 => Some(format!("#{}{}{}", &digits[..2], &digits[4..6], &digits[8..10]).into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::read;

    #[test]
    fn the_dark_picture_is_for_the_dark_style_alone() {
        for (style, dark, wanted) in [
            ("light", "wallpaper-dark = '/night'", Some("/day")),
            ("dark", "wallpaper-dark = '/night'", Some("/night")),
            ("dark", "", Some("/day")),
        ] {
            let settings = read(&format!("[appearance]\nstyle = '{style}'\nwallpaper = '/day'\n{dark}"));
            assert_eq!(settings.appearance.picture(), wanted.map(|path| Either::That(path.into())).as_ref());
        }
        let night = read("[appearance]\nwallpaper-dark = '/night'");
        assert_eq!(night.appearance.picture(), None);
        let Some(Either::This(colour)) = read("appearance.wallpaper = '#36363a'").appearance.wallpaper.clone() else {
            unreachable!("a colour is no path")
        };
        assert_eq!((colour.as_str(), colour.rgba()), ("#36363a", [0x36, 0x36, 0x3a, 255]));
    }
}
