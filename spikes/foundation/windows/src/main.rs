//! Two static 1280x800 toplevels in wl_shm, so window content costs the client nothing. With
//! `full <width> <height>`: one toplevel of that size instead, redrawn whole on every frame callback.
mod full;

use std::os::fd::AsFd;

use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

const W: i32 = 1280;
const H: i32 = 800;

struct App {
    windows: Vec<(wl_surface::WlSurface, wl_buffer::WlBuffer)>,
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
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        e: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            wm.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, usize> for App {
    fn event(
        app: &mut Self,
        xdg: &xdg_surface::XdgSurface,
        e: xdg_surface::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = e {
            xdg.ack_configure(serial);
            let (surface, buffer) = &app.windows[*i];
            surface.attach(Some(buffer), 0, 0);
            surface.damage_buffer(0, 0, W, H);
            surface.commit();
        }
    }
}
delegate_noop!(App: ignore xdg_toplevel::XdgToplevel);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: ignore wl_buffer::WlBuffer);
delegate_noop!(App: wl_compositor::WlCompositor);
delegate_noop!(App: wl_shm_pool::WlShmPool);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [mode, w, h] = &args[..]
        && mode == "full"
    {
        return full::run(w.parse().unwrap(), h.parse().unwrap());
    }
    let conn = Connection::connect_to_env().unwrap();
    let (globals, mut queue) = registry_queue_init::<App>(&conn).unwrap();
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).unwrap();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap();
    let mut app = App { windows: Vec::new() };
    for i in 0..2usize {
        let len = (W * H * 4) as usize;
        let fd = rustix::fs::memfd_create("spike", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let mut px = vec![0u8; len];
        for (n, p) in px.chunks_exact_mut(4).enumerate() {
            let (x, y) = (n as i32 % W, n as i32 / W);
            let head = y < 46;
            let line = !head && y % 24 < 10 && x > 40 && x < 40 + (y / 24 * 97) % 1100;
            let base = if head {
                0x3a
            } else if line {
                0x9a
            } else {
                0x24 + 8 * i as u8
            };
            p.copy_from_slice(&[base + 4, base, base, 0xff]);
        }
        rustix::io::write(&fd, &px).unwrap();
        let pool = shm.create_pool(fd.as_fd(), len as i32, &qh, ());
        let buffer = pool.create_buffer(0, W, H, W * 4, wl_shm::Format::Argb8888, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let region = compositor.create_region(&qh, ());
        region.add(0, 0, W, H);
        surface.set_opaque_region(Some(&region));
        let xdg = wm.get_xdg_surface(&surface, &qh, i);
        let top = xdg.get_toplevel(&qh, ());
        top.set_title(format!("window {i}"));
        surface.commit();
        app.windows.push((surface, buffer));
    }
    loop {
        queue.blocking_dispatch(&mut app).unwrap();
    }
}
delegate_noop!(App: wayland_client::protocol::wl_region::WlRegion);
