//! The icons that apps have in the bar: StatusNotifier items, and their menus over dbusmenu.

use async_io::block_on;
use zbus::{Connection, connection::Builder};

pub use fs_tray::{
    CheckState, Event, IconSource, Item, MenuEventKind, MenuItem, Pixmap, Status, Toggle, closest_pixmap,
};
use fs_tray::{Tray, TrayEvents};

use crate::xembed;

const ITEM: &str = "org.kde.StatusNotifierItem";
const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";

/// The place where apps put their icons, for as long as this is there. An app that finds one can hide its last window behind
/// its icon.
pub struct Host {
    icons: Icons,
    events: TrayEvents,
}

/// The icons there are, and what the user does with them.
#[derive(Clone)]
pub struct Icons {
    tray: Tray,
    /// Its own: what is served on a connection stays there until that ends.
    bus: Connection,
}

impl Host {
    /// Opens it on the user's bus.
    pub async fn start() -> zbus::Result<Self> {
        let bus = Builder::session()?.build().await?;
        let (tray, events) = Tray::start(bus.clone()).await?;
        Ok(Self { icons: Icons { tray, bus }, events })
    }

    /// The icons.
    pub fn icons(&self) -> Icons {
        self.icons.clone()
    }

    /// The next change, or none when the bus is gone. Nothing changes while nobody waits for this.
    pub async fn next(&mut self) -> Option<Event> {
        self.events.next().await
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let bus = self.icons.bus.clone();
        blocking::unblock(move || {
            if let Err(error) = block_on(bus.close()) {
                tracing::debug!("the bus of the tray is gone already: {error}");
            }
        })
        .detach();
    }
}

impl Icons {
    /// All of them as they are now.
    pub fn all(&self) -> Vec<Item> {
        self.tray.items()
    }

    /// Does what a click on an icon is for, with a token that lets a window of its app take the focus. `at` is where the icon
    /// is, for apps of X11. False when the app knows no such thing, and then its menu is all there is.
    pub async fn press(&self, key: &str, token: Option<String>, at: (i32, i32)) -> zbus::Result<bool> {
        let Some(Item { service, path, .. }) = self.tray.item(key) else { return Ok(true) };
        self.give(key, token).await?;
        // The crate has this call too, but does not say when an app lacks it.
        match self.bus.call_method(Some(&*service), &*path, Some(ITEM), "Activate", &at).await {
            Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == UNKNOWN_METHOD => Ok(false),
            done => done.map(|_| true),
        }
    }

    /// Does what a click with the middle button is for.
    pub async fn press_middle(&self, key: &str, at: (i32, i32)) -> zbus::Result<()> {
        self.ask(key, "SecondaryActivate", at).await
    }

    /// Asks an app without a dbusmenu tree to show its own menu.
    pub async fn context_menu(&self, key: &str, at: (i32, i32)) -> zbus::Result<()> {
        self.ask(key, "ContextMenu", at).await
    }

    async fn ask(&self, key: &str, what: &str, at: (i32, i32)) -> zbus::Result<()> {
        let Some(Item { service, path, .. }) = self.tray.item(key) else { return Ok(()) };
        self.bus.call_method(Some(&*service), &*path, Some(ITEM), what, &at).await?;
        Ok(())
    }

    /// The menu of an icon. Until [`Self::close_menu`] it is kept as the app has it.
    pub async fn open_menu(&self, key: &str) -> zbus::Result<MenuItem> {
        let menu = self.tray.open_menu(key).await?;
        self.tell(key, 0, MenuEventKind::Opened).await;
        Ok(menu)
    }

    /// The menu that is open, as it is now.
    pub fn menu(&self, key: &str) -> Option<MenuItem> {
        self.tray.menu(key)
    }

    /// Has the app fill a menu in the menu.
    pub async fn unfold(&self, key: &str, row: i32) -> zbus::Result<()> {
        self.tray.menu_about_to_show(key, row).await?;
        self.tell(key, row, MenuEventKind::Opened).await;
        Ok(())
    }

    /// Does what a row of the menu is for.
    pub async fn choose(&self, key: &str, row: i32, token: Option<String>) -> zbus::Result<()> {
        self.give(key, token).await?;
        self.tray.menu_click(key, row).await
    }

    /// The menu is no longer open.
    pub async fn close_menu(&self, key: &str) {
        self.tray.close_menu(key);
        self.tell(key, 0, MenuEventKind::Closed).await;
    }

    async fn give(&self, key: &str, token: Option<String>) -> zbus::Result<()> {
        match token {
            Some(token) => self.tray.provide_activation_token(key, &token).await,
            None => Ok(()),
        }
    }

    /// Some apps have no answer to this, and do what they are asked all the same.
    async fn tell(&self, key: &str, row: i32, what: MenuEventKind) {
        if let Err(error) = self.tray.menu_event(key, row, what).await {
            tracing::debug!("an app does not hear of its menu: {error}");
        }
    }
}

/// The window of an old program that an icon is, if [`xembed`] has put it here.
pub fn old_window(item: &Item) -> Option<u32> {
    item.path.strip_prefix(xembed::PATH)?.strip_prefix('/')?.parse().ok()
}
