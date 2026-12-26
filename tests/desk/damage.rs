//! A commit that changes a few pixels costs these and no others, and what is seen is the same as when all of it is drawn.

use std::{fs::File, io::Write, os::fd::AsFd};

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image, budget};
use rustix::fs::MemfdFlags;
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_output::Transform, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
};
use wayland_protocols::wp::{
    linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1::Flags, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1},
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use crate::windows::{BLUE, app, client::App, ms, plain, window_at};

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
        surface.attach(Some(&self.buffer()), 0, 0);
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
