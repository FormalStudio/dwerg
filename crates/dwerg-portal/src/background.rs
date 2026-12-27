//! `org.freedesktop.impl.portal.Background`: an app goes on without a window, and is started at login. The frontend remembers
//! what the user has said of it, and writes the file that starts it.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use dwerg_protocol::share::client::dwerg_share_manager_v1::{self, DwergShareManagerV1};
use wayland_client::{
    Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::{self, WlRegistry},
};
use zbus::{
    Connection, fdo, interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedValue},
};

use crate::{
    request::{Results, done, only_frontend},
    session,
    settings::PATH,
};

/// The user has nothing against it.
const ALLOW: u32 = 1;

/// An app has a window. There is another number for one in use, of which the frontend makes nothing else.
const RUNS: u32 = 1;

/// The apps with windows, or none as long as they are not known.
type Apps = Arc<Mutex<Option<Vec<String>>>>;

#[derive(Clone, Default)]
pub(crate) struct Background {
    apps: Apps,
}

#[interface(name = "org.freedesktop.impl.portal.Background")]
impl Background {
    /// Which sandboxed apps have windows. The frontend ends one that the user has forbidden this and that is not said to have
    /// any, and leaves all alone after an error.
    async fn get_app_state(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        only_frontend(bus, &header).await?;
        let apps = self.apps.lock().unwrap_or_else(PoisonError::into_inner);
        let apps = apps.as_ref().ok_or_else(|| fdo::Error::Failed("it is not known which apps have windows".into()))?;
        Ok(apps.iter().map(|app| (app.clone(), RUNS.into())).collect())
    }

    /// An app has no window any more. Like GNOME's, this lets it go on without a question.
    async fn notify_background(
        &self,
        _handle: ObjectPath<'_>,
        _app_id: String,
        _name: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        Ok(done([("result", ALLOW.into())])?)
    }

    /// The frontend asks for the state again.
    #[zbus(signal)]
    async fn running_applications_changed(to: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

impl Background {
    /// Has a thread hear of the apps from the compositor, for as long as that is there.
    pub fn follow(&self, bus: Connection) -> io::Result<()> {
        let follows = Follows { apps: self.apps.clone(), new: Vec::new(), bus };
        thread::Builder::new().name("apps".into()).spawn(move || {
            let apps = follows.apps.clone();
            let Err(error) = follows.run();
            *apps.lock().unwrap_or_else(PoisonError::into_inner) = None;
            tracing::error!("it is not known any more which apps have windows: {error}");
        })?;
        Ok(())
    }
}

/// The thread's side.
struct Follows {
    apps: Apps,
    /// The list that is being told.
    new: Vec<String>,
    bus: Connection,
}

impl Follows {
    fn run(mut self) -> Result<std::convert::Infallible, Box<dyn std::error::Error>> {
        let (connection, _) = session::connect()?;
        let (globals, mut queue) = registry_queue_init::<Self>(&connection)?;
        let manager: DwergShareManagerV1 = globals.bind(&queue.handle(), 1..=1, ())?;
        manager.follow_apps();
        loop {
            queue.blocking_dispatch(&mut self)?;
        }
    }

    fn told(&mut self, is_whole: bool) {
        let new = std::mem::take(&mut self.new);
        *self.apps.lock().unwrap_or_else(PoisonError::into_inner) = is_whole.then_some(new);
        let tell = async { Background::running_applications_changed(&SignalEmitter::new(&self.bus, PATH)?).await };
        if let Err(error) = async_io::block_on(tell) {
            tracing::error!("the frontend is not told that other apps have windows: {error}");
        }
    }
}

impl Dispatch<DwergShareManagerV1, ()> for Follows {
    fn event(
        state: &mut Self,
        _: &DwergShareManagerV1,
        event: dwerg_share_manager_v1::Event,
        (): &(),
        _: &wayland_client::Connection,
        _: &QueueHandle<Self>,
    ) {
        use dwerg_share_manager_v1::Event;
        match event {
            Event::App { app_id } => state.new.push(app_id),
            Event::Apps { is_whole } => state.told(is_whole != 0),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Follows {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &wayland_client::Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
