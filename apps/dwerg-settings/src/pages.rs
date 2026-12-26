//! Which pages there are, and in what order.

use dwerg_settings::Page;
use nd::prelude::*;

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

/// The pages under the names of their groups.
pub const PAGES: [(&str, &[Page]); 4] = [
    ("Devices", &[Page::Displays, Page::Sound, Page::Power, Page::Pointing, Page::Keyboard]),
    ("Desktop", &[Page::Appearance, Page::Bar, Page::Windows, Page::Workspaces, Page::Notifications]),
    ("Apps", &[Page::Apps]),
    ("System", &[Page::Privacy, Page::Accessibility, Page::Region]),
];

/// Where a page is. A new one does not build before it has a line here.
pub fn place(page: Page) -> Place {
    let (id, title, symbol, icon) = match page {
        Page::Displays => ("displays", "Displays", "video-display-symbolic", Icon::Maximize),
        Page::Sound => ("sound", "Sound", "audio-speakers-symbolic", Icon::Volume),
        Page::Power => ("power", "Power", "battery-symbolic", Icon::Settings),
        Page::Pointing => ("pointing", "Touchpad and Mouse", "input-mouse-symbolic", Icon::Hand),
        Page::Keyboard => ("keyboard", "Keyboard and Shortcuts", "input-keyboard-symbolic", Icon::Code),
        Page::Appearance => ("appearance", "Appearance", "preferences-desktop-appearance-symbolic", Icon::Image),
        Page::Bar => ("bar", "Bar and Dock", "preferences-desktop-apps-symbolic", Icon::PanelBottom),
        Page::Windows => ("windows", "Windows and Tiling", "focus-windows-symbolic", Icon::AppWindow),
        Page::Workspaces => {
            ("workspaces", "Workspaces and Overview", "preferences-desktop-multitasking-symbolic", Icon::Copy)
        }
        Page::Notifications => {
            ("notifications", "Notifications", "preferences-system-notifications-symbolic", Icon::BellOff)
        }
        Page::Apps => ("apps", "Apps", "view-app-grid-symbolic", Icon::Inbox),
        Page::Privacy => ("privacy", "Privacy and Lock", "preferences-system-privacy-symbolic", Icon::Lock),
        Page::Accessibility => {
            ("accessibility", "Accessibility", "preferences-desktop-accessibility-symbolic", Icon::User)
        }
        Page::Region => ("region", "Date, Language and Region", "preferences-desktop-locale-symbolic", Icon::Globe),
    };
    Place { id, title, icon: Icon::symbolic(symbol, icon) }
}

/// The page with an id.
pub(crate) fn page(id: &str) -> Option<Page> {
    PAGES.iter().flat_map(|(_, pages)| *pages).copied().find(|page| place(*page).id == id)
}
