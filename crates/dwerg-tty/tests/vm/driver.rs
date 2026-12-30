//! What the driver refuses, and what the report says of it.

use std::{os::fd::OwnedFd, time::Duration};

use dwerg_comp::control::Command;
use dwerg_test::{Client, Role, budget};
use rustix::process::{Pid, PidfdFlags, PidfdGetfdFlags, pidfd_getfd, pidfd_open};
use smithay::reexports::drm::Device as _;

use crate::{
    seat::{Awake, Buffers, Commit, Commits, Flips, Game, Painter, Seat, run, until},
    vkms::{Card, Device, Plane},
};

/// Takes the compositor's right to the displays of a card away behind its back, and gives the card as the compositor has it,
/// with which it can be given back. It can have more than one file of a card, and only one has the right.
fn take_away(card: &Card) -> Device {
    let pid = Seat::pid().unwrap();
    let open = std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten();
    let is_card =
        |path: &std::path::Path| std::fs::read_link(path).is_ok_and(|to| to.as_os_str() == card.path().as_str());
    let process = pidfd_open(Pid::from_raw(pid as i32).unwrap(), PidfdFlags::empty()).unwrap();
    let mut files = open.filter(|fd| is_card(&fd.path())).map(|fd| {
        let number = fd.file_name().to_str().unwrap().parse().unwrap();
        let fd: OwnedFd = pidfd_getfd(&process, number, PidfdGetfdFlags::empty()).unwrap();
        Device::from(fd)
    });
    files.find(|file| file.release_master_lock().is_ok()).expect("the compositor has the card")
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn frames_go_on_after_the_driver_has_refused_some() {
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    // The display is none of the compositor's once the card was refused for a while.
    let frames = || seat.displays()["displays"][&card.connectors()[0]]["frames"].as_u64().unwrap_or(0);
    for _ in 0..3 {
        take_away(&card);
        // The compositor takes a card that nobody has.
        let other = card.open();
        other.acquire_master_lock().unwrap();
        // What was handed over before is still seen.
        std::thread::sleep(Duration::from_millis(100));
        let before = frames();
        std::thread::sleep(Duration::from_millis(900));
        assert!(frames() <= before, "nothing can be shown");
        other.release_master_lock().unwrap();
        // The count begins at nothing for a display that was given up.
        until("frames are seen again", || {
            let before = frames();
            std::thread::sleep(Duration::from_millis(400));
            (frames() > before + 10).then_some(())
        });
        // One that goes again within 1.5 s is given up after 3 s in all, and the painter's panel with it.
        std::thread::sleep(Duration::from_secs(2));
    }
    painter.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn what_is_drawn_once_is_shown_after_the_driver_has_refused_it() {
    let card = Card::new(1, &[Plane::Cursor]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let mut app = seat.connect_as(Client::Sandboxed);
    let frames = || seat.displays()["displays"][&card.connectors()[0]]["frames"].as_u64().unwrap();
    for color in [0xff20_4080, 0xff80_4020, 0xff40_8020] {
        std::thread::sleep(Duration::from_millis(300));
        let device = take_away(&card);
        app.window("app", (300, 200), color);
        std::thread::sleep(Duration::from_millis(300));
        let before = frames();
        device.acquire_master_lock().unwrap();
        until("it is seen", || (frames() > before).then_some(()));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_mode_that_cannot_be_set_makes_place_for_the_next() {
    let card = Card::new(1, &[]);
    let name = &card.connectors()[0];
    let mode = |seat: &Seat| {
        seat.lit(1);
        until("it shows something", || {
            let report = seat.displays();
            (report["displays"][name]["frames"].as_u64()? > 0).then_some(report)
        })
    };
    let seat = Seat::start(&card, "");
    let best = mode(&seat)["displays"][name]["mode"].as_str().unwrap().to_owned();
    drop(seat);
    let size = best.split('@').next().unwrap();
    let seat = Seat::start_with(&card, "", &[&format!("DWERG_TROUBLE=refuse={size}")], &[]);
    let report = mode(&seat);
    let other = report["displays"][name]["mode"].as_str().unwrap();
    assert!(!other.starts_with(size), "{report:#}");
    let steps = report["steps"].as_array().unwrap();
    let refusals: Vec<_> = steps.iter().filter(|step| step["what"] == "refusal").collect();
    assert!(refusals.iter().any(|step| step["error"].as_str().unwrap().contains(size)), "{report:#}");
    // None is tried again.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(seat.displays()["steps"].as_array().unwrap().len(), steps.len());
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_main_thread_asks_the_driver_nothing_while_a_mode_is_set() {
    let card = Card::new(2, &[Plane::Overlay, Plane::Cursor]);
    card.plug(1, false);
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=slow=400"], &[]);
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    let game = Game::start(&seat, &card, (640, 480), Buffers::Whole);
    let commits = Commits::trace();
    let move_pointer = || {
        for step in 0..60 {
            seat.act(&Command::Pointer { x: 100. + f64::from(step), y: 200. });
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    move_pointer();
    for connected in [true, false, true] {
        card.plug(1, connected);
        move_pointer();
    }
    seat.lit(2);
    let commits = commits.take();
    game.end();
    painter.end();
    let main = Seat::pid().unwrap();
    let asks = |from: f64, to: f64| {
        let within = commits.iter().filter(|it| it.thread == main && (from..to).contains(&it.at));
        within.filter(|it| it.flags & (Commit::TEST | Commit::MODE) != 0).count()
    };
    // One that lights a display. That which puts it out is not slow here, and a frame may be tried just before it.
    let lights = Commit::MODE | Commit::EVENT;
    let sets = |it: &&Commit| it.thread != main && it.flags & (lights | Commit::TEST) == lights;
    let set: Vec<_> = commits.iter().filter(sets).map(|it| it.at).collect();
    assert!(set.len() >= 2, "{} commits, and none sets a mode", commits.len());
    for at in set {
        assert_eq!(asks(at - 0.38, at), 0, "in the 380 ms before {at}");
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn what_is_drawn_after_the_pointer_alone_is_in_time() {
    let card = Card::new(1, &[Plane::Cursor]);
    let name = &card.connectors()[0];
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let mut shell = seat.connect_as(Client::Shell);
    let menu = shell.surface(Role::Panel, "", Some(0), (0, 500));
    let size = shell.size(&menu).unwrap();
    let pictures = [0xff20_2020, 0xff60_6060].map(|color| shell.buffer(size, color));
    let _awake = Awake::start();
    let counts = || {
        let display = seat.displays()["displays"][name].clone();
        ["frames", "missed"].map(|count| display[count].as_u64().unwrap())
    };
    let round = || {
        for picture in pictures.iter().cycle().take(30) {
            // As many as the record of what frames cost has room for.
            for step in 0..70 {
                seat.act(&Command::Pointer { x: 100. + f64::from(step), y: 700. });
                std::thread::sleep(Duration::from_millis(4));
            }
            menu.surface.attach(Some(picture), 0, 0);
            menu.surface.damage_buffer(0, 0, size.0, size.1);
            menu.surface.commit();
            shell.connection.flush().unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let missed = (0..2).map(|_| {
        let before = counts();
        round();
        let after = counts();
        eprintln!("{} of {} frames were late", after[1] - before[1], after[0] - before[0]);
        // Of the thirty that drew something.
        (after[1] - before[1]) as f64 * 100. / 30.
    });
    budget!("display", "missed-after-the-pointer-alone", missed.fold(f64::INFINITY, f64::min));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_stays_gives_up_its_planes_and_a_new_one_gets_a_lower_mode() {
    let card = Card::new(2, &[Plane::Overlay]);
    card.plug(1, false);
    let names = card.connectors();
    // Larger than anything the driver takes.
    let seat = Seat::start(&card, &format!("{}=9000x9000@10", names[1]));
    seat.lit(1);
    let move_pointer = |x: f64| seat.act(&Command::Pointer { x, y: 100. });
    let on_a_plane = |displays: usize| {
        let mut x = 100.;
        until("the pointer has a plane", || {
            x = if x > 300. { 100. } else { x + 10. };
            move_pointer(x);
            std::thread::sleep(Duration::from_millis(30));
            (card.planes() == displays + 1).then_some(())
        });
    };
    on_a_plane(1);
    card.plug(1, true);
    seat.lit(2);
    let report = seat.displays();
    let steps = report["steps"].as_array().unwrap();
    let of_new: Vec<_> = steps.iter().filter(|step| step["display"] == names[1].as_str()).collect();
    let what: Vec<_> = of_new.iter().map(|step| step["what"].as_str().unwrap()).collect();
    assert_eq!(what, ["probe", "room", "preparation", "link"], "{report:#}");
    assert_ne!(report["displays"][&names[1]]["mode"], "9000x9000@10.000");
    on_a_plane(2);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_report_has_each_step_of_a_change() {
    let card = Card::new(2, &[Plane::Cursor]);
    let names = card.connectors();
    let seat = Seat::start(&card, "");
    seat.lit(2);
    // The first frame takes long, as the driver makes its programs then.
    std::thread::sleep(Duration::from_millis(500));
    card.plug(1, false);
    seat.lit(1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(seat.displays()["displays"].as_object().unwrap().keys().collect::<Vec<_>>(), [&names[0]]);
    card.plug(1, true);
    seat.lit(2);
    let report = seat.displays();
    assert_eq!(report["driver"], "vkms");
    assert_eq!(report["realtime"], true);
    let steps = report["steps"].as_array().unwrap();
    let of_second: Vec<_> = steps.iter().filter(|step| step["display"] == names[1].as_str()).collect();
    let what: Vec<_> = of_second.iter().map(|step| step["what"].as_str().unwrap()).collect();
    assert_eq!(what, ["probe", "preparation", "link", "probe", "loss", "preparation", "link"], "{report:#}");
    let loss = of_second[4]["milliseconds"].as_f64().unwrap();
    assert!((300. ..2000.).contains(&loss), "{loss}");
    assert_eq!(report["gaps"].as_array().unwrap().len(), 0, "{report:#}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_pointer_without_a_plane_is_drawn_in_time() {
    let card = Card::new(1, &[]);
    let names = card.connectors();
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    let missed = Flips::missed(1, || {
        for step in 0..250 {
            seat.act(&Command::Pointer { x: 100. + f64::from(step), y: 200. });
            std::thread::sleep(Duration::from_millis(8));
        }
    });
    painter.end();
    let display = seat.displays()["displays"][&names[0]].clone();
    assert_eq!(display["pointer"].get("Plane"), None, "{display:#}");
    assert!(
        display["pointer"].as_object().unwrap().values().filter_map(|n| n.as_u64()).sum::<u64>() > 100,
        "{display:#}"
    );
    budget!("display", "missed-with-a-drawn-pointer", missed);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_has_to_stay_dark_does() {
    let card = Card::new(2, &[]);
    let names = card.connectors();
    let only = format!("DWERG_TROUBLE=only={}", names[0]);
    let gpu = format!("DWERG_GPU={}", card.path());
    let program = std::env::var("DWERG_TTY_DESK").unwrap();
    let would_light = |environment: &[&str]| run("env", &[environment, &[&program, "would-light"]].concat());
    assert_eq!(would_light(&[&gpu]).lines().count(), 2);
    assert_eq!(would_light(&[&gpu, &only]).trim(), names[0]);
    let seat = Seat::start_with(&card, "", &[&only], &[]);
    seat.lit(1);
    std::thread::sleep(Duration::from_secs(1));
    let report = seat.displays();
    let lit: Vec<_> = report["displays"].as_object().unwrap().keys().collect();
    assert_eq!(lit, [&names[0]], "{report:#}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_program_that_is_started_gets_no_file_of_the_gpu() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TTY_TEST=leaves"], &["sleep", "1000"]);
    seat.lit(1);
    let shell = until("the shell runs", || run("pgrep", &["-x", "sleep"]).trim().lines().next().map(str::to_owned));
    let open = std::fs::read_dir(format!("/proc/{shell}/fd")).unwrap().flatten();
    let files: Vec<_> = open.map(|fd| std::fs::read_link(fd.path()).unwrap()).collect();
    assert!(
        files.len() >= 3 && !files.iter().any(|file| file.starts_with("/dev/dri") || file.ends_with("zero")),
        "{files:?}"
    );
}
