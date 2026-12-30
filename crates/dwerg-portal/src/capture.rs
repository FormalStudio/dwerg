//! `org.freedesktop.impl.portal.InputCapture`: past the edge of a display the user's hands go to an app, which hands them on
//! to another computer. The compositor watches the edges, and what is done then goes to the app with `libei`.

use std::{
    collections::HashMap,
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_channel::{Receiver, Sender};
use reis::eis;
use wayland_client::{
    Connection as Wayland, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::{self, WlRegistry},
};
use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{self, ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use dwerg_protocol::share::client::{
    dwerg_capture_v1::{self, DwergCaptureV1},
    dwerg_share_manager_v1::DwergShareManagerV1,
    dwerg_share_v1::{self, Device, DwergShareV1, Kind, Purpose, Yes},
};

use crate::{
    eis::{Eis, Outlet, Way, serve},
    request::{Caller, End, Results, done, only_frontend, option, until_closed},
    screencast::{FORGOTTEN, LASTING, lasts, restored, with_restore},
    session,
    sessions::Sessions,
    settings::PATH,
};

/// What can be captured. A finger is never past an edge.
const CAN: Device = Device::Keyboard.union(Device::Pointer);

type Options = HashMap<String, OwnedValue>;
/// Left, top, width and height.
type Zone = [i32; 4];

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct InputCapture {
    pub sessions: Sessions<Session>,
}

pub(crate) struct Session {
    app_id: String,
    runs: Option<Runs>,
}

/// One that the user has allowed, or is asked for.
struct Runs {
    socket: UnixStream,
    connection: Wayland,
    capture: DwergCaptureV1,
    zones: Arc<Mutex<Zones>>,
    outlet: Arc<Outlet>,
    devices: Device,
    is_granted: bool,
    eis: Option<Eis>,
}

impl Drop for Runs {
    fn drop(&mut self) {
        // Its thread reads the end of it, and the compositor gives the hands back.
        self.socket.shutdown(Shutdown::Both).ok();
    }
}

#[derive(Default)]
struct Zones {
    all: Vec<Zone>,
    /// The number of the list, which an app says with its barriers.
    set: u32,
}

fn lock(zones: &Mutex<Zones>) -> MutexGuard<'_, Zones> {
    zones.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the compositor says that is not the app's input.
#[derive(Debug)]
enum Said {
    Granted(Yes),
    Refused,
    Zones,
    Captured { activation: u32, barrier: u32, at: (f64, f64) },
    Released { activation: u32, at: (f64, f64) },
    Disabled,
}

/// What an app wants.
struct Wish {
    app_id: String,
    devices: Device,
    known: Device,
    lasts: bool,
}

impl Runs {
    /// Has the user asked. What the compositor says ends when that does.
    fn start(wish: &Wish) -> Result<(Self, Receiver<Said>), Box<dyn std::error::Error>> {
        let (connection, socket) = session::connect()?;
        let (globals, mut queue) = registry_queue_init::<Hears>(&connection)?;
        let handle = queue.handle();
        let shares: DwergShareManagerV1 = globals.bind(&handle, 2..=2, ())?;
        let share = shares.create_share(&handle, ());
        shares.destroy();
        share.set_app(wish.app_id.clone());
        share.set_kinds(Kind::empty(), 0);
        share.set_devices(wish.devices);
        share.restore_devices(wish.known);
        if wish.lasts {
            share.offer_to_remember();
        }
        let capture = share.get_capture(&handle, ());
        share.ask(Purpose::Capture);
        connection.flush()?;
        let (tells, said) = async_channel::unbounded();
        let (zones, outlet) = (Arc::<Mutex<Zones>>::default(), Arc::<Outlet>::default());
        let mut hears = Hears { zones: zones.clone(), next: Vec::new(), outlet: outlet.clone(), tells, is_over: false };
        std::thread::Builder::new().name("capture".into()).spawn(move || {
            while !hears.is_over {
                if let Err(error) = queue.blocking_dispatch(&mut hears) {
                    tracing::debug!("nothing is captured any more: {error}");
                    break;
                }
            }
            hears.outlet.ends();
        })?;
        let (devices, is_granted, eis) = (wish.devices, false, None);
        Ok((Self { socket, connection, capture, zones, outlet, devices, is_granted, eis }, said))
    }

    fn does(&self, what: impl FnOnce(&DwergCaptureV1)) {
        what(&self.capture);
        self.connection.flush().ok();
    }
}

/// The thread of a session.
struct Hears {
    zones: Arc<Mutex<Zones>>,
    next: Vec<Zone>,
    outlet: Arc<Outlet>,
    tells: Sender<Said>,
    is_over: bool,
}

impl Hears {
    fn tell(&self, said: Said) {
        self.tells.try_send(said).ok();
    }
}

delegate_noop!(Hears: DwergShareManagerV1);

impl Dispatch<WlRegistry, GlobalListContents> for Hears {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Wayland,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<DwergShareV1, ()> for Hears {
    fn event(
        hears: &mut Self,
        _: &DwergShareV1,
        event: dwerg_share_v1::Event,
        (): &(),
        _: &Wayland,
        _: &QueueHandle<Self>,
    ) {
        use dwerg_share_v1::Event;
        match event {
            Event::Granted { yes } => {
                let yes = if let WEnum::Value(yes) = yes { yes } else { Yes::Once };
                hears.tell(Said::Granted(yes));
            }
            Event::Refused { .. } => {
                hears.tell(Said::Refused);
                hears.is_over = true;
            }
            Event::Ended => hears.is_over = true,
            _ => {}
        }
    }
}

impl Dispatch<DwergCaptureV1, ()> for Hears {
    fn event(
        hears: &mut Self,
        _: &DwergCaptureV1,
        event: dwerg_capture_v1::Event,
        (): &(),
        _: &Wayland,
        _: &QueueHandle<Self>,
    ) {
        use dwerg_capture_v1::Event;
        let outlet = &hears.outlet;
        match event {
            Event::Zone { x, y, width, height } => hears.next.push([x, y, width, height]),
            Event::Zones { set } => {
                *lock(&hears.zones) = Zones { all: std::mem::take(&mut hears.next), set };
                hears.tell(Said::Zones);
            }
            Event::Captured { activation, barrier, x, y } => {
                outlet.begins(activation);
                hears.tell(Said::Captured { activation, barrier, at: (x, y) });
            }
            Event::Released { activation, x, y } => {
                outlet.ends();
                hears.tell(Said::Released { activation, at: (x, y) });
            }
            Event::Disabled => hears.tell(Said::Disabled),
            Event::Move { x, y } => outlet.send::<eis::Pointer>(|to| to.motion_relative(x as f32, y as f32)),
            Event::Button { button, pressed } => outlet.send::<eis::Button>(|to| {
                use eis::button::ButtonState::{Press, Released};
                to.button(button, if pressed == 1 { Press } else { Released });
            }),
            Event::Scroll { x, y } => outlet.send::<eis::Scroll>(|to| to.scroll(x as f32, y as f32)),
            Event::ScrollStop => outlet.send::<eis::Scroll>(|to| to.scroll_stop(1, 1, 0)),
            Event::Turn { x, y } => outlet.send::<eis::Scroll>(|to| to.scroll_discrete(x, y)),
            Event::Key { key, pressed } => outlet.send::<eis::Keyboard>(|to| {
                use eis::keyboard::KeyState::{Press, Released};
                to.key(key, if pressed == 1 { Press } else { Released });
            }),
            Event::Modifiers { depressed, latched, locked, group } => outlet.holds(depressed, latched, locked, group),
            _ => {}
        }
    }
}

/// Whether a barrier is where the pointer can leave the displays: level or upright, along the edge of one and no further, with
/// no other behind it. The last pixel is counted by some apps and by others the one after that.
fn is_at_edge([x1, y1, x2, y2]: [i32; 4], zones: &[Zone]) -> bool {
    let turned = |[x, y, width, height]: Zone| [y, x, height, width];
    if x1 != x2 {
        let zones: Vec<_> = zones.iter().copied().map(turned).collect();
        return y1 == y2 && is_at_edge([y1, x1, y2, x2], &zones);
    }
    let (first, last) = (y1.min(y2), y1.max(y2));
    let is_along = |[_, y, _, height]: &Zone| *y <= first && last <= y + height;
    let is_beside = |[_, y, _, height]: &Zone| first < y + height && *y < last;
    let left = zones.iter().any(|zone| zone[0] == x1 && is_along(zone));
    let right = zones.iter().any(|zone| zone[0] + zone[2] == x1 && is_along(zone));
    let is_past_left = zones.iter().any(|zone| zone[0] + zone[2] == x1 && is_beside(zone));
    let is_past_right = zones.iter().any(|zone| zone[0] == x1 && is_beside(zone));
    first < last && (left && !is_past_left || right && !is_past_right)
}

/// Tells the app what becomes of its session, until that is over.
async fn tell(bus: Connection, sessions: Sessions<Session>, path: OwnedObjectPath, said: Receiver<Said>) {
    let tells = async {
        let to = SignalEmitter::new(&bus, PATH)?;
        while let Ok(said) = said.recv().await {
            let about = |activation: u32, (x, y): (f64, f64)| {
                HashMap::from([("activation_id", Value::from(activation)), ("cursor_position", (x, y).into())])
            };
            let path = path.as_ref();
            match said {
                Said::Captured { activation, barrier, at } => {
                    let mut about = about(activation, at);
                    about.insert("barrier_id", barrier.into());
                    InputCapture::activated(&to, path, about).await?;
                }
                Said::Released { activation, at } => {
                    InputCapture::deactivated(&to, path, about(activation, at)).await?;
                }
                Said::Disabled => InputCapture::disabled(&to, path, HashMap::new()).await?,
                Said::Zones => InputCapture::zones_changed(&to, path, HashMap::new()).await?,
                Said::Granted(_) | Said::Refused => {}
            }
        }
        zbus::Result::Ok(())
    };
    if let Err(error) = tells.await {
        tracing::error!("an app is not told what is captured: {error}");
    }
    sessions.close(&bus, &path).await;
}

impl InputCapture {
    async fn begin(
        &self,
        caller: Caller,
        handle: ObjectPath<'_>,
        path: OwnedObjectPath,
        options: &Options,
        server: &ObjectServer,
        bus: &Connection,
    ) -> fdo::Result<(u32, Results)> {
        let devices = CAN & Device::from_bits_truncate(option(options, "capabilities").unwrap_or_default());
        let persists = option(options, "persist_mode").unwrap_or(FORGOTTEN).min(LASTING);
        let (said, app_id, before) = {
            let mut sessions = self.sessions.lock();
            let Some(session) = sessions.get_mut(&path).filter(|session| session.runs.is_none()) else {
                return Ok(End::Failed.alone());
            };
            let app_id = session.app_id.clone();
            let before = options.get("restore_data").and_then(|data| restored(data, &app_id));
            let (before, known, _) = before.unwrap_or_else(|| (FORGOTTEN, Device::empty(), Vec::new()));
            if devices.is_empty() {
                return Ok(End::Failed.alone());
            }
            let wish = Wish { app_id: app_id.clone(), devices, known, lasts: persists == LASTING };
            match Runs::start(&wish) {
                Ok((runs, said)) => {
                    session.runs = Some(runs);
                    (said, app_id, before)
                }
                Err(error) => {
                    tracing::error!("nothing is captured: {error}");
                    return Ok(End::Failed.alone());
                }
            }
        };
        let answers = async {
            loop {
                match said.recv().await {
                    Ok(Said::Granted(yes)) => return Some(Some(yes)),
                    Ok(Said::Refused) => return Some(None),
                    Ok(_) => {}
                    Err(_) => return None,
                }
            }
        };
        let answer = until_closed(server, caller, &handle, answers).await?;
        let yes = {
            let mut sessions = self.sessions.lock();
            let Some(session) = sessions.get_mut(&path) else { return Ok(End::Failed.alone()) };
            let Some(yes) = answer.flatten() else {
                session.runs = None;
                return Ok(End::Cancelled.alone());
            };
            session.runs.iter_mut().for_each(|runs| runs.is_granted = true);
            yes
        };
        bus.executor().spawn(tell(bus.clone(), self.sessions.clone(), path, said), "what is captured").detach();
        let results = [("capabilities", devices.bits().into()), ("clipboard_enabled", false.into())];
        Ok(with_restore(results, &app_id, lasts(persists, before, yes), devices, &[])?)
    }

    /// Does something with a session that the user has allowed.
    fn with<T>(&self, path: &OwnedObjectPath, does: impl FnOnce(&mut Runs) -> T) -> Option<T> {
        let mut sessions = self.sessions.lock();
        sessions.get_mut(path)?.runs.as_mut().filter(|runs| runs.is_granted).map(does)
    }
}

fn is_done<T>(did: Option<T>) -> (u32, Results) {
    if did.is_some() { End::Done } else { End::Failed }.alone()
}

#[interface(name = "org.freedesktop.impl.portal.InputCapture")]
impl InputCapture {
    /// For a frontend that does not know the second version of this yet: the user is asked at once.
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn create_session(
        &self,
        handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let session = Session { app_id, runs: None };
        if !self.sessions.create(server, caller.clone(), session_handle.clone(), session).await? {
            return Ok(End::Failed.alone());
        }
        let answer = self.begin(caller, handle, session_handle.clone(), &options, server, bus).await;
        if !matches!(answer, Ok((0, _))) {
            self.sessions.close(bus, &session_handle).await;
        }
        answer
    }

    #[zbus(name = "CreateSession2")]
    async fn create_session_2(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Results> {
        let caller = only_frontend(bus, &header).await?;
        if !self.sessions.create(server, caller, session_handle, Session { app_id, runs: None }).await? {
            return Err(fdo::Error::Failed("there is a session at this path".into()));
        }
        Ok(Results::new())
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn start(
        &self,
        handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        self.begin(caller, handle, session_handle, &options, server, bus).await
    }

    async fn get_zones(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let zones = self.with(&session_handle, |runs| {
            let zones = lock(&runs.zones);
            let size = |side: i32| side.max(0).cast_unsigned();
            let zone = |[x, y, width, height]: &Zone| (size(*width), size(*height), *x, *y);
            (zones.all.iter().map(zone).collect::<Vec<_>>(), zones.set)
        });
        let Some((zones, set)) = zones else { return Ok(End::Failed.alone()) };
        Ok(done([("zones", zones.into()), ("zone_set", set.into())])?)
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn set_pointer_barriers(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _options: Options,
        barriers: Vec<Options>,
        zone_set: u32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let place = |barrier: &Options| {
            let place = barrier.get("position")?.try_clone().ok()?;
            let (x1, y1, x2, y2) = <(i32, i32, i32, i32)>::try_from(place).ok()?;
            Some([x1, y1, x2, y2])
        };
        let failed = self.with(&session_handle, |runs| {
            let zones = lock(&runs.zones);
            let mut failed = Vec::new();
            runs.does(|to| {
                to.clear_barriers();
                for barrier in &barriers {
                    let id = option(barrier, "barrier_id").unwrap_or_default();
                    let place = place(barrier).filter(|place| id != 0 && is_at_edge(*place, &zones.all));
                    match place.filter(|_| zones.set == zone_set) {
                        Some([x1, y1, x2, y2]) => to.add_barrier(id, x1, y1, x2, y2),
                        None => failed.push(id),
                    }
                }
            });
            failed
        });
        let Some(failed) = failed else { return Ok(End::Failed.alone()) };
        Ok(done([("failed_barriers", failed.into())])?)
    }

    async fn enable(
        &self,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        Ok(is_done(self.with(&session_handle, |runs| runs.does(DwergCaptureV1::enable))))
    }

    async fn disable(
        &self,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        Ok(is_done(self.with(&session_handle, |runs| runs.does(DwergCaptureV1::disable))))
    }

    async fn release(
        &self,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let activation = option(&options, "activation_id").unwrap_or_default();
        let at = options.get("cursor_position").and_then(|at| at.try_clone().ok());
        let at = at.and_then(|at| <(f64, f64)>::try_from(at).ok());
        Ok(is_done(self.with(&session_handle, |runs| {
            runs.does(|to| match at {
                Some((x, y)) => to.release_at(activation, x, y),
                None => to.release(activation),
            });
        })))
    }

    #[zbus(name = "ConnectToEIS")]
    async fn connect_to_eis(
        &self,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<zvariant::OwnedFd> {
        only_frontend(bus, &header).await?;
        let connected = self.with(&session_handle, |runs| {
            let (theirs, own) = serve(Way::Out(runs.outlet.clone()), runs.devices)?;
            runs.eis = Some(own);
            std::io::Result::Ok(theirs)
        });
        let denied = || fdo::Error::AccessDenied("the user has not allowed this".into());
        let theirs = connected.ok_or_else(denied)?.map_err(|error| fdo::Error::Failed(error.to_string()))?;
        Ok(OwnedFd::from(theirs).into())
    }

    #[zbus(signal)]
    async fn disabled(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activated(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn zones_changed(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_capabilities(&self) -> u32 {
        CAN.bits()
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_barrier_is_at_an_edge_that_the_pointer_can_leave_by() {
        // A lower one stands to the right of a higher one.
        let zones = [[0, 0, 1920, 1080], [1920, 0, 1280, 720]];
        let is = |x1, y1, x2, y2| is_at_edge([x1, y1, x2, y2], &zones);
        assert!(is(0, 0, 0, 1079) && is(0, 0, 0, 1080) && is(0, 1079, 0, 0));
        assert!(is(3200, 0, 3200, 719) && is(0, 0, 1919, 0) && is(1920, 720, 3199, 720));
        assert!(is(1920, 720, 1920, 1079), "under the lower one");
        assert!(!is(1920, 0, 1920, 1079) && !is(1920, 0, 1920, 719), "the pointer goes on there");
        assert!(!is(0, 0, 0, 1200) && !is(0, 0, 3199, 0), "along one display");
        assert!(!is(5, 0, 5, 1079) && !is(0, 0, 10, 10) && !is(0, 5, 0, 5));
    }
}
