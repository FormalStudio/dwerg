//! `org.gtk.Notifications`, by which GLib's apps speak when the desktop has it, and the portal for those in a sandbox.
//! Such a notice belongs to the app and not to the program that sent it, so a press on it can start the app again.

use std::{collections::HashMap, sync::Arc};

use async_channel::{Receiver, Sender, unbounded};
use zbus::{
    Connection, interface,
    names::WellKnownName,
    zvariant::{LE, ObjectPath, OwnedValue, Value, serialized::Context, serialized_size},
};

use super::{
    Act, BUTTONS, Button, Event, Id, NAMED, Notice, Picture, Urgency,
    freedesktop::{icon, picture},
    get, text,
};

const NAME: &str = "org.gtk.Notifications";
const PATH: &str = "/org/gtk/Notifications";

/// What GLib has before the name of an action that is the app's and not a window's.
const OF_THE_APP: &str = "app.";

/// How many bytes what an action is for has at most. It is kept for as long as the notice is.
const TARGET: usize = 64 * 1024;

type Said = HashMap<String, OwnedValue>;

pub struct Server(Connection);

impl Server {
    /// Serves on one connection, and reaches apps by another one.
    pub async fn start(serves: &Connection, reaches: Connection) -> zbus::Result<(Self, Receiver<Event>)> {
        let (tells, told) = unbounded();
        serves.object_server().at(PATH, Notifications(tells)).await?;
        // Whoever has the name keeps it, and it comes here when they end.
        serves.request_name_with_flags(NAME, Default::default()).await?;
        Ok((Self(reaches), told))
    }

    /// Opens an app or has it do something, for which the bus starts it when it does not run.
    pub async fn act(&self, app: &str, action: Option<(&str, Option<&OwnedValue>)>, token: Option<&str>) {
        if let Err(error) = self.ask(app, action, token).await {
            tracing::warn!("{app} does not take the answer to its notification: {error}");
        }
    }

    async fn ask(
        &self,
        app: &str,
        action: Option<(&str, Option<&OwnedValue>)>,
        token: Option<&str>,
    ) -> zbus::Result<()> {
        let name = WellKnownName::try_from(app)?;
        let path = path(app)?;
        // GTK reads the second one.
        let names = ["activation-token", "desktop-startup-id"];
        let platform: HashMap<&str, Value<'_>> =
            token.into_iter().flat_map(|token| names.map(|name| (name, Value::from(token)))).collect();
        let interface = Some("org.freedesktop.Application");
        match action {
            Some((action, target)) => {
                let target: Vec<&Value<'_>> = target.into_iter().map(|target| &**target).collect();
                self.0.call_method(Some(name), path, interface, "ActivateAction", &(action, target, platform)).await?
            }
            None => self.0.call_method(Some(name), path, interface, "Activate", &(platform,)).await?,
        };
        Ok(())
    }
}

/// Where an app has its object, by the rule for `DBusActivatable`.
fn path(app: &str) -> zbus::Result<ObjectPath<'static>> {
    Ok(ObjectPath::try_from(format!("/{}", app.replace('.', "/").replace('-', "_")))?)
}

struct Notifications(Sender<Event>);

#[interface(name = "org.gtk.Notifications")]
impl Notifications {
    async fn add_notification(&self, app_id: String, id: String, notification: Said) -> zbus::fdo::Result<()> {
        // It is asked back by this name.
        if WellKnownName::try_from(&*app_id).is_err() {
            return Err(zbus::fdo::Error::InvalidArgs("the app has no such id".into()));
        }
        if id.len() > NAMED {
            return Err(zbus::fdo::Error::LimitsExceeded("the notification's id is too long".into()));
        }
        self.0.send(Event::Shown(Box::new(notice(app_id.into(), id.into(), &notification)))).await.ok();
        Ok(())
    }

    async fn remove_notification(&self, app_id: String, id: String) {
        self.0.send(Event::Gone(Id::Named(app_id.into(), id.into()))).await.ok();
    }
}

fn notice(app: Arc<str>, id: Arc<str>, said: &Said) -> Notice {
    let texts = |name| get::<&str>(said, name).unwrap_or_default();
    let body = match get::<&str>(said, "markup-body") {
        Some(body) => text::marked(body, text::BODY),
        None => text::text(texts("body"), text::BODY),
    };
    let hints: Vec<&str> = match said.get("display-hint").map(|hints| &**hints) {
        Some(Value::Array(hints)) => hints.iter().filter_map(|hint| hint.downcast_ref::<&str>().ok()).collect(),
        _ => Vec::new(),
    };
    Notice {
        id: Id::Named(app.clone(), id),
        app: Some(app),
        app_name: "".into(),
        app_icon: None,
        title: text::line(texts("title"), text::TITLE).into(),
        body: body.into(),
        picture: said.get("icon").and_then(|icon| shown(icon)),
        buttons: buttons(said),
        opens: Some(act(said, "default-action", "default-action-target")),
        urgency: match texts("priority") {
            "low" => Urgency::Low,
            "high" => Urgency::High,
            "urgent" => Urgency::Critical,
            // From before there were four.
            "" if get::<bool>(said, "urgent") == Some(true) => Urgency::Critical,
            _ => Urgency::Normal,
        },
        is_call: false,
        is_passing: hints.contains(&"transient"),
        stays: false,
        progress: None,
        at: crate::clock::now(),
    }
}

/// An action of the app by its names in a notification or a button. Without a good one the app is opened, as GLib does. One
/// for something that is too large is none: the app would do it with nothing.
fn act(said: &Said, action: &str, target: &str) -> Act {
    let name = get::<&str>(said, action).and_then(|name| name.strip_prefix(OF_THE_APP));
    let name = name.filter(|name| name.len() <= NAMED);
    let target = match said.get(target) {
        Some(target) if !is_small(target) => return Act::Action(None),
        target => target.and_then(|target| target.try_clone().ok()).map(Arc::new),
    };
    Act::Action(name.map(|name| (name.into(), target)))
}

fn is_small(value: &OwnedValue) -> bool {
    serialized_size(Context::new_dbus(LE, 0), &**value).is_ok_and(|size| *size <= TARGET)
}

fn buttons(said: &Said) -> Vec<Button> {
    let Some(Value::Array(all)) = said.get("buttons").map(|buttons| &**buttons) else { return Vec::new() };
    let read = |button: &Value<'_>| {
        let said = Said::try_from(button.try_to_owned().ok()?).ok()?;
        let label = text::line(get::<&str>(&said, "label")?, text::TITLE).into();
        // One that is for nothing, or for something that is no action of the app, can not be pressed.
        match act(&said, "action", "target") {
            Act::Action(None) => None,
            act => Some(Button { label, act }),
        }
    };
    all.iter().filter_map(read).take(BUTTONS).collect()
}

/// An icon as GLib writes it down: what kind it is, and what that kind needs.
fn shown(said: &Value<'_>) -> Option<Picture> {
    let Value::Structure(said) = said else { return None };
    let [kind, of] = said.fields() else { return None };
    let of = match of {
        Value::Value(of) => of,
        of => of,
    };
    match kind.downcast_ref::<&str>().ok()? {
        "themed" => {
            let Value::Array(names) = of else { return None };
            // The first is the best, and the others are for themes without it.
            icon(names.iter().next()?.downcast_ref::<&str>().ok()?)
        }
        "file" => picture(of.downcast_ref::<&str>().ok()?).filter(|picture| matches!(picture, Picture::File(_))),
        "bytes" => {
            let Value::Array(bytes) = of else { return None };
            let bytes: Option<Vec<u8>> = bytes.iter().map(|byte| byte.downcast_ref::<u8>().ok()).collect();
            Some(Picture::Bytes(bytes?.into()))
        }
        _ => None,
    }
}
