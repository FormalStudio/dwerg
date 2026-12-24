//! A client that redraws all of its shm buffer for every frame it is offered, like a game or a video
//! player without dmabufs. Three buffers, so it never waits for a release.
use std::{os::fd::AsFd, ptr};

use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_callback, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

struct App {
    size: (i32, i32),
    surface: wl_surface::WlSurface,
    pixels: *mut u32,
    buffers: Vec<(wl_buffer::WlBuffer, bool)>,
    tick: u32,
    /// A frame was offered while every buffer was still held.
    owed: bool,
}

impl App {
    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let Some(i) = self.buffers.iter().position(|b| !b.1) else {
            self.owed = true;
            return;
        };
        let (w, h) = self.size;
        let len = (w * h) as usize;
        self.tick += 1;
        // SAFETY: the pool is mapped for the life of the process and this buffer is not held.
        let px = unsafe { std::slice::from_raw_parts_mut(self.pixels.add(i * len), len) };
        px.fill(0xff000000 | (self.tick.wrapping_mul(0x010203) & 0xffffff));
        self.buffers[i].1 = true;
        self.surface.attach(Some(&self.buffers[i].0), 0, 0);
        self.surface.damage_buffer(0, 0, w, h);
        self.surface.frame(qh, ());
        self.surface.commit();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for App {
    fn event(
        app: &mut Self,
        xdg: &xdg_surface::XdgSurface,
        e: xdg_surface::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = e {
            xdg.ack_configure(serial);
            app.draw(qh);
        }
    }
}
impl Dispatch<wl_callback::WlCallback, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        app.draw(qh);
    }
}
impl Dispatch<wl_buffer::WlBuffer, usize> for App {
    fn event(
        app: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        i: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        app.buffers[*i].1 = false;
        if std::mem::take(&mut app.owed) {
            app.draw(qh);
        }
    }
}
delegate_noop!(App: ignore xdg_wm_base::XdgWmBase);
delegate_noop!(App: ignore xdg_toplevel::XdgToplevel);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: wl_compositor::WlCompositor);
delegate_noop!(App: wl_shm_pool::WlShmPool);
delegate_noop!(App: wl_region::WlRegion);

pub fn run(w: i32, h: i32) {
    let conn = Connection::connect_to_env().unwrap();
    let (globals, mut queue) = registry_queue_init::<App>(&conn).unwrap();
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).unwrap();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap();
    let one = (w * h * 4) as usize;
    let fd = rustix::fs::memfd_create("spike-full", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    rustix::fs::ftruncate(&fd, 3 * one as u64).unwrap();
    // SAFETY: a fresh mapping of our own file, never unmapped.
    let pixels = unsafe {
        use rustix::mm::{MapFlags, ProtFlags, mmap};
        mmap(ptr::null_mut(), 3 * one, ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED, &fd, 0).unwrap()
    };
    let pool = shm.create_pool(fd.as_fd(), 3 * one as i32, &qh, ());
    let buffers = (0..3usize)
        .map(|i| (pool.create_buffer((i * one) as i32, w, h, w * 4, wl_shm::Format::Xrgb8888, &qh, i), false))
        .collect();
    let surface = compositor.create_surface(&qh, ());
    let xdg = wm.get_xdg_surface(&surface, &qh, ());
    let top = xdg.get_toplevel(&qh, ());
    top.set_title("full".into());
    surface.commit();
    let mut app = App { size: (w, h), surface, pixels: pixels.cast(), buffers, tick: 0, owed: false };
    loop {
        queue.blocking_dispatch(&mut app).unwrap();
    }
}
