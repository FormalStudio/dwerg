//! `org.freedesktop.impl.portal.RemoteDesktop`: an app moves the pointer, types and touches, after the same question and
//! with the same sign in the bar as a cast, which it can have beside that. What comes over D-Bus and what comes with `libei`
//! go the same way.

use std::{collections::HashMap, os::fd::OwnedFd};

use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    zvariant::{self, ObjectPath, OwnedObjectPath, OwnedValue},
};

use crate::{
    cast::{Control, Device, Node},
    eis::{self, Region, Way},
    request::{End, Results, done, only_frontend, option},
    screencast::{ScreenCast, Session, mapping},
    sessions::Sessions,
};

/// The interface. Its sessions are those of the casts, since an app chooses its displays there.
pub(crate) struct RemoteDesktop {
    casts: ScreenCast,
}

type Options = HashMap<String, OwnedValue>;

impl RemoteDesktop {
    pub fn new(casts: ScreenCast) -> Self {
        Self { casts }
    }

    fn sessions(&self) -> &Sessions<Session> {
        &self.casts.sessions
    }

    /// Does something for an app that may. Without waiting for anything, or a key could come up before it goes down: each
    /// call has a task of its own.
    fn does(
        &self,
        header: &Header<'_>,
        session: &OwnedObjectPath,
        device: Device,
        what: impl FnOnce(&Control, &[Node]) -> fdo::Result<()>,
    ) -> fdo::Result<()> {
        let sessions = self.sessions().lock();
        let is_owner = |session: &&Session| session.owner.as_deref() == header.sender().map(|name| name.as_str());
        let session = sessions.get(session).filter(is_owner);
        let controls = session.filter(|session| session.wish.devices.contains(device));
        match controls.and_then(|session| session.controls.as_ref()) {
            Some(controls) => what(&controls.control, &controls.nodes),
            None => Err(fdo::Error::AccessDenied("the user has not allowed this".into())),
        }
    }
}

/// Which source of the compositor a stream of PipeWire is.
fn index_of(nodes: &[Node], stream: u32) -> fdo::Result<i32> {
    let index = nodes.iter().position(|node| node.id == stream).and_then(|index| i32::try_from(index).ok());
    index.ok_or_else(|| fdo::Error::InvalidArgs(format!("the session has no stream {stream}")))
}

/// Where the streams of an app are for `libei`, or the displays when it has none. Windows have no place that an app is told,
/// so they are put beside everything else.
fn regions(control: &Control, nodes: &[Node]) -> Vec<Region> {
    let size = |width: i32, height: i32| (width.max(0).cast_unsigned(), height.max(0).cast_unsigned());
    if nodes.is_empty() {
        let left = control.zones.iter().map(|[x, ..]| *x).min().unwrap_or_default().min(0);
        let top = control.zones.iter().map(|[_, y, ..]| *y).min().unwrap_or_default().min(0);
        let region = |[x, y, width, height]: &[i32; 4]| Region {
            index: -1,
            at: size(x - left, y - top),
            size: size(*width, *height),
            base: (*x, *y),
            mapping: None,
        };
        return control.zones.iter().map(region).collect();
    }
    let displays = nodes.iter().filter_map(|node| Some((node.at?, node.logical)));
    let left = displays.clone().map(|((x, _), _)| x).min().unwrap_or_default().min(0);
    let top = displays.clone().map(|((_, y), _)| y).min().unwrap_or_default().min(0);
    let mut right = displays.map(|((x, _), (width, _))| x + width - left).max().unwrap_or_default();
    let region = |(index, node): (usize, &Node)| {
        let (width, height) = node.logical;
        let at = node.at.map(|(x, y)| (x - left, y - top)).unwrap_or_else(|| {
            right += width;
            (right - width, 0)
        });
        Some(Region {
            index: i32::try_from(index).ok()?,
            at: size(at.0, at.1),
            size: size(width, height),
            base: (0, 0),
            mapping: Some(mapping(index)),
        })
    };
    nodes.iter().enumerate().filter_map(region).collect()
}

#[interface(name = "org.freedesktop.impl.portal.RemoteDesktop")]
impl RemoteDesktop {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn create_session(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let id = session_handle.to_string();
        let mut session = Session::new(app_id, true);
        session.owner = header.sender().map(ToString::to_string);
        if !self.sessions().create(server, caller, session_handle, session).await? {
            return Ok(End::Failed.alone());
        }
        Ok(done([("session_id", id.into())])?)
    }

    async fn select_devices(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let mut sessions = self.sessions().lock();
        let Some(session) = sessions.get_mut(&session_handle).filter(|session| session.is_remote) else {
            return Ok(End::Failed.alone());
        };
        let types = option(&options, "types").unwrap_or(Device::all().bits());
        session.wish.devices = Device::from_bits_truncate(types);
        session.persist(&options);
        Ok(if session.wish.devices.is_empty() { End::Failed } else { End::Done }.alone())
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn start(
        &self,
        handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        if let Some(session) = self.sessions().lock().get_mut(&session_handle)
            && session.wish.devices.is_empty()
        {
            // It has not said which, and the default is all.
            session.wish.devices = Device::all();
        }
        self.casts.begin(caller, handle, session_handle, true, server, bus).await
    }

    async fn notify_pointer_motion(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        dx: f64,
        dy: f64,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Pointer, |control, _| {
            control.does(|to| to.move_by(dx, dy));
            Ok(())
        })
    }

    async fn notify_pointer_motion_absolute(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        stream: u32,
        x: f64,
        y: f64,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Pointer, |control, nodes| {
            let index = index_of(nodes, stream)?;
            control.does(|to| to.move_to(index, x, y));
            Ok(())
        })
    }

    async fn notify_pointer_button(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        button: i32,
        state: u32,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Pointer, |control, _| {
            control.does(|to| to.button(button.cast_unsigned(), state));
            Ok(())
        })
    }

    async fn notify_pointer_axis(
        &self,
        session_handle: OwnedObjectPath,
        options: Options,
        dx: f64,
        dy: f64,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Pointer, |control, _| {
            control.does(|to| {
                if (dx, dy) != (0., 0.) {
                    to.scroll(dx, dy);
                }
                if option(&options, "finish").unwrap_or(false) {
                    to.scroll_stop();
                }
            });
            Ok(())
        })
    }

    async fn notify_pointer_axis_discrete(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        axis: u32,
        steps: i32,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        /// What a wheel counts for one step.
        const STEP: i32 = 120;
        self.does(&header, &session_handle, Device::Pointer, |control, _| {
            let turned = steps.saturating_mul(STEP);
            control.does(|to| if axis == 0 { to.turn(0, turned) } else { to.turn(turned, 0) });
            Ok(())
        })
    }

    async fn notify_keyboard_keycode(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        keycode: i32,
        state: u32,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Keyboard, |control, _| {
            control.does(|to| to.key(keycode.cast_unsigned(), state));
            Ok(())
        })
    }

    async fn notify_keyboard_keysym(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        keysym: i32,
        state: u32,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Keyboard, |control, _| {
            control.does(|to| to.symbol(keysym.cast_unsigned(), state));
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn notify_touch_down(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        stream: u32,
        slot: u32,
        x: f64,
        y: f64,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Touch, |control, nodes| {
            let index = index_of(nodes, stream)?;
            control.does(|to| to.touch_down(slot, index, x, y));
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn notify_touch_motion(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        stream: u32,
        slot: u32,
        x: f64,
        y: f64,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Touch, |control, nodes| {
            let index = index_of(nodes, stream)?;
            control.does(|to| to.touch_move(slot, index, x, y));
            Ok(())
        })
    }

    async fn notify_touch_up(
        &self,
        session_handle: OwnedObjectPath,
        _options: Options,
        slot: u32,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.does(&header, &session_handle, Device::Touch, |control, _| {
            control.does(|to| to.touch_up(slot));
            Ok(())
        })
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
        let mut sessions = self.sessions().lock();
        let session = sessions.get_mut(&session_handle);
        let Some((controls, devices)) =
            session.and_then(|session| Some((session.controls.as_mut()?, session.wish.devices)))
        else {
            return Err(fdo::Error::AccessDenied("the user has not allowed this".into()));
        };
        let way = Way::In(controls.control.clone(), regions(&controls.control, &controls.nodes));
        let (theirs, own) = eis::serve(way, devices).map_err(|error| fdo::Error::Failed(error.to_string()))?;
        controls.eis = Some(own);
        Ok(OwnedFd::from(theirs).into())
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn available_device_types(&self) -> u32 {
        Device::all().bits()
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}
