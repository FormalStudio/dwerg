//! The first picture of a display that comes, as the kernel has it.

use std::time::{Duration, Instant};

use dwerg_comp::control::Command;
use dwerg_test::{Client, Role, ScriptedClient};

use crate::{
    seat::{OTHER, OURS, Seat, switch, until},
    vkms::Card,
};

const PANEL: u32 = 0x20_4080;

/// Each picture that a pipe shows in the time after something was done, without those that look like the one before.
fn pictures(card: &Card, pipe: usize, time: Duration, then: impl FnOnce()) -> Vec<[u32; 2]> {
    let device = card.open();
    let mut seen = Vec::new();
    let begin = Instant::now();
    then();
    while begin.elapsed() < time {
        if let Some(picture) = device.shown(pipe).filter(|picture| seen.last() != Some(picture)) {
            seen.push(picture);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    seen
}

/// The shell gives the display that comes next its panel.
fn give_panel(shell: &mut ScriptedClient) {
    let output = shell.next_output(1);
    let panel = shell.surface(Role::Panel, "", Some(output), (0, 32));
    shell.fill(&panel, 0xff00_0000 | PANEL);
}

/// A display, and one that is not plugged in.
fn stage(environment: &[&str]) -> (Card, Seat, ScriptedClient) {
    let card = Card::new(2, &[]);
    card.plug(1, false);
    let seat = Seat::start_with(&card, "", environment, &[]);
    seat.lit(1);
    let mut shell = seat.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000 | PANEL);
    (card, seat, shell)
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_mode_is_set_with_the_panel_in_the_picture() {
    let (card, seat, mut shell) = stage(&[]);
    for _ in 0..5 {
        let seen = pictures(&card, 1, Duration::from_millis(1000), || {
            card.plug(1, true);
            give_panel(&mut shell);
        });
        assert_eq!(seen.iter().map(|picture| picture[0]).collect::<Vec<_>>(), [PANEL], "{seen:06x?}");
        seat.lit(2);
        card.plug(1, false);
        // Until it is not waited for any more.
        seat.lit(1);
        until("the shell has heard", || {
            shell.sync();
            (shell.heard.globals.iter().filter(|global| global.1 == "wl_output").count() == 1).then_some(())
        });
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_without_a_panel_is_lit_when_the_time_is_over() {
    let (card, seat, _shell) = stage(&[]);
    let begin = Instant::now();
    card.plug(1, true);
    seat.lit(2);
    let took = begin.elapsed();
    assert!(took > Duration::from_millis(450), "it was lit after {took:?}, and nobody has waited for its panel");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_lock_while_the_mode_is_set_leaves_nothing_of_the_session_in_the_picture() {
    let (card, seat, mut shell) = stage(&["DWERG_TROUBLE=slow=300"]);
    let seen = pictures(&card, 1, Duration::from_millis(1500), || {
        card.plug(1, true);
        give_panel(&mut shell);
        // The picture is drawn, and the mode is being set with it.
        std::thread::sleep(Duration::from_millis(150));
        seat.act(&Command::Lock(true));
    });
    assert!(!seen.is_empty(), "it was not lit");
    assert!(seen.iter().flatten().all(|color| *color == 0), "{seen:06x?}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_was_on_its_way_leaves_nothing_behind() {
    let (card, seat, mut shell) = stage(&["DWERG_TROUBLE=slow=100"]);
    let outputs = |shell: &mut ScriptedClient, count: usize| {
        until("the shell has heard", || {
            shell.sync();
            (shell.heard.globals.iter().filter(|global| global.1 == "wl_output").count() == count).then_some(())
        });
    };
    // The display that stays can still have only the one it was lit with.
    let most = card.framebuffers() + 1;
    for wait in 0..20 {
        card.plug(1, true);
        outputs(&mut shell, 2);
        if wait % 2 == 0 {
            give_panel(&mut shell);
        }
        std::thread::sleep(Duration::from_millis(wait * 13 % 90));
        card.plug(1, false);
        // One that was lit in time is held for a while.
        outputs(&mut shell, 1);
    }
    until("the kernel has none of its pictures", || (card.framebuffers() <= most).then_some(()));

    // It is there again with a picture that was asked for anew.
    card.plug(1, true);
    outputs(&mut shell, 2);
    switch(OTHER);
    outputs(&mut shell, 1);
    switch(OURS);
    give_panel(&mut shell);
    seat.lit(2);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_still_picture_is_whole_on_a_display_that_comes_back() {
    const WINDOW: u32 = 0xe0_1b24;
    let (card, seat, mut shell) = stage(&[]);
    card.plug(1, true);
    give_panel(&mut shell);
    seat.lit(2);
    seat.act(&Command::Pointer { x: 1500., y: 400. });
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("still", (900, 700), 0xff00_0000 | WINDOW);
    app.sync();
    drop(window);
    let device = card.open();
    let whole = || device.shown(1) == Some([PANEL, WINDOW]);
    until("the window is seen", || whole().then_some(()));
    // Its buffers and what the compositor knows of them are filled.
    for x in 0..20 {
        seat.act(&Command::PointerBy { x: -f64::from(x), y: 0. });
        std::thread::sleep(Duration::from_millis(20));
    }
    for wait in [100, 300, 700, 100] {
        card.plug(1, false);
        std::thread::sleep(Duration::from_millis(wait));
        card.plug(1, true);
        until("it is lit with all of it", || whole().then_some(()));
        // So long that the next loss has a wait of its own.
        std::thread::sleep(Duration::from_millis(1600));
        assert!(whole(), "{:06x?}", device.shown(1));
    }
}
