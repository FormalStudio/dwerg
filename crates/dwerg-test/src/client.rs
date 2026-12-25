use std::{
    fs::File,
    io::Write,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::Path,
};

use dwerg_protocol::client::{
    dwerg_desktop_v1::{self, DwergDesktopV1},
    dwerg_drag_v1::DwergDragV1,
    dwerg_input_method_v1::DwergInputMethodV1,
    dwerg_lock_v1::DwergLockV1,
    dwerg_shell_v1::{DwergShellV1, Role},
    dwerg_surface_v1::{self, DwergSurfaceV1},
};
use rustix::fs::MemfdFlags;
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    backend::WaylandError,
    delegate_noop,
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_output::WlOutput,
        wl_pointer::{self, WlPointer},
        wl_region::WlRegion,
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
        wl_touch::{self, WlTouch},
    },
};
use wayland_protocols::{
    wp::{
        linux_dmabuf::zv1::client::{
            zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1},
            zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        },
        pointer_gestures::zv1::client::{
            zwp_pointer_gesture_swipe_v1::{self, ZwpPointerGestureSwipeV1},
            zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::{
        dialog::v1::client::{xdg_dialog_v1::XdgDialogV1, xdg_wm_dialog_v1::XdgWmDialogV1},
        shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::{self, XdgToplevel},
            xdg_wm_base::{self, XdgWmBase},
        },
    },
};

/// A client that does what the test says and nothing else. The objects are open, so a test can send any request, also
/// one no real client would.
#[derive(Debug)]
pub struct ScriptedClient {
    /// The connection.
    pub connection: Connection,
    /// For requests that make an object.
    pub handle: QueueHandle<Heard>,
    /// `wl_compositor`.
    pub compositor: WlCompositor,
    registry: WlRegistry,
    /// The outputs in the order they were announced.
    pub outputs: Vec<WlOutput>,
    /// `wl_seat`. The client has its pointer, keyboard, touch and swipes, and keeps what they say in [`Heard`].
    pub seat: WlSeat,
    /// The role protocol, for clients that see it.
    pub shell: Option<DwergShellV1>,
    /// What the compositor said.
    pub heard: Heard,
    queue: EventQueue<Heard>,
    shm: WlShm,
    wm: XdgWmBase,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    viewporter: WpViewporter,
    dialogs: Option<XdgWmDialogV1>,
}

/// What the compositor said to a [`ScriptedClient`], in order.
#[derive(Debug, Default)]
pub struct Heard {
    /// Every global it announced: number, interface, version.
    pub globals: Vec<(u32, String, u32)>,
    /// Events of surfaces with a role.
    pub surfaces: Vec<(DwergSurfaceV1, dwerg_surface_v1::Event)>,
    /// Events of the model.
    pub desktop: Vec<dwerg_desktop_v1::Event>,
    /// Events of the pointer.
    pub pointer: Vec<wl_pointer::Event>,
    /// Events of the keyboard.
    pub keyboard: Vec<wl_keyboard::Event>,
    /// Events of fingers on a screen.
    pub touch: Vec<wl_touch::Event>,
    /// Events of three or more fingers on the touchpad.
    pub swipes: Vec<zwp_pointer_gesture_swipe_v1::Event>,
    /// Frame callbacks that were answered.
    pub frames: u32,
    /// Windows that were asked to close.
    pub closing: Vec<XdgToplevel>,
    /// Windows' configures: serial.
    windows: Vec<(XdgSurface, u32)>,
}

/// A surface with a role that a [`ScriptedClient`] made.
#[derive(Clone, Debug)]
pub struct RoleSurface {
    /// The surface.
    pub surface: WlSurface,
    /// Its role.
    pub role: DwergSurfaceV1,
}

/// A window that a [`ScriptedClient`] made.
#[derive(Clone, Debug)]
pub struct Window {
    /// The surface.
    pub surface: WlSurface,
    /// Its window.
    pub toplevel: XdgToplevel,
    xdg: XdgSurface,
}

impl ScriptedClient {
    /// Connects to a socket and binds what every client needs.
    pub fn connect(socket: &Path) -> Self {
        Self::connect_without(socket, "")
    }

    /// One that has not come to this interface yet.
    pub fn connect_without(socket: &Path, interface: &str) -> Self {
        Self::without(Connection::from_socket(UnixStream::connect(socket).unwrap()).unwrap(), interface)
    }

    /// The same on a connection there is already.
    pub fn new(connection: Connection) -> Self {
        Self::without(connection, "")
    }

    fn without(connection: Connection, interface: &str) -> Self {
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        let registry = connection.display().get_registry(&handle, ());
        let mut heard = Heard::default();
        queue.roundtrip(&mut heard).unwrap();
        heard.globals.retain(|global| global.1 != interface);
        let named = |name: &str| heard.globals.iter().filter(|g| g.1 == name).map(|g| (g.0, g.2)).collect::<Vec<_>>();
        let one = |name: &str| *named(name).first().unwrap_or_else(|| panic!("no {name}"));
        let seat: WlSeat = registry.bind(one("wl_seat").0, 8, &handle, ());
        let pointer = seat.get_pointer(&handle, ());
        seat.get_keyboard(&handle, ());
        seat.get_touch(&handle, ());
        let gestures: ZwpPointerGesturesV1 = registry.bind(one("zwp_pointer_gestures_v1").0, 1, &handle, ());
        gestures.get_swipe_gesture(&pointer, &handle, ());
        let mut client = Self {
            seat,
            compositor: registry.bind(one("wl_compositor").0, 6, &handle, ()),
            shm: registry.bind(one("wl_shm").0, 1, &handle, ()),
            wm: registry.bind(one("xdg_wm_base").0, 3, &handle, ()),
            dmabuf: named("zwp_linux_dmabuf_v1").first().map(|(name, _)| registry.bind(*name, 3, &handle, ())),
            viewporter: registry.bind(one("wp_viewporter").0, 1, &handle, ()),
            dialogs: named("xdg_wm_dialog_v1").first().map(|(name, _)| registry.bind(*name, 1, &handle, ())),
            outputs: named("wl_output").iter().map(|o| registry.bind(o.0, 4, &handle, ())).collect(),
            shell: named("dwerg_shell_v1").first().map(|(name, version)| registry.bind(*name, *version, &handle, ())),
            registry,
            connection,
            handle,
            heard,
            queue,
        };
        client.sync();
        client
    }

    /// Waits for one more output, and gives its place in `outputs`.
    pub fn next_output(&mut self, bound: usize) -> usize {
        let last = loop {
            let there: Vec<_> = self.heard.globals.iter().filter(|global| global.1 == "wl_output").collect();
            if there.len() > bound
                && let Some(last) = there.last()
            {
                break last.0;
            }
            self.wait();
        };
        self.outputs.push(self.registry.bind(last, 4, &self.handle, ()));
        self.outputs.len() - 1
    }

    /// Whether a global of this interface was announced.
    pub fn sees(&self, interface: &str) -> bool {
        self.heard.globals.iter().any(|global| global.1 == interface)
    }

    /// Sends everything and waits until the compositor has done it. Ends the test when it disconnects the client.
    pub fn sync(&mut self) {
        self.queue.roundtrip(&mut self.heard).unwrap();
    }

    /// Sends everything and waits until the compositor says something, as an app does that draws by itself.
    pub fn wait(&mut self) {
        self.queue.blocking_dispatch(&mut self.heard).unwrap();
    }

    /// Sends everything and returns the interface and code of the protocol error it has to lead to.
    pub fn error(&mut self) -> (String, u32) {
        match self.queue.roundtrip(&mut self.heard) {
            Err(wayland_client::DispatchError::Backend(WaylandError::Protocol(e))) => (e.object_interface, e.code),
            other => panic!("no protocol error: {other:?}"),
        }
    }

    /// Asks for a role and waits for the first configure. The output is by its place in `outputs`.
    pub fn surface(&mut self, role: Role, name: &str, output: Option<usize>, size: (i32, i32)) -> RoleSurface {
        let shell = self.shell.as_ref().expect("this client does not see dwerg_shell_v1");
        let surface = self.compositor.create_surface(&self.handle, ());
        let output = output.map(|i| &self.outputs[i]);
        let role = shell.get_surface(&surface, role, name.into(), output, &self.handle, ());
        role.set_size(size.0, size.1);
        surface.commit();
        let made = RoleSurface { surface, role };
        self.sync();
        assert!(self.size(&made).is_some(), "no configure");
        made
    }

    /// The size of the last configure.
    pub fn size(&self, of: &RoleSurface) -> Option<(i32, i32)> {
        self.events(of)
            .filter_map(|e| match e {
                dwerg_surface_v1::Event::Configure { width, height, .. } => Some((*width, *height)),
                _ => None,
            })
            .last()
    }

    /// What a surface was told, in order.
    pub fn events(&self, of: &RoleSurface) -> impl Iterator<Item = &dwerg_surface_v1::Event> {
        self.heard.surfaces.iter().filter(move |(role, _)| *role == of.role).map(|(_, event)| event)
    }

    /// Commits a picture of one colour, 0xAARRGGBB, in the size of the last configure, at scale 1.
    pub fn fill(&mut self, surface: &RoleSurface, color: u32) {
        let size = self.size(surface).unwrap();
        self.commit(&surface.surface, size, color);
    }

    /// Opens a window of one colour.
    pub fn window(&mut self, app_id: &str, size: (i32, i32), color: u32) -> Window {
        self.window_that(app_id, size, color, |_, _| {})
    }

    /// Opens a dialog of one colour that has to be answered before its window can be used.
    pub fn modal_dialog(&mut self, of: &Window, size: (i32, i32), color: u32) -> Window {
        self.window_that("", size, color, |client, toplevel| {
            toplevel.set_parent(Some(&of.toplevel));
            let dialogs = client.dialogs.as_ref().expect("no xdg_wm_dialog_v1");
            dialogs.get_xdg_dialog(toplevel, &client.handle, ()).set_modal();
        })
    }

    /// One that says more of itself before it has a size.
    fn window_that(
        &mut self,
        app_id: &str,
        size: (i32, i32),
        color: u32,
        says: impl FnOnce(&Self, &XdgToplevel),
    ) -> Window {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.wm.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg.get_toplevel(&self.handle, ());
        toplevel.set_app_id(app_id.into());
        toplevel.set_title(app_id.into());
        says(self, &toplevel);
        surface.commit();
        self.sync();
        let serial = self.heard.windows.iter().rev().find(|(window, _)| *window == xdg).expect("no configure").1;
        xdg.ack_configure(serial);
        self.commit(&surface, size, color);
        Window { surface, toplevel, xdg }
    }

    /// Says that a window's next picture is for the last configure.
    pub fn acknowledge(&mut self, window: &Window) {
        self.sync();
        let last = self.heard.windows.iter().rev().find(|(xdg, _)| *xdg == window.xdg);
        window.xdg.ack_configure(last.expect("no configure").1);
    }

    /// Has the compositor scale what a surface shows to this size.
    pub fn scale(&self, surface: &WlSurface, (width, height): (i32, i32)) {
        self.viewporter.get_viewport(surface, &self.handle, ()).set_destination(width, height);
    }

    /// A buffer in memory of a GPU, without an alpha channel and with its rows one after the other.
    pub fn gpu_buffer(&self, memory: BorrowedFd<'_>, (width, height): (i32, i32), stride: u32) -> WlBuffer {
        /// `XRGB8888`, as in the kernel's `drm_fourcc.h`.
        const FORMAT: u32 = u32::from_le_bytes(*b"XR24");
        let params = self.dmabuf.as_ref().expect("no linux-dmabuf").create_params(&self.handle, ());
        params.add(memory, 0, 0, stride, 0, 0);
        params.create_immed(width, height, FORMAT, Flags::empty(), &self.handle, ())
    }

    /// Commits a picture of one colour, asks for a frame callback, and waits until the compositor has it.
    pub fn commit(&mut self, surface: &WlSurface, size: (i32, i32), color: u32) {
        self.draw(surface, size, color);
        self.sync();
    }

    /// Commits a picture of one colour, asks for a frame callback, and waits for nothing.
    pub fn draw(&mut self, surface: &WlSurface, size: (i32, i32), color: u32) {
        let buffer = self.buffer(size, color);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.frame(&self.handle, ());
        surface.commit();
        self.connection.flush().unwrap();
    }

    /// A buffer of one colour, 0xAARRGGBB, not multiplied by alpha.
    pub fn buffer(&self, size: (i32, i32), color: u32) -> WlBuffer {
        self.pixels(size, |_, _| color)
    }

    /// A buffer with a colour for each pixel, by its column and row.
    pub fn pixels(&self, (width, height): (i32, i32), color: impl Fn(i32, i32) -> u32) -> WlBuffer {
        let pixel = |color: u32| {
            let alpha = color >> 24;
            let part = |shift: u32| ((color >> shift & 0xff) * alpha + 127) / 255;
            (alpha << 24 | part(16) << 16 | part(8) << 8 | part(0)).to_le_bytes()
        };
        let color = &color;
        let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| pixel(color(x, y)))).collect();
        let mut file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
        file.write_all(&pixels).unwrap();
        self.in_file(&file, (width, height))
    }

    /// A buffer whose file ends after its first page.
    pub fn short_buffer(&self, size: (i32, i32)) -> WlBuffer {
        let mut file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
        file.write_all(&[0xff; 4096]).unwrap();
        self.in_file(&file, size)
    }

    fn in_file(&self, file: &File, (width, height): (i32, i32)) -> WlBuffer {
        let pool = self.shm.create_pool(file.as_fd(), width * height * 4, &self.handle, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Argb8888, &self.handle, ());
        pool.destroy();
        buffer
    }
}

impl Dispatch<WlRegistry, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } => heard.globals.push((name, interface, version)),
            wl_registry::Event::GlobalRemove { name } => heard.globals.retain(|global| global.0 != name),
            _ => {}
        }
    }
}

impl Dispatch<DwergSurfaceV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        surface: &DwergSurfaceV1,
        event: dwerg_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let dwerg_surface_v1::Event::Configure { serial, .. } = event {
            surface.ack_configure(serial);
        }
        heard.surfaces.push((surface.clone(), event));
    }
}

impl Dispatch<DwergDesktopV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &DwergDesktopV1,
        event: dwerg_desktop_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.desktop.push(event);
    }
}

impl Dispatch<WlPointer, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.pointer.push(event);
    }
}

impl Dispatch<WlKeyboard, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.keyboard.push(event);
    }
}

impl Dispatch<WlTouch, ()> for Heard {
    fn event(heard: &mut Self, _: &WlTouch, event: wl_touch::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        heard.touch.push(event);
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &ZwpPointerGestureSwipeV1,
        event: zwp_pointer_gesture_swipe_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        heard.swipes.push(event);
    }
}

impl Dispatch<WlCallback, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            heard.frames += 1;
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Heard {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Heard {
    fn event(
        heard: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            heard.windows.push((surface.clone(), serial));
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Heard {
    fn event(
        heard: &mut Self,
        window: &XdgToplevel,
        event: xdg_toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            heard.closing.push(window.clone());
        }
    }
}

delegate_noop!(Heard: WlCompositor);
delegate_noop!(Heard: WlShmPool);
delegate_noop!(Heard: WlRegion);
delegate_noop!(Heard: ZwpPointerGesturesV1);
delegate_noop!(Heard: WpViewporter);
delegate_noop!(Heard: XdgWmDialogV1);
delegate_noop!(Heard: ignore XdgDialogV1);
delegate_noop!(Heard: WpViewport);
delegate_noop!(Heard: ignore ZwpLinuxDmabufV1);
delegate_noop!(Heard: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(Heard: ignore WlSeat);
delegate_noop!(Heard: ignore WlShm);
delegate_noop!(Heard: ignore WlBuffer);
delegate_noop!(Heard: ignore WlSurface);
delegate_noop!(Heard: ignore WlOutput);
delegate_noop!(Heard: ignore DwergShellV1);
delegate_noop!(Heard: ignore DwergDragV1);
delegate_noop!(Heard: ignore DwergLockV1);
delegate_noop!(Heard: ignore DwergInputMethodV1);
