//! What the thread of a cast knows, and what it is told by the compositor.

use std::{
    os::fd::OwnedFd,
    rc::Rc,
    time::{Duration, Instant},
};

use pipewire::{core::CoreRc, stream::StreamState};
use rustix::time::{Itimerspec, TimerfdTimerFlags, Timespec, timerfd_settime};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{BindError, GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_pointer::WlPointer,
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1},
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

use dwerg_protocol::share::client::{
    dwerg_control_v1::{self, DwergControlV1},
    dwerg_share_manager_v1::DwergShareManagerV1,
    dwerg_share_v1::{self, DwergShareV1, Kind, Purpose, Refusal, Yes},
};

use super::{
    Control, Event, Known, Node, Pointer as Wants, Wish,
    format::Format,
    pointer::Pointer,
    pool::{Part, Pool},
    stream::{Hears, Sessions, Stream},
};

pub(super) type Tell = Box<dyn Fn(Event)>;

/// What PipeWire said, of a stream by its number.
pub(super) enum Heard {
    State(usize, StreamState),
    Format(usize, Option<Format>),
    Buffer,
}

/// Which of the two pictures of a stream something is about.
#[derive(Clone, Copy, Debug)]
pub(super) enum Of {
    Stream(usize),
    Pointer(usize),
}

/// Something that the user has chosen.
struct Chosen {
    known: Known,
    logical: (i32, i32),
    at: Option<(i32, i32)>,
}

/// What was asked for, before the answer.
pub(super) struct Share {
    globals: GlobalList,
    handle: QueueHandle<State>,
    shm: WlShm,
    dmabuf: Option<(Connection, ZwpLinuxDmabufV1)>,
    share: DwergShareV1,
    control: Option<Control>,
}

pub(super) struct State {
    of: Share,
    pointer: Wants,
    /// Nothing where the app asked for nothing to see.
    core: Option<CoreRc>,
    hears: Hears,
    chosen: Vec<Chosen>,
    yes: Yes,
    /// It was granted without anything to see.
    needs_none: bool,
    /// One for each of those once it is granted. One that has ended leaves its place.
    streams: Vec<Option<Stream>>,
    tell: Tell,
    has_started: bool,
    pub is_over: bool,
    timer: Rc<OwnedFd>,
}

impl State {
    /// Has the user asked, unless the app was allowed the same before.
    pub fn ask(connection: &Connection, wish: &Wish) -> Result<(EventQueue<Self>, Share), Box<dyn std::error::Error>> {
        let (globals, queue) = registry_queue_init::<Self>(connection)?;
        let handle = queue.handle();
        let shm = globals.bind(&handle, 1..=1, ())?;
        let dmabuf = globals.bind(&handle, 3..=3, ()).ok().map(|dmabuf| (connection.clone(), dmabuf));
        let shares: DwergShareManagerV1 = globals.bind(&handle, 2..=2, ())?;
        let share = shares.create_share(&handle, ());
        shares.destroy();
        share.set_app(wish.app_id.clone());
        let mut kinds = Kind::empty();
        kinds.set(Kind::Display, wish.displays);
        kinds.set(Kind::Window, wish.windows);
        share.set_kinds(kinds, wish.several.into());
        for known in wish.known.iter().cloned() {
            match known {
                Known::Display { make, model, serial, connector } => {
                    share.restore_display(make, model, serial, connector);
                }
                Known::Window { identifier, app_id } => share.restore_window(identifier, app_id),
            }
        }
        if wish.lasts {
            share.offer_to_remember();
        }
        let control = (!wish.devices.is_empty()).then(|| {
            share.set_devices(wish.devices);
            share.restore_devices(wish.known_devices);
            Control { connection: connection.clone(), object: share.get_control(&handle, ()), zones: Vec::new() }
        });
        share.ask(if control.is_some() { Purpose::Control } else { Purpose::Cast });
        Ok((queue, Share { globals, handle, shm, dmabuf, share, control }))
    }

    pub fn new(of: Share, pointer: Wants, tell: Tell, timer: Rc<OwnedFd>, core: Option<CoreRc>, hears: Hears) -> Self {
        let (chosen, streams) = (Vec::new(), Vec::new());
        Self {
            of,
            pointer,
            core,
            hears,
            chosen,
            yes: Yes::Once,
            needs_none: false,
            streams,
            tell,
            has_started: false,
            is_over: false,
            timer,
        }
    }

    fn bind<I: Proxy + 'static>(&self) -> Result<I, BindError>
    where
        Self: Dispatch<I, ()>,
    {
        self.of.globals.bind(&self.of.handle, 1..=1, ())
    }

    /// Begins with what was chosen. Without one of them there is no cast: an app would take the other one for the first.
    fn begin(&mut self) {
        for number in 0..self.chosen.len() {
            match self.stream(number) {
                Ok(stream) => self.streams.push(Some(stream)),
                Err(error) => {
                    tracing::error!("{:?} is not cast: {error}", self.chosen[number].known);
                    self.is_over = true;
                    return;
                }
            }
        }
    }

    fn stream(&self, number: usize) -> Result<Stream, Box<dyn std::error::Error>> {
        let core = self.core.as_ref().ok_or("the app asked for nothing to see")?;
        let sessions = self.sessions(number)?;
        let pool = Pool::new(self.of.shm.clone(), self.of.dmabuf.clone(), self.of.handle.clone());
        Ok(Stream::new(number, sessions, pool, core, &self.hears)?)
    }

    /// The pictures of something that was chosen, and those of the pointer on it.
    fn sessions(&self, number: usize) -> Result<Sessions, BindError> {
        let (share, handle) = (&self.of.share, &self.of.handle);
        let copies: ExtImageCopyCaptureManagerV1 = self.bind()?;
        let source = share.get_source(number as u32, handle, ());
        let options = if self.pointer == Wants::Drawn { Options::PaintCursors } else { Options::empty() };
        let session = copies.create_session(&source, options, handle, Of::Stream(number));
        let follows = (self.pointer == Wants::Told).then(|| self.bind::<WlSeat>()).transpose()?.map(|seat| {
            let own = seat.get_pointer(handle, ());
            let follows = copies.create_pointer_cursor_session(&source, &own, handle, number);
            Pointer::new(follows, number, handle)
        });
        source.destroy();
        copies.destroy();
        Ok((session, follows))
    }

    /// The nodes of all streams, once each has one.
    fn nodes(&self) -> Option<Vec<Node>> {
        let nodes = self.streams.iter().zip(&self.chosen).map(|(stream, chosen)| {
            let (id, size) = stream.as_ref()?.as_node()?;
            Some(Node { id, size, logical: chosen.logical, at: chosen.at, known: chosen.known.clone() })
        });
        nodes.collect::<Option<Vec<_>>>().filter(|nodes| !nodes.is_empty() || self.needs_none)
    }

    fn get(&mut self, number: usize) -> Option<&mut Stream> {
        self.streams.get_mut(number)?.as_mut()
    }

    fn pointer(&mut self, number: usize) -> Option<&mut Pointer> {
        self.get(number)?.pointer.as_mut()
    }

    /// A stream is over. Without the last of them so is the cast, and before it began one is enough.
    fn end(&mut self, number: usize) {
        if let Some(stream) = self.streams.get_mut(number) {
            *stream = None;
        }
        self.is_over |= !self.has_started || self.streams.iter().all(Option::is_none);
    }

    fn keep(&mut self, number: usize, done: Result<(), pipewire::Error>) {
        if let Err(error) = done {
            tracing::error!("PipeWire does not take a stream: {error}");
            self.end(number);
        }
    }

    pub fn hear(&mut self, heard: Heard) {
        match heard {
            Heard::State(number, now) => {
                if self.get(number).is_some_and(|stream| !stream.is(&now)) {
                    self.end(number);
                }
            }
            Heard::Format(number, format) => {
                if let Some(done) = self.get(number).map(|stream| stream.has(format)) {
                    self.keep(number, done);
                }
            }
            Heard::Buffer => {}
        }
    }

    /// Does what is due and has the timer wake it for the rest.
    pub fn go_on(&mut self) {
        let now = Instant::now();
        let (shm, handle) = (&self.of.shm, &self.of.handle);
        let streams = self.streams.iter_mut().enumerate();
        let next = streams.filter_map(|(number, stream)| stream.as_mut()?.go_on(number, now, shm, handle)).min();
        // A timer of zero is one that is off.
        let wait = next.map_or(Duration::ZERO, |next| next.saturating_duration_since(now).max(Duration::from_nanos(1)));
        let at = Timespec { tv_sec: wait.as_secs().cast_signed(), tv_nsec: wait.subsec_nanos().into() };
        let never = Timespec { tv_sec: 0, tv_nsec: 0 };
        let once = Itimerspec { it_interval: never, it_value: at };
        if let Err(error) = timerfd_settime(&*self.timer, TimerfdTimerFlags::empty(), &once) {
            tracing::error!("a cast has no timer: {error}");
            self.is_over = true;
        }
        if !self.has_started
            && let Some(nodes) = self.nodes()
        {
            self.has_started = true;
            self.of.control.iter().for_each(|control| (self.tell)(Event::Controls(control.clone())));
            (self.tell)(Event::Started(nodes, self.yes));
        }
    }
}

delegate_noop!(State: ignore DwergShareManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore WlPointer);
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore WlShm);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<DwergControlV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &DwergControlV1,
        event: dwerg_control_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (dwerg_control_v1::Event::Zone { x, y, width, height }, Some(control)) = (event, &mut state.of.control) {
            control.zones.push([x, y, width, height]);
        }
    }
}

impl Dispatch<DwergShareV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &DwergShareV1,
        event: dwerg_share_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use dwerg_share_v1::Event as Said;
        match event {
            Said::Display { make, model, serial, connector, x, y, width, height, .. } => {
                let known = Known::Display { make, model, serial, connector };
                state.chosen.push(Chosen { known, logical: (width, height), at: Some((x, y)) });
            }
            Said::Window { identifier, app_id, width, height, .. } => {
                state.chosen.push(Chosen {
                    known: Known::Window { identifier, app_id },
                    logical: (width, height),
                    at: None,
                });
            }
            Said::Granted { yes } => {
                state.yes = yes.into_result().unwrap_or(Yes::Once);
                state.needs_none = state.of.control.is_some() && state.chosen.is_empty();
                state.begin();
            }
            Said::Refused { why } => {
                if why == WEnum::Value(Refusal::User) {
                    (state.tell)(Event::Refused);
                }
                state.is_over = true;
            }
            Said::Back { index } => {
                let number = index as usize;
                match state.sessions(number) {
                    Ok(sessions) => {
                        if let Some(stream) = state.get(number) {
                            stream.is_back(sessions);
                        }
                    }
                    Err(_) => state.end(number),
                }
            }
            Said::Gone { index } => state.end(index as usize),
            Said::Ended => state.is_over = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, Of> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        of: &Of,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event::{BufferSize, DmabufDevice, DmabufFormat, Done, Stopped};
        match (event, *of) {
            (BufferSize { width, height }, Of::Stream(number)) => {
                state.get(number).into_iter().for_each(|stream| stream.size = (width, height));
            }
            (BufferSize { width, height }, Of::Pointer(number)) => {
                state.pointer(number).into_iter().for_each(|pointer| pointer.size = (width, height));
            }
            (DmabufDevice { device }, Of::Stream(number)) => {
                let device = device.try_into().map(u64::from_ne_bytes).unwrap_or_default();
                state.get(number).into_iter().for_each(|stream| stream.layouts.device = device);
            }
            (DmabufFormat { format, modifiers }, Of::Stream(number)) => {
                let modifiers: Vec<_> = modifiers.as_chunks().0.iter().copied().map(u64::from_ne_bytes).collect();
                if !modifiers.is_empty()
                    && let Some(stream) = state.get(number)
                {
                    stream.layouts.formats.push((format, modifiers));
                }
            }
            (Done, Of::Stream(number)) => {
                if let Some(done) = state.get(number).map(Stream::can_be) {
                    state.keep(number, done);
                }
            }
            // What was shared is gone, a display perhaps for a while only. The share says which.
            (Stopped, Of::Stream(number)) => match state.has_started {
                true => state.get(number).into_iter().for_each(Stream::is_away),
                false => state.end(number),
            },
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, Of> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        of: &Of,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event::{Damage, Failed, PresentationTime, Ready};
        match *of {
            Of::Stream(number) => {
                let Some(stream) = state.get(number) else { return };
                match event {
                    Damage { x, y, width, height } => {
                        stream.changes(Part { left: x, top: y, right: x + width, bottom: y + height });
                    }
                    PresentationTime { tv_sec_hi, tv_sec_lo, tv_nsec } => {
                        let seconds = u64::from(tv_sec_hi) << 32 | u64::from(tv_sec_lo);
                        stream.is_of((seconds * 1_000_000_000 + u64::from(tv_nsec)).cast_signed());
                    }
                    Ready => stream.is_ready(),
                    Failed { .. } => stream.failed(),
                    _ => {}
                }
            }
            Of::Pointer(number) => {
                let Some(pointer) = state.pointer(number) else { return };
                match event {
                    Ready => pointer.comes(true),
                    Failed { .. } => pointer.comes(false),
                    _ => {}
                }
            }
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureCursorSessionV1,
        event: ext_image_copy_capture_cursor_session_v1::Event,
        number: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_cursor_session_v1::Event::{Enter, Hotspot, Leave, Position};
        let Some(pointer) = state.pointer(*number) else { return };
        match event {
            Enter => pointer.enters(true),
            Leave => pointer.enters(false),
            Position { x, y } => pointer.moves((x, y)),
            Hotspot { x, y } => pointer.is_held_at((x, y)),
            _ => {}
        }
    }
}
