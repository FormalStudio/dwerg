//! Notifications that the services of this process show the user, over the bus like those of any app: the shell shows them,
//! or whatever else the user has for that.

use std::collections::HashMap;

use futures_lite::{Stream, StreamExt};
use zbus::{Connection, MatchRule, Message, MessageStream, message::Type, zvariant::Value};

use crate::bus;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// A notification.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Notification<'a> {
    /// The number of the one that it takes the place of, or 0.
    pub replaces: u32,
    pub icon: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    /// A key and a label each.
    pub buttons: &'a [[&'a str; 2]],
    /// Whether it is still there after a button of it was pressed.
    pub stays: bool,
    /// How much of something is done, out of 100. One that has it changes often, so it is shown without a banner.
    pub progress: Option<u8>,
    /// The app that a click opens, by the name of its desktop file.
    pub app: Option<&'a str>,
}

/// Shows one and returns its number, or 0 when nobody shows any.
pub(crate) async fn show(user: &Connection, what: Notification<'_>) -> u32 {
    let Notification { replaces, icon, title, body, buttons, stays, progress, app } = what;
    let mut hints = HashMap::<&str, Value<'_>>::new();
    if let Some(progress) = progress {
        hints.insert("value", i32::from(progress).into());
        hints.insert("urgency", 0_u8.into());
        hints.insert("suppress-sound", true.into());
    }
    if let Some(app) = app {
        hints.insert("desktop-entry", app.into());
    }
    if stays || progress.is_some() {
        hints.insert("resident", true.into());
    }
    let what = &("Dwerg", replaces, icon, title, body, buttons.concat(), hints, -1);
    let said = user.call_method(Some(NAME), PATH, Some(NAME), "Notify", what).await;
    said.and_then(|said| said.body().deserialize()).unwrap_or_else(|error| {
        tracing::warn!("the user is not told of something: {}", bus::name_of(&error));
        0
    })
}

/// Takes one away. The user may have done it.
pub(crate) async fn close(user: &Connection, notice: u32) {
    if notice != 0 {
        user.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &notice).await.ok();
    }
}

/// A button that the user has pressed.
#[derive(Debug)]
pub(crate) struct Press {
    pub notice: u32,
    pub action: String,
    /// What lets an app come to the front.
    pub token: String,
}

/// The buttons that are pressed, of every notification there is.
pub(crate) struct Presses {
    signals: MessageStream,
    token: String,
}

impl Presses {
    pub(crate) async fn new(user: &Connection) -> zbus::Result<Self> {
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.interface(NAME)?.build();
        Ok(Self { signals: MessageStream::for_match_rule(rule, user, None).await?, token: String::new() })
    }

    /// The next one, or nothing once the bus has gone. It loses none when it is dropped before that.
    pub(crate) async fn next(&mut self) -> Option<Press> {
        loop {
            let message = self.signals.next().await?.ok()?;
            let (header, body) = (message.header(), message.body());
            let read = || body.deserialize::<(u32, String)>().ok();
            match header.member().map(|member| member.as_str()) {
                Some("ActivationToken") => self.token = read().map(|(_, token)| token).unwrap_or_default(),
                Some("ActionInvoked") => {
                    let Some((notice, action)) = read() else { continue };
                    return Some(Press { notice, action, token: std::mem::take(&mut self.token) });
                }
                _ => {}
            }
        }
    }
}

/// The numbers of the notifications that go away, for whatever reason.
pub(crate) async fn closed(user: &Connection) -> zbus::Result<impl Stream<Item = u32> + Unpin + use<>> {
    let rule =
        MatchRule::builder().msg_type(Type::Signal).sender(NAME)?.interface(NAME)?.member("NotificationClosed")?;
    let signals = MessageStream::for_match_rule(rule.build(), user, None).await?;
    let id = |message: zbus::Result<Message>| Some(message.ok()?.body().deserialize::<(u32, u32)>().ok()?.0);
    Ok(signals.filter_map(id))
}
