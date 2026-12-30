//! `org.freedesktop.impl.portal.Notification`: what apps in a sandbox say. It goes to the shell the way of every other app's.
//! What the user does with it comes back here, and goes to the app itself when it is an action of that, or to the frontend.

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    os::fd::AsFd,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use futures_lite::future;
use zbus::{
    Connection,
    export::ordered_stream::OrderedStreamExt,
    fdo, interface,
    message::Header,
    object_server::SignalEmitter,
    proxy,
    zvariant::{ObjectPath, OwnedValue, Structure, Value},
};

use crate::{
    request::{only_frontend, option},
    settings::PATH,
    shell::text,
};

type Said = HashMap<String, OwnedValue>;

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn activation_token(&self, id: u32, activation_token: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
}

/// What is done with a press: the name of the action, and what it is of.
#[derive(Debug, Default)]
struct Action {
    name: String,
    target: Option<OwnedValue>,
}

/// One that is there.
struct Shown {
    app_id: String,
    id: String,
    number: u32,
    /// By the keys that the shell knows them by.
    actions: HashMap<String, Action>,
    /// What lets the app bring up a window.
    token: String,
}

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct Notification(Arc<Mutex<Vec<Shown>>>);

/// The key of what a press on the notification itself does.
const DEFAULT: &str = "default";
/// The most that a picture can be.
const PICTURE: u64 = 4 << 20;

/// The part of a serialized icon or sound, by its kind.
fn part(value: &Value<'_>) -> Option<(String, OwnedValue)> {
    let value = match value {
        Value::Value(own) => own,
        own => own,
    };
    <(String, OwnedValue)>::try_from(Structure::try_from(value.try_clone().ok()?).ok()?).ok()
}

/// A picture in the way of `image-data`.
fn pixels(bytes: &[u8]) -> Option<Value<'static>> {
    let picture = image::load_from_memory(bytes).ok()?.thumbnail(256, 256).into_rgba8();
    let (width, height) = (picture.width().cast_signed(), picture.height().cast_signed());
    Some((width, height, width * 4, true, 8, 4, picture.into_raw()).into())
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The actions of a notification with the key and the label of each.
fn actions(said: &Said) -> Vec<(String, String, Action)> {
    let target = |of: &Said, key: &str| of.get(key).and_then(|target| target.try_clone().ok());
    let own = Action { name: text(said, "default-action"), target: target(said, "default-action-target") };
    let mut all = vec![(DEFAULT.to_owned(), String::new(), own)];
    let buttons = said.get("buttons").and_then(|buttons| buttons.try_clone().ok());
    let buttons = buttons.and_then(|buttons| Vec::<Said>::try_from(buttons).ok()).unwrap_or_default();
    for (at, button) in buttons.iter().enumerate() {
        let action = Action { name: text(button, "action"), target: target(button, "target") };
        all.push((at.to_string(), text(button, "label"), action));
    }
    all
}

impl Notification {
    fn lock(&self) -> MutexGuard<'_, Vec<Shown>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands on what the user does with them.
    pub async fn follow(self, bus: Connection) {
        let follows = async {
            let shell = NotificationsProxy::new(&bus).await?;
            let mut tokens = shell.receive_activation_token().await?;
            let mut presses = shell.receive_action_invoked().await?;
            let mut ends = shell.receive_notification_closed().await?;
            let tokens = async {
                while let Some(token) = tokens.next().await {
                    let token = token.args()?;
                    let mut all = self.lock();
                    let shown = all.iter_mut().find(|shown| shown.number == *token.id());
                    shown.into_iter().for_each(|shown| shown.token = (*token.activation_token()).to_owned());
                }
                zbus::Result::Ok(())
            };
            let presses = async {
                while let Some(press) = presses.next().await {
                    let press = press.args()?;
                    let pressed = self.lock().iter_mut().find(|shown| shown.number == *press.id()).and_then(|shown| {
                        let action = shown.actions.get(*press.action_key())?;
                        let target = action.target.as_ref().and_then(|target| target.try_clone().ok());
                        let action = Action { name: action.name.clone(), target };
                        Some((shown.app_id.clone(), shown.id.clone(), action, std::mem::take(&mut shown.token)))
                    });
                    let Some((app_id, id, action, token)) = pressed else { continue };
                    if let Err(error) = does(&bus, &app_id, &id, action, token).await {
                        tracing::warn!("{app_id} does not hear of a press: {error}");
                    }
                }
                zbus::Result::Ok(())
            };
            let ends = async {
                while let Some(end) = ends.next().await {
                    let end = end.args()?;
                    self.lock().retain(|shown| shown.number != *end.id());
                }
                zbus::Result::Ok(())
            };
            let (first, (second, third)) = future::zip(tokens, future::zip(presses, ends)).await;
            first.and(second).and(third)
        };
        if let Err(error) = follows.await {
            tracing::error!("apps do not hear of what is done with their notifications: {error}");
        }
    }
}

/// An action that the app has exported is called there, and the others the frontend tells it of.
async fn does(bus: &Connection, app_id: &str, id: &str, action: Action, token: String) -> zbus::Result<()> {
    let platform =
        HashMap::from([("activation-token", Value::from(token.clone())), ("desktop-startup-id", token.into())]);
    let target: Vec<Value<'static>> = action.target.into_iter().map(Into::into).collect();
    let own = action.name.strip_prefix("app.");
    if own.is_some() || action.name.is_empty() {
        let path = ObjectPath::try_from(format!("/{}", app_id.replace('.', "/").replace('-', "_")))?;
        let interface = Some("org.freedesktop.Application");
        let called = match own {
            Some(name) => {
                bus.call_method(Some(app_id), &path, interface, "ActivateAction", &(name, &target, &platform)).await
            }
            None => bus.call_method(Some(app_id), &path, interface, "Activate", &(&platform,)).await,
        };
        // One that is not on the bus hears of it as of any other.
        if called.is_ok() {
            return Ok(());
        }
    }
    let mut parameter = target;
    parameter.push(platform.into());
    let name = if action.name.is_empty() { DEFAULT } else { &action.name };
    Notification::action_invoked(&SignalEmitter::new(bus, PATH)?, app_id, id, name, parameter).await
}

#[interface(name = "org.freedesktop.impl.portal.Notification")]
impl Notification {
    async fn add_notification(
        &self,
        app_id: String,
        id: String,
        notification: Said,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        let said = notification;
        let hinted = said.get("display-hint").and_then(|hints| hints.try_clone().ok());
        let hinted = hinted.and_then(|hints| Vec::<String>::try_from(hints).ok()).unwrap_or_default();
        let is_hinted = |hint: &str| hinted.iter().any(|one| one == hint);
        let urgency = match option(&said, "priority").unwrap_or("normal") {
            "low" => 0_u8,
            "urgent" => 2,
            _ => 1,
        };
        let mut hints = HashMap::from([
            ("desktop-entry", Value::from(app_id.clone())),
            ("urgency", urgency.into()),
            ("transient", is_hinted("transient").into()),
            ("resident", is_hinted("persistent").into()),
        ]);
        let category = text(&said, "category");
        if !category.is_empty() {
            hints.insert("category", category.into());
        }
        if option(&said, "sound") == Some("silent") {
            hints.insert("suppress-sound", true.into());
        }
        let mut icon = String::new();
        match said.get("icon").and_then(|icon| part(icon)) {
            Some((kind, names)) if kind == "themed" => {
                let names = Vec::<String>::try_from(names).unwrap_or_default();
                icon = names.into_iter().next().unwrap_or_default();
            }
            Some((kind, bytes)) if kind == "bytes" => {
                let picture = Vec::<u8>::try_from(bytes).ok().and_then(|bytes| pixels(&bytes));
                hints.extend(picture.map(|picture| ("image-data", picture)));
            }
            Some((kind, file)) if kind == "file-descriptor" => {
                let mut bytes = Vec::new();
                if let Value::Fd(file) = &*file
                    && let Ok(file) = file.as_fd().try_clone_to_owned()
                    && File::from(file).take(PICTURE).read_to_end(&mut bytes).is_ok()
                {
                    hints.extend(pixels(&bytes).map(|picture| ("image-data", picture)));
                }
            }
            _ => {}
        }
        let body = Some(text(&said, "markup-body")).filter(|body| !body.is_empty());
        let body = body.unwrap_or_else(|| escaped(&text(&said, "body")));
        let actions = actions(&said);
        let keys: Vec<_> = actions.iter().flat_map(|(key, label, _)| [key.as_str(), label.as_str()]).collect();
        let shell = NotificationsProxy::new(bus).await?;
        let is_same = |shown: &Shown| shown.app_id == app_id && shown.id == id;
        let before = self.lock().iter().find(|shown| is_same(shown)).map(|shown| shown.number);
        if let Some(before) = before.filter(|_| is_hinted("show-as-new")) {
            shell.close_notification(before).await?;
        }
        let replaces = before.filter(|_| !is_hinted("show-as-new")).unwrap_or_default();
        let number = shell.notify("", replaces, &icon, &text(&said, "title"), &body, &keys, hints, -1).await?;
        let actions = actions.into_iter().map(|(key, _, action)| (key, action)).collect();
        let mut all = self.lock();
        all.retain(|shown| !is_same(shown) && shown.number != number);
        all.push(Shown { app_id, id, number, actions, token: String::new() });
        Ok(())
    }

    async fn remove_notification(
        &self,
        app_id: String,
        id: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        let gone: Vec<_> = self.lock().extract_if(.., |shown| shown.app_id == app_id && shown.id == id).collect();
        for shown in gone {
            NotificationsProxy::new(bus).await?.close_notification(shown.number).await?;
        }
        Ok(())
    }

    #[zbus(signal)]
    async fn action_invoked(
        to: &SignalEmitter<'_>,
        app_id: &str,
        id: &str,
        action: &str,
        parameter: Vec<Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_options(&self) -> HashMap<&'static str, Value<'static>> {
        HashMap::from([("category", vec!["call.incoming", "call.ongoing", "call.unanswered"].into())])
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_pressed_has_a_key_and_an_action() {
        let owned = |value: Value<'_>| value.try_to_owned().unwrap();
        let button = HashMap::from([
            ("label".to_owned(), owned("Reply".into())),
            ("action".to_owned(), owned("app.reply".into())),
            ("target".to_owned(), owned(7_u32.into())),
        ]);
        let said = HashMap::from([
            ("default-action".to_owned(), owned("open".into())),
            ("buttons".to_owned(), owned(vec![button].into())),
        ]);
        let all: Vec<_> = actions(&said).into_iter().map(|(key, label, of)| (key, label, of.name)).collect();
        let said = |key: &str, label: &str, name: &str| (key.to_owned(), label.to_owned(), name.to_owned());
        assert_eq!(all, [said(DEFAULT, "", "open"), said("0", "Reply", "app.reply")]);
        assert_eq!(escaped("a < b & c"), "a &lt; b &amp; c");
    }
}
