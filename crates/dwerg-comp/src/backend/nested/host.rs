//! The client side: windows, their buffers, and the input they get.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io,
    os::{fd::AsFd, unix::fs::FileExt},
};

use dwerg_layout::OutputId;
use dwerg_render::Image;
use rustix::fs::MemfdFlags;
use smithay::{
    backend::input::{Axis, AxisSource, InputTime},
    input::pointer::AxisFrame,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, Capability, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::cursor_shape::v1::client::{
        wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
        wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
    },
    xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};

/// How many pictures a window has at most: one that is shown, one on its way and one to draw into.
const PICTURES: usize = 3;

/// What the host said, for the compositor.
pub(super) enum Event {
    /// The last picture of a window is seen, and it is time for the next.
    Shown(OutputId),
    /// A picture can be drawn into again.
    Free,
    /// Somebody closed a window.
    Closed(OutputId),
    /// The pointer is at a pixel of a window.
    Pointer(OutputId, f64, f64),
    Button(u32, bool),
    Axis(Turn),
    Key(u32, bool),
}

/// What a wheel or a touchpad did, both ways at once.
#[derive(Default)]
pub(super) struct Turn {
    source: Option<AxisSource>,
    /// For each axis how far, how many clicks, and whether the fingers were lifted.
    axes: BTreeMap<u32, (f64, i32, bool)>,
}

impl Turn {
    pub(super) fn frame(self, time: InputTime) -> AxisFrame {
        let mut frame = AxisFrame::new(time);
        if let Some(source) = self.source {
            frame = frame.source(source);
        }
        for (axis, (by, clicks, stopped)) in self.axes {
            let axis = if axis == 0 { Axis::Vertical } else { Axis::Horizontal };
            if by != 0. {
                frame = frame.value(axis, by);
            }
            if clicks != 0 {
                frame = frame.v120(axis, clicks * 120);
            }
            if stopped {
                frame = frame.stop(axis);
            }
        }
        frame
    }
}

struct Picture {
    file: File,
    buffer: WlBuffer,
    /// The host reads from it.
    busy: bool,
}

struct Window {
    surface: WlSurface,
    xdg: XdgSurface,
    toplevel: XdgToplevel,
    configured: bool,
    /// It was given a picture that is not seen yet.
    waits: bool,
    pictures: Vec<Picture>,
}

/// What the windows are made with, and what they were told.
pub(super) struct Host {
    handle: QueueHandle<Host>,
    compositor: WlCompositor,
    shm: WlShm,
    wm: XdgWmBase,
    _seat: Option<WlSeat>,
    cursors: Option<WpCursorShapeManagerV1>,
    pointer: Option<(WlPointer, Option<WpCursorShapeDeviceV1>)>,
    keyboard: Option<WlKeyboard>,
    windows: BTreeMap<OutputId, Window>,
    /// The window the pointer is on.
    on: Option<OutputId>,
    turn: Turn,
    /// Keys that are down. The host does not say when they are let go beside its window.
    keys: BTreeSet<u32>,
    events: Vec<Event>,
}

impl Host {
    pub(super) fn new(connection: &Connection) -> Result<(Self, EventQueue<Self>), Box<dyn std::error::Error>> {
        let (globals, queue) = registry_queue_init::<Self>(connection)?;
        let handle = queue.handle();
        let host = Self {
            compositor: globals.bind(&handle, 4..=6, ())?,
            shm: globals.bind(&handle, 1..=1, ())?,
            wm: globals.bind(&handle, 1..=5, ())?,
            _seat: globals.bind(&handle, 5..=7, ()).ok(),
            cursors: globals.bind(&handle, 1..=1, ()).ok(),
            pointer: None,
            keyboard: None,
            windows: BTreeMap::new(),
            on: None,
            turn: Turn::default(),
            keys: BTreeSet::new(),
            events: Vec::new(),
            handle,
        };
        Ok((host, queue))
    }

    pub(super) fn open(&mut self, output: OutputId, name: &str, (width, height): (i32, i32)) {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.wm.get_xdg_surface(&surface, &self.handle, output);
        let toplevel = xdg.get_toplevel(&self.handle, output);
        toplevel.set_title(format!("Dwerg {name}"));
        toplevel.set_app_id("dwerg".into());
        toplevel.set_min_size(width, height);
        toplevel.set_max_size(width, height);
        surface.commit();
        let window = Window { surface, xdg, toplevel, configured: false, waits: false, pictures: Vec::new() };
        self.windows.insert(output, window);
    }

    pub(super) fn close(&mut self, output: OutputId) {
        let Some(window) = self.windows.remove(&output) else { return };
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        window.pictures.iter().for_each(|picture| picture.buffer.destroy());
        self.on.take_if(|on| *on == output);
    }

    pub(super) fn is_configured(&self) -> bool {
        self.windows.values().all(|window| window.configured)
    }

    pub(super) fn take(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Whether a window can be given a picture now.
    pub(super) fn takes_frame(&self, output: OutputId) -> bool {
        self.windows.get(&output).is_some_and(|window| {
            !window.waits && (window.pictures.len() < PICTURES || window.pictures.iter().any(|picture| !picture.busy))
        })
    }

    pub(super) fn show(&mut self, output: OutputId, image: &Image) -> io::Result<()> {
        let Some(window) = self.windows.get_mut(&output) else { return Ok(()) };
        let (width, height) = (image.width as i32, image.height as i32);
        let free = match window.pictures.iter().position(|picture| !picture.busy) {
            Some(free) => free,
            None => {
                let file = File::from(rustix::fs::memfd_create("dwerg-nested", MemfdFlags::CLOEXEC)?);
                file.set_len(image.pixels.len() as u64)?;
                let pool = self.shm.create_pool(file.as_fd(), image.pixels.len() as i32, &self.handle, ());
                let format = wl_shm::Format::Xrgb8888;
                let buffer = pool.create_buffer(0, width, height, width * 4, format, &self.handle, output);
                pool.destroy();
                window.pictures.push(Picture { file, buffer, busy: false });
                window.pictures.len() - 1
            }
        };
        let picture = &mut window.pictures[free];
        let mut pixels = image.pixels.clone();
        // That format has blue first.
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.swap(0, 2));
        picture.file.write_all_at(&pixels, 0)?;
        picture.busy = true;
        window.waits = true;
        window.surface.attach(Some(&picture.buffer), 0, 0);
        window.surface.damage_buffer(0, 0, width, height);
        window.surface.frame(&self.handle, output);
        window.surface.commit();
        Ok(())
    }

    fn at(&mut self, x: f64, y: f64) {
        if let Some(on) = self.on {
            self.events.push(Event::Pointer(on, x, y));
        }
    }
}

delegate_noop!(Host: WlCompositor);
delegate_noop!(Host: WlShmPool);
delegate_noop!(Host: WpCursorShapeManagerV1);
delegate_noop!(Host: WpCursorShapeDeviceV1);
delegate_noop!(Host: ignore WlShm);
delegate_noop!(Host: ignore WlSurface);

impl Dispatch<WlRegistry, GlobalListContents> for Host {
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

impl Dispatch<XdgWmBase, ()> for Host {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, OutputId> for Host {
    fn event(
        host: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        output: &OutputId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
            if let Some(window) = host.windows.get_mut(output) {
                window.configured = true;
            }
        }
    }
}

impl Dispatch<XdgToplevel, OutputId> for Host {
    fn event(
        host: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        output: &OutputId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            host.events.push(Event::Closed(*output));
        }
    }
}

impl Dispatch<WlBuffer, OutputId> for Host {
    fn event(
        host: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        output: &OutputId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (wl_buffer::Event::Release, Some(window)) = (event, host.windows.get_mut(output)) {
            window.pictures.iter_mut().filter(|picture| picture.buffer == *buffer).for_each(|p| p.busy = false);
            host.events.push(Event::Free);
        }
    }
}

impl Dispatch<WlCallback, OutputId> for Host {
    fn event(
        host: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        output: &OutputId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (wl_callback::Event::Done { .. }, Some(window)) = (event, host.windows.get_mut(output)) {
            window.waits = false;
            host.events.push(Event::Shown(*output));
        }
    }
}

impl Dispatch<WlSeat, ()> for Host {
    fn event(
        host: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(has) } = event else { return };
        if has.contains(Capability::Pointer) && host.pointer.is_none() {
            let pointer = seat.get_pointer(handle, ());
            let cursor = host.cursors.as_ref().map(|cursors| cursors.get_pointer(&pointer, handle, ()));
            host.pointer = Some((pointer, cursor));
        }
        if has.contains(Capability::Keyboard) && host.keyboard.is_none() {
            host.keyboard = Some(seat.get_keyboard(handle, ()));
        }
    }
}

impl Dispatch<WlPointer, ()> for Host {
    fn event(host: &mut Self, _: &WlPointer, event: wl_pointer::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        use wl_pointer::Event as Said;
        match event {
            Said::Enter { serial, surface, surface_x, surface_y } => {
                host.on =
                    host.windows.iter().find(|(_, window)| window.surface.id() == surface.id()).map(|(id, _)| *id);
                // The compositor draws no pointer of its own yet.
                if let Some((_, Some(cursor))) = &host.pointer {
                    cursor.set_shape(serial, Shape::Default);
                }
                host.at(surface_x, surface_y);
            }
            Said::Leave { .. } => host.on = None,
            Said::Motion { surface_x, surface_y, .. } => host.at(surface_x, surface_y),
            // The host sends the release of what was pressed here, wherever the pointer is by then.
            Said::Button { button, state, .. } => {
                host.events.push(Event::Button(button, state == WEnum::Value(wl_pointer::ButtonState::Pressed)));
            }
            Said::Axis { axis, value, .. } => host.turn.axes.entry(axis.into()).or_default().0 += value,
            Said::AxisDiscrete { axis, discrete } => host.turn.axes.entry(axis.into()).or_default().1 += discrete,
            Said::AxisStop { axis, .. } => host.turn.axes.entry(axis.into()).or_default().2 = true,
            Said::AxisSource { axis_source: WEnum::Value(source) } => {
                host.turn.source = match source {
                    wl_pointer::AxisSource::Wheel => Some(AxisSource::Wheel),
                    wl_pointer::AxisSource::Finger => Some(AxisSource::Finger),
                    wl_pointer::AxisSource::Continuous => Some(AxisSource::Continuous),
                    _ => Some(AxisSource::WheelTilt),
                };
            }
            Said::Frame => {
                let turn = std::mem::take(&mut host.turn);
                if !turn.axes.is_empty() {
                    host.events.push(Event::Axis(turn));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Host {
    fn event(
        host: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                let news = if pressed { host.keys.insert(key) } else { host.keys.remove(&key) };
                if news {
                    host.events.push(Event::Key(key, pressed));
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                let held = std::mem::take(&mut host.keys);
                host.events.extend(held.into_iter().map(|key| Event::Key(key, false)));
            }
            _ => {}
        }
    }
}
