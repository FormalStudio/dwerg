//! The server's side of `libei`, which programs that hand input on speak instead of D-Bus. An app that controls the session
//! sends through it, and one that captures input receives. Neither gets a device that the user has not allowed.

use std::{
    error::Error,
    io::{self, Seek, SeekFrom, Write},
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use reis::{
    PendingRequestResult,
    eis::{
        self,
        button::ButtonState,
        connection::DisconnectReason,
        device::DeviceType,
        handshake::ContextType,
        keyboard::{KeyState, KeymapType},
    },
    enumflags2::BitFlags,
    handshake::EisHandshaker,
    request::{Connection, Device, DeviceCapability as Can, EisRequest, EisRequestConverter, Seat},
};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{MemfdFlags, memfd_create},
    io::Errno,
    time::{ClockId, clock_gettime},
};

use crate::{
    cast::{Control, Device as Allowed},
    session,
};

/// A piece of what an app reaches with places, and what the compositor calls it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Region {
    /// The number of the stream, or -1 for the desktop itself.
    pub index: i32,
    /// The upper left corner and the size that the app is told.
    pub at: (u32, u32),
    pub size: (u32, u32),
    /// What is added to a place in it for the compositor.
    pub base: (i32, i32),
    /// The name that the stream has in the answer of the portal.
    pub mapping: Option<String>,
}

impl Region {
    /// What the compositor calls a place, if it is in here.
    fn place(&self, x: f32, y: f32) -> Option<(i32, f64, f64)> {
        let inside = |at: f32, from: u32, size: u32| {
            let at = f64::from(at) - f64::from(from);
            (0. ..f64::from(size)).contains(&at).then_some(at)
        };
        let (x, y) = (inside(x, self.at.0, self.size.0)?, inside(y, self.at.1, self.size.1)?);
        Some((self.index, x + f64::from(self.base.0), y + f64::from(self.base.1)))
    }
}

/// What goes through a connection.
pub(crate) enum Way {
    /// From the app into the session.
    In(Control, Vec<Region>),
    /// From the user to the app.
    Out(Arc<Outlet>),
}

/// A connection of an app, which ends with this.
pub(crate) struct Eis(UnixStream);

impl Drop for Eis {
    fn drop(&mut self) {
        self.0.shutdown(Shutdown::Both).ok();
    }
}

/// Makes a connection for these devices, and gives the app's end of it.
pub(crate) fn serve(way: Way, allowed: Allowed) -> io::Result<(UnixStream, Eis)> {
    let (theirs, ours) = UnixStream::pair()?;
    let ends = ours.try_clone()?;
    thread::Builder::new().name("eis".into()).spawn(move || {
        let mut served = Served { way, allowed, devices: Vec::new() };
        if let Err(error) = served.run(ours) {
            tracing::warn!("an app that uses libei is cut off: {error}");
        }
        served.is_over();
    })?;
    Ok((theirs, Eis(ends)))
}

struct Served {
    way: Way,
    allowed: Allowed,
    devices: Vec<Device>,
}

impl Served {
    fn run(&mut self, socket: UnixStream) -> Result<(), Box<dyn Error>> {
        let context = eis::Context::new(socket)?;
        let mut shakes = EisHandshaker::new(&context, 1);
        let mut converter: Option<EisRequestConverter> = None;
        loop {
            context.flush()?;
            match poll(&mut [PollFd::new(&context, PollFlags::IN)], None) {
                Err(Errno::INTR) => continue,
                done => done?,
            };
            match context.read() {
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                done => done?,
            };
            while let Some(request) = context.pending_request() {
                let request = match request {
                    PendingRequestResult::Request(request) => request,
                    PendingRequestResult::ParseError(error) => return Err(error.into()),
                    // The app has not heard yet that it is gone.
                    PendingRequestResult::InvalidObject(_) => continue,
                };
                let Some(converter) = &mut converter else {
                    if let Some(shaken) = shakes.handle_request(request)? {
                        let new = converter.insert(EisRequestConverter::new(&context, shaken, 1));
                        if !self.begins(new.handle()) {
                            context.flush()?;
                            return Ok(());
                        }
                    }
                    continue;
                };
                converter.handle_request(request)?;
                while let Some(request) = converter.next_request() {
                    match request {
                        EisRequest::Disconnect => return Ok(()),
                        EisRequest::Bind(bind) => self.binds(converter.handle(), &bind.seat, bind.capabilities)?,
                        EisRequest::DeviceClosed(closed) => self.closes(|device| *device == closed.device),
                        request => self.does(request),
                    }
                }
            }
        }
    }

    /// What the seat has, by what was allowed.
    fn can(&self) -> BitFlags<Can> {
        let mut can = BitFlags::empty();
        if self.allowed.contains(Allowed::Pointer) {
            can |= Can::Pointer | Can::Button | Can::Scroll;
        }
        if self.allowed.contains(Allowed::Keyboard) {
            can |= Can::Keyboard;
        }
        if let Way::In(..) = self.way {
            if self.allowed.contains(Allowed::Pointer) {
                can |= Can::PointerAbsolute;
            }
            if self.allowed.contains(Allowed::Touch) {
                can |= Can::Touch;
            }
            if self.allowed.contains(Allowed::Keyboard) {
                can |= Can::Text;
            }
        }
        can
    }

    /// The app has said what it is. False when that is no use here.
    fn begins(&mut self, connection: &Connection) -> bool {
        let wanted = match self.way {
            Way::In(..) => ContextType::Sender,
            Way::Out(_) => ContextType::Receiver,
        };
        if connection.context_type() != wanted {
            connection.disconnected(DisconnectReason::Mode, Some("this session goes the other way"));
            return false;
        }
        let _seat = connection.add_seat(Some("seat0"), self.can());
        true
    }

    /// The app wants these from now on, and no others.
    fn binds(&mut self, connection: &Connection, seat: &Seat, wants: BitFlags<Can>) -> io::Result<()> {
        const KINDS: [(&str, Can); 5] = [
            ("pointer", Can::Pointer),
            ("absolute pointer", Can::PointerAbsolute),
            ("touchscreen", Can::Touch),
            ("keyboard", Can::Keyboard),
            ("text", Can::Text),
        ];
        self.closes(|device| KINDS.iter().any(|(_, kind)| device.has_capability(*kind) && !wants.contains(*kind)));
        for (name, kind) in KINDS {
            if !wants.contains(kind) || self.devices.iter().any(|device| device.has_capability(kind)) {
                continue;
            }
            let more = match kind {
                Can::Pointer | Can::PointerAbsolute => (Can::Button | Can::Scroll) & wants,
                _ => BitFlags::empty(),
            };
            let keymap = if kind == Can::Keyboard { Some(session::keymap()?) } else { None };
            let device = seat.add_device(Some(name), DeviceType::Virtual, more | kind, |device| {
                if let (Can::PointerAbsolute | Can::Touch, Way::In(_, regions)) = (kind, &self.way) {
                    regions.iter().for_each(|region| tell_region(device, region));
                }
                if let Some((keyboard, keymap)) = device.interface::<eis::Keyboard>().zip(keymap.as_ref())
                    && let Err(error) = send_keymap(&keyboard, keymap)
                {
                    tracing::warn!("an app is not told the layout of the keyboard: {error}");
                }
            });
            device.resumed();
            self.devices.push(device);
        }
        if let Way::Out(outlet) = &self.way {
            outlet.has(connection, &self.devices);
        }
        connection.flush()?;
        Ok(())
    }

    fn closes(&mut self, is: impl Fn(&Device) -> bool) {
        self.devices.extract_if(.., |device| is(device)).for_each(|device| device.remove());
    }

    /// The app does something, once it has ended a frame.
    fn does(&self, request: EisRequest) {
        let Way::In(control, regions) = &self.way else { return };
        let place = |x, y| regions.iter().find_map(|region| region.place(x, y));
        control.does(|to| match request {
            EisRequest::PointerMotion(by) => to.move_by(by.dx.into(), by.dy.into()),
            EisRequest::PointerMotionAbsolute(at) => {
                if let Some((index, x, y)) = place(at.dx_absolute, at.dy_absolute) {
                    to.move_to(index, x, y);
                }
            }
            EisRequest::Button(button) => to.button(button.button, (button.state == ButtonState::Press).into()),
            EisRequest::ScrollDelta(by) => to.scroll(by.dx.into(), by.dy.into()),
            EisRequest::ScrollDiscrete(by) => to.turn(by.discrete_dx, by.discrete_dy),
            EisRequest::ScrollStop(_) | EisRequest::ScrollCancel(_) => to.scroll_stop(),
            EisRequest::KeyboardKey(key) => to.key(key.key, (key.state == KeyState::Press).into()),
            EisRequest::TouchDown(touch) => {
                if let Some((index, x, y)) = place(touch.x, touch.y) {
                    to.touch_down(touch.touch_id, index, x, y);
                }
            }
            EisRequest::TouchMotion(touch) => {
                if let Some((index, x, y)) = place(touch.x, touch.y) {
                    to.touch_move(touch.touch_id, index, x, y);
                }
            }
            EisRequest::TouchUp(touch) => to.touch_up(touch.touch_id),
            EisRequest::TouchCancel(touch) => to.touch_up(touch.touch_id),
            EisRequest::TextKeysym(key) => to.symbol(key.keysym, (key.state == KeyState::Press).into()),
            EisRequest::TextUtf8(text) => {
                for symbol in text.text.chars().map(symbol_of) {
                    to.symbol(symbol, 1);
                    to.symbol(symbol, 0);
                }
            }
            _ => {}
        });
    }

    fn is_over(&mut self) {
        if let Way::Out(outlet) = &self.way {
            let mut sending = outlet.lock();
            (sending.connection, sending.devices) = (None, Vec::new());
        }
    }
}

/// The symbol of xkbcommon for a character. Those of Latin-1 have the same number, and two keys write no character there.
fn symbol_of(character: char) -> u32 {
    match character {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        ' '..='~' | '\u{a0}'..='\u{ff}' => character.into(),
        _ => 0x0100_0000 | u32::from(character),
    }
}

fn tell_region(device: &Device, region: &Region) {
    /// Since when a region has a name.
    const NAMED: u32 = 2;
    let ((x, y), (width, height)) = (region.at, region.size);
    if let Some(mapping) = region.mapping.as_ref().filter(|_| device.device().version() >= NAMED) {
        device.device().region_mapping_id(mapping);
    }
    device.device().region(x, y, width, height, 1.);
}

fn send_keymap(keyboard: &eis::Keyboard, keymap: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::from(memfd_create("keymap", MemfdFlags::CLOEXEC)?);
    file.write_all(keymap)?;
    file.seek(SeekFrom::Start(0))?;
    keyboard.keymap(KeymapType::Xkb, u32::try_from(keymap.len()).map_err(io::Error::other)?, file.as_fd());
    Ok(())
}

/// What the user does, on its way to an app that may not have connected yet.
#[derive(Default)]
pub(crate) struct Outlet(Mutex<Sending>);

#[derive(Default)]
struct Sending {
    connection: Option<Connection>,
    devices: Vec<Device>,
    /// The number of the activation that is under way.
    active: Option<u32>,
}

impl Outlet {
    fn lock(&self) -> MutexGuard<'_, Sending> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has(&self, connection: &Connection, devices: &[Device]) {
        let mut sending = self.lock();
        if let Some(active) = sending.active {
            devices.iter().filter(|new| !sending.devices.contains(new)).for_each(|new| new.start_emulating(active));
        }
        sending.connection = Some(connection.clone());
        sending.devices = devices.to_vec();
    }

    /// What comes now is from this activation.
    pub fn begins(&self, activation: u32) {
        let mut sending = self.lock();
        sending.active = Some(activation);
        sending.devices.iter().for_each(|device| device.start_emulating(activation));
        sending.flush();
    }

    pub fn ends(&self) {
        let mut sending = self.lock();
        if sending.active.take().is_some() {
            sending.devices.iter().for_each(Device::stop_emulating);
            sending.flush();
        }
    }

    /// The user did something with the device that can do it.
    pub fn send<I: reis::request::DeviceInterface>(&self, what: impl FnOnce(&I)) {
        let sending = self.lock();
        let device = sending.devices.iter().find_map(|device| Some((device, device.interface::<I>()?)));
        if let Some((device, interface)) = device {
            what(&interface);
            let now = clock_gettime(ClockId::Monotonic);
            device.frame(now.tv_sec.cast_unsigned() * 1_000_000 + now.tv_nsec.cast_unsigned() / 1000);
            sending.flush();
        }
    }

    /// What is held on the keyboard.
    pub fn holds(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let sending = self.lock();
        let keyboard = sending.devices.iter().find_map(Device::interface::<eis::Keyboard>);
        if let Some((keyboard, connection)) = keyboard.zip(sending.connection.as_ref()) {
            // In the order that libei has them, which is not Wayland's.
            connection.with_next_serial(|serial| keyboard.modifiers(serial, depressed, locked, latched, group));
            sending.flush();
        }
    }
}

impl Sending {
    fn flush(&self) {
        self.connection.iter().for_each(|connection| _ = connection.flush());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_in_the_region_that_has_it() {
        let region = Region { index: 1, at: (1920, 0), size: (800, 600), base: (0, 0), mapping: None };
        assert_eq!(region.place(1930., 20.), Some((1, 10., 20.)));
        assert_eq!(region.place(1919., 20.), None);
        assert_eq!(region.place(1930., 600.), None);
        let desktop = Region { index: -1, at: (0, 0), size: (800, 600), base: (-100, 0), mapping: None };
        assert_eq!(desktop.place(10., 20.), Some((-1, -90., 20.)));
    }

    #[test]
    fn a_character_has_its_symbol() {
        assert_eq!(['a', '\n', 'é', '€'].map(symbol_of), [0x61, 0xff0d, 0xe9, 0x0100_20ac]);
    }
}
