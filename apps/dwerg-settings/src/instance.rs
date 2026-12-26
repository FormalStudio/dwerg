//! One window for all. A second start of the app hands on what it was asked for over `org.freedesktop.Application`, and ends.

use std::{collections::HashMap, time::Duration};

use async_channel::{Receiver, Sender};
use async_io::block_on;
use zbus::{
    Connection, connection,
    fdo::{RequestNameFlags, RequestNameReply},
    interface,
    zvariant::{OwnedValue, Value},
};

const NAME: &str = "org.dwerg.Settings";
const PATH: &str = "/org/dwerg/Settings";
/// The action that shows a page or a setting.
const SHOW: &str = "show";
/// How long an app that does not answer is waited for.
const PATIENCE: Duration = Duration::from_secs(3);

/// What others ask of the app: a page or a setting, or only the window.
struct Application(Sender<Option<String>>);

#[interface(name = "org.freedesktop.Application")]
impl Application {
    fn activate(&self, _platform: HashMap<String, OwnedValue>) {
        self.0.try_send(None).ok();
    }

    fn open(&self, _files: Vec<String>, platform: HashMap<String, OwnedValue>) {
        self.activate(platform);
    }

    fn activate_action(&self, name: &str, about: Vec<OwnedValue>, _platform: HashMap<String, OwnedValue>) {
        let about = about.into_iter().next().and_then(|about| String::try_from(about).ok());
        self.0.try_send(about.filter(|_| name == SHOW)).ok();
    }
}

/// What other starts of the app ask for, as long as this is kept.
pub struct Wishes {
    /// Each is a page or a setting, or nothing for the window as it is.
    pub asked: Receiver<Option<String>>,
    _bus: Option<Connection>,
}

/// Becomes the app that others hand on to. Nothing when there is one, which now shows what is wanted. Without a bus each
/// start is an app of its own.
pub fn begin(wanted: Option<&str>) -> Option<Wishes> {
    let (sender, asked) = async_channel::unbounded();
    let bus = match block_on(own_or_tell(sender, wanted)) {
        Ok(None) => return None,
        Ok(bus) => bus,
        Err(error) => {
            tracing::warn!("another window of the app is not asked: {error}");
            None
        }
    };
    Some(Wishes { asked, _bus: bus })
}

/// Gives the bus on which the app has its name now, or nothing when somebody else has it and was told.
async fn own_or_tell(wishes: Sender<Option<String>>, wanted: Option<&str>) -> zbus::Result<Option<Connection>> {
    let bus = connection::Builder::session()?.method_timeout(PATIENCE);
    let bus = bus.serve_at(PATH, Application(wishes))?.build().await?;
    match bus.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into()).await {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Ok(Some(bus)),
        Ok(_) | Err(zbus::Error::NameTaken) => tell(&bus, wanted).await.map(|()| None),
        Err(error) => Err(error),
    }
}

async fn tell(bus: &Connection, wanted: Option<&str>) -> zbus::Result<()> {
    let interface = Some("org.freedesktop.Application");
    let platform = HashMap::<&str, Value<'_>>::new();
    match wanted {
        Some(wanted) => {
            let body = (SHOW, vec![Value::from(wanted)], platform);
            bus.call_method(Some(NAME), PATH, interface, "ActivateAction", &body).await?;
        }
        None => drop(bus.call_method(Some(NAME), PATH, interface, "Activate", &(platform,)).await?),
    }
    Ok(())
}
