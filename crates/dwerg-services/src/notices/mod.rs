//! Notifications: what apps have to say, by both interfaces that they use for it, as one kind of [`Notice`].
//!
//! [`Notices::serve`] takes the names on the bus and tells what comes and goes. What is shown, and for how long, is
//! somebody else's to decide. No text of a notice ever goes into a log.

mod freedesktop;
mod gtk;
pub(crate) mod text;

use std::{collections::HashMap, fmt, sync::Arc};

use chrono::{DateTime, Local};
use zbus::{Connection, connection::Builder, zvariant::OwnedValue};

use crate::{bus, chimes::Chime, media::cover};

/// How many buttons of a notice there are at most.
pub const BUTTONS: usize = 3;
/// The longest name of anything that an app sends, in bytes. No path is longer.
const NAMED: usize = 4096;

/// What a notice is called by who sent it. The same one again takes the place of the one before.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Id {
    /// By `org.freedesktop.Notifications`, which gives out numbers.
    Number(u32),
    /// An entry for ongoing work in the message list.
    Live(crate::live::Source),
    /// Lost the activity's connection while work was still under way.
    Stopped(crate::live::Source),
    /// A crash reported by the desktop, keyed by the application.
    Crash(Arc<str>),
    /// By `org.gtk.Notifications`: the app, and its own name for it.
    Named(Arc<str>, Arc<str>),
    /// The desktop's own.
    Own(&'static str),
}

impl fmt::Debug for Id {
    /// Without an app's own name for it, which can be a person's.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(number) => write!(f, "{number}"),
            Self::Live(_) => write!(f, "live activity"),
            Self::Stopped(_) => write!(f, "stopped activity"),
            Self::Crash(_) => write!(f, "app crash"),
            Self::Named(app, _) => write!(f, "one of {app}"),
            Self::Own(name) => write!(f, "{name}"),
        }
    }
}

/// How much it matters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    /// Only in the list.
    Low,
    /// As most are.
    #[default]
    Normal,
    /// Before the others.
    High,
    /// It stays until the user has seen to it.
    Critical,
}

/// A picture that came with a notice.
#[derive(Clone, PartialEq)]
pub enum Picture {
    /// The name of an icon in the theme.
    Icon(Arc<str>),
    /// A file.
    File(Arc<std::path::Path>),
    /// What a file of an image has in it.
    Bytes(Arc<[u8]>),
    /// Red, green, blue and how opaque, 8 bits each, row by row.
    Pixels {
        /// How many in a row.
        width: u32,
        /// How many rows.
        height: u32,
        /// All of them.
        rgba: Arc<[u8]>,
    },
}

impl Picture {
    /// It as a square of so many pixels at each side: red, green, blue and how opaque. It blocks, and there is none for the
    /// name of an icon or for what cannot be read.
    pub fn square(&self, side: u32) -> Option<Vec<u8>> {
        let read = match self {
            Self::Icon(_) => return None,
            Self::File(file) => cover::of_file(file),
            Self::Bytes(bytes) => cover::of_bytes(bytes),
            Self::Pixels { width, height, rgba } => cover::of_pixels(*width, *height, rgba),
        };
        // Its place is private too.
        let read = read.inspect_err(|error| tracing::debug!("the picture of a notification cannot be read: {error}"));
        Some(read.ok()?.at(side).into_raw())
    }
}

/// What a press does, for the one who sent the notice to understand.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// A key that is sent back.
    Key(Arc<str>),
    /// An action of the app and what it is for. Without one the app is only opened.
    Action(Option<(Arc<str>, Option<Arc<OwnedValue>>)>),
}

/// A button of a notice.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    /// What it says.
    pub label: Arc<str>,
    /// What it does.
    pub act: Act,
}

/// What an app has to say.
#[derive(Clone, PartialEq)]
pub struct Notice {
    /// Its name.
    pub id: Id,
    /// Which of all that had this name, for the server to know what the user has seen. 0 where it does not count.
    pub turn: u64,
    /// The app's desktop file without its ending, if it says one.
    pub app: Option<Arc<str>>,
    /// What the app calls itself. It is empty for one that is known by its desktop file only.
    pub app_name: Arc<str>,
    /// The icon the app gives for itself.
    pub app_icon: Option<Picture>,
    /// In one line.
    pub title: Arc<str>,
    /// The text, without anything that is not to be read.
    pub body: Arc<str>,
    /// Of a person, a cover or the like.
    pub picture: Option<Picture>,
    /// In their order.
    pub buttons: Vec<Button>,
    /// What a press on the notice itself does, if there is something.
    pub opens: Option<Act>,
    /// How much it matters.
    pub urgency: Urgency,
    /// Whether somebody calls, which does not wait until a game is over.
    pub is_call: bool,
    /// Whether it is not kept in the list once its banner has gone.
    pub is_passing: bool,
    /// Whether it stays after a button of it was pressed.
    pub stays: bool,
    /// How far something is, from 0 to 1.
    pub progress: Option<f64>,
    /// What is to be heard with it.
    pub chime: Option<Chime>,
    /// When it came.
    pub at: DateTime<Local>,
}

/// What has happened.
#[derive(Clone, PartialEq)]
pub enum Event {
    /// One has come, or is another one now.
    Shown(Box<Notice>),
    /// The app has taken one back.
    Gone(Id),
    /// Who sent it has gone. It is still true, but nobody hears its buttons.
    Unheard(Id),
}

/// Why a notice ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Its time is over.
    Expired,
    /// The user has put it away.
    Dismissed,
}

/// The two servers.
pub struct Notices {
    numbered: freedesktop::Server,
    named: gtk::Server,
}

impl Notices {
    /// Takes both names on the user's bus, or waits for them behind who has them now. `hear` is called for as long as this
    /// runs, and `there` once with what ends notices and answers them.
    pub async fn serve(hear: impl Fn(Event), there: impl FnOnce(Arc<Self>)) -> zbus::Result<()> {
        Self::serve_on(Builder::session()?, bus::session().await?, hear, there).await
    }

    /// The same on the bus of this address.
    pub async fn serve_at(bus: &str, hear: impl Fn(Event), there: impl FnOnce(Arc<Self>)) -> zbus::Result<()> {
        let builder = || Builder::address(bus);
        Self::serve_on(builder()?, builder()?.build().await?, hear, there).await
    }

    /// The same on any bus: a connection to serve from, and one to reach apps by.
    pub async fn serve_on(
        serves: Builder<'_>,
        reaches: Connection,
        hear: impl Fn(Event),
        there: impl FnOnce(Arc<Self>),
    ) -> zbus::Result<()> {
        Self::with_activities(
            serves,
            reaches,
            &hear,
            |_, notice| {
                if let Some(notice) = notice {
                    hear(Event::Shown(notice));
                }
            },
            there,
        )
        .await
    }

    /// The shell takes live updates separately from notices which go straight into the message list.
    pub async fn serve_live(
        address: Option<&str>,
        hear: impl Fn(Event),
        live: impl Fn(crate::live::Change, Option<Box<Notice>>),
        there: impl FnOnce(Arc<Self>),
    ) -> zbus::Result<()> {
        let (serves, reaches) = match address {
            Some(address) => (Builder::address(address)?, Builder::address(address)?.build().await?),
            None => (Builder::session()?, bus::session().await?),
        };
        Self::with_activities(serves, reaches, hear, live, there).await
    }

    /// The lock process may only ask for this filtered snapshot.
    pub fn publish(&self, rows: crate::live::Rows) {
        self.numbered.publish(rows);
    }

    /// Sends a live button press to the job or notification it came from. The turn is that of the activity.
    pub async fn press(&self, source: &crate::live::Source, turn: u64, key: &str, token: Option<&str>) {
        self.numbered.press(source, turn, key, token).await;
    }

    async fn with_activities(
        serves: Builder<'_>,
        reaches: Connection,
        hear: impl Fn(Event),
        live: impl Fn(crate::live::Change, Option<Box<Notice>>),
        there: impl FnOnce(Arc<Self>),
    ) -> zbus::Result<()> {
        let (numbered, said) = freedesktop::Server::start(serves).await?;
        let (named, told) = gtk::Server::start(numbered.connection(), reaches).await?;
        let notices = Arc::new(Self { numbered, named });
        there(notices.clone());
        futures_lite::future::or(notices.numbered.follow(said, &hear, &live), async {
            while let Ok(event) = told.recv().await {
                hear(event);
            }
            Ok(())
        })
        .await
    }

    /// Tells the app that a notice has ended, by its name and its turn.
    pub async fn end(&self, id: &Id, turn: u64, why: End) {
        match id {
            Id::Number(number) => self.numbered.end(*number, turn, why).await,
            // An app that names its notices is not told.
            Id::Named(..) | Id::Own(_) | Id::Live(_) | Id::Stopped(_) | Id::Crash(_) => {}
        }
    }

    /// Does what a press on a notice is for. `token` is what lets a window of the app take the focus. A notice that does
    /// not stay has ended with it, and that is not told again.
    pub async fn act(&self, notice: &Notice, act: &Act, token: Option<&str>) {
        match (&notice.id, act) {
            (Id::Number(number), Act::Key(key)) => self.numbered.act(*number, notice.turn, key, token).await,
            (Id::Named(app, _), Act::Action(action)) => {
                let action = action.as_ref().map(|(name, target)| (&**name, target.as_deref()));
                self.named.act(app, action, token).await;
            }
            _ => {}
        }
    }
}

/// What a hint or a property has, of the type that it should have.
pub(crate) fn get<'a, T>(of: &'a HashMap<String, OwnedValue>, name: &str) -> Option<T>
where
    T: TryFrom<&'a zbus::zvariant::Value<'a>>,
{
    T::try_from(of.get(name)?).ok()
}
