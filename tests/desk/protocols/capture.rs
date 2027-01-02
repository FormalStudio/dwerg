//! What programs that may see the screen are given of it.

use std::{
    fs::File,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::FileExt,
    },
    time::Duration,
};

use drm::{
    buffer::{Buffer as _, DrmFourcc},
    control::Device as _,
};
use dwerg_comp::control::{Command, Gpu};
use dwerg_test::{Desk, Image, budget};
use rustix::fs::MemfdFlags;
use wayland_client::{
    Proxy,
    protocol::{wl_buffer::WlBuffer, wl_shm::Format},
};
use wayland_protocols::{
    ext::{
        foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
        image_capture_source::v1::client::{
            ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
            ext_image_capture_source_v1::ExtImageCaptureSourceV1,
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        },
        image_copy_capture::v1::client::{
            ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
            ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
            ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        },
    },
    wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1::Flags, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

use super::cursor::{once, point, with_pointer};
use crate::{
    title_bars::barred,
    windows::{
        BLUE, GREEN, RED, app,
        client::{App, Made},
        ms, rgba, shell, window_at,
    },
    x11::client::x11_app,
};

const GLOBALS: [&str; 4] = [
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "ext_image_copy_capture_manager_v1",
    "zwlr_screencopy_manager_v1",
];

/// A buffer of a program, which it can read.
pub(crate) struct Buffer {
    file: File,
    pub(crate) buffer: WlBuffer,
    size: (u32, u32),
}

impl Buffer {
    pub(crate) fn new(app: &App, size: (u32, u32), format: Format) -> Self {
        let file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
        let (width, height) = (size.0 as i32, size.1 as i32);
        file.set_len(u64::from(size.0 * size.1 * 4)).unwrap();
        let pool = app.shm.create_pool(file.as_fd(), width * height * 4, &app.handle, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, format, &app.handle, ());
        Self { file, buffer, size }
    }

    pub(crate) fn image(&self) -> Image {
        let (width, height) = self.size;
        let mut pixels = vec![0; (width * height * 4) as usize];
        self.file.read_exact_at(&mut pixels, 0).unwrap();
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.swap(0, 2));
        Image { width, height, pixels }
    }
}

/// The numbers in what an object was told.
fn numbers(event: &str) -> Vec<i32> {
    event.split(|c: char| !c.is_ascii_digit()).filter_map(|number| number.parse().ok()).collect()
}

/// A program that follows something.
pub(crate) struct Stream {
    pub(crate) app: App,
    pub(crate) session: ExtImageCopyCaptureSessionV1,
    pub(crate) frame: Option<ExtImageCopyCaptureFrameV1>,
    buffer: Buffer,
}

impl Stream {
    pub(crate) fn new(app: App, source: &ExtImageCaptureSourceV1, options: Options) -> Self {
        let copies: ExtImageCopyCaptureManagerV1 = app.bind();
        let session = copies.create_session(source, options, &app.handle, ());
        Self::of_session(app, session)
    }

    /// Of the pointer by itself, on the first display.
    pub(crate) fn of_pointer(app: App) -> Self {
        let source = app.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&app.output(0), &app.handle, ());
        let copies: ExtImageCopyCaptureManagerV1 = app.bind();
        let pointer = copies.create_pointer_cursor_session(&source, &app.pointer, &app.handle, ());
        let session = pointer.get_capture_session(&app.handle, ());
        Self::of_session(app, session)
    }

    fn of_session(mut app: App, session: ExtImageCopyCaptureSessionV1) -> Self {
        app.sync();
        let size = Self::size(&app, &session);
        let buffer = Buffer::new(&app, size, Format::Xrgb8888);
        Self { app, session, frame: None, buffer }
    }

    pub(crate) fn output(desk: &Desk, options: Options) -> Self {
        Self::of_output(shell(desk), options)
    }

    pub(crate) fn of_output(app: App, options: Options) -> Self {
        let source = app.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&app.output(0), &app.handle, ());
        Self::new(app, &source, options)
    }

    pub(crate) fn image(&self) -> Image {
        self.buffer.image()
    }

    /// The shell takes a specific window for the Print tool.
    pub(crate) fn print_window(desk: &Desk, id: u32) -> Self {
        let app = shell(desk);
        let desktop = app.shell.as_ref().unwrap().get_desktop(&app.handle, ());
        let source = desktop.capture_window(id, &app.handle, ());
        Self::new(app, &source, Options::empty())
    }

    /// Of the first window in the list.
    fn window(desk: &Desk, options: Options) -> Self {
        let mut app = shell(desk);
        let source = window_source(&mut app);
        Self::new(app, &source, options)
    }

    fn size(app: &App, session: &ExtImageCopyCaptureSessionV1) -> (u32, u32) {
        let size = numbers(app.last(session, "BufferSize").unwrap());
        (size[0] as u32, size[1] as u32)
    }

    /// Asks for a picture, and says what the buffer lacks.
    pub(crate) fn ask(&mut self, old: Option<(i32, i32, i32, i32)>) {
        if let Some(before) = self.frame.take() {
            before.destroy();
        }
        let frame = self.session.create_frame(&self.app.handle, ());
        frame.attach_buffer(&self.buffer.buffer);
        let whole = (0, 0, self.buffer.size.0 as i32, self.buffer.size.1 as i32);
        let (x, y, width, height) = old.unwrap_or(whole);
        frame.damage_buffer(x, y, width, height);
        frame.capture();
        self.app.sync();
        self.frame = Some(frame);
    }

    /// The answer to what was asked for, if there is one by now.
    pub(crate) fn is_answered(&mut self) -> bool {
        self.app.sync();
        self.frame.as_ref().is_some_and(|frame| is_answered(&self.app, frame))
    }

    /// Whether the picture that was asked for comes within some frames.
    pub(crate) fn comes(&mut self, desk: &Desk) -> bool {
        let frame = self.frame.clone().unwrap();
        (0..20).any(|_| {
            desk.frame();
            self.app.sync();
            assert_eq!(self.app.last(&frame, "Failed"), None);
            let ready = self.app.last(&frame, "Ready").is_some();
            // The software renderer goes on by itself, and the clock of the test knows nothing of that.
            std::thread::sleep(Duration::from_millis(if ready { 0 } else { 2 }));
            ready
        })
    }

    pub(crate) fn next(&mut self, desk: &Desk) -> Image {
        self.ask(None);
        assert!(self.comes(desk));
        self.buffer.image()
    }

    /// What the last picture is said to have that the one before has not.
    fn changed(&self) -> Vec<i32> {
        numbers(self.app.last(self.frame.as_ref().unwrap(), "Damage").unwrap())
    }
}

pub(crate) fn window_source(app: &mut App) -> ExtImageCaptureSourceV1 {
    let list: ExtForeignToplevelListV1 = app.bind();
    app.sync();
    let Some(Made::Window(window)) = app.made(&list).into_iter().next() else { panic!("no window") };
    app.bind::<ExtForeignToplevelImageCaptureSourceManagerV1>().create_source(&window, &app.handle, ())
}

/// Without alpha, which a buffer of the format of a display does not have.
pub(crate) fn opaque(mut image: Image) -> Image {
    image.pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
    image
}

#[test]
fn a_picture_of_a_display_is_what_it_shows_and_the_next_one_comes_when_that_changes() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    let captured = |run: &mut dyn FnMut()| desk.cost(run).frames.iter().map(|frame| frame.captured).sum::<u64>();
    let nobody = captured(&mut || {
        other.paint(&window.surface, (80, 60), BLUE);
        window.surface.commit();
        other.sync();
        desk.frame();
    });
    budget!("protocols", "captures-for-nobody", nobody as f64);
    let mut stream = Stream::output(&desk, Options::empty());
    let mut image = None;
    assert_eq!(captured(&mut || image = Some(stream.next(&desk))), 1);
    let image = image.unwrap();
    assert!(opaque(image) == opaque(desk.capture(1)), "not the same picture");
    assert_eq!(stream.changed(), [0, 0, 640, 480]);

    stream.ask(Some((0, 0, 1, 1)));
    assert!(!stream.comes(&desk), "nothing is different");
    other.paint(&window.surface, (80, 60), GREEN);
    window.surface.commit();
    other.sync();
    assert!(stream.comes(&desk));
    assert!(opaque(stream.buffer.image()) == opaque(desk.capture(1)), "the old and the new do not fit");
    let changed = stream.changed();
    assert!(changed[2] <= 80 && changed[3] <= 60, "{changed:?}");
}

#[test]
fn the_pointer_is_in_a_picture_only_when_it_is_asked_for() {
    let desk = with_pointer(&["640x480"]);
    point(&desk, 100., 50.);
    once(&desk, 1, |image| image.bounds(rgba(RED)).is_some());
    let mut without = Stream::output(&desk, Options::empty());
    assert_eq!(without.next(&desk).bounds(rgba(RED)), None);
    let mut with = Stream::output(&desk, Options::PaintCursors);
    assert_eq!(opaque(with.next(&desk)).bounds(rgba(RED)), Some([98., 47., 8., 8.]));
    assert!(desk.capture(1).bounds(rgba(RED)).is_some(), "it stays on the display");
}

#[test]
fn the_pointer_is_a_stream_of_its_own() {
    let desk = with_pointer(&["1280x960*2"]);
    let mut other = app(&desk);
    window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    point(&desk, 20., 10.);
    once(&desk, 1, |image| image.bounds(rgba(RED)).is_some());
    let mut app = shell(&desk);
    let copies: ExtImageCopyCaptureManagerV1 = app.bind();
    let output = app.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&app.output(0), &app.handle, ());
    let window = window_source(&mut app);
    let over = |of: &ExtImageCaptureSourceV1| copies.create_pointer_cursor_session(of, &app.pointer, &app.handle, ());
    let (display, window) = (over(&output), over(&window));
    let session = display.get_capture_session(&app.handle, ());
    app.sync();
    desk.frame();
    app.sync();
    assert_eq!(numbers(app.last(&display, "Position").unwrap()), [40, 20]);
    assert_eq!(numbers(app.last(&display, "Hotspot").unwrap()), [2, 3]);
    assert_eq!(app.told(&window), [""; 0]);

    point(&desk, 110., 70.);
    desk.frame();
    app.sync();
    assert_eq!(numbers(app.last(&display, "Position").unwrap()), [220, 140]);
    assert_eq!(numbers(app.last(&window, "Position").unwrap()), [20, 40]);
    assert_eq!(Stream::size(&app, &session), (8, 8));
    let buffer = Buffer::new(&app, (8, 8), Format::Argb8888);
    let mut stream = Stream { app, session, frame: None, buffer };
    assert_eq!(stream.next(&desk).bounds(rgba(RED)), Some([0., 0., 8., 8.]));

    point(&desk, 20., 10.);
    desk.frame();
    stream.app.sync();
    assert!(stream.app.last(&window, "Leave").is_some());
    stream.ask(None);
    assert!(!stream.comes(&desk), "it moved and looks the same");
}

#[test]
fn a_pointer_whose_picture_is_gone_leaves_its_stream() {
    let desk = with_pointer(&["640x480"]);
    let mut other = app(&desk);
    window_at(&desk, &mut other, "app", (0., 0.), (300, 300), BLUE);
    point(&desk, 100., 50.);
    other.sync();
    let picture = other.surface();
    other.pointer.set_cursor(other.serial(&other.pointer), Some(&picture), 5, 5);
    other.paint(&picture, (10, 10), GREEN);
    picture.commit();
    other.sync();
    let mut app = shell(&desk);
    let output = app.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&app.output(0), &app.handle, ());
    let copies: ExtImageCopyCaptureManagerV1 = app.bind();
    let pointer = copies.create_pointer_cursor_session(&output, &app.pointer, &app.handle, ());
    app.sync();
    desk.frame();
    app.sync();
    assert_eq!(numbers(app.last(&pointer, "Position").unwrap()), [100, 50]);
    assert_eq!(app.last(&pointer, "Leave"), None);
    picture.destroy();
    other.sync();
    desk.frame();
    app.sync();
    assert!(app.last(&pointer, "Leave").is_some());
}

#[test]
fn a_window_is_shown_by_itself_and_goes_on_where_nobody_sees_it() {
    let desk = with_pointer(&["640x480"]);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    window_at(&desk, &mut other, "above", (120., 60.), (200, 200), GREEN);
    point(&desk, 105., 55.);
    once(&desk, 1, |image| image.bounds(rgba(RED)).is_some());
    let mut stream = Stream::window(&desk, Options::PaintCursors);
    let image = opaque(stream.next(&desk));
    assert_eq!((image.width, image.height), (80, 60));
    assert_eq!(image.bounds(rgba(GREEN)), None);
    assert_eq!(image.bounds(rgba(RED)), Some([3., 2., 8., 8.]));
    assert_eq!(image.at(79, 59), rgba(BLUE));

    window.toplevel.set_minimized();
    other.sync();
    desk.advance(ms(1000));
    let mut answers = 0;
    let mut callback = window.surface.frame(&other.handle, ());
    window.surface.commit();
    for _ in 0..50 {
        desk.advance(ms(10));
        other.sync();
        if other.last(&callback, "Done").is_some() {
            answers += 1;
            callback = window.surface.frame(&other.handle, ());
            other.paint(&window.surface, (80, 60), 0xff00_0000 | answers);
            window.surface.commit();
            other.sync();
        }
    }
    assert!((20..=35).contains(&answers), "{answers} in half a second");
    let image = opaque(stream.next(&desk));
    assert!(image.at(40, 30)[2] > 15, "it is an old picture");
    // Whoever films it sees it, so it is not told that nobody does. `suspended` is 9.
    for _ in 0..8 {
        desk.advance(ms(500));
        desk.frame();
        other.sync();
    }
    assert!(!other.last(&window.toplevel, "Configure ").unwrap().contains("9, 0, 0, 0"));

    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    other.sync();
    stream.app.sync();
    assert!(stream.app.last(&stream.session, "Stopped").is_some());
}

#[test]
fn a_window_is_shown_with_its_title_bar_and_the_pointer_on_that() {
    const FILL: u32 = 0xff22_2226;
    let desk = with_pointer(&["1280x960*2"]);
    let theme = desk.dir().join("theme");
    desk.control(&Command::Settings { toml: format!("appearance = {{ cursor = {theme:?}, style = \"dark\" }}") });
    let mut other = app(&desk);
    let _barred = barred(&desk, &mut other, "app", (100., 80.), (200, 104), BLUE);
    // Over its button.
    window_at(&desk, &mut other, "above", (250., 60.), (100, 100), GREEN);
    point(&desk, 120., 90.);
    once(&desk, 1, |image| image.bounds(rgba(RED)).is_some());
    let mut stream = Stream::window(&desk, Options::PaintCursors);
    let image = opaque(stream.next(&desk));
    assert_eq!((image.width, image.height), (400, 300));
    assert_eq!(image.bounds(rgba(FILL)), Some([0., 0., 400., 92.]));
    assert_eq!(image.bounds(rgba(BLUE)), Some([0., 92., 400., 208.]));
    assert_eq!((image.bounds(rgba(GREEN)), image.bounds(rgba(RED))), (None, Some([38., 17., 8., 8.])));
    // The circle of its button, beside the icon.
    assert_ne!(image.at(336, 46), rgba(FILL));
    point(&desk, 110., 140.);
    assert_eq!(opaque(stream.next(&desk)).bounds(rgba(RED)), Some([18., 117., 8., 8.]));

    // In the overview the bar is over the part of the app too, and as much smaller as that is.
    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(1000));
    let report = desk.report();
    let frame = report.frames.iter().rfind(|frame| !frame.places.is_empty()).unwrap();
    let [left, top, width, _] = frame.places.iter().find(|(id, _)| *id == 1).unwrap().1;
    let scale = width / 200.;
    point(&desk, left + 20. * scale, top - 26. * scale);
    let [x, y, ..] = opaque(stream.next(&desk)).bounds(rgba(RED)).unwrap();
    assert!((x - 38.).abs() <= 2. && (y - 37.).abs() <= 2., "{x}, {y}");
}

/// X11 has the points of the larger scale on both displays.
#[test]
fn an_x11_window_is_shown_with_its_title_bar_in_the_pixels_of_its_display() {
    for (outputs, scale) in [(["1280x960*2", "640x480"], 2), (["640x480", "1280x960*2"], 1)] {
        let desk = Desk::start(&outputs);
        let x11 = x11_app(&desk);
        x11.show(x11.titled("app", (0, 0, 400, 208), BLUE));
        desk.until("it is there", |report| !report.windows.is_empty());
        desk.advance(ms(1000));
        let image = opaque(Stream::window(&desk, Options::empty()).next(&desk));
        assert_eq!((image.width, image.height), (200 * scale, 150 * scale), "{outputs:?}");
        let [top, width, height] = [46 * scale, 200 * scale, 104 * scale].map(f64::from);
        assert_eq!(image.bounds(rgba(BLUE)), Some([0., top, width, height]), "{outputs:?}");
    }
}

#[test]
fn a_window_of_another_size_is_asked_for_with_another_buffer() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    let mut stream = Stream::window(&desk, Options::empty());
    stream.next(&desk);
    stream.ask(None);
    other.paint(&window.surface, (120, 60), BLUE);
    window.surface.commit();
    other.sync();
    desk.frame();
    stream.app.sync();
    assert_eq!(Stream::size(&stream.app, &stream.session), (120, 60));
    let failed = stream.app.last(stream.frame.as_ref().unwrap(), "Failed").unwrap();
    assert!(failed.contains("BufferConstraints"), "{failed}");
    stream.buffer = Buffer::new(&stream.app, (120, 60), Format::Argb8888);
    assert_eq!(stream.next(&desk).bounds(rgba(BLUE)), Some([0., 0., 120., 60.]));
}

pub(crate) fn is_answered(app: &App, frame: &impl Proxy) -> bool {
    app.last(frame, "Failed").or(app.last(frame, "Ready")).is_some()
}

#[test]
fn a_locked_screen_gives_nothing_away() {
    let desk = with_pointer(&["640x480"]);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (0., 0.), (80, 60), BLUE);
    point(&desk, 20., 10.);
    let mut streams = [Stream::output(&desk, Options::empty()), Stream::window(&desk, Options::empty())];
    streams.iter_mut().for_each(|stream| _ = stream.next(&desk));
    let app = &streams[0].app;
    let output = app.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&app.output(0), &app.handle, ());
    let pointer = app.bind::<ExtImageCopyCaptureManagerV1>();
    let pointer = pointer.create_pointer_cursor_session(&output, &app.pointer, &app.handle, ());
    streams[0].app.sync();
    once(&desk, 1, |image| image.bounds(rgba(RED)).is_some());

    desk.control(&Command::Lock(true));
    streams[0].app.sync();
    assert!(streams[0].app.last(&pointer, "Leave").is_some());
    streams[0].app.forget();
    other.paint(&window.surface, (80, 60), GREEN);
    window.surface.commit();
    other.sync();
    point(&desk, 40., 10.);
    let frame = old_frame(&streams[0].app, 0);
    frame.copy(&streams[0].buffer.buffer);
    let drawn = desk.cost(|| {
        for stream in &mut streams {
            stream.ask(None);
            desk.frame();
            stream.app.sync();
            assert!(!is_answered(&stream.app, stream.frame.as_ref().unwrap()), "a recorder that is refused asks again");
        }
    });
    assert_eq!(drawn.frames.iter().map(|frame| frame.captured).sum::<u64>(), 0);
    assert!(!is_answered(&streams[0].app, &frame));
    assert_eq!(streams[0].app.told(&pointer), [""; 0]);

    // Those that wait have the first picture after it, without asking again.
    desk.control(&Command::Lock(false));
    assert!(streams.iter_mut().all(|stream| stream.comes(&desk)));
    assert!(streams[1].buffer.image().bounds(rgba(GREEN)).is_some());
    assert!(streams[0].app.last(&frame, "Ready").is_some());
}

#[test]
fn a_picture_that_is_being_copied_when_the_lock_comes_is_not_given() {
    let desk = Desk::start(&["640x480"]);
    let mut stream = Stream::output(&desk, Options::empty());
    desk.control(&Command::HoldCopies(true));
    desk.control(&Command::Reset);
    stream.ask(None);
    assert!((0..20).any(|_| {
        desk.frame();
        desk.report().frames.iter().any(|frame| frame.captured > 0)
    }));
    stream.app.sync();
    let frame = stream.frame.clone().unwrap();
    assert!(!is_answered(&stream.app, &frame));
    desk.control(&Command::Lock(true));
    desk.control(&Command::HoldCopies(false));
    stream.app.sync();
    assert!(stream.app.last(&frame, "Failed").is_some());
    assert_eq!(stream.app.last(&frame, "Ready"), None);
}

#[test]
fn nobody_else_is_told_that_the_screen_can_be_seen() {
    let desk = Desk::start(&["640x480"]);
    let (shell, app) = (shell(&desk), app(&desk));
    assert!(GLOBALS.into_iter().all(|global| shell.sees(global)));
    assert!(!GLOBALS.into_iter().any(|global| app.sees(global)));
}

/// Of the protocol that came before.
pub(crate) fn old_frame(app: &App, overlay: i32) -> ZwlrScreencopyFrameV1 {
    app.bind::<ZwlrScreencopyManagerV1>().capture_output(overlay, &app.output(0), &app.handle, ())
}

pub(crate) fn screencopy(desk: &Desk, size: (u32, u32)) -> Image {
    let mut app = shell(desk);
    let frame = old_frame(&app, 1);
    app.sync();
    let buffer = Buffer::new(&app, size, Format::Xrgb8888);
    frame.copy(&buffer.buffer);
    assert!(ready(desk, &mut app, &frame));
    opaque(buffer.image())
}

fn ready(desk: &Desk, app: &mut App, frame: &ZwlrScreencopyFrameV1) -> bool {
    (0..20).any(|_| {
        desk.frame();
        app.sync();
        assert_eq!(app.last(frame, "Failed"), None);
        std::thread::sleep(Duration::from_millis(2));
        app.last(frame, "Ready").is_some()
    })
}

#[test]
fn a_recorder_of_the_older_kind_gets_a_piece_and_then_what_changes() {
    let desk = Desk::start(&["1280x960*2"]);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    let mut app = shell(&desk);
    let manager: ZwlrScreencopyManagerV1 = app.bind();
    let piece = |app: &App| manager.capture_output_region(0, &app.output(0), 110, 0, 1000, 70, &app.handle, ());
    let come = |app: &mut App, frame: &ZwlrScreencopyFrameV1| ready(&desk, app, frame);
    let frame = piece(&app);
    app.sync();
    assert_eq!(numbers(app.last(&frame, "Buffer {").unwrap())[..], [8888, 1060, 140, 4240]);
    assert!(app.last(&frame, "BufferDone").is_some());
    let buffer = Buffer::new(&app, (1060, 140), Format::Xrgb8888);
    frame.copy(&buffer.buffer);
    assert!(come(&mut app, &frame));
    assert_eq!(opaque(buffer.image()).bounds(rgba(BLUE)), Some([0., 100., 140., 40.]));
    assert_eq!(app.last(&frame, "Damage"), None);

    let first = piece(&app);
    first.copy_with_damage(&buffer.buffer);
    assert!(come(&mut app, &first), "it was told of nothing so far");
    let next = piece(&app);
    next.copy_with_damage(&buffer.buffer);
    assert!(!come(&mut app, &next));
    other.paint(&window.surface, (80, 60), GREEN);
    window.surface.commit();
    other.sync();
    assert!(come(&mut app, &next));
    assert_eq!(numbers(app.last(&next, "Damage").unwrap()), [0, 100, 140, 40]);
    assert_eq!(opaque(buffer.image()).bounds(rgba(GREEN)), Some([0., 100., 140., 40.]));

    let nothing = manager.capture_output_region(0, &app.output(0), 700, 0, 10, 10, &app.handle, ());
    app.sync();
    assert!(app.last(&nothing, "Failed").is_some());
    let frame = piece(&app);
    frame.copy(&Buffer::new(&app, (10, 10), Format::Xrgb8888).buffer);
    assert_eq!(app.error(), ("zwlr_screencopy_frame_v1".into(), 1));
}

/// The older protocol does not say how a picture is turned, and its programs turn what they get as the display says it is.
#[test]
fn a_recorder_of_the_older_kind_gets_a_turned_display_as_its_panel_has_it() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Settings {
        toml: "windows.round-corners = false\n[[display]]\nmodel = 'Headless 1'\ntransform = '90'".into(),
    });
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    let mut upright = Stream::output(&desk, Options::empty());
    let picture = opaque(upright.next(&desk));
    assert_eq!((picture.width, picture.height), (480, 640));
    assert!(picture == opaque(desk.capture(1)) && picture.bounds(rgba(BLUE)) == Some([100., 50., 80., 60.]));
    assert_eq!(upright.changed(), [0, 0, 480, 640]);

    let mut app = shell(&desk);
    let manager: ZwlrScreencopyManagerV1 = app.bind();
    let take = |app: &mut App, frame: &ZwlrScreencopyFrameV1, size: (u32, u32), damaged: &mut dyn FnMut()| {
        app.sync();
        let said = numbers(app.last(frame, "Buffer {").unwrap());
        assert_eq!(said[1..3], [size.0 as i32, size.1 as i32]);
        let buffer = Buffer::new(app, size, Format::Xrgb8888);
        frame.copy_with_damage(&buffer.buffer);
        app.sync();
        damaged();
        let is_there = (0..20).any(|_| {
            desk.frame();
            app.sync();
            std::thread::sleep(Duration::from_millis(2));
            app.last(frame, "Ready").is_some()
        });
        assert!(is_there);
        opaque(buffer.image())
    };
    let whole_display = |app: &App| manager.capture_output(0, &app.output(0), &app.handle, ());
    // What is 100 from the left is that far from the lower edge, and what is 50 from the upper one is that from the left.
    let whole = whole_display(&app);
    let panel = take(&mut app, &whole, (640, 480), &mut || {});
    assert_eq!(panel.bounds(rgba(BLUE)), Some([50., 300., 60., 80.]));
    let next = whole_display(&app);
    let panel = take(&mut app, &next, (640, 480), &mut || {
        other.paint(&window.surface, (80, 60), GREEN);
        window.surface.commit();
        other.sync();
    });
    assert_eq!(panel.bounds(rgba(GREEN)), Some([50., 300., 60., 80.]));
    assert_eq!(numbers(app.last(&next, "Damage").unwrap()), [50, 300, 60, 80]);
    // A piece of the window's upper left corner.
    let piece = manager.capture_output_region(0, &app.output(0), 90, 30, 100, 40, &app.handle, ());
    let panel = take(&mut app, &piece, (40, 100), &mut || {
        other.paint(&window.surface, (80, 60), BLUE);
        window.surface.commit();
        other.sync();
    });
    assert_eq!(panel.bounds(rgba(BLUE)), Some([20., 10., 20., 80.]));
}

/// One that asks for more than there is, or leaves in the middle, costs nobody else anything.
#[test]
fn a_program_that_captures_without_an_end_is_refused() {
    let mut desk = Desk::start(&["640x480"]);
    let mut greedy = shell(&desk);
    let source =
        greedy.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&greedy.output(0), &greedy.handle, ());
    let copies: ExtImageCopyCaptureManagerV1 = greedy.bind();
    let sessions: Vec<_> =
        (0..70).map(|_| copies.create_session(&source, Options::empty(), &greedy.handle, ())).collect();
    greedy.sync();
    let stopped = |session: &&ExtImageCopyCaptureSessionV1| greedy.last(*session, "Stopped").is_some();
    assert_eq!(sessions.iter().filter(stopped).count(), 6);
    let buffer = Buffer::new(&greedy, (640, 480), Format::Xrgb8888);
    for session in &sessions[..10] {
        let frame = session.create_frame(&greedy.handle, ());
        frame.attach_buffer(&buffer.buffer);
        frame.damage_buffer(i32::MAX, i32::MAX, i32::MAX, i32::MAX);
        frame.capture();
    }
    buffer.file.set_len(0).unwrap();
    greedy.flush();
    desk.frame();
    drop(greedy);
    desk.frame();
    assert!(desk.is_alive());
    assert!(Stream::output(&desk, Options::empty()).comes_first(&desk));
}

/// The older protocol has no stream that could be counted: one manager asks as often as it likes.
#[test]
fn a_program_that_asks_for_a_hundred_pictures_at_once_gets_some() {
    let desk = Desk::start(&["640x480"]);
    let (mut greedy, mut other) = (shell(&desk), Stream::output(&desk, Options::empty()));
    let manager: ZwlrScreencopyManagerV1 = greedy.bind();
    let buffer = Buffer::new(&greedy, (640, 480), Format::Xrgb8888);
    let frames: Vec<_> = (0..100)
        .map(|_| {
            let frame = manager.capture_output(0, &greedy.output(0), &greedy.handle, ());
            frame.copy(&buffer.buffer);
            frame
        })
        .collect();
    greedy.sync();
    let count = |app: &App, what: &str| frames.iter().filter(|frame| app.last(*frame, what).is_some()).count();
    assert_eq!(count(&greedy, "Failed"), 84, "at once");
    assert!(other.comes_first(&desk), "nobody else is refused");
    for _ in 0..20 {
        desk.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
    greedy.sync();
    assert_eq!([count(&greedy, "Ready"), count(&greedy, "Failed")], [16, 84]);
    // They are answered, so there is room again.
    let next = manager.capture_output(0, &greedy.output(0), &greedy.handle, ());
    next.copy(&buffer.buffer);
    greedy.sync();
    assert_eq!(greedy.last(&next, "Failed"), None);
}

#[test]
fn a_stream_ends_with_its_display() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = shell(&desk);
    let source = app.bind::<ExtOutputImageCaptureSourceManagerV1>().create_source(&app.output(1), &app.handle, ());
    app.sync();
    let mut stream = Stream::new(app, &source, Options::empty());
    stream.next(&desk);
    stream.ask(None);
    desk.control(&Command::Disconnect { output: 2 });
    stream.app.sync();
    assert!(stream.app.last(&stream.session, "Stopped").is_some());
    assert!(stream.app.last(stream.frame.as_ref().unwrap(), "Failed").is_some());
}

impl Stream {
    fn comes_first(&mut self, desk: &Desk) -> bool {
        self.ask(None);
        self.comes(desk)
    }
}

/// A card node, the only kind that makes buffers without the driver's own library.
struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl drm::Device for Card {}
impl drm::control::Device for Card {}

/// A device that is there with its number, or none outside `dev/vm`.
pub fn card() -> Option<(File, u64)> {
    let open = |number| File::options().read(true).write(true).open(format!("/dev/dri/card{number}"));
    let card = (0..64).find_map(|number| open(number).ok());
    if card.is_none() {
        assert!(std::env::var_os("DWERG_DEVICE").is_none(), "no device");
        eprintln!("not tested: no device");
    }
    card.map(|card| {
        let node = rustix::fs::fstat(&card).unwrap().st_rdev;
        (card, node)
    })
}

/// Has the desk draw on this device.
pub fn draw_on(desk: &Desk, node: u64) {
    draw_with(desk, node, vec![0]);
}

/// The same with these layouts.
pub fn draw_with(desk: &Desk, node: u64, modifiers: Vec<u64>) {
    let codes = [DrmFourcc::Argb8888, DrmFourcc::Xrgb8888].map(|code| code as u32).to_vec();
    let gpu = Gpu { node, integrated: true, codes, drawn: modifiers.clone(), modifiers };
    desk.control(&Command::Gpus { gpus: vec![gpu], plane: None });
}

/// With a DRM device only, which `dev/vm` has.
#[test]
fn a_recorder_gets_its_pictures_in_a_buffer_of_the_gpu() {
    let Some((card, node)) = card() else { return };
    let card = Card(card);
    let desk = Desk::start(&["640x480"]);
    draw_on(&desk, node);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    desk.frame();
    let mut stream = Stream::output(&desk, Options::empty());
    let said = stream.app.told(&stream.session);
    assert!(said.iter().any(|event| event.starts_with("DmabufDevice")), "{said:?}");
    assert!(said.iter().any(|event| event.starts_with("DmabufFormat")), "{said:?}");

    let size = stream.buffer.size;
    let mut dumb = card.create_dumb_buffer(size, DrmFourcc::Argb8888, 32).unwrap();
    let fd = card.buffer_to_prime_fd(dumb.handle(), drm::CLOEXEC | drm::RDWR).unwrap();
    let app = &stream.app;
    let params = app.bind::<ZwpLinuxDmabufV1>().create_params(&app.handle, ());
    params.add(fd.as_fd(), 0, 0, dumb.pitch(), 0, 0);
    let code = DrmFourcc::Argb8888 as u32;
    stream.buffer.buffer = params.create_immed(size.0 as i32, size.1 as i32, code, Flags::empty(), &app.handle, ());
    let mut image = || {
        let pitch = dumb.pitch() as usize;
        let mapped = card.map_dumb_buffer(&mut dumb).unwrap();
        let rows = mapped.chunks_exact(pitch).take(size.1 as usize);
        let mut pixels: Vec<_> = rows.flat_map(|row| row[..size.0 as usize * 4].to_vec()).collect();
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.swap(0, 2));
        opaque(Image { width: size.0, height: size.1, pixels })
    };
    stream.ask(None);
    assert!(stream.comes(&desk));
    assert!(image() == opaque(desk.capture(1)), "not the same picture");

    stream.ask(Some((0, 0, 1, 1)));
    other.paint(&window.surface, (80, 60), GREEN);
    window.surface.commit();
    other.sync();
    assert!(stream.comes(&desk));
    assert!(image() == opaque(desk.capture(1)), "the old and the new do not fit");
}

#[test]
fn a_picture_of_a_display_that_is_off_is_refused() {
    let desk = Desk::start(&["640x480"]);
    let mut stream = Stream::output(&desk, Options::empty());
    stream.next(&desk);
    // One that waits for a change, and one that is asked for later.
    stream.ask(Some((0, 0, 1, 1)));
    desk.control(&Command::Power { output: 1, on: false });
    let refused = |stream: &mut Stream| {
        desk.advance(ms(20));
        stream.app.sync();
        stream.app.last(stream.frame.as_ref().unwrap(), "Failed").is_some()
    };
    assert!(refused(&mut stream));
    stream.ask(None);
    assert!(refused(&mut stream));
    let mut other = app(&desk);
    window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    desk.control(&Command::Power { output: 1, on: true });
    assert_eq!(stream.next(&desk).at(140, 80)[..3], rgba(BLUE)[..3]);
}

#[test]
fn a_display_that_comes_and_stays_dark_gives_no_picture() {
    let desk = Desk::start(&[]);
    desk.control(&Command::PowerNew(false));
    desk.control(&Command::Connect { output: "640x480".into() });
    let mut stream = Stream::output(&desk, Options::empty());
    stream.ask(None);
    desk.advance(ms(20));
    stream.app.sync();
    assert!(stream.app.last(stream.frame.as_ref().unwrap(), "Failed").is_some());
}

/// A call in which a window is shared does not freeze when the screens go off.
#[test]
fn a_window_that_is_followed_goes_on_while_its_display_is_off() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    let window = window_at(&desk, &mut other, "app", (100., 50.), (80, 60), BLUE);
    let mut stream = Stream::window(&desk, Options::empty());
    stream.next(&desk);
    desk.control(&Command::Power { output: 1, on: false });
    for color in [GREEN, RED, BLUE] {
        stream.ask(Some((0, 0, 1, 1)));
        desk.advance(ms(100));
        stream.app.sync();
        assert!(stream.app.last(stream.frame.as_ref().unwrap(), "Ready").is_none(), "nothing is different");
        other.paint(&window.surface, (80, 60), color);
        window.surface.commit();
        other.sync();
        assert!(stream.comes(&desk));
        assert_eq!(stream.buffer.image().at(40, 30)[..3], rgba(color)[..3]);
    }
}
