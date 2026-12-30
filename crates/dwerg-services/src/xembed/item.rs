//! An old icon as the bus has it: a StatusNotifier item without a menu tree, whose app opens its menu by itself.

use async_channel::Sender;
use zbus::{Connection, connection::Builder, fdo, interface, object_server::SignalEmitter};

use super::{Do, picture::Picture};

/// Where such an item is on its connection, by which the bar knows one. The number of its window comes after this.
pub(crate) const PATH: &str = "/StatusNotifierItem/XEmbed";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

pub(super) const LEFT: u8 = 1;
pub(super) const MIDDLE: u8 = 2;
pub(super) const RIGHT: u8 = 3;

/// What there is to see of an icon.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Face {
    pub id: String,
    pub title: String,
    pub picture: Option<Picture>,
    pub shown: bool,
}

struct Item {
    window: u32,
    face: Face,
    does: Sender<Do>,
}

impl Item {
    fn press(&self, button: u8, x: i32, y: i32) -> fdo::Result<()> {
        let side = |side: i32| side.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let press = Do::Press { window: self.window, button, at: (side(x), side(y)) };
        self.does.try_send(press).map_err(|_| fdo::Error::Failed("the tray has gone".into()))
    }
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        &self.face.id
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        &self.face.title
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        if self.face.shown { "Active" } else { "Passive" }
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        self.window.cast_signed()
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Picture> {
        self.face.picture.iter().cloned().collect()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    fn activate(&self, x: i32, y: i32) -> fdo::Result<()> {
        self.press(LEFT, x, y)
    }

    fn secondary_activate(&self, x: i32, y: i32) -> fdo::Result<()> {
        self.press(MIDDLE, x, y)
    }

    fn context_menu(&self, x: i32, y: i32) -> fdo::Result<()> {
        self.press(RIGHT, x, y)
    }

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

/// An icon on the bus. Each has a connection of its own, since the end of that is how a tray hears that an icon is gone.
pub(super) struct Published {
    pub bus: Connection,
    path: String,
    face: Face,
    is_known: bool,
}

impl Published {
    pub async fn new(window: u32, face: Face, does: Sender<Do>) -> zbus::Result<Self> {
        let item = Item { window, face: face.clone(), does };
        let path = format!("{PATH}/{window}");
        let bus = Builder::session()?.serve_at(&*path, item)?.build().await?;
        Ok(Self { bus, path, face, is_known: false })
    }

    /// Says what there is to see now. The tray hears of the icon with its first picture.
    pub async fn show(&mut self, face: Face) -> zbus::Result<()> {
        if self.face != face {
            let item = self.bus.object_server().interface::<_, Item>(&*self.path).await?;
            item.get_mut().await.face = face.clone();
            let before = std::mem::replace(&mut self.face, face);
            if self.is_known {
                let to = item.signal_emitter();
                if before.picture != self.face.picture {
                    Item::new_icon(to).await?;
                }
                if before.title != self.face.title {
                    Item::new_title(to).await?;
                }
                if before.shown != self.face.shown {
                    Item::new_status(to, if self.face.shown { "Active" } else { "Passive" }).await?;
                }
            }
        }
        if !self.is_known && self.face.picture.is_some() {
            let path = "/StatusNotifierWatcher";
            self.bus.call_method(Some(WATCHER), path, Some(WATCHER), "RegisterStatusNotifierItem", &self.path).await?;
            self.is_known = true;
        }
        Ok(())
    }

    pub fn face(&self) -> &Face {
        &self.face
    }
}
