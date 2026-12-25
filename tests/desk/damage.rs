//! A commit that changes a few pixels costs these and no others, and what is seen is the same as when all of it is drawn.

use std::{fs::File, io::Write, os::fd::AsFd};

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image, budget};
use rustix::fs::MemfdFlags;
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_output::Transform, wl_surface::WlSurface};
use wayland_protocols::wp::{
    linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1::Flags, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1},
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use crate::windows::{BLUE, app, client::App, ms, window_at};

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
        surface.attach(Some(&self.buffer()), 0, 0);
        damage.iter().for_each(|[x, y, width, height]| surface.damage_buffer(*x, *y, *width, *height));
        surface.commit();
        self.app.sync();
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

const CASES: [Case; 9] = [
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

/// The same client on a desk, once with the damage it has and once with everything.
struct Twin {
    desk: Desk,
    canvas: Canvas,
    child: Canvas,
    surfaces: [WlSurface; 2],
    view: WpViewport,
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
    fn new(output: &str, memory: Memory, exact: bool) -> Self {
        let desk = Desk::start(&[output]);
        let mut canvas = Canvas::new(&desk, memory, SIZE);
        let window = window_at(&desk, &mut canvas.app, "app", (30., 20.), SIZE, BLUE);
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
        window_at(&desk, &mut child_canvas.app, "over", (120., 60.), (60, 60), 0x8000_4000);
        rest(&desk);
        Self {
            desk,
            canvas,
            child: child_canvas,
            surfaces: [window.surface, child],
            view,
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
        match dice.below(16) {
            0 => root.set_buffer_transform(TURNS[dice.below(8) as usize]),
            1 => {
                // Buffers of 192x128 can be shown at 2, turned or not.
                root.set_buffer_scale(1 + dice.below(2));
            }
            2 => self.view.set_destination(100 + dice.below(80), 60 + dice.below(60)),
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
            _ => calm = !self.moves,
        }
        for _ in 0..1 + dice.below(3) {
            let of_child = dice.below(3) == 0;
            let canvas = if of_child { &mut self.child } else { &mut self.canvas };
            let count = dice.below(4) + if dice.below(10) == 0 { 30 } else { 0 };
            let rects: Vec<_> = (0..count).map(|_| dice.rect(canvas.size)).collect();
            for rect in &rects {
                let color = 0xff00_0000 | (dice.below(256) << 16 | dice.below(256) << 8 | dice.below(256)) as u32;
                canvas.change(*rect, color);
            }
            let damage = if self.exact { &rects[..] } else { &[EVERYWHERE] };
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

    fn image(&self) -> Image {
        self.desk.frame();
        self.desk.capture(1)
    }
}

fn compare(memory: Memory) {
    for (seed, output) in ["320x240", "320x240*1.25", "480x360*1.5", "480x360*2"].into_iter().enumerate() {
        let mut dice = Dice(seed as u64 + 1);
        let [mut exact, mut whole] = [true, false].map(|exact| Twin::new(output, memory, exact));
        let mut drawn = [0; 2];
        for step in 0..80 {
            let seed = dice.0;
            let calm = [&mut exact, &mut whole].map(|twin| twin.step(&mut Dice(seed)))[0];
            dice.0 = dice.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let (a, b) = (exact.image(), whole.image());
            if calm {
                for (drawn, twin) in drawn.iter_mut().zip([&exact, &whole]) {
                    *drawn += twin.desk.report().frames.last().map_or(0, |frame| frame.damaged);
                }
            }
            if a != b {
                let count = a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b);
                panic!(
                    "{memory:?} on {output}, step {step}: {} pixels are not what they are when all is drawn",
                    count.count()
                );
            }
        }
        let [exact, whole] = drawn;
        assert!(exact * 2 < whole, "{memory:?} on {output}: {exact} of {whole}");
    }
}

#[test]
fn a_picture_drawn_in_pieces_is_the_whole_one_from_ordinary_memory() {
    compare(Memory::Ordinary);
}

#[test]
fn a_picture_drawn_in_pieces_is_the_whole_one_from_the_gpu() {
    compare(Memory::Gpu);
}
