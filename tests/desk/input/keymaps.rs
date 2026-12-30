//! What the layout of a program may cost the others: its size, how long it takes to compile, and what apps are given of it.

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::Write as _,
    os::fd::{AsFd as _, OwnedFd},
    path::PathBuf,
    sync::mpsc::Sender,
    time::Instant,
};

use dwerg_comp::ClockKind;
use dwerg_test::{DeskOptions, probe::children};
use rustix::fs::{CWD, FileType, MemfdFlags, Mode, fstat, memfd_create, mknodat};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{
        wl_keyboard::{Event, KeymapFormat, WlKeyboard},
        wl_seat::WlSeat,
    },
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

use super::{
    typed::{focused, told},
    *,
};
use crate::{
    a11y::typed_by,
    windows::{BLUE, RED, app, client::App, client::Heard, shell, window_at},
};

/// The most bytes of a layout, with the zero at its end.
const MOST: usize = 256 * 1024;

/// `no_keymap`, the one error of the protocol.
const REFUSED: (&str, u32) = ("zwp_virtual_keyboard_v1", 0);

/// A layout with one key that types this symbol, and more in its types.
fn layout(symbol: &str, types: &str) -> String {
    format!(
        "xkb_keymap {{ xkb_keycodes {{ <K> = 38; }}; xkb_types {{ include \"complete\" {types} }}; \
         xkb_compat {{ include \"complete\" }}; xkb_symbols {{ key <K> {{ [ {symbol} ] }}; }}; }};"
    )
}

fn file(text: &str) -> File {
    let mut file = File::from(memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
    file.write_all(text.as_bytes()).unwrap();
    file.write_all(&[0]).unwrap();
    file
}

/// Gives a keyboard a layout and does not wait for anything.
fn gives(keyboard: &ZwpVirtualKeyboardV1, text: &str) {
    keyboard.keymap(KeymapFormat::XkbV1 as u32, file(text).as_fd(), text.len() as u32 + 1);
}

fn keyboard(program: &App) -> ZwpVirtualKeyboardV1 {
    let manager: ZwpVirtualKeyboardManagerV1 = program.bind();
    manager.create_virtual_keyboard(&program.seat, &program.handle, ())
}

fn taps(keyboard: &ZwpVirtualKeyboardV1) {
    taps_of(keyboard, A);
}

fn taps_of(keyboard: &ZwpVirtualKeyboardV1, key: u32) {
    keyboard.key(0, key, 1);
    keyboard.key(0, key, 0);
}

/// Opens a window and sees to it that it is shown.
fn draws(desk: &Desk, name: &str, color: u32) {
    let before = desk.capture(1);
    let mut other = app(desk);
    let _window = window_at(desk, &mut other, name, (320., 100.), (200, 200), color);
    desk.frame();
    assert_ne!(desk.capture(1), before);
}

fn is_refused(program: &mut App) {
    let (interface, code) = program.error();
    assert_eq!((interface.as_str(), code), REFUSED);
}

#[test]
fn a_layout_over_the_bound_is_refused_and_one_at_the_bound_types() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let text = layout("U1F600", "");
    let at_bound = format!("{text}{}", " ".repeat(MOST - 1 - text.len()));

    let mut program = shell(&desk);
    gives(&keyboard(&program), &format!("{at_bound} "));
    is_refused(&mut program);
    // Its file is far shorter than that.
    let mut program = shell(&desk);
    keyboard(&program).keymap(KeymapFormat::XkbV1 as u32, file(&text).as_fd(), u32::MAX);
    is_refused(&mut program);
    // As long as it may be, and most of it is not there.
    let mut program = shell(&desk);
    keyboard(&program).keymap(KeymapFormat::XkbV1 as u32, file(&text).as_fd(), MOST as u32);
    program.sync();
    desk.settle();

    let mut program = shell(&desk);
    let keyboard = keyboard(&program);
    gives(&keyboard, &at_bound);
    taps(&keyboard);
    program.sync();
    desk.settle();
    app.sync();
    assert_eq!(typed(), "😀");
    draws(&desk, "other", RED);
}

#[test]
fn what_a_program_does_after_it_gave_a_layout_waits_for_that() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let mut program = shell(&desk);
    let keyboard = keyboard(&program);
    for symbol in ["U1F600", "z", "eacute"] {
        gives(&keyboard, &layout(symbol, ""));
        taps(&keyboard);
    }
    // One that does not compile changes nothing.
    gives(&keyboard, "xkb_keymap {");
    taps(&keyboard);
    keyboard.destroy();
    program.sync();
    drop(program);
    desk.settle();
    press(&desk, &[A]);
    app.sync();
    assert_eq!(typed(), "😀zééa");
}

/// A pipe that a layout can include. It is not compiled before somebody writes to that.
struct Gate(PathBuf);

impl Gate {
    fn new(desk: &Desk, name: &str) -> Self {
        let path = desk.dir().join(name);
        mknodat(CWD, &path, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        Self(path)
    }

    fn layout(&self) -> String {
        layout("z", &format!("include \"{}\"", self.0.display()))
    }

    /// The layout has an end, and is none, so the keyboard keeps the one it had.
    fn open(&self) {
        drop(OpenOptions::new().write(true).open(&self.0).unwrap());
    }
}

/// The processes and threads of the compositor that are there for a layout.
fn compilers(desk: &Desk) -> usize {
    let is_for_one = |pid: &u32| fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap().contains("--dwerg-layout");
    let threads = fs::read_dir(format!("/proc/{}/task", desk.pid())).unwrap();
    let names = threads.filter_map(|thread| fs::read_to_string(thread.unwrap().path().join("comm")).ok());
    children(desk.pid()).iter().filter(|pid| is_for_one(pid)).count() + names.filter(|name| name == "keymap\n").count()
}

/// One that types by the layout of the user.
fn seats_keyboard(program: &App) -> ZwpVirtualKeyboardV1 {
    let keyboard = keyboard(program);
    keyboard.keymap(KeymapFormat::NoKeymap as u32, file("").as_fd(), 1);
    keyboard
}

#[test]
fn a_layout_that_is_not_ready_in_time_is_refused_and_leaves_nothing_behind() {
    let desk = Desk::start(&["640x480"]);
    let gate = Gate::new(&desk, "gate");
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    for _ in 0..3 {
        let mut hangs = shell(&desk);
        let hung = keyboard(&hangs);
        gives(&hung, &gate.layout());
        taps(&hung);
        hangs.sync();
        // One whose keyboard is gone hears of no error and is ended all the same.
        let mut gone = shell(&desk);
        let hung = keyboard(&gone);
        gives(&hung, &gate.layout());
        hung.destroy();
        gone.sync();
        desk.advance(ms(1900));
        assert!(compilers(&desk) > 0);
        press(&desk, &[A]);
        app.sync();
        assert_eq!(typed(), "a", "the user types meanwhile");
        hangs.sync();
        gone.sync();
        desk.advance(ms(200));
        is_refused(&mut hangs);
        assert!(gone.is_dead());
    }
    desk.settle();
    assert_eq!(compilers(&desk), 0);
    app.sync();
    assert_eq!(typed(), "");
}

#[test]
fn a_program_whose_layouts_never_end_holds_up_no_other() {
    let desk = Desk::start(&["640x480"]);
    let gate = Gate::new(&desk, "gate");
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let mut hangs = shell(&desk);
    for _ in 0..8 {
        gives(&keyboard(&hangs), &gate.layout());
    }
    hangs.sync();
    let mut program = shell(&desk);
    let types = keyboard(&program);
    gives(&types, &layout("U1F600", ""));
    taps(&types);
    program.sync();
    desk.settle();
    app.sync();
    assert_eq!(typed(), "😀");
    draws(&desk, "other", BLUE);
    hangs.sync();
}

/// Each of them keeps a file open in the compositor.
#[test]
fn the_layouts_that_wait_have_a_limit_for_each_program_and_for_all() {
    let desk = Desk::start(&["640x480"]);
    let gate = Gate::new(&desk, "gate");
    let waits = |program: &mut App, layouts: usize| {
        let keyboard = keyboard(program);
        for _ in 0..=layouts {
            gives(&keyboard, &gate.layout());
            program.push();
        }
    };
    let mut greedy = shell(&desk);
    waits(&mut greedy, 65);
    is_refused(&mut greedy);

    let mut many: Vec<_> = (0..4).map(|_| shell(&desk)).collect();
    for program in &mut many {
        waits(program, 63);
        program.sync();
    }
    let mut modest = shell(&desk);
    waits(&mut modest, 5);
    modest.sync();
    assert_eq!(many.iter_mut().map(App::is_dead).filter(|is_dead| *is_dead).count(), 1);
    modest.sync();
}

#[test]
fn a_program_types_with_several_keyboards_in_the_order_it_does() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let mut program = shell(&desk);
    let [first, second, third] = [keyboard(&program), seats_keyboard(&program), keyboard(&program)];
    gives(&third, &layout("z", ""));
    program.sync();
    desk.settle();
    gives(&first, &layout("U1F600", ""));
    for keyboard in [&first, &second, &third, &second] {
        taps(keyboard);
    }
    program.sync();
    desk.settle();
    app.sync();
    assert_eq!(typed(), "😀aza");
}

#[test]
fn nothing_is_typed_after_an_error() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let mut program = shell(&desk);
    let keyboard = keyboard(&program);
    gives(&keyboard, &layout("z", ""));
    keyboard.keymap(KeymapFormat::XkbV1 as u32, file("").as_fd(), MOST as u32 + 1);
    taps(&keyboard);
    program.flush();
    desk.settle();
    is_refused(&mut program);
    desk.settle();
    app.sync();
    assert_eq!(typed(), "");
}

/// One that ends without destroying its keyboard has failed, and nobody waits for its layouts.
#[test]
fn nothing_is_typed_for_a_program_that_is_gone() {
    let desk = Desk::start(&["640x480"]);
    let gate = Gate::new(&desk, "gate");
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let mut program = shell(&desk);
    let keyboard = seats_keyboard(&program);
    keyboard.key(0, S, 1);
    gives(&keyboard, &gate.layout());
    taps(&keyboard);
    gives(&keyboard, &layout("U1F600", ""));
    taps(&keyboard);
    program.sync();
    let ears = app.keyboard.clone();
    assert_eq!(keys(&told(&mut app, &ears)), ["Key 31 down"]);
    drop((keyboard, program));
    desk.settle();
    assert_eq!(keys(&told(&mut app, &ears)), ["Key 31 up"], "once, and before the layout ends");
    gate.open();
    desk.settle();
    assert_eq!(keys(&told(&mut app, &ears)), [""; 0]);
    assert_eq!(typed(), "s");
}

fn keys(told: &[String]) -> Vec<&str> {
    told.iter().map(String::as_str).filter(|event| event.starts_with("Key ")).collect()
}

#[test]
fn what_waits_is_not_typed_into_the_window_that_has_the_keyboard_next() {
    let desk = Desk::start(&["640x480"]);
    let gate = Gate::new(&desk, "gate");
    let (mut old, _) = focused(&desk);
    let mut program = shell(&desk);
    let keyboard = seats_keyboard(&program);
    gives(&keyboard, &gate.layout());
    taps(&keyboard);
    // Ctrl, by the layout of the user, from then on.
    keyboard.modifiers(1 << 2, 0, 0, 0);
    keyboard.key(0, S, 1);
    program.sync();
    old.forget();
    let mut new = app(&desk);
    let _window = window_at(&desk, &mut new, "new", (320., 100.), (200, 200), RED);
    keyboard.key(0, S, 0);
    program.sync();
    new.forget();
    gate.open();
    desk.settle();
    let ears = [old.keyboard.clone(), new.keyboard.clone()];
    assert_eq!(keys(&told(&mut old, &ears[0])), [""; 0]);
    assert_eq!(told(&mut new, &ears[1]), [""; 0]);

    taps(&keyboard);
    program.sync();
    let heard = told(&mut new, &ears[1]);
    assert_eq!(keys(&heard).len(), 2);
    assert_eq!(heard.last_chunk().unwrap(), &["Modifiers 4 0", "Key 30 down", "Key 30 up"].map(str::to_owned));
}

/// Nearly as much as may wait. What a program types when it sees the first of it comes before the last of it.
#[test]
fn others_have_their_turn_while_much_that_waited_is_done() {
    let desk = Desk::start(&["640x480"]);
    let gates = [0, 1, 2, 3, 4].map(|number| Gate::new(&desk, &format!("gate-{number}")));
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let mut other = shell(&desk);
    let others = seats_keyboard(&other);
    other.sync();
    let mut program = shell(&desk);
    let keyboard = seats_keyboard(&program);
    // How long it takes is up to the machine, so the other one can miss it, but not each time.
    let all = gates.map(|gate| {
        gives(&keyboard, &gate.layout());
        keyboard.key(0, Q, 1);
        for _ in 0..60_000 {
            // It is down already.
            keyboard.key(0, Q, 1);
            assert!(program.push());
        }
        keyboard.key(0, Q, 0);
        taps_of(&keyboard, S);
        program.sync();
        gate.open();
        let mut text = String::new();
        while text.is_empty() {
            app.sync();
            text.push_str(&typed());
        }
        taps(&others);
        other.sync();
        desk.settle();
        app.sync();
        text + &typed()
    });
    assert!(all.iter().all(|text| ["qas", "qsa"].contains(&text.as_str())), "{all:?}");
    assert!(all.iter().any(|text| text == "qas"), "{all:?}");
}

struct Files(Sender<(OwnedFd, u32)>);

impl Dispatch<WlKeyboard, Files> for Heard {
    fn event(_: &mut Self, _: &WlKeyboard, event: Event, files: &Files, _: &Connection, _: &QueueHandle<Self>) {
        if let Event::Keymap { fd, size, .. } = event {
            files.0.send((fd, size)).unwrap();
        }
    }
}

#[test]
fn every_keyboard_that_reads_by_a_layout_is_given_the_same_file() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    // Before version 7 an app may map the file as one that is shared.
    let seats: [WlSeat; 2] = [app.bind_as(9), app.bind_as(6)];
    let (to, files) = std::sync::mpsc::channel();
    let _keyboards: Vec<_> =
        (0..10).map(|number| seats[number % 2].get_keyboard(&app.handle, Files(to.clone()))).collect();
    app.sync();
    assert_eq!(files.try_iter().count(), 10, "each has the user's");

    let mut program = shell(&desk);
    let keyboard = keyboard(&program);
    // Without what X11 needs, so it is not what the program wrote.
    gives(&keyboard, "xkb_keymap { xkb_keycodes { <LONG_NAME> = 38; }; xkb_symbols { key <LONG_NAME> { [ z ] }; }; };");
    taps(&keyboard);
    taps(&keyboard);
    program.sync();
    desk.settle();
    app.sync();
    let files: Vec<_> = files.try_iter().collect();
    assert_eq!(files.len(), 10);
    let numbers: BTreeSet<_> = files.iter().map(|(file, size)| (fstat(file).unwrap().st_ino, *size)).collect();
    assert_eq!(numbers.len(), 1, "{numbers:?}");
    let (file, _) = &files[0];
    assert_eq!(rustix::io::pwrite(file, b"x", 0), Err(rustix::io::Errno::PERM));
}

/// The dearest layout under the bound that is known has nothing but includes, and takes seconds.
#[test]
fn an_app_has_its_answer_while_the_dearest_layout_is_compiled() {
    let desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock: ClockKind::Real, shell: Vec::new() });
    let mut other = app(&desk);
    let program = shell(&desk);
    let keyboard = keyboard(&program);
    let include = "include \"complete\" ";
    let text = layout("z", &include.repeat((MOST - 1 - layout("z", "").len()) / include.len()));
    let begin = Instant::now();
    gives(&keyboard, &text);
    program.flush();
    let mut answers = Vec::new();
    while begin.elapsed() < ms(1500) {
        let asked = Instant::now();
        other.sync();
        answers.push(asked.elapsed());
    }
    answers.sort();
    let (half, longest) = (answers[answers.len() / 2], answers[answers.len() - 1]);
    println!(
        "{} bytes: {} answers to another app, half within {half:?}, all within {longest:?}",
        text.len() + 1,
        answers.len()
    );
    assert!(longest < ms(500), "{longest:?}");
}
