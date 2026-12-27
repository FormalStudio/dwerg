//! `org.freedesktop.Notifications`, by which most apps speak. The server itself is FormalShell's.

use std::{future::poll_fn, path::Path, sync::Arc, task::Poll};

use async_channel::Receiver;
use fs_notifd::{CloseReason, Error, Event as Told, Identity, Image, Notification};
use futures_lite::{StreamExt, future::or};
use zbus::{
    Connection, MatchRule, MessageStream, connection::Builder, fdo::DBusProxy, message::Type, names::UniqueName,
};

use super::{Act, BUTTONS, Button, End, Event, Id, NAMED, Notice, Picture, Urgency, text};

/// The key of what a press on the notice itself does.
const DEFAULT: &str = "default";

pub struct Server(fs_notifd::Server);

impl Server {
    pub async fn start(bus: Builder<'_>) -> zbus::Result<(Self, Receiver<Told>)> {
        let identity =
            Identity { name: "Dwerg".into(), vendor: "Dwerg".into(), version: env!("CARGO_PKG_VERSION").into() };
        match fs_notifd::Server::start_on(bus, identity).await {
            Ok((server, told)) => Ok((Self(server), told)),
            Err(Error::Bus(error)) => Err(error),
            Err(other) => Err(zbus::Error::Failure(other.to_string())),
        }
    }

    pub fn connection(&self) -> &Connection {
        self.0.connection()
    }

    /// Tells what comes and goes, for as long as the server runs. A notice whose buttons nobody hears any more goes with who
    /// sent it. The others stay, since many a program sends one and ends.
    pub async fn follow(&self, told: Receiver<Told>, hear: &impl Fn(Event)) -> zbus::Result<()> {
        let bus = DBusProxy::new(self.connection()).await?;
        let mut senders = Vec::new();
        loop {
            let hears = async { told.recv().await.map(Next::Told).unwrap_or(Next::End) };
            match or(hears, left(&mut senders)).await {
                Next::Told(Told::Notified(notification) | Told::Replaced(notification)) => {
                    let is_heard =
                        notification.actions.is_empty() || self.watch(&notification.sender, &mut senders, &bus).await?;
                    let mut notice = notice(*notification);
                    if !is_heard {
                        (notice.buttons, notice.opens) = (Vec::new(), None);
                    }
                    hear(Event::Shown(Box::new(notice)));
                }
                Next::Told(Told::Closed { id }) => hear(Event::Gone(Id::Number(id))),
                Next::Left(sender) => {
                    for id in self.answers_to(&sender) {
                        self.end(id, End::Dismissed).await;
                        hear(Event::Gone(Id::Number(id)));
                    }
                }
                Next::End => return Ok(()),
            }
            senders.retain(|(sender, _)| !self.answers_to(sender).is_empty());
        }
    }

    /// The notices with something to press that this sender has.
    fn answers_to(&self, sender: &str) -> Vec<u32> {
        let all = self.0.live();
        all.iter().filter(|one| one.sender == sender && !one.actions.is_empty()).map(|one| one.id).collect()
    }

    /// Has [`left`] tell when a sender leaves the bus. Returns whether it is still there.
    async fn watch(&self, sender: &str, senders: &mut Vec<Sender>, bus: &DBusProxy<'_>) -> zbus::Result<bool> {
        if senders.iter().any(|(watched, _)| watched == sender) {
            return Ok(true);
        }
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, sender)?
            .arg(2, "")?
            .build();
        senders.push((sender.to_owned(), MessageStream::for_match_rule(rule, self.connection(), Some(1)).await?));
        Ok(bus.name_has_owner(UniqueName::try_from(sender)?.into()).await?)
    }

    pub async fn end(&self, id: u32, why: End) {
        let why = match why {
            End::Expired => CloseReason::Expired,
            End::Dismissed => CloseReason::Dismissed,
        };
        if let Err(error) = self.0.close(id, why).await {
            tracing::warn!("the end of notification {id} is not told: {error}");
        }
    }

    pub async fn act(&self, id: u32, key: &str, token: Option<&str>) {
        match self.0.invoke_action(id, key, token).await {
            Ok(_) => {}
            // The app has taken it back in the same moment.
            Err(Error::NoSuchNotification(_) | Error::NoSuchAction { .. }) => {}
            Err(error) => tracing::warn!("an answer to notification {id} is not told: {error}"),
        }
    }
}

/// A sender by its name on the bus, and what tells that it has left.
type Sender = (String, MessageStream);

enum Next {
    Told(Told),
    /// This sender has left the bus.
    Left(String),
    End,
}

async fn left(senders: &mut [Sender]) -> Next {
    poll_fn(|context| {
        for (sender, tells) in senders.iter_mut() {
            if tells.poll_next(context).is_ready() {
                return Poll::Ready(Next::Left(sender.clone()));
            }
        }
        Poll::Pending
    })
    .await
}

fn notice(from: Notification) -> Notice {
    let some = |text: &str| (!text.is_empty() && text.len() <= NAMED).then(|| Arc::from(text));
    let key = |key: &str| Act::Key(key.into());
    let has_default = from.actions.iter().any(|action| action.key == DEFAULT);
    let buttons = from.actions.iter().filter(|action| action.key != DEFAULT);
    Notice {
        id: Id::Number(from.id),
        app: some(from.desktop_entry.trim_end_matches(".desktop")),
        app_name: text::line(&from.app_name, text::TITLE).into(),
        app_icon: picture(&from.app_icon),
        title: text::line(&from.summary, text::TITLE).into(),
        body: text::marked(&from.body, text::BODY).into(),
        picture: from.image.and_then(|image| match image {
            Image::Path(path) => picture(&path),
            Image::Data(data) => {
                Some(Picture::Pixels { width: data.width, height: data.height, rgba: data.rgba.into() })
            }
        }),
        buttons: buttons
            .take(BUTTONS)
            .map(|action| Button { label: text::line(&action.label, text::TITLE).into(), act: key(&action.key) })
            .collect(),
        opens: has_default.then(|| key(DEFAULT)),
        urgency: match from.urgency {
            fs_notifd::Urgency::Low => Urgency::Low,
            fs_notifd::Urgency::Normal => Urgency::Normal,
            fs_notifd::Urgency::Critical => Urgency::Critical,
        },
        is_call: from.category.as_deref().is_some_and(|kind| kind == "call" || kind.starts_with("call.")),
        is_passing: from.transient,
        stays: from.resident,
        progress: from.value.map(|value| value.as_fraction()),
        chime: match from.suppress_sound {
            true => None,
            false => crate::chimes::Chime::wanted(from.sound_file.as_deref(), from.sound_name.as_deref()),
        },
        at: crate::clock::now(),
    }
}

/// The name of an icon in the theme, which is no path.
pub fn icon(name: &str) -> Option<Picture> {
    (!name.is_empty() && name.len() <= NAMED && !name.contains('/')).then(|| Picture::Icon(name.into()))
}

/// A path, or an address of a file, or the name of an icon.
pub fn picture(named: &str) -> Option<Picture> {
    let path = named.strip_prefix("file://").unwrap_or(named);
    match Path::new(path) {
        _ if path.is_empty() => None,
        file if file.is_absolute() => (path.len() <= NAMED).then(|| Picture::File(file.into())),
        _ => icon(path),
    }
}
