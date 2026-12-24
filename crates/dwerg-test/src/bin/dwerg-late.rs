//! A window whose second picture is announced long before it is ready, as a game's is when the GPU is slow. It needs a
//! DRM device for the buffers and the sync points, and says `no device` or `no explicit sync` without one.
//!
//! It shows blue and says `blue`, commits red with a sync point that nobody has reached and says `waiting`, and reaches the
//! point at the next line it reads. Then come `red`, when that is on the screen, and `released`, when blue came back.
//! The window stays until the next line, or the end of the input.
//!
//! With the argument `parts` it has subsurfaces instead, whose buffers are replaced before their parent commits, and ends
//! well when these came back with that commit.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
#![allow(clippy::print_stdout, reason = "the test reads it there")]

use std::{
    fs::File,
    os::fd::{AsFd, BorrowedFd},
};

use drm::{
    Device,
    buffer::{Buffer, DrmFourcc},
    control::{Device as _, syncobj},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_registry::{self, WlRegistry},
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::{
        linux_dmabuf::zv1::client::{
            zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1},
            zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        },
        linux_drm_syncobj::v1::client::{
            wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
            wp_linux_drm_syncobj_surface_v1::WpLinuxDrmSyncobjSurfaceV1,
            wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
        },
    },
    xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    },
};

const SIZE: (u32, u32) = (256, 256);

struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Device for Card {}
impl drm::control::Device for Card {}

impl Card {
    /// The first with sync points. Only a card node makes buffers without the driver's own library.
    fn open() -> Option<Self> {
        let open = |number| File::options().read(true).write(true).open(format!("/dev/dri/card{number}")).map(Card);
        (0..64).filter_map(|number| open(number).ok()).find(|card| card.create_syncobj(false).is_ok())
    }

    fn reach(&self, timeline: syncobj::Handle, point: u64) {
        self.syncobj_timeline_signal(&[timeline], &[point]).unwrap();
    }

    fn is_reached(&self, timeline: syncobj::Handle, point: u64) -> bool {
        self.syncobj_timeline_wait(&[timeline], &[point], 0, true, true, false).is_ok()
    }

    fn wait(&self, timeline: syncobj::Handle, point: u64) {
        self.syncobj_timeline_wait(&[timeline], &[point], i64::MAX, true, true, false).unwrap();
    }
}

#[derive(Default)]
struct Heard {
    configured: bool,
    shown: bool,
}

delegate_noop!(Heard: WlCompositor);
delegate_noop!(Heard: WlSubcompositor);
delegate_noop!(Heard: WlSubsurface);
delegate_noop!(Heard: ignore WlSurface);
delegate_noop!(Heard: ignore WlBuffer);
delegate_noop!(Heard: ignore XdgToplevel);
delegate_noop!(Heard: ignore ZwpLinuxDmabufV1);
delegate_noop!(Heard: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(Heard: WpLinuxDrmSyncobjManagerV1);
delegate_noop!(Heard: WpLinuxDrmSyncobjSurfaceV1);
delegate_noop!(Heard: WpLinuxDrmSyncobjTimelineV1);

impl Dispatch<WlRegistry, GlobalListContents> for Heard {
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
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
            heard.configured = true;
        }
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
        heard.shown |= matches!(event, wl_callback::Event::Done { .. });
    }
}

fn paint(card: &Card, dmabuf: &ZwpLinuxDmabufV1, handle: &QueueHandle<Heard>, color: u32) -> WlBuffer {
    let mut dumb = card.create_dumb_buffer(SIZE, DrmFourcc::Xrgb8888, 32).unwrap();
    for pixel in card.map_dumb_buffer(&mut dumb).unwrap().as_chunks_mut().0 {
        *pixel = color.to_le_bytes();
    }
    let fd = card.buffer_to_prime_fd(dumb.handle(), drm::CLOEXEC | drm::RDWR).unwrap();
    let params = dmabuf.create_params(handle, ());
    params.add(fd.as_fd(), 0, 0, dumb.pitch(), 0, 0);
    let (width, height) = (SIZE.0 as i32, SIZE.1 as i32);
    params.create_immed(width, height, DrmFourcc::Xrgb8888 as u32, Flags::empty(), handle, ())
}

fn main() {
    let Some(card) = Card::open() else { return println!("no device") };
    let connection = Connection::connect_to_env().unwrap();
    let (globals, mut queue) = registry_queue_init::<Heard>(&connection).unwrap();
    let handle = queue.handle();
    let Ok(manager) = globals.bind::<WpLinuxDrmSyncobjManagerV1, _, _>(&handle, 1..=1, ()) else {
        return println!("no explicit sync");
    };
    let compositor: WlCompositor = globals.bind(&handle, 4..=6, ()).unwrap();
    let wm: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
    let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&handle, 3..=3, ()).unwrap();
    let mut heard = Heard::default();

    let surface = compositor.create_surface(&handle, ());
    let xdg = wm.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title("dwerg-late".into());
    surface.commit();
    while !heard.configured {
        queue.blocking_dispatch(&mut heard).unwrap();
    }

    let timeline = || {
        let points = card.create_syncobj(false).unwrap();
        let shared = card.syncobj_to_fd(points, false).unwrap();
        (points, manager.import_timeline(shared.as_fd(), &handle, ()))
    };
    if std::env::args().nth(1).as_deref() == Some("parts") {
        let parts: WlSubcompositor = globals.bind(&handle, 1..=1, ()).unwrap();
        for next in ["nothing", "a buffer without points"] {
            let part = compositor.create_surface(&handle, ());
            let _role = parts.get_subsurface(&part, &surface, &handle, ());
            let (points, timeline) = timeline();
            let sync = manager.get_surface(&part, &handle, ());
            card.reach(points, 1);
            part.attach(Some(&paint(&card, &dmabuf, &handle, 0xff35_84e4)), 0, 0);
            sync.set_acquire_point(&timeline, 0, 1);
            sync.set_release_point(&timeline, 0, 2);
            part.commit();
            queue.roundtrip(&mut heard).unwrap();
            assert!(!card.is_reached(points, 2), "the parent can still show it");
            sync.destroy();
            let buffer = (next != "nothing").then(|| paint(&card, &dmabuf, &handle, 0xffe0_1b24));
            part.attach(buffer.as_ref(), 0, 0);
            part.commit();
            surface.commit();
            queue.roundtrip(&mut heard).unwrap();
            assert!(card.is_reached(points, 2), "it did not come back after {next}");
        }
        return println!("released");
    }

    let (points, timeline) = timeline();
    let sync = manager.get_surface(&surface, &handle, ());
    let commit = |color, acquire: u32, release: u32| {
        surface.attach(Some(&paint(&card, &dmabuf, &handle, color)), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        sync.set_acquire_point(&timeline, 0, acquire);
        sync.set_release_point(&timeline, 0, release);
        surface.frame(&handle, ());
        surface.commit();
    };
    let mut shown = || {
        while !std::mem::take(&mut heard.shown) {
            queue.blocking_dispatch(&mut heard).unwrap();
        }
    };

    // Points of one timeline are reached in order, and blue comes back after red is ready.
    card.reach(points, 1);
    commit(0xff35_84e4, 1, 3);
    shown();
    println!("blue");
    commit(0xffe0_1b24, 2, 4);
    connection.flush().unwrap();
    println!("waiting");
    std::io::stdin().read_line(&mut String::new()).unwrap();
    card.reach(points, 2);
    shown();
    println!("red");
    card.wait(points, 3);
    println!("released");
    std::io::stdin().read_line(&mut String::new()).unwrap();
}
