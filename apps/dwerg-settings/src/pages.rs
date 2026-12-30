//! Which pages there are, and in what order.

use dwerg_settings::{Action, Level, Page, Record, records};
use nd::prelude::*;

use crate::{
    Model, Shown, fingers,
    keyboard::LAYOUTS,
    shortcuts::{self, COMMANDS},
};

/// Where a page is in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Its id.
    pub id: &'static str,
    /// What it is called.
    pub title: &'static str,
    /// Its picture.
    pub icon: Icon,
}

/// A thin divider separates groups that have visible pages.
pub const PAGES: [(&str, &[Page]); 5] = [
    ("Connections", &[Page::Network, Page::Bluetooth, Page::Headphones]),
    ("Devices", &[Page::Displays, Page::Sound, Page::Printers, Page::Power, Page::Pointing, Page::Keyboard]),
    (
        "Desktop",
        &[Page::Appearance, Page::Screensaver, Page::Bar, Page::Windows, Page::Workspaces, Page::Notifications],
    ),
    ("Apps", &[Page::Apps, Page::Plugins]),
    ("System", &[Page::Privacy, Page::Users, Page::Fingerprint, Page::Accessibility, Page::Region, Page::About]),
];

/// Where a page is. A new one does not build before it has a line here.
pub fn place(page: Page) -> Place {
    let (symbol, icon) = match page {
        Page::Network => ("network-wireless-symbolic", Icon::Globe),
        Page::Bluetooth => ("bluetooth-active-symbolic", Icon::Circle),
        Page::Headphones => ("audio-headphones-symbolic", Icon::Volume),
        Page::Displays => ("video-display-symbolic", Icon::Maximize),
        Page::Sound => ("audio-speakers-symbolic", Icon::Volume),
        Page::Printers => ("printer-symbolic", Icon::Inbox),
        Page::Plugins => ("application-x-addon-symbolic", Icon::Settings),
        Page::Power => ("system-shutdown-symbolic", Icon::Settings),
        Page::Pointing => ("input-mouse-symbolic", Icon::Hand),
        Page::Keyboard => ("input-keyboard-symbolic", Icon::Code),
        Page::Appearance => ("preferences-desktop-appearance-symbolic", Icon::Image),
        Page::Screensaver => ("preferences-desktop-screensaver-symbolic", Icon::Clock),
        Page::Bar => ("preferences-desktop-apps-symbolic", Icon::PanelBottom),
        Page::Windows => ("focus-windows-symbolic", Icon::AppWindow),
        Page::Workspaces => ("preferences-desktop-multitasking-symbolic", Icon::Copy),
        Page::Notifications => ("preferences-system-notifications-symbolic", Icon::BellOff),
        Page::Apps => ("view-app-grid-symbolic", Icon::Inbox),
        Page::Privacy => ("preferences-system-privacy-symbolic", Icon::Lock),
        Page::Users => ("system-users-symbolic", Icon::User),
        Page::Fingerprint => ("auth-fingerprint-symbolic", Icon::Lock),
        Page::Accessibility => ("preferences-desktop-accessibility-symbolic", Icon::User),
        Page::About => ("help-about-symbolic", Icon::Circle),
        Page::Region => ("preferences-system-time-symbolic", Icon::Clock),
    };
    Place { id: page.id(), title: page.title(), icon: Icon::symbolic(symbol, icon) }
}

/// Compact navigation label, retaining device-specific titles where appropriate.
pub fn short_title(page: Page, full: &'static str) -> &'static str {
    match page {
        Page::Keyboard => "Keyboard",
        Page::Workspaces => "Workspaces",
        Page::Windows => "Windows",
        Page::Bar => "Bar & Dock",
        Page::Privacy => "Privacy",
        Page::Region => "Time & Region",
        Page::Pointing => "Touchpad & Mouse",
        _ => full,
    }
}

/// What a page is called on this machine.
pub(crate) fn title(page: Page, model: &Model) -> &'static str {
    match page {
        Page::Fingerprint => fingers::title(page, model.reader()),
        Page::Region => "Time & Region",
        Page::Power if model.battery().is_some() => "Battery",
        Page::Network if !model.machine().has_wifi() => "Network",
        page => page.title(),
    }
}

/// The settings that do something. One that waits for a package of the roadmap is in none of what the app shows.
pub fn working() -> impl Iterator<Item = &'static Record> {
    records().iter().filter(|record| record.about.more.waits.is_none())
}

/// Whether this machine has anything that a page is for.
pub(crate) fn is_there(page: Page, model: &Model) -> bool {
    match page {
        Page::About | Page::Users | Page::Printers | Page::Plugins => true,
        Page::Network => model.machine().has_networks(),
        Page::Headphones => {
            let known = model.machine().known();
            !known.headphones.is_empty()
                || known
                    .bluetooth
                    .devices
                    .iter()
                    .any(|device| device.paired && matches!(device.icon.as_str(), "audio-headphones" | "audio-headset"))
        }
        Page::Bluetooth => model.machine().known().bluetooth.exists,
        Page::Fingerprint => model.reader().is_some(),
        page => working().any(|record| record.about.page == page),
    }
}

/// What is on a page that is no setting, and so has no words of its own to be found by.
fn words(page: Page) -> &'static str {
    match page {
        Page::About => {
            "about dwerg version system information hardware computer device name model processor cpu memory ram storage disk graphics gpu architecture linux distribution os kernel wayland software updates firmware packages restart"
        }
        Page::Power => "power mode profile performance balanced battery saver",
        Page::Network => {
            "wi-fi wifi wireless network internet wired ethernet vpn password airplane mode hotspot sharing proxy automatic manual socks enterprise certificate hidden sign in"
        }
        Page::Headphones => {
            "headphones airpods earbuds noise control cancelling cancellation anc adaptive transparency battery charging case microphone level personalised personalized volume one airpod"
        }
        Page::Bluetooth => "bluetooth wireless devices headphones pair connect",
        Page::Sound => "sound volume output input device speakers headphones microphone mute apps",
        Page::Printers => "printers printing queue jobs cancel test page ink toner paper cups add address default",
        Page::Apps => "apps applications installed",
        Page::Users => "users accounts name login administrator password profile picture avatar add remove",
        Page::Region => "time date zone language formats region locale automatic network clock ntp",
        _ => "",
    }
}

pub(crate) fn destination(page: Page, wanted: &str) -> Option<Shown> {
    let wanted = wanted.to_lowercase();
    let matches =
        |terms: &str| wanted.split_whitespace().all(|part| terms.split(' ').any(|word| word.starts_with(part)));
    if matches(words(page)) {
        return Some(Shown::Page(page.id()));
    }
    if page != Page::Apps {
        return None;
    }
    [
        ("apps applications start at login startup autostart session.autostart", Shown::Startup),
        ("apps applications default web browser mail calendar music video photos text files terminal", Shown::Defaults),
        ("other default file types mime links associations", Shown::FileTypes),
        ("add a startup app start at login", Shown::AddStartup),
    ]
    .into_iter()
    .find_map(|(terms, shown)| matches(terms).then_some(shown))
}

/// The page with an id.
pub(crate) fn page(id: &str) -> Option<Page> {
    PAGES.iter().flat_map(|(_, pages)| *pages).copied().find(|page| page.id() == id)
}

/// Settings that are together on a page.
struct Together {
    /// Their heading.
    title: &'static str,
    /// Their keys. One that ends in a dot is all of a section that no other line has.
    keys: &'static [&'static str],
}

/// What a page shows, in its order. What is advanced comes after it, in the order of the file.
fn groups(page: Page) -> Vec<Together> {
    let groups: &[(&'static str, &'static [&'static str])] = match page {
        Page::Displays => &[
            ("Displays", &["display"]),
            ("Brightness", &["power.automatic-brightness"]),
            ("Night Light", &["night-light.when", "night-light.temperature"]),
        ],
        Page::Sound => &[("Volume", &["sound.maximum"]), ("Sounds", &["appearance.event-sounds", "appearance.sounds"])],
        Page::Power => &[
            ("Battery Care", &["power.charge-limit"]),
            ("Screen", &["power.screen-off", "power.dim"]),
            ("Automatic Suspend", &["power.suspend-battery", "power.suspend-plugged"]),
            ("Power Button and Lid", &["power.button", "power.lid"]),
            ("Hibernation", &["power.hibernate-after"]),
            ("Battery", &["power.saver-on-low-battery", "bar.battery-percentage"]),
            ("Background Apps", &["housekeeping.efficiency-cores"]),
        ],
        Page::Screensaver => &[
            (
                "Style",
                &[
                    "power.screensaver-style",
                    "power.screensaver-shuffle",
                    "power.screensaver-text",
                    "power.shuffle-font",
                ],
            ),
            ("Schedule", &["power.screensaver"]),
        ],
        Page::Pointing => &[
            (
                "Touchpad",
                &[
                    "touchpad.enabled",
                    "touchpad.speed",
                    "touchpad.scroll-speed",
                    "touchpad.natural-scroll",
                    "touchpad.acceleration",
                ],
            ),
            ("Mouse", &["mouse.speed", "mouse.scroll-speed", "mouse.natural-scroll", "mouse.acceleration"]),
            ("Touchpad Clicks and Gestures", &["touchpad."]),
            ("Mouse Buttons", &["mouse."]),
            ("Gestures", &["gestures."]),
            ("Pointing Stick", &["pointing-stick."]),
            ("Drag and Drop", &["drag.spring-delay"]),
            ("Single Devices", &["input.device"]),
        ],
        Page::Keyboard => &[
            ("Layouts", &[LAYOUTS, "keyboard.layout-per-window"]),
            ("Typing", &["keyboard."]),
            ("Backlight", &["power.automatic-keyboard-light"]),
            ("Super Key", &["keys.super", "keys.super-right"]),
            ("Your Own", &[COMMANDS]),
        ],
        Page::Appearance => &[
            ("Style", &["appearance.style", "appearance.accent", "appearance.matugen-style", "appearance.gtk3-theme"]),
            ("Background", &["appearance.wallpaper", "appearance.wallpaper-dark", "appearance.wallpaper-folder"]),
            ("Fonts", &["fonts.interface", "fonts.document", "fonts.monospace", "fonts.scale"]),
            ("Icons and Pointer", &["appearance.icons", "appearance.cursor", "appearance.cursor-size"]),
            ("Effects", &["appearance.blur"]),
        ],
        Page::Bar => &[
            ("Bar Items", &["bar.left", "bar.center", "bar.right"]),
            ("Bar", &["bar."]),
            ("Now Playing", &["now-playing."]),
            ("Quick Settings", &["quick-settings."]),
            ("Dock", &["dock."]),
        ],
        Page::Windows => &[
            ("Window Layout", &["tiling.layout", crate::plugins::LAYOUT, "tiling.column-width"]),
            ("Title Bar", &["windows.buttons", "windows.buttons-side", "windows.round-corners"]),
            (
                "Focus and Movement",
                &["windows.focus", "windows.pointer-follows-focus", "windows.modifier", "windows.modifier-resizes"],
            ),
            ("Tiling", &["tiling.edges", "tiling.together", "tiling.offer", "tiling.gap", "tiling.outer-gap"]),
            ("Switch Between", &["switcher.alt-tab", "switcher.super-tab", "switcher.workspace"]),
            ("Window Rules", &["windows.rule"]),
        ],
        Page::Workspaces => &[
            ("Workspaces", &["workspaces."]),
            (
                "Workspace Switching",
                &["workspaces.free-direction", "workspaces.dwindle-direction", "workspaces.scrolling-direction"],
            ),
            ("Overview", &["overview."]),
            (
                "Hot Corners",
                &["overview.top-left", "overview.top-right", "overview.bottom-left", "overview.bottom-right"],
            ),
        ],
        Page::Notifications => &[
            ("Banners", &["notifications.do-not-disturb", "notifications.position", "notifications.time"]),
            ("Live Activities", &["live.lock-screen"]),
        ],
        Page::Network | Page::Bluetooth | Page::Apps | Page::Users | Page::Printers | Page::Plugins => &[],
        Page::Headphones => &[("Connection", &["headphones.auto-connect"])],
        Page::Privacy => &[
            ("Screen Lock", &["lock."]),
            ("Login", &["session.", "privacy.show-at-login"]),
            ("Permissions", &["privacy."]),
        ],
        Page::Fingerprint => &[("Screen Lock", &["lock.fingerprint"])],
        Page::Accessibility => &[
            ("Seeing", &["accessibility.high-contrast", "accessibility.large-text", "accessibility.screen-reader"]),
            ("Zoom", &["accessibility.zoom", "accessibility.zoom-factor", "accessibility.zoom-follow"]),
            ("Motion", &["motion.reduced"]),
            ("Hearing", &["accessibility.visual-alerts"]),
            ("Typing", &["accessibility."]),
        ],
        Page::About => &[("Software Updates", &["updates.check"])],
        Page::Region => &[
            (
                "Date and Time",
                &[
                    "clock.automatic-zone",
                    "clock.format",
                    "clock.date",
                    "clock.weekday",
                    "clock.seconds",
                    "clock.week-numbers",
                ],
            ),
            ("Language and Formats", &["clock.first-day"]),
            ("World Clocks", &["clock.world-clocks"]),
        ],
    };
    groups.iter().map(|&(title, keys)| Together { title, keys }).collect()
}

/// The records of a page under their headings: those that are shown and are no app's own. One that no line of the page has
/// comes last, without a heading.
pub fn homes(page: Page) -> Vec<(&'static str, Vec<&'static Record>)> {
    let is_here =
        |record: &&Record| record.about.page == page && record.about.level == Level::Shown && !record.key.contains('*');
    let mut left: Vec<&'static Record> = working().filter(is_here).collect();
    let groups = groups(page);
    let named: Vec<&str> = groups.iter().flat_map(|group| group.keys).copied().collect();
    let mut homes = Vec::new();
    for group in &groups {
        let mut here = Vec::new();
        for key in group.keys {
            let is_it = |record: &Record| {
                record.key == *key
                    || key.ends_with('.') && record.key.starts_with(key) && !named.contains(&record.key.as_str())
            };
            here.extend(left.extract_if(.., |record| is_it(record)));
        }
        homes.push((group.title, here));
    }
    // The shortcuts are together as their table has them.
    for record in left.extract_if(.., |record| shortcuts::has_page(record)) {
        let section = record.key.strip_prefix("keys.").and_then(Action::named).map_or("", Action::section);
        match homes.last_mut() {
            Some((title, here)) if *title == section => here.push(record),
            _ => homes.push((section, vec![record])),
        }
    }
    homes.push(("", left));
    homes.retain(|(_, records)| !records.is_empty());
    homes
}
