//! Two cards with displays of their own.

use std::{
    fs,
    os::fd::AsFd,
    path::PathBuf,
    time::{Duration, Instant},
};

use dwerg_comp::{
    control::{Command, Level},
    surface::Way,
};
use dwerg_test::{Client, budget};
use wayland_client::protocol::wl_pointer;

use crate::{
    hands::{leave_by_keys, plugged},
    seat::{Awake, Flips, OTHER, OURS, Painter, Seat, moves, shows_text, switch, until},
    uinput::Device,
    vkms::Card,
};

const GREEN: u32 = 0xff20_8040;
const BLUE: u32 = 0xff20_4080;

/// A card for the apps and another one, each with a display.
fn cards() -> [Card; 2] {
    ["dwerg", "dwerg-other"].map(|name| Card::called(name, 1, &[]))
}

fn start([first, second]: &[Card; 2]) -> Seat {
    Seat::start_on(&[first, second], "", &[], &[])
}

/// Whether the compositor has a file of a card.
fn has_open(card: &Card) -> bool {
    let files = fs::read_dir(format!("/proc/{}/fd", Seat::pid().unwrap())).unwrap().flatten();
    // The kernel adds a word to the name of what is not there any more.
    let is_it = |to: PathBuf| to.to_str().is_some_and(|to| to.trim_end_matches(" (deleted)") == card.path());
    files.filter_map(|file| fs::read_link(file.path()).ok()).any(is_it)
}

/// Which GPUs have pictures.
fn gpus(seat: &Seat) -> Vec<u32> {
    seat.report().pictures.iter().map(|(gpu, _)| *gpu).collect()
}

/// Opens a window that fills the only display of the second card.
fn fill_second(seat: &Seat) -> dwerg_test::ScriptedClient {
    let mut app = seat.connect_as(Client::Sandboxed);
    seat.act(&Command::Pointer { x: 1024. + 500., y: 400. });
    let window = app.window("app", (320, 200), GREEN);
    window.toplevel.set_fullscreen(None);
    app.acknowledge(&window);
    app.commit(&window.surface, (1024, 768), GREEN);
    app
}

/// Waits until the middle of what a card shows has the colour of the window.
fn shows_window(card: &Card) {
    let device = card.open();
    until("the window is seen", || device.shown(0).filter(|[_, middle]| *middle == GREEN & 0xff_ffff));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_card_is_open_for_as_long_as_something_hangs_on_it() {
    let cards = cards();
    cards[1].plug(0, false);
    let seat = start(&cards);
    seat.lit(1);
    assert!(!has_open(&cards[1]), "nothing hangs on it");
    let mut last = gpus(&seat);
    assert_eq!(last.len(), 1);
    for _ in 0..2 {
        cards[1].plug(0, true);
        seat.lit(2);
        moves_with_a_painter(&seat);
        let now = gpus(&seat);
        assert_eq!(now.len(), 2, "{now:?}");
        assert_ne!(now, last, "nothing of the last time is used again");
        last = now;
        let gone = Instant::now();
        cards[1].plug(0, false);
        seat.lit(1);
        std::thread::sleep(Duration::from_secs(5));
        assert!(has_open(&cards[1]), "it can come back");
        until("the card is closed", || (!has_open(&cards[1])).then_some(()));
        assert!(gone.elapsed() > Duration::from_secs(9), "{:?}", gone.elapsed());
        assert_eq!(gpus(&seat).len(), 1);
    }
}

fn moves_with_a_painter(seat: &Seat) {
    let numbers: Vec<_> = seat.report().outputs.iter().map(|output| output.number).collect();
    let painters = [0, 1].map(|output| Painter::start(seat, output));
    moves(seat, &numbers);
    painters.into_iter().for_each(Painter::end);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_is_seen_on_the_display_of_the_second_card() {
    let cards = cards();
    let seat = start(&cards);
    seat.lit(2);
    let _app = fill_second(&seat);
    shows_window(&cards[1]);
}

/// Which columns of the desktop have a colour in a row that goes over both displays. The first card's is on the left.
fn columns(cards: &[Card; 2], y: u32, color: u32) -> Option<Vec<u32>> {
    let rows = [0, 1].map(|n| cards[n].open().row(0, y));
    let [first, second] = [rows[0].as_ref()?, rows[1].as_ref()?];
    let all = first.iter().chain(second).zip(0..);
    Some(all.filter(|(seen, _)| **seen == color & 0xff_ffff).map(|(_, x)| x).collect())
}

/// Moves a window from the second display to the first and back, and looks whether all of it is there wherever it stops.
fn goes_over_both(from_gpu: bool, faults: &[fn(&[u32]) -> Command], way: Option<Way>) {
    const LEFT: u32 = 0x110;
    const SIZE: (i32, i32) = (600, 400);
    let cards = cards();
    let seat = start(&cards);
    seat.lit(2);
    // The numbers are given in the order in which the cards were opened.
    faults.iter().for_each(|fault| seat.act(&fault(&gpus(&seat))));
    let mut app = seat.connect_as(Client::Sandboxed);
    seat.act(&Command::Pointer { x: 1024. + 500., y: 700. });
    let place = Some((1024. + 200., 200.));
    seat.act(&Command::Wish { app: "app".into(), place, level: Level::Normal, listed: true, focus: true });
    let window = app.window("app", SIZE, GREEN);
    let device = cards[0].open();
    let show = |app: &mut dwerg_test::ScriptedClient, color: u32| {
        if from_gpu {
            let (memory, stride) = device.picture(SIZE, |_, _| color);
            let buffer = app.gpu_buffer(memory.as_fd(), SIZE, stride);
            window.surface.attach(Some(&buffer), 0, 0);
            window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            window.surface.commit();
            app.sync();
        } else {
            app.commit(&window.surface, SIZE, color);
        }
    };
    let whole = |at: u32, color: u32| {
        // Its frame has a line of one pixel over each edge.
        let right: Vec<_> = (at + 1..at + SIZE.0 as u32 - 1).collect();
        let begin = Instant::now();
        loop {
            let seen = columns(&cards, 300, color);
            if seen.as_ref() == Some(&right) {
                break;
            }
            let ends = seen.map(|seen| (seen.first().copied(), seen.last().copied(), seen.len()));
            assert!(begin.elapsed() < Duration::from_secs(10), "{color:x} is to begin at {at} and is at {ends:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    show(&mut app, GREEN);
    whole(1224, GREEN);
    seat.act(&Command::Pointer { x: 1224. + 300., y: 500. });
    seat.act(&Command::Button { code: LEFT, pressed: true });
    app.sync();
    let pressed = app.heard.pointer.iter().rev().find_map(|event| match event {
        wl_pointer::Event::Button { serial, .. } => Some(*serial),
        _ => None,
    });
    window.toplevel._move(&app.seat, pressed.expect("the window was not pressed"));
    app.sync();
    // Whole on one, over the border with most of it on either, and back.
    for (n, at) in [1100, 1000, 724, 440, 300, 500, 900, 1023, 1024, 1300].into_iter().enumerate() {
        let last = if n % 2 == 0 { GREEN } else { BLUE };
        let next = if n % 2 == 0 { BLUE } else { GREEN };
        seat.act(&Command::Pointer { x: f64::from(at) + 300., y: 500. });
        whole(at, last);
        show(&mut app, next);
        whole(at, next);
    }
    seat.act(&Command::Button { code: LEFT, pressed: false });
    let copies = seat.report().copies;
    let went: Vec<_> = copies.iter().flat_map(|found| found.ways.keys().copied()).collect();
    assert_eq!(went, Vec::from_iter(way), "{copies:?}");
    // The report names the cards, for whoever reads it knows no numbers.
    let said = seat.displays();
    let names: Vec<_> = said["cards"].as_object().unwrap().values().filter_map(|name| name.as_str()).collect();
    assert_eq!(names, [0, 1].map(|n| format!("card{}", cards[n].number)));
    assert_eq!(said["copies"].as_array().unwrap().len(), copies.len());
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_is_whole_while_it_goes_from_one_card_to_the_other() {
    goes_over_both(false, &[], None);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_drawn_by_one_card_is_whole_while_it_goes_to_the_other() {
    goes_over_both(true, &[], Some(Way::Imported));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_that_the_other_card_cannot_read_is_whole_while_it_goes_there() {
    goes_over_both(true, &[|gpus| Command::Unread(gpus[1])], Some(Way::Read));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_that_the_other_card_reads_wrongly_goes_there_through_a_buffer_of_ours() {
    // The rows of the window are 2400 bytes apart.
    goes_over_both(true, &[|gpus| Command::Misread(gpus[1], 1024)], Some(Way::Between));
}

/// The software drivers of the virtual cards stand in for NVIDIA's.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_of_a_card_that_draws_for_no_other_goes_there_by_vulkan() {
    let faults: [fn(&[u32]) -> Command; 2] = [|gpus| Command::Misread(gpus[1], 1024), |gpus| Command::Undrawn(gpus[0])];
    goes_over_both(true, &faults, Some(Way::Vulkan));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn nothing_is_left_on_the_second_card_while_another_terminal_is_seen() {
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let cards = cards();
    let seat = start(&cards);
    seat.lit(2);
    let _app = fill_second(&seat);
    for time in 1..=10 {
        shows_window(&cards[1]);
        leave_by_keys(&mut keyboard, &format!("for the {time}. time"));
        assert!(shows_text(OTHER));
        for _ in 0..5 {
            assert!(!cards[1].is_lit(), "the session is seen beside the other terminal\n{}", cards[1].state());
            std::thread::sleep(Duration::from_millis(20));
        }
        switch(OURS);
        until("both displays are lit", || cards.iter().all(Card::is_lit).then_some(()));
    }
    shows_window(&cards[1]);
    seat.end("TERM");
    assert!(cards[1].is_let_go(), "the session is seen after its end\n{}", cards[1].state());
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_card_that_is_taken_away_and_given_back_has_its_display_and_windows_again() {
    let mut cards = cards();
    let number = cards[1].number;
    let seat = start(&cards);
    seat.lit(2);
    let first = seat.report().outputs[1].number;
    let _app = fill_second(&seat);
    let mut counts = Vec::new();
    for _ in 0..5 {
        shows_window(&cards[1]);
        counts.push((cards[0].framebuffers(), cards[1].framebuffers()));
        cards[1].lose();
        seat.lit(1);
        until("the card is closed", || (!has_open(&cards[1])).then_some(()));
        // The window has gone to the other display meanwhile, with its picture.
        shows_window(&cards[0]);
        // The seat's own file is closed after that.
        std::thread::sleep(Duration::from_millis(200));
        cards[1].give_back();
        assert_eq!(cards[1].number, number, "somebody still has a file of it");
        let report = seat.lit(2);
        assert_eq!(report.outputs[1].number, first, "it is the same display");
    }
    shows_window(&cards[1]);
    counts.push((cards[0].framebuffers(), cards[1].framebuffers()));
    // Those of one display: four buffers of its own at most, and the console's.
    assert!(counts.iter().all(|(first, second)| *first <= 5 && *second <= 5), "{counts:?}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_card_that_is_back_before_it_was_closed_is_lit_under_its_new_number() {
    let mut cards = cards();
    let [first, second] = [0, 1].map(|n| cards[n].number);
    let named = format!("DWERG_GPU=/dev/dri/card{first},/dev/dri/card{second},/dev/dri/card{}", second + 1);
    let seat = Seat::start_on(&[&cards[0], &cards[1]], "", &[&named], &[]);
    seat.lit(2);
    let _app = fill_second(&seat);
    shows_window(&cards[1]);
    cards[1].lose();
    cards[1].give_back();
    assert_eq!(cards[1].number, second + 1, "the compositor was faster than this test");
    until("its display is lit", || cards[1].is_lit().then_some(()));
    let report = seat.lit(2);
    let numbers: Vec<_> = report.outputs.iter().map(|output| output.number).collect();
    let painters = [0, 1].map(|output| Painter::start(&seat, output));
    moves(&seat, &numbers);
    painters.into_iter().for_each(Painter::end);
    assert_eq!(gpus(&seat).len(), 2, "nothing of the last time is kept");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_card_that_cannot_be_used_is_given_back_and_used_the_next_time() {
    let cards = cards();
    cards[1].plug(0, false);
    let seat = Seat::start_on(&[&cards[0], &cards[1]], "", &["DWERG_TROUBLE=gpu=bad-gpu"], &[]);
    seat.lit(1);
    let bad = seat.file("bad-gpu");
    fs::write(&bad, "").unwrap();
    cards[1].plug(0, true);
    until("the card is opened", || has_open(&cards[1]).then_some(()));
    until("the card is given back", || (!has_open(&cards[1])).then_some(()));
    assert_eq!(seat.report().outputs.len(), 1);
    fs::remove_file(&bad).unwrap();
    cards[1].plug(0, false);
    cards[1].plug(0, true);
    seat.lit(2);
    // Closed without a thread it goes back as well, and can be opened after that.
    fs::write(&bad, "").unwrap();
    cards[1].plug(0, false);
    seat.lit(1);
    until("the card is closed", || (!has_open(&cards[1])).then_some(()));
    fs::remove_file(&bad).unwrap();
    cards[1].plug(0, true);
    seat.lit(2);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_mode_that_is_set_on_one_card_takes_no_frame_from_the_other() {
    // The kernel says of a flip only the number of its pipe, so the display of the other card is on its second one.
    let cards = [Card::new(1, &[]), Card::called("dwerg-other", 2, &[])];
    cards[1].plug(0, false);
    let seat = Seat::start_on(&[&cards[0], &cards[1]], "", &["DWERG_TROUBLE=slow=300"], &[]);
    seat.lit(2);
    seat.act(&Command::Hasten { times: 20 });
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    std::thread::sleep(Duration::from_millis(500));
    let missed = Flips::missed(1, || {
        for _ in 0..3 {
            seat.act(&Command::Reset);
            cards[1].plug(1, false);
            seat.lit(1);
            cards[1].plug(1, true);
            seat.lit(2);
        }
    });
    painter.end();
    budget!("display", "missed-beside-a-hotplug", missed);
}
