//! A commit that changes a few pixels costs these and no others, and what is seen is the same as when all of it is drawn.

use std::{fs::File, io::Write, os::fd::AsFd};

use dwerg_comp::{
    control::Command,
    surface::{Found, Way},
};
use dwerg_protocol::client::dwerg_surface_v1::{Attach, Driver, Kind};
use dwerg_test::{Desk, Image, Role, budget};
use rustix::fs::MemfdFlags;
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_output::Transform, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
};
use wayland_protocols::{
    ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options,
    wp::{
        linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1::Flags, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1},
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
};

use crate::{
    protocols::capture::{Stream, window_source},
    windows::{
        BLUE, app,
        client::{App, Window},
        ms, plain, rgba, shell, window_at,
    },
};

/// Where a client has its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Memory {
    /// The main thread reads them.
    Ordinary,
    /// The thread for large pictures does.
    Apart,
    /// Nobody does before they are drawn.
    Gpu,
}

type Rect = [i32; 4];

/// A client's picture and where it shows it.
struct Canvas {
    app: App,
    memory: Memory,
    size: (i32, i32),
    pixels: Vec<u32>,
    /// Buffers of the GPU have no alpha channel.
    opaque: bool,
}

impl Canvas {
    fn new(desk: &Desk, memory: Memory, size: (i32, i32)) -> Self {
        if memory == Memory::Apart {
            desk.control(&Command::Apart);
        }
        let pixels = (0..size.0 * size.1).map(|i| pattern(i % size.0, i / size.0)).collect();
        Self { app: app(desk), memory, size, pixels, opaque: false }
    }

    fn change(&mut self, [x, y, width, height]: Rect, color: u32) {
        for row in y..y + height {
            let from = (row * self.size.0 + x) as usize;
            self.pixels[from..from + width as usize].fill(color);
        }
    }

    fn buffer(&self) -> WlBuffer {
        let ((width, height), stride) = (self.size, self.size.0 * 4);
        if self.memory != Memory::Gpu {
            return self.app.buffer(self.size, |x, y| self.pixels[(y * width + x) as usize]);
        }
        let mut file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
        file.write_all(&self.pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).collect::<Vec<_>>()).unwrap();
        let params = self.app.bind_as::<ZwpLinuxDmabufV1>(3).create_params(&self.app.handle, ());
        let code = if self.opaque { *b"XR24" } else { *b"AR24" };
        params.add(file.as_fd(), 0, 0, stride as u32, 0, 0);
        params.create_immed(width, height, u32::from_le_bytes(code), Flags::empty(), &self.app.handle, ())
    }

    fn commit(&mut self, surface: &WlSurface, damage: &[Rect]) {
        damage.iter().for_each(|[x, y, width, height]| surface.damage_buffer(*x, *y, *width, *height));
        self.commit_as_is(surface);
    }

    /// With the damage that the surface was told of before.
    fn commit_as_is(&mut self, surface: &WlSurface) {
        self.send(surface);
    }

    fn send(&mut self, surface: &WlSurface) -> WlBuffer {
        let buffer = self.buffer();
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
        self.app.sync();
        buffer
    }

    /// Whether the client may draw into it again.
    fn has_back(&mut self, buffer: &WlBuffer) -> bool {
        self.app.sync();
        self.app.told(buffer).iter().any(|event| event.contains("Release"))
    }
}

/// Something that shows when it is one pixel beside its place.
fn pattern(x: i32, y: i32) -> u32 {
    0xff00_0000 | ((x * 7 % 256) << 16 | (y * 5 % 256) << 8 | ((x / 9 + y / 7) % 2 * 200)) as u32
}

const EVERYWHERE: Rect = [0, 0, i32::MAX, i32::MAX];
/// Where the cursor of a terminal blinks.
const CURSOR: Rect = [700, 500, 10, 20];

/// Waits for the thread that reads pictures as well, which the clock of the test knows nothing of.
fn rest(desk: &Desk) {
    for _ in 0..10 {
        desk.advance(ms(50));
        std::thread::sleep(ms(5));
    }
}

/// The pixels that are drawn for a cursor that blinks in a window of 1600x1000.
fn drawn(memory: Memory) -> u32 {
    let desk = Desk::start(&["1920x1200"]);
    let mut canvas = Canvas::new(&desk, memory, (1600, 1000));
    let window = window_at(&desk, &mut canvas.app, "app", (100., 100.), canvas.size, BLUE);
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let cost = desk.cost(|| {
        canvas.change(CURSOR, 0xffff_ffff);
        canvas.commit(&window.surface, &[CURSOR]);
        rest(&desk);
    });
    let picture = desk.capture(1);
    assert_eq!((picture.at(805, 610), cost.damaged() > 0), ([255; 4], true), "{memory:?}");
    cost.damaged() as u32
}

#[test]
fn a_cursor_that_blinks_in_a_large_window_is_all_that_is_drawn() {
    budget!("core", "damage-of-a-cursor-in-memory", drawn(Memory::Ordinary));
    budget!("core", "damage-of-a-cursor-in-memory-of-a-thread", drawn(Memory::Apart));
    budget!("core", "damage-of-a-cursor-of-the-gpu", drawn(Memory::Gpu));
}

/// A client that changes all of its picture and says that it changed the cursor has only that read.
#[test]
fn a_cursor_that_blinks_in_a_large_window_is_all_that_is_read() {
    let read = |memory| {
        let desk = Desk::start(&["1920x1200"]);
        let mut canvas = Canvas::new(&desk, memory, (1600, 1000));
        let window = window_at(&desk, &mut canvas.app, "app", (100., 100.), canvas.size, BLUE);
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
        // The thread has two textures in turn, and one of them does not know the first picture yet.
        for _ in 0..3 {
            canvas.commit(&window.surface, &[CURSOR]);
            rest(&desk);
        }
        canvas.change([0, 0, 1600, 1000], 0xffff_ffff);
        canvas.commit(&window.surface, &[CURSOR]);
        rest(&desk);
        // All of it is drawn again.
        desk.control(&Command::Overview { view: 1 });
        desk.advance(ms(1000));
        desk.control(&Command::Overview { view: 0 });
        desk.advance(ms(1000));
        let picture = desk.capture(1);
        (100..1100)
            .flat_map(|y| (100..1700).map(move |x| (x, y)))
            .filter(|(x, y)| picture.at(*x, *y) == [255; 4])
            .count()
    };
    budget!("core", "pixels-read-for-a-cursor", read(Memory::Ordinary) as u32);
    budget!("core", "pixels-read-for-a-cursor-by-a-thread", read(Memory::Apart) as u32);
}

/// Over the border of two displays, the second of which has a GPU that cannot read the window. The thread takes it there.
fn over_a_border() -> (Desk, Canvas, Window) {
    over_a_border_with(&[Command::Unread(1)])
}

fn over_a_border_with(faults: &[Command]) -> (Desk, Canvas, Window) {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    plain(&desk);
    faults.iter().for_each(|fault| _ = desk.control(fault));
    desk.control(&Command::Apart);
    let mut canvas = Canvas::new(&desk, Memory::Gpu, (800, 600));
    let window = window_at(&desk, &mut canvas.app, "app", (1000., 100.), canvas.size, BLUE);
    desk.control(&Command::Pointer { x: 50., y: 50. });
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    (desk, canvas, window)
}

/// Every frame takes the compositor's thread into the driver of the display's GPU.
#[test]
fn a_display_is_drawn_only_for_the_windows_it_shows() {
    let drawn = |x: f64, memory: Memory| {
        let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
        plain(&desk);
        let mut canvas = Canvas::new(&desk, memory, (800, 600));
        let window = window_at(&desk, &mut canvas.app, "app", (x, 100.), canvas.size, BLUE);
        desk.control(&Command::Pointer { x: 50., y: 50. });
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
        desk.control(&Command::Reset);
        for color in 1..=10 {
            canvas.change([0, 0, 800, 600], 0xff00_0000 | (color * 7919));
            canvas.commit(&window.surface, &[EVERYWHERE]);
            rest(&desk);
        }
        let frames = desk.report().frames;
        [1, 2].map(|output| frames.iter().filter(|frame| frame.output == output).count().min(10))
    };
    for memory in [Memory::Ordinary, Memory::Apart, Memory::Gpu] {
        assert_eq!(drawn(100., memory), [10, 0], "{memory:?}");
        assert_eq!(drawn(1000., memory), [10, 10], "{memory:?}");
        assert_eq!(drawn(1400., memory), [0, 10], "{memory:?}");
    }
}

/// A recorder that waits for a display to change has it drawn for its own windows, and not for a video on the other one.
#[test]
fn a_display_that_is_recorded_is_not_drawn_for_a_window_on_another_one() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    plain(&desk);
    let mut canvas = Canvas::new(&desk, Memory::Ordinary, (800, 600));
    let window = window_at(&desk, &mut canvas.app, "app", (1400., 100.), canvas.size, BLUE);
    desk.control(&Command::Pointer { x: 50., y: 50. });
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let mut recording = Stream::output(&desk, Options::empty());
    recording.next(&desk);
    recording.ask(Some((0, 0, 1, 1)));
    assert!(!recording.comes(&desk), "nothing is different");
    desk.control(&Command::Reset);
    for colour in 1..=10 {
        canvas.change([0, 0, 800, 600], 0xff00_0000 | (colour * 7919));
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
    }
    let frames = desk.report().frames;
    let drawn = [1, 2].map(|output| frames.iter().filter(|frame| frame.output == output).count().min(10));
    assert_eq!(drawn, [0, 10]);
    assert!(!recording.is_answered(), "the recorder has a picture of nothing new");
}

/// The window opened on the workspace of the first display, which has no part of it.
#[test]
fn a_recording_of_a_window_goes_on_when_it_lies_on_the_display_beside_its_own() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    plain(&desk);
    let mut canvas = Canvas::new(&desk, Memory::Ordinary, (800, 600));
    let window = window_at(&desk, &mut canvas.app, "app", (1400., 100.), canvas.size, BLUE);
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let mut app = shell(&desk);
    let source = window_source(&mut app);
    let mut recording = Stream::new(app, &source, Options::empty());
    recording.next(&desk);
    for colour in [0xff20_c040, 0xffc0_4020] {
        recording.ask(Some((0, 0, 1, 1)));
        assert!(!recording.comes(&desk), "nothing is different");
        canvas.change([0, 0, 800, 600], colour);
        canvas.commit(&window.surface, &[EVERYWHERE]);
        assert!(recording.comes(&desk), "the recording hears of no new picture");
    }
}

/// What a program records is not larger, so it has what the magnifier leaves out.
#[test]
fn a_recording_of_a_magnified_display_goes_on_with_a_window_that_is_outside_of_it() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut canvas = Canvas::new(&desk, Memory::Ordinary, (800, 600));
    // What the first display has of it is far from the pointer.
    let window = window_at(&desk, &mut canvas.app, "app", (1000., 100.), canvas.size, BLUE);
    desk.control(&Command::Pointer { x: 50., y: 50. });
    let zoom = "windows.round-corners = false\naccessibility.zoom = true\naccessibility.zoom-factor = 2";
    desk.control(&Command::Settings { toml: zoom.into() });
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let mut recording = Stream::output(&desk, Options::empty());
    recording.next(&desk);
    for colour in [0xff20_c040, 0xffc0_4020] {
        recording.ask(Some((0, 0, 1, 1)));
        assert!(!recording.comes(&desk), "nothing is different");
        canvas.change([0, 0, 800, 600], colour);
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
        assert_eq!(desk.capture(1).bounds(rgba(colour)), None, "the magnifier leaves it out");
        assert!(recording.comes(&desk), "the recording hears of no new picture");
        assert_eq!(recording.image().bounds(rgba(colour)), Some([1000., 100., 280., 600.]));
    }
}

/// Of such a window the picture that is laid into the preview first is never seen.
#[test]
fn a_preview_goes_on_with_what_covers_all_of_a_window_on_another_display() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    plain(&desk);
    let mut canvas = Canvas::new(&desk, Memory::Gpu, (800, 600));
    // What is opaque by its region alone lets the edge of the window show where it is drawn smaller.
    canvas.opaque = true;
    let window = window_at(&desk, &mut canvas.app, "app", (1400., 100.), canvas.size, BLUE);
    let film = canvas.app.surface();
    let place = canvas.app.subcompositor.get_subsurface(&film, &window.surface, &canvas.app.handle, ());
    place.set_desync();
    canvas.commit(&film, &[EVERYWHERE]);
    window.surface.commit();
    canvas.app.sync();
    desk.control(&Command::Pointer { x: 50., y: 50. });
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (200, 100));
    shell.paint(&popup.surface, (200, 100), BLUE);
    popup.role.add_part(Kind::Preview, Attach::Surface, 1, Driver::Track, 0, 0., 0.);
    // Nothing counts as hidden in the round corners of the popup.
    popup.role.add_stop(0, 0., 0., 50., 12., 100., 75., 0., 0., 0., 1., 0);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    rest(&desk);
    for colour in [0xff20_c040, 0xffc0_4020, 0xff40_20c0] {
        canvas.change([0, 0, 800, 600], colour);
        canvas.commit(&film, &[EVERYWHERE]);
        rest(&desk);
        assert_eq!([1, 2].map(|display| desk.capture(display).bounds(rgba(colour)).is_some()), [true; 2]);
    }
}

/// How many pixels of the window are another colour on the displays than in the buffer.
fn wrong(desk: &Desk, canvas: &Canvas) -> [usize; 2] {
    let (width, height) = canvas.size;
    let all = |display: u32, columns: std::ops::Range<i32>, left: i32| {
        let picture = desk.capture(display);
        let of = |x: i32, y: i32| rgba(canvas.pixels[(y * width + x) as usize]);
        let all = columns.flat_map(|x| (0..height).map(move |y| (x, y)));
        all.filter(|(x, y)| picture.at((x + left) as u32, (y + 100) as u32) != of(*x, *y)).count()
    };
    [all(1, 0..280, 1000), all(2, 280..width, -280)]
}

#[test]
fn a_window_that_a_gpu_cannot_read_is_whole_there_after_every_commit() {
    let (desk, mut canvas, window) = over_a_border();
    assert_eq!(wrong(&desk, &canvas), [0, 0]);
    let part = |at: i32| [at * 97 % 700, at * 61 % 500, 90, 70];
    for at in 0..6 {
        canvas.change(part(at), 0xff00_4060 + at as u32);
        canvas.commit(&window.surface, &[part(at)]);
        rest(&desk);
        assert_eq!(wrong(&desk, &canvas), [0, 0], "{at}");
    }
    // Faster than anybody takes them over.
    for at in 6..16 {
        canvas.change(part(at), 0xff00_4060 + at as u32);
        canvas.commit(&window.surface, &[part(at)]);
    }
    rest(&desk);
    assert_eq!(wrong(&desk, &canvas), [0, 0], "at once");
    // In ordinary memory for once, which every GPU can read, and back.
    for memory in [Memory::Ordinary, Memory::Gpu] {
        canvas.memory = memory;
        canvas.change([300, 0, 400, 600], if memory == Memory::Gpu { 0xff80_2010 } else { 0xff20_c040 });
        canvas.commit(&window.surface, &[[300, 0, 400, 600]]);
        rest(&desk);
        assert_eq!(wrong(&desk, &canvas), [0, 0], "{memory:?}");
    }
    // The GPU closes, and the window is on the one that is left.
    desk.control(&Command::Lose { output: 2 });
    desk.control(&Command::CloseGpu(1));
    desk.advance(ms(3000));
    canvas.change(part(20), 0xff00_ff00);
    canvas.commit(&window.surface, &[part(20)]);
    rest(&desk);
    assert!(desk.capture(1).bounds(rgba(0xff00_ff00)).is_some());
}

#[test]
fn a_picture_counts_on_the_gpu_that_has_a_copy_of_it() {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    let pictures = || desk.report().memory.iter().map(|(_, [pictures, _])| *pictures).collect::<Vec<_>>();
    let before = pictures();
    desk.control(&Command::Unread(1));
    let mut canvas = Canvas::new(&desk, Memory::Gpu, (800, 600));
    let window = window_at(&desk, &mut canvas.app, "app", (1000., 100.), canvas.size, BLUE);
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let with = pictures();
    // On the first one it is the client's own.
    let copy = with[1] - before[1];
    let whole = 4 * 800 * 600;
    assert!(copy >= whole && copy < whole + whole / 2, "{before:?} and {with:?}");
    assert!(with[0] - before[0] < whole / 2, "{before:?} and {with:?}");
    desk.control(&Command::Lose { output: 2 });
    desk.control(&Command::CloseGpu(1));
    assert_eq!(pictures().len(), 1);
}

/// Says that a window of the first GPU is whole on the second one after each change, and went there by this way alone. Its
/// rows are 3200 bytes apart.
fn goes_there(faults: &[Command], way: Way) -> Found {
    let (desk, mut canvas, window) = over_a_border_with(faults);
    assert_eq!(wrong(&desk, &canvas), [0, 0], "{way:?}");
    for at in 0..12 {
        let part = [at * 97 % 700, at * 61 % 500, 90, 70];
        canvas.change(part, 0xff00_4060 + at as u32);
        canvas.commit(&window.surface, &[part]);
        if at % 3 > 0 {
            rest(&desk);
            assert_eq!(wrong(&desk, &canvas), [0, 0], "{way:?}, {at}");
        }
    }
    // What is seen through in the new picture has nothing of the old one.
    let red = 0xffc0_2020;
    canvas.change([400, 200, 100, 100], red);
    canvas.commit(&window.surface, &[[400, 200, 100, 100]]);
    rest(&desk);
    assert_eq!(desk.capture(2).at(150, 350), rgba(red));
    canvas.change([400, 200, 100, 100], 0);
    canvas.commit(&window.surface, &[[400, 200, 100, 100]]);
    rest(&desk);
    assert_ne!(desk.capture(2).at(150, 350), rgba(red), "{way:?}");
    let mut copies = desk.report().copies;
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert_eq!((copies[0].from, copies[0].to), (0, 1));
    assert_eq!(copies[0].ways.keys().collect::<Vec<_>>(), [&way], "{copies:?}");
    assert_eq!(copies[0].pitches.get(&3200), Some(&(way == Way::Imported)), "{copies:?}");
    copies.remove(0)
}

#[test]
fn a_window_of_another_gpu_is_whole_there_when_that_one_reads_its_buffer() {
    goes_there(&[Command::Misread(1, 1)], Way::Imported);
}

#[test]
fn a_window_that_another_gpu_reads_wrongly_is_whole_there_through_a_buffer_of_ours() {
    goes_there(&[Command::Misread(1, 1024)], Way::Between);
}

#[test]
fn a_window_of_another_gpu_is_whole_there_when_that_one_reads_nothing_right() {
    let copies = goes_there(&[Command::Misread(1, 1 << 20)], Way::Read);
    let layouts = &copies.vulkan.as_ref().unwrap().layouts;
    assert!(!layouts.is_empty() && layouts.iter().all(|tried| !tried.is_right), "{copies:?}");
}

/// As NVIDIA's driver does, whose GLES draws into no buffer that others read.
#[test]
fn a_window_of_a_gpu_that_draws_for_no_other_is_whole_there_by_vulkan() {
    let copies = goes_there(&NO_WAY_BUT_VULKAN, Way::Vulkan);
    // It draws on the processor, which has one queue for everything.
    let vulkan = copies.vulkan.as_ref().unwrap();
    assert!(!vulkan.copies_only);
    assert_eq!(vulkan.drawn_first, 0);
    let last = vulkan.layouts.last().unwrap();
    assert!(last.is_right && last.into.is_multiple_of(1024) && last.pitch == 3200, "{copies:?}");
    assert!(vulkan.layouts.iter().filter(|tried| !tried.is_right).all(|tried| !tried.into.is_multiple_of(1024)));
}

/// NVIDIA's gives its windows a layout that its Vulkan does not list. GLES draws them into a buffer that Vulkan reads first.
#[test]
fn a_window_in_a_layout_that_vulkan_does_not_list_is_whole_there_by_vulkan() {
    let [misread, undrawn] = NO_WAY_BUT_VULKAN;
    let copies = goes_there(&[misread, undrawn, Command::Unlisted(0)], Way::Vulkan);
    let vulkan = copies.vulkan.as_ref().unwrap();
    assert!(vulkan.layouts.last().unwrap().is_right, "{copies:?}");
    assert!(vulkan.drawn_first >= copies.ways[&Way::Vulkan].copies, "{copies:?}");
}

const NO_WAY_BUT_VULKAN: [Command; 2] = [Command::Misread(1, 1024), Command::Undrawn(0)];

/// The GPU that gets a picture can go in the middle of a copy, after the other one has begun to read.
#[test]
fn a_copy_is_done_with_before_the_next_one_when_the_other_gpu_fails() {
    for first in [&[][..], &[Command::Unlisted(0)]] {
        let [misread, undrawn] = NO_WAY_BUT_VULKAN;
        let (desk, mut canvas, window) =
            over_a_border_with(&[&[misread, undrawn, Command::Fenced(1)][..], first].concat());
        let mut show = |at: i32| {
            let part = [at * 97 % 700, at * 61 % 500, 90, 70];
            canvas.change(part, 0xff00_4060 + at as u32);
            canvas.commit(&window.surface, &[part]);
            rest(&desk);
            assert_eq!(wrong(&desk, &canvas), [0, 0], "{at}");
            let found = desk.report().copies.remove(0);
            assert!(!found.vulkan.as_ref().unwrap().is_busy, "copy {at}, {first:?}: {found:?}");
            [Way::Vulkan, Way::Read].map(|way| found.ways.get(&way).map_or(0, |it| it.copies))
        };
        let right = show(1);
        assert!(right[0] > 0 && right[1] == 0, "{right:?}");
        desk.control(&Command::Unread(1));
        let failed = show(2);
        assert_eq!(failed, [right[0], 1]);
        // There is no such GPU.
        desk.control(&Command::Unread(9));
        assert_eq!(show(3), [right[0] + 1, 1]);
    }
}

/// A GPU that is lost ends its fences too, so that only the last wait tells that nothing was copied.
#[test]
fn a_picture_that_vulkan_could_not_copy_is_read_back() {
    let (desk, mut canvas, window) = over_a_border_with(&NO_WAY_BUT_VULKAN);
    let mut show = |at: i32| {
        let part = [at * 97 % 700, at * 61 % 500, 90, 70];
        canvas.change(part, 0xff00_4060 + at as u32);
        canvas.commit(&window.surface, &[part]);
        rest(&desk);
        assert_eq!(wrong(&desk, &canvas), [0, 0], "{at}");
        let found = desk.report().copies.remove(0);
        [Way::Vulkan, Way::Read].map(|way| found.ways.get(&way).map_or(0, |it| it.copies))
    };
    let right = show(1);
    assert!(right[0] > 0 && right[1] == 0, "{right:?}");
    desk.control(&Command::Lost(0));
    assert_eq!(show(2), [right[0], 1]);
    desk.control(&Command::Lost(9));
    assert_eq!(show(3), [right[0] + 1, 1], "Vulkan is opened again");
}

#[test]
fn a_gpu_that_is_lost_while_a_layout_is_tried_says_nothing_of_it() {
    let [misread, undrawn] = NO_WAY_BUT_VULKAN;
    let (desk, mut canvas, window) = over_a_border_with(&[misread, undrawn, Command::Lost(0)]);
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let found = || desk.report().copies.remove(0);
    let before = found();
    assert_eq!(before.ways.keys().collect::<Vec<_>>(), [&Way::Read], "{before:?}");
    assert!(before.vulkan.as_ref().unwrap().layouts.is_empty(), "nothing was compared: {before:?}");
    desk.control(&Command::Lost(9));
    // After two that failed in a row the next try is a second later.
    std::thread::sleep(ms(1100));
    canvas.commit(&window.surface, &[EVERYWHERE]);
    rest(&desk);
    let after = found();
    assert!(after.ways.contains_key(&Way::Vulkan), "the same layout goes by Vulkan now: {after:?}");
    assert!(after.vulkan.as_ref().unwrap().layouts.last().unwrap().is_right, "{after:?}");
    assert_eq!(wrong(&desk, &canvas), [0, 0]);
}

/// It is room for another buffer that was missing, and not a way.
#[test]
fn a_gpu_that_had_no_memory_for_a_buffer_is_asked_again() {
    let [misread, undrawn] = NO_WAY_BUT_VULKAN;
    let drawn_first = [misread.clone(), undrawn, Command::Unlisted(0)];
    for (faults, way) in [(&[misread][..], Way::Between), (&drawn_first, Way::Vulkan)] {
        let (desk, mut canvas, window) = over_a_border_with(&[faults, &[Command::Full(0)]].concat());
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
        let ways = || desk.report().copies.remove(0).ways;
        assert!(!ways().is_empty() && !ways().contains_key(&way), "{:?}", ways());
        assert_eq!(wrong(&desk, &canvas), [0, 0]);
        // There is no such GPU.
        desk.control(&Command::Full(9));
        // After two that failed in a row the next try is a second later.
        std::thread::sleep(ms(1100));
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
        assert!(ways().contains_key(&way), "{way:?}: {:?}", ways());
        assert_eq!(wrong(&desk, &canvas), [0, 0]);
    }
}

/// One that is wide and one that is high, neither of which has room in a buffer that was made for the other. One of them is
/// not seen through, which is another format.
#[test]
fn windows_that_go_to_another_gpu_in_turn_share_a_buffer() {
    let [misread, undrawn] = NO_WAY_BUT_VULKAN;
    let first = [misread.clone(), undrawn.clone(), Command::Unlisted(0)];
    for (faults, way) in
        [(&NO_WAY_BUT_VULKAN[..1], Way::Between), (&NO_WAY_BUT_VULKAN, Way::Vulkan), (&first, Way::Vulkan)]
    {
        let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
        plain(&desk);
        faults.iter().for_each(|fault| _ = desk.control(fault));
        desk.control(&Command::Apart);
        let mut windows =
            [("wide", (1400., 50.), (700, 300)), ("high", (2150., 50.), (300, 700))].map(|(name, at, size)| {
                let mut canvas = Canvas::new(&desk, Memory::Gpu, size);
                canvas.opaque = name == "high";
                let window = window_at(&desk, &mut canvas.app, name, at, size, BLUE);
                (canvas, window)
            });
        let mut in_turn = |times: usize| {
            for _ in 0..times {
                for (canvas, window) in &mut windows {
                    let copies = || {
                        desk.report().copies.first().map_or(0, |found| found.ways.get(&way).map_or(0, |it| it.copies))
                    };
                    let before = copies();
                    // The first picture of a window goes there on the main thread, and is none of these.
                    for _ in 0..20 {
                        if copies() == before {
                            canvas.commit(&window.surface, &[EVERYWHERE]);
                            rest(&desk);
                        }
                    }
                    assert!(copies() > before, "{way:?}");
                }
            }
            desk.report().copies.remove(0)
        };
        // The first copies open Vulkan, which on a busy machine is so slow that another thread begins anew.
        let (before, after) = (in_turn(2), in_turn(4));
        assert_eq!(after.buffers, before.buffers, "{way:?}: {before:?} {after:?}");
    }
}

#[test]
fn the_memory_of_a_window_that_closes_is_let_go_of_without_another_picture() {
    // Vulkan has the client's own buffers, or the one of ours that they are drawn into.
    for (first, least) in [(&[][..], 3), (&[Command::Unlisted(0)], 2)] {
        let [misread, undrawn] = NO_WAY_BUT_VULKAN;
        let (desk, mut canvas, window) =
            over_a_border_with(&[&[misread, undrawn, Command::Fenced(1)][..], first].concat());
        for _ in 0..3 {
            canvas.commit(&window.surface, &[EVERYWHERE]);
            rest(&desk);
        }
        let buffers = || desk.report().copies[0].vulkan.as_ref().unwrap().buffers;
        assert!(buffers() >= least, "{first:?}: {}", buffers());
        drop((canvas, window));
        // Before a picture that no display shows is thrown away, and all else with it.
        for _ in 0..20 {
            desk.advance(ms(100));
            std::thread::sleep(ms(5));
        }
        assert_eq!(buffers(), 0, "{first:?}");
    }
}

#[test]
fn a_buffer_of_ours_goes_with_the_last_window_of_its_format() {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    plain(&desk);
    NO_WAY_BUT_VULKAN.iter().chain([&Command::Unlisted(0)]).for_each(|fault| _ = desk.control(fault));
    desk.control(&Command::Apart);
    let mut windows = [("opaque", 1400.), ("clear", 2000.)].map(|(name, x)| {
        let mut canvas = Canvas::new(&desk, Memory::Gpu, (400, 300));
        canvas.opaque = name == "opaque";
        let window = window_at(&desk, &mut canvas.app, name, (x, 50.), canvas.size, BLUE);
        (canvas, window, Vec::new())
    });
    for _ in 0..3 {
        for (canvas, window, old) in &mut windows {
            window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            old.push(canvas.send(&window.surface));
            rest(&desk);
        }
    }
    let buffers = || desk.report().copies[0].vulkan.as_ref().unwrap().buffers;
    assert_eq!(buffers(), 3, "one for each format, and the one that the other GPU reads");
    let [opaque, (mut canvas, window, old)] = windows;
    drop(opaque);
    (0..4).for_each(|_| rest(&desk));
    assert_eq!(buffers(), 2, "the other window still goes through its own");
    // It goes by Vulkan as it is from now on.
    desk.control(&Command::Unlisted(9));
    canvas.commit(&window.surface, &[EVERYWHERE]);
    old.iter().for_each(WlBuffer::destroy);
    canvas.app.sync();
    (0..4).for_each(|_| rest(&desk));
    assert_eq!(buffers(), 2, "the window's own, and the one that the other GPU reads");
}

/// Looks until the window is so on the two displays. The thread is waited for by the clock on the wall.
fn until(desk: &Desk, what: &str, is_so: impl Fn() -> bool) {
    let begin = std::time::Instant::now();
    while !is_so() {
        assert!(begin.elapsed() < std::time::Duration::from_secs(20), "{what}");
        desk.advance(ms(20));
        std::thread::sleep(ms(20));
    }
}

#[test]
fn a_gpu_that_hangs_in_a_copy_holds_no_window_for_long() {
    // The one that reads the window, and the one that gets it.
    for hangs in [0, 1] {
        let (desk, mut canvas, window) = over_a_border();
        let before = desk.capture(2);
        desk.control(&Command::HangUploads(Some(hangs)));
        for colour in [0xff20_c040, 0xffc0_4020] {
            canvas.change([0, 0, 800, 600], colour);
            canvas.commit(&window.surface, &[EVERYWHERE]);
            until(&desk, "the display of the other GPU has the picture", || wrong(&desk, &canvas)[0] == 0);
        }
        assert_eq!(before.at(100, 300), desk.capture(2).at(100, 300), "a picture came by a GPU that hangs, {hangs}");
        desk.control(&Command::HangUploads(None));
        until(&desk, "both have it when the GPU goes on", || wrong(&desk, &canvas) == [0, 0]);
        canvas.change([50, 60, 400, 70], 0xff00_80ff);
        canvas.commit(&window.surface, &[[50, 60, 400, 70]]);
        until(&desk, "the next one is on both", || wrong(&desk, &canvas) == [0, 0]);
    }
}

/// The thread is given up, and may read the buffer as long as it has not ended.
#[test]
fn a_buffer_goes_back_to_its_client_only_when_the_gpu_that_hangs_is_done_with_it() {
    for hangs in [0, 1] {
        let (desk, mut canvas, window) = over_a_border();
        // The thread knows both GPUs from now on, and hangs with the next picture.
        canvas.commit(&window.surface, &[EVERYWHERE]);
        rest(&desk);
        desk.control(&Command::HangUploads(Some(hangs)));
        let sent = [0xff20_c040, 0xffc0_4020, 0xff40_20c0].map(|colour| {
            canvas.change([0, 0, 800, 600], colour);
            window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            let buffer = canvas.send(&window.surface);
            until(&desk, "the display of the other GPU has the picture", || wrong(&desk, &canvas)[0] == 0);
            buffer
        });
        rest(&desk);
        assert_eq!([0, 1].map(|at| canvas.has_back(&sent[at])), [false, true], "{hangs}");
        desk.control(&Command::HangUploads(None));
        until(&desk, "both have it when the GPU goes on", || wrong(&desk, &canvas) == [0, 0]);
        let canvas = std::cell::RefCell::new(canvas);
        until(&desk, "the thread has ended", || canvas.borrow_mut().has_back(&sent[0]));
    }
}

/// Of two pictures of such a surface that count with the same commit of its parent, the first one is never seen and goes back
/// with it.
#[test]
fn a_buffer_of_a_part_of_a_window_waits_for_the_gpu_that_hangs_too() {
    for [is_late, is_counted] in [[false, false], [true, false], [false, true], [true, true]] {
        let (desk, mut canvas, window) = over_a_border();
        let child = canvas.app.surface();
        let _place = canvas.app.subcompositor.get_subsurface(&child, &window.surface, &canvas.app.handle, ());
        let send = |canvas: &mut Canvas, colour| {
            canvas.change([0, 0, 800, 600], colour);
            child.damage_buffer(0, 0, i32::MAX, i32::MAX);
            canvas.send(&child)
        };
        for colour in [0xff10_2030, 0xff30_2010] {
            send(&mut canvas, colour);
            window.surface.commit();
            canvas.app.sync();
            rest(&desk);
        }
        assert_eq!(wrong(&desk, &canvas), [0, 0]);

        let mut other = Canvas::new(&desk, Memory::Ordinary, (640, 480));
        let beside = window_at(&desk, &mut other.app, "other", (100., 150.), other.size, BLUE);
        let mut goes_on = |colour: u32| {
            other.change([0, 0, 640, 480], colour);
            other.commit(&beside.surface, &[EVERYWHERE]);
            until(&desk, "the other window goes on", || desk.capture(1).at(200, 300) == rgba(colour));
        };
        desk.control(&Command::HangUploads(Some(0)));
        let first = send(&mut canvas, 0xff20_c040);
        if is_late {
            goes_on(0xff80_8080);
        }
        if is_counted {
            window.surface.commit();
            canvas.app.sync();
        }
        if is_late && is_counted {
            until(&desk, "it is seen without the other GPU", || wrong(&desk, &canvas)[0] == 0);
        }
        let _second = send(&mut canvas, 0xffc0_4020);
        window.surface.commit();
        canvas.app.sync();
        std::thread::sleep(ms(1100));
        goes_on(0xff90_9090);
        rest(&desk);
        let case = format!("given up before the second: {is_late}, with a commit of its own: {is_counted}");
        if is_counted {
            until(&desk, "the second is seen without the other GPU", || wrong(&desk, &canvas)[0] == 0);
        }
        assert!(!canvas.has_back(&first), "{case}");
        desk.control(&Command::HangUploads(None));
        until(&desk, "the last picture is on both", || wrong(&desk, &canvas) == [0, 0]);
        let canvas = std::cell::RefCell::new(canvas);
        until(&desk, "the thread has ended", || canvas.borrow_mut().has_back(&first));
    }
}

#[test]
fn a_gpu_that_goes_in_the_middle_of_a_copy_holds_no_window_for_long() {
    let (desk, mut canvas, window) = over_a_border();
    let green = |desk: &Desk| desk.capture(1).bounds(rgba(0xff00_ff00)).is_some();
    desk.control(&Command::HangUploads(Some(1)));
    canvas.change([0, 0, 800, 600], 0xff00_ff00);
    canvas.commit(&window.surface, &[EVERYWHERE]);
    canvas.app.sync();
    desk.control(&Command::Lose { output: 2 });
    desk.control(&Command::CloseGpu(1));
    until(&desk, "the GPU that is left shows it", || green(&desk));
    desk.control(&Command::HangUploads(None));
    canvas.change([0, 0, 800, 600], 0xff20_4060);
    canvas.commit(&window.surface, &[EVERYWHERE]);
    until(&desk, "and what comes after it", || desk.capture(1).bounds(rgba(0xff20_4060)).is_some() && !green(&desk));
}

/// Everything is different, and a cursor is said to be.
#[test]
fn only_the_damage_goes_to_a_gpu_that_cannot_read_a_window() {
    let (desk, mut canvas, window) = over_a_border();
    // Two textures take turns, and both are to know the first picture.
    for _ in 0..3 {
        canvas.commit(&window.surface, &[CURSOR]);
        rest(&desk);
    }
    canvas.change([0, 0, 800, 600], 0xffff_ffff);
    canvas.commit(&window.surface, &[CURSOR]);
    rest(&desk);
    desk.control(&Command::DrawAfresh);
    rest(&desk);
    let picture = desk.capture(2);
    let new = (0..520).flat_map(|x| (100..700).map(move |y| (x, y))).filter(|(x, y)| picture.at(*x, *y) == [255; 4]);
    assert_eq!(new.count(), (CURSOR[2] * CURSOR[3]) as usize);
}

/// A way to show a buffer, and the pixels that a change of [`SPOT`] may cost in it.
struct Case {
    what: &'static str,
    output: &'static str,
    show: fn(&WlSurface, &WpViewport),
    damage: &'static [Rect],
    most: u64,
}

/// A change in a buffer of 400x300.
const SPOT: Rect = [100, 80, 10, 20];

const CASES: [Case; 12] = [
    Case { what: "as it is", output: "640x480", show: |_, _| {}, damage: &[SPOT], most: 200 },
    Case { what: "a new buffer without damage", output: "640x480", show: |_, _| {}, damage: &[], most: 0 },
    // 12.5 by 25 pixels, and 4 on each side for the filter.
    Case { what: "made larger by the output", output: "800x600*1.25", show: |_, _| {}, damage: &[SPOT], most: 22 * 34 },
    Case {
        what: "made for the scale of the output",
        output: "800x600*1.25",
        show: |_, view| view.set_destination(320, 240),
        damage: &[SPOT],
        most: 200,
    },
    // 5 by 10, and 3 on each side.
    Case {
        what: "a buffer of scale 2",
        output: "640x480",
        show: |surface, _| surface.set_buffer_scale(2),
        damage: &[SPOT],
        most: 12 * 17,
    },
    Case {
        what: "turned",
        output: "640x480",
        show: |surface, _| surface.set_buffer_transform(Transform::Flipped90),
        damage: &[SPOT],
        most: 200,
    },
    Case {
        what: "a piece with half of it",
        output: "640x480",
        show: |_, view| {
            view.set_source(105., 40., 200., 150.);
            view.set_destination(200, 150);
        },
        damage: &[SPOT],
        most: 100,
    },
    Case {
        what: "a piece without it",
        output: "640x480",
        show: |_, view| {
            view.set_source(200., 40., 100., 150.);
            view.set_destination(100, 150);
        },
        damage: &[SPOT],
        most: 0,
    },
    // Each pixel across is one of the buffer, and each down is stretched: 28, and 1 on each side.
    Case {
        what: "stretched down",
        output: "640x480",
        show: |_, view| view.set_destination(400, 420),
        damage: &[SPOT],
        most: 12 * 32,
    },
    // 7.5 by 200, and 1 by 6 on each side.
    Case {
        what: "smaller across and larger down",
        output: "640x480",
        show: |_, view| {
            view.set_source(0., 70., 400., 40.);
            view.set_destination(300, 400);
        },
        damage: &[SPOT],
        most: 10 * 213,
    },
    // From the mipmaps, of which a texel is 16 of the buffer: 1.25 by 20, and 4 by 34 on each side.
    Case {
        what: "much smaller across",
        output: "640x480",
        show: |_, view| view.set_destination(50, 300),
        damage: &[SPOT],
        most: 11 * 90,
    },
    // 20 by 40, and 5 on each side.
    Case {
        what: "a piece made larger",
        output: "640x480",
        show: |_, view| {
            view.set_source(80., 60., 100., 75.);
            view.set_destination(200, 150);
        },
        damage: &[SPOT],
        most: 31 * 51,
    },
];

#[test]
fn a_change_costs_its_own_pixels_however_the_buffer_is_shown() {
    for Case { what, output, show, damage, most } in CASES {
        for (memory, of_child) in [(Memory::Ordinary, false), (Memory::Gpu, false), (Memory::Ordinary, true)] {
            let run = |exact: bool| {
                let desk = Desk::start(&[output]);
                let mut canvas = Canvas::new(&desk, memory, (400, 300));
                let window = window_at(&desk, &mut canvas.app, "app", (40., 40.), canvas.size, BLUE);
                let mut surface = window.surface.clone();
                if of_child {
                    let app = &canvas.app;
                    let child = app.surface();
                    app.subcompositor.get_subsurface(&child, &surface, &app.handle, ()).set_desync();
                    surface.commit();
                    surface = child;
                }
                let view = canvas.app.bind::<WpViewporter>().get_viewport(&surface, &canvas.app.handle, ());
                show(&surface, &view);
                canvas.commit(&surface, &[EVERYWHERE]);
                rest(&desk);
                let cost = desk.cost(|| {
                    if !damage.is_empty() {
                        canvas.change(SPOT, 0xffff_ffff);
                    }
                    canvas.commit(&surface, if exact { damage } else { &[EVERYWHERE] });
                    if !exact {
                        desk.control(&Command::DrawAfresh);
                    }
                    desk.frame();
                });
                (cost.damaged(), desk.capture(1))
            };
            let ((drawn, picture), (all, whole)) = (run(true), run(false));
            assert!(picture == whole, "{what}, {memory:?}, {of_child}");
            assert!(drawn <= most && most < all, "{what}, {memory:?}, {of_child}: {drawn} of {all}, not {most}");
        }
    }
}

/// Toolkits say "everything" with the largest numbers there are, also of a buffer that is turned or has a scale.
#[test]
fn everything_as_damage_of_the_surface_is_all_of_the_buffer() {
    for memory in [Memory::Ordinary, Memory::Gpu] {
        let desk = Desk::start(&["640x480"]);
        plain(&desk);
        let mut canvas = Canvas::new(&desk, memory, (400, 300));
        let window = window_at(&desk, &mut canvas.app, "app", (40., 40.), canvas.size, BLUE);
        for transform in TURNS {
            for scale in [1, 2] {
                window.surface.set_buffer_transform(transform);
                window.surface.set_buffer_scale(scale);
                let mut show = |color, surface_damage| {
                    canvas.change([0, 0, 400, 300], color);
                    if surface_damage {
                        window.surface.damage(0, 0, i32::MAX, i32::MAX);
                        canvas.commit_as_is(&window.surface);
                    } else {
                        canvas.commit(&window.surface, &[EVERYWHERE]);
                    }
                    desk.frame();
                    desk.capture(1)
                };
                let before = show(0xff00_ff00, false);
                let after = show(0xffff_0000, true);
                let count = |image: &Image, color| {
                    image.pixels.as_chunks::<4>().0.iter().filter(|pixel| **pixel == color).count()
                };
                let green = [0, 255, 0, 255];
                let size = 400 * 300 / (scale * scale) as usize;
                assert_eq!(count(&before, green), size, "{memory:?}, {transform:?} at {scale}");
                let left = (count(&after, green), count(&after, [255, 0, 0, 255]));
                assert_eq!(left, (0, size), "{memory:?}, {transform:?} at {scale}");
            }
        }
    }
}

/// Numbers that are the same in every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, end: i32) -> i32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % end as u64) as i32
    }

    fn rect(&mut self, (width, height): (i32, i32)) -> Rect {
        let (x, y) = (self.below(width), self.below(height));
        let most = if self.below(4) == 0 { 60 } else { 9 };
        [x, y, 1 + self.below(most.min(width - x)), 1 + self.below(most.min(height - y))]
    }
}

/// The same client on a desk, once with the damage it has, and once with all of it drawn anew for each picture that is
/// looked at.
struct Twin {
    desk: Desk,
    canvas: Canvas,
    child: Canvas,
    surfaces: [WlSurface; 2],
    view: WpViewport,
    place: WlSubsurface,
    /// Whether the small surface waits for the commits of the large one.
    waits: bool,
    /// Another app's, which can hide both.
    cover: WlSurface,
    covered: bool,
    view_of_desk: u32,
    /// The overview opens or closes, so the windows move and shrink or grow.
    moves: bool,
    exact: bool,
}

const SIZE: (i32, i32) = (192, 128);
const TURNS: [Transform; 8] = [
    Transform::Normal,
    Transform::_90,
    Transform::_180,
    Transform::_270,
    Transform::Flipped,
    Transform::Flipped90,
    Transform::Flipped180,
    Transform::Flipped270,
];

impl Twin {
    fn new((outputs, at, _): Screens, memory: Memory, exact: bool) -> Self {
        let desk = Desk::start(outputs);
        let mut canvas = Canvas::new(&desk, memory, SIZE);
        let window = window_at(&desk, &mut canvas.app, "app", at, SIZE, BLUE);
        let view = canvas.app.bind::<WpViewporter>().get_viewport(&window.surface, &canvas.app.handle, ());
        let child = canvas.app.surface();
        let place = canvas.app.subcompositor.get_subsurface(&child, &window.surface, &canvas.app.handle, ());
        place.set_position(20, 30);
        place.set_desync();
        let pixels = vec![0x6000_3060; 64 * 48];
        let mut child_canvas = Canvas { app: app(&desk), memory, size: (64, 48), pixels, opaque: false };
        std::mem::swap(&mut child_canvas.app, &mut canvas.app);
        child_canvas.commit(&child, &[EVERYWHERE]);
        std::mem::swap(&mut child_canvas.app, &mut canvas.app);
        canvas.commit(&window.surface, &[EVERYWHERE]);
        // Another app's window, through which it is seen.
        let over = &mut child_canvas.app;
        let glass = window_at(&desk, over, "over", (at.0 + 90., at.1 + 40.), (60, 60), 0x8000_4000);
        glass.xdg.set_window_geometry(0, 0, 60, 60);
        let cover = over.surface();
        let hides = over.subcompositor.get_subsurface(&cover, &glass.surface, &over.handle, ());
        hides.set_position(-400, -300);
        hides.set_desync();
        glass.surface.commit();
        rest(&desk);
        Self {
            desk,
            canvas,
            child: child_canvas,
            surfaces: [window.surface, child],
            view,
            place,
            waits: false,
            cover,
            covered: false,
            view_of_desk: 0,
            moves: false,
            exact,
        }
    }

    /// Some commits, with a frame to come after them. Whether they change nothing but pixels.
    fn step(&mut self, dice: &mut Dice) -> bool {
        let [root, child] = self.surfaces.clone();
        let mut calm = false;
        if self.moves && dice.below(4) == 0 {
            self.desk.advance(ms(1000));
            self.moves = false;
        }
        // What is around the picture changes now and then.
        let change = dice.below(16);
        match change {
            0 => root.set_buffer_transform(TURNS[dice.below(8) as usize]),
            1 => {
                // Buffers of 192x128 can be shown at 2, turned or not.
                root.set_buffer_scale(1 + dice.below(2));
            }
            2 => {
                let (width, height) = (100 + dice.below(80), 60 + dice.below(60));
                match dice.below(3) {
                    0 => self.view.set_destination(SIZE.0, height),
                    1 => self.view.set_destination(width / 6, SIZE.1),
                    _ => self.view.set_destination(width, height),
                }
            }
            3 => {
                let (x, y) = (dice.below(20), dice.below(20));
                self.view.set_source(f64::from(x) + 0.5, f64::from(y), 40., 30.);
                self.view.set_destination(120, 90);
            }
            4 => {
                self.view.set_source(-1., -1., -1., -1.);
                self.view.set_destination(-1, -1);
            }
            5 => self.child.opaque = !self.child.opaque,
            6 => {
                self.view_of_desk = 1 - self.view_of_desk;
                self.desk.control(&Command::Overview { view: self.view_of_desk });
                self.desk.advance(ms(dice.below(300) as u64));
                self.moves = true;
            }
            7 => {
                self.waits = !self.waits;
                if self.waits { self.place.set_sync() } else { self.place.set_desync() }
            }
            8 => {
                self.covered = !self.covered;
                if self.covered {
                    self.child.app.paint(&self.cover, (1000, 800), 0xff10_2030);
                } else {
                    self.cover.attach(None, 0, 0);
                }
                self.cover.commit();
                self.child.app.sync();
            }
            _ => calm = !self.moves,
        }
        // The overview makes room for a window that has another size.
        self.moves |= change < 9 && self.view_of_desk == 1;
        for _ in 0..1 + dice.below(3) {
            let of_child = dice.below(3) == 0;
            let canvas = if of_child { &mut self.child } else { &mut self.canvas };
            let count = dice.below(4) + if dice.below(10) == 0 { 30 } else { 0 };
            let rects: Vec<_> = (0..count).map(|_| dice.rect(canvas.size)).collect();
            for rect in &rects {
                let color = 0xff00_0000 | (dice.below(256) << 16 | dice.below(256) << 8 | dice.below(256)) as u32;
                canvas.change(*rect, color);
            }
            let of_surface = dice.below(12) == 0;
            calm &= count < 30 && !of_surface;
            let damage = match (self.exact, of_surface) {
                (true, true) => {
                    let surface = if of_child { &child } else { &root };
                    surface.damage(0, 0, i32::MAX, i32::MAX);
                    &[]
                }
                (true, false) => &rects[..],
                (false, _) => &[EVERYWHERE],
            };
            if of_child {
                // Its surface belongs to the client of the window.
                std::mem::swap(&mut self.child.app, &mut self.canvas.app);
                self.child.commit(&child, damage);
                std::mem::swap(&mut self.child.app, &mut self.canvas.app);
            } else {
                self.canvas.commit(&root, damage);
            }
        }
        calm
    }

    /// What its outputs show after the next frame, and the pixels that were drawn for it.
    fn images(&self) -> (Vec<Image>, u64) {
        if !self.exact {
            self.desk.control(&Command::DrawAfresh);
        }
        let from = self.desk.report().now;
        self.desk.frame();
        let report = self.desk.report();
        let drawn = report.frames.iter().filter(|frame| frame.drawn_at >= from).map(|frame| frame.damaged).sum();
        (report.outputs.iter().map(|output| self.desk.capture(output.number)).collect(), drawn)
    }
}

/// Outputs beside each other, where on them the window is, and the largest of their scales.
type Screens = (&'static [&'static str], (f64, f64), f64);

fn compare(memory: Memory, screens: &[Screens]) {
    for (seed, screens) in screens.iter().enumerate() {
        let mut dice = Dice(seed as u64 + 1);
        let [mut exact, mut whole] = [true, false].map(|exact| Twin::new(*screens, memory, exact));
        let (mut calm_steps, mut drawn) = (0, 0);
        for step in 0..80 {
            let seed = dice.0;
            let calm = [&mut exact, &mut whole].map(|twin| twin.step(&mut Dice(seed)))[0];
            dice.0 = dice.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let ((a, cost), (b, _)) = (exact.images(), whole.images());
            if calm {
                (calm_steps, drawn) = (calm_steps + 1, drawn + cost);
            }
            for (output, (a, b)) in a.iter().zip(&b).enumerate() {
                let pixels = a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0);
                let wrong = pixels.filter(|(a, b)| a != b).count();
                assert_eq!(wrong, 0, "pixels of {output} are wrong, {memory:?} on {screens:?}, step {step}");
            }
        }
        let window = f64::from(SIZE.0 * SIZE.1) * screens.2 * screens.2;
        assert!(calm_steps > 10, "{calm_steps}");
        let share = drawn as f64 / (window * f64::from(calm_steps));
        assert!(share < 0.1, "{memory:?} on {screens:?}: {share} of the window for each step");
    }
}

const PLACE: (f64, f64) = (30., 20.);
const FINE: [Screens; 2] = [(&["320x240"], PLACE, 1.), (&["480x360*2"], PLACE, 2.)];
const BETWEEN: [Screens; 2] = [(&["320x240*1.25"], PLACE, 1.25), (&["480x360*1.5"], PLACE, 1.5)];
/// The window is on both.
const SEVERAL: [Screens; 1] = [(&["320x240", "480x360*1.5"], (220., 20.), 1.5)];

#[test]
fn a_picture_drawn_in_pieces_is_the_whole_one() {
    compare(Memory::Ordinary, &FINE);
    compare(Memory::Gpu, &FINE);
}

#[test]
fn a_picture_drawn_in_pieces_is_the_whole_one_between_two_scales() {
    compare(Memory::Ordinary, &BETWEEN);
    compare(Memory::Gpu, &BETWEEN);
}

#[test]
fn a_picture_drawn_in_pieces_is_the_whole_one_on_two_outputs() {
    compare(Memory::Ordinary, &SEVERAL);
    compare(Memory::Gpu, &SEVERAL);
}
