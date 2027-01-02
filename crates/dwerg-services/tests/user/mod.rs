//! What a user's session has beside the services: whoever shows notifications, the portal that opens an address, and a file
//! manager. Each says what it was asked for.
#![allow(dead_code, reason = "each test needs a part of it")]
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{collections::HashMap, os::fd::AsRawFd, time::Duration};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::future::or;
use zbus::{
    Connection, interface,
    object_server::SignalEmitter,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue},
};

type Hints = HashMap<String, OwnedValue>;

const PATH: &str = "/org/freedesktop/Notifications";

/// What comes, or the end of the test.
pub async fn soon<T>(what: &str, comes: impl Future<Output = T>) -> T {
    let late = async {
        Timer::after(Duration::from_secs(20)).await;
        panic!("{what} does not come");
    };
    or(comes, late).await
}

/// A notification that was shown, or put away with no title.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub id: u32,
    pub title: String,
    pub body: String,
    pub buttons: Vec<String>,
    pub progress: Option<i32>,
    /// The app that a click opens.
    pub app: Option<String>,
}

struct Notices(Sender<Shown>, u32);

#[interface(name = "org.freedesktop.Notifications")]
impl Notices {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    fn notify(
        &mut self,
        _app: &str,
        replaces: u32,
        _icon: &str,
        title: String,
        body: String,
        buttons: Vec<String>,
        hints: Hints,
        _timeout: i32,
    ) -> u32 {
        self.1 += u32::from(replaces == 0);
        let id = if replaces == 0 { self.1 } else { replaces };
        let progress = hints.get("value").map(|value| value.try_into().unwrap());
        let app = hints.get("desktop-entry").map(|app| app.try_clone().unwrap().try_into().unwrap());
        self.0.try_send(Shown { id, title, body, buttons, progress, app }).unwrap();
        id
    }

    fn close_notification(&self, id: u32) {
        self.0.try_send(Shown { id, ..Shown::default() }).unwrap();
    }

    #[zbus(signal)]
    async fn action_invoked(to: &SignalEmitter<'_>, id: u32, action: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activation_token(to: &SignalEmitter<'_>, id: u32, token: &str) -> zbus::Result<()>;
}

struct Portal(Sender<String>);

#[interface(name = "org.freedesktop.portal.OpenURI")]
impl Portal {
    #[zbus(name = "OpenURI")]
    fn open_uri(&self, _parent: &str, uri: &str, options: Hints) -> OwnedObjectPath {
        let token = options.get("activation_token").map(|token| String::try_from(token.try_clone().unwrap()).unwrap());
        self.0.try_send(format!("open {uri} {}", token.unwrap_or_default()).trim_end().to_owned()).unwrap();
        OwnedObjectPath::try_from("/request").unwrap()
    }

    fn open_file(&self, _parent: &str, file: OwnedFd, options: Hints) -> OwnedObjectPath {
        let token = options.get("activation_token").map(|token| String::try_from(token.try_clone().unwrap()).unwrap());
        let file = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
        self.0
            .try_send(format!("open {} {}", file.display(), token.unwrap_or_default()).trim_end().to_owned())
            .unwrap();
        OwnedObjectPath::try_from("/request").unwrap()
    }
}

struct Files(Sender<String>);

#[interface(name = "org.freedesktop.FileManager1")]
impl Files {
    fn show_items(&self, items: Vec<String>, _token: &str) {
        self.0.try_send(format!("show {}", items.join(" "))).unwrap();
    }
}

pub struct User {
    bus: Connection,
    shown: Receiver<Shown>,
    asked: Receiver<String>,
}

impl User {
    pub async fn start(bus: Connection) -> Self {
        let (shows, shown) = async_channel::unbounded();
        let (asks, asked) = async_channel::unbounded();
        let server = bus.object_server();
        server.at(PATH, Notices(shows, 0)).await.unwrap();
        server.at("/org/freedesktop/portal/desktop", Portal(asks.clone())).await.unwrap();
        server.at("/org/freedesktop/FileManager1", Files(asks)).await.unwrap();
        for name in ["org.freedesktop.Notifications", "org.freedesktop.portal.Desktop", "org.freedesktop.FileManager1"]
        {
            bus.request_name(name).await.unwrap();
        }
        Self { bus, shown, asked }
    }

    /// The next notification.
    pub async fn shown(&self) -> Shown {
        soon("a notification", self.shown.recv()).await.unwrap()
    }

    /// The next one that this is true of.
    pub async fn until(&self, is: impl Fn(&Shown) -> bool) -> Shown {
        loop {
            let shown = self.shown().await;
            if is(&shown) {
                return shown;
            }
        }
    }

    /// Whether nothing was shown that no test has looked at.
    pub fn is_quiet(&self) -> bool {
        self.shown.is_empty()
    }

    /// What it was asked to open or to show.
    pub async fn asked(&self) -> String {
        soon("something to open", self.asked.recv()).await.unwrap()
    }

    /// Presses a button.
    pub async fn press(&self, id: u32, action: &str) {
        let to = SignalEmitter::new(&self.bus, PATH).unwrap();
        Notices::activation_token(&to, id, "token").await.unwrap();
        Notices::action_invoked(&to, id, action).await.unwrap();
    }
}
