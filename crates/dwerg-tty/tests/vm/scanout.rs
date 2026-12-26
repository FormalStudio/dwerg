//! A fullscreen window's own buffer on the screen, and each row of the list of what ends that: `docs/ARCHITECTURE.md`, "What
//! ends scanout of a game".

use std::time::Duration;

use dwerg_comp::{
    control::{Client, Command, Level},
    scanout::Scanout,
};
use dwerg_protocol::client::dwerg_surface_v1::Event;
use dwerg_test::{Role, ScriptedClient};

use crate::{
    seat::{Awake, Buffers, Game, Seat, until},
    vkms::{Card, Plane},
};

const SIZE: (i32, i32) = (1280, 720);

/// From `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;

/// A game on a display with these planes besides the primary one.
struct Play {
    game: Option<Game>,
    seat: Seat,
    card: Card,
    _awake: Awake,
}

impl Play {
    fn start(planes: &[Plane], buffers: Buffers) -> Self {
        Self::on(Card::new(1, planes), buffers)
    }

    fn on(card: Card, buffers: Buffers) -> Self {
        let seat = Seat::start(&card, &format!("{}=1280x720@60", card.connectors()[0]));
        seat.lit(1);
        let game = Game::start(&seat, &card, SIZE, buffers);
        Self { game: Some(game), seat, card, _awake: Awake::start() }
    }

    /// The rows of the frames there are while something is done and for a while after.
    fn rows(&self, act: impl FnOnce()) -> Vec<Scanout> {
        self.seat.act(&Command::Reset);
        act();
        std::thread::sleep(Duration::from_millis(300));
        self.seat.report().frames.iter().map(|frame| frame.scanout).collect()
    }

    /// Waits until the last frames all have this row.
    fn settles(&self, row: Scanout) {
        until(&format!("frames are {row:?}"), || {
            let rows = self.rows(|| {});
            (rows.len() > 5 && rows.iter().all(|other| *other == row)).then_some(())
        });
    }
}

impl Drop for Play {
    fn drop(&mut self) {
        if let Some(game) = self.game.take().filter(|_| !std::thread::panicking()) {
            game.end();
        }
    }
}

/// Everything between the first and the last frame that was drawn.
fn drawn(rows: &[Scanout]) -> &[Scanout] {
    let first = rows.iter().position(|row| *row != Scanout::Shown).unwrap_or(rows.len());
    let last = rows.iter().rposition(|row| *row != Scanout::Shown).map_or(first, |last| last + 1);
    &rows[first..last]
}

/// Something of the shell's that is open for a moment, and the rows of the frames meanwhile and afterwards.
fn opened(play: &Play, shell: &mut ScriptedClient, role: Role) -> Vec<Scanout> {
    let part = shell.surface(role, "it", (role == Role::Osd).then_some(0), (200, 60));
    shell.fill(&part, 0xffff_ffff);
    let rows = play.rows(|| {
        part.role.open();
        part.surface.commit();
        shell.sync();
        std::thread::sleep(Duration::from_millis(500));
        eprintln!("{role:?}: {} planes", play.card.planes());
        part.role.close();
        shell.sync();
        std::thread::sleep(Duration::from_millis(500));
    });
    part.role.destroy();
    part.surface.destroy();
    shell.sync();
    rows
}

fn moves_pointer(play: &Play) {
    for step in 0..20 {
        play.seat.act(&Command::Pointer { x: 100. + f64::from(step) * 10., y: 100. });
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn what_is_over_a_game_has_planes_of_its_own() {
    let play = Play::start(&[Plane::Overlay, Plane::Cursor], Buffers::Whole);
    play.settles(Scanout::Shown);
    let frames = play.seat.report().frames;
    assert!(frames.iter().all(|frame| frame.passes == 0), "{frames:?}");
    assert_eq!(play.card.planes(), 1);
    assert_eq!(drawn(&play.rows(|| moves_pointer(&play))), [], "the pointer");
    assert_eq!(play.card.planes(), 2, "{}", play.card.state());
    let path = play.seat.file("shot");
    assert_eq!(drawn(&play.rows(|| play.seat.act(&Command::Capture { output: 1, path }))), [], "a screenshot");
    let mut shell = play.seat.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    let painted = play.rows(|| {
        shell.fill(&panel, 0xffff_ffff);
        shell.sync();
    });
    assert_eq!(drawn(&painted), [], "the bar");
    let mut other = play.seat.connect_as(Client::Sandboxed);
    let hidden = play.rows(|| {
        let (app, level) = ("hidden".to_owned(), Level::OverFullscreen);
        play.seat.act(&Command::Wish { app, place: Some((50., 50.)), level, listed: false, focus: false });
        other.window("hidden", (1, 1), 0);
    });
    assert_eq!(drawn(&hidden), [], "an overlay that hides itself");
    for role in [Role::Osd, Role::Banner] {
        assert_eq!(drawn(&opened(&play, &mut shell, role)), [], "{role:?}");
    }
    assert_eq!(play.card.planes(), 2, "{}", play.card.state());
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn what_the_user_asks_for_ends_scanout_until_it_has_gone() {
    // An overlay plane would do for a small switcher.
    let play = Play::start(&[Plane::Cursor], Buffers::Whole);
    play.settles(Scanout::Shown);
    let mut shell = play.seat.connect_as(Client::Shell);
    let asked = |rows: &[Scanout], what: &str| {
        let drawn = drawn(rows);
        assert!(!drawn.is_empty() && drawn.iter().all(|row| *row == Scanout::Asked), "{what}: {drawn:?}");
        assert_eq!(rows.last(), Some(&Scanout::Shown), "{what}");
    };
    asked(&opened(&play, &mut shell, Role::Dialog), "a dialog");
    let switcher = shell.surface(Role::Switcher, "switcher", None, (200, 60));
    shell.fill(&switcher, 0xffff_ffff);
    let rows = play.rows(|| {
        play.seat.act(&Command::Toggle { name: "switcher".into() });
        shell.sync();
        let update = shell.events(&switcher).find_map(|event| match event {
            Event::Update { serial } => Some(*serial),
            _ => None,
        });
        switcher.role.ready(update.unwrap());
        shell.fill(&switcher, 0xffff_ffff);
        std::thread::sleep(Duration::from_millis(600));
        // A press beside it closes it.
        play.seat.act(&Command::Pointer { x: 20., y: 20. });
        for pressed in [true, false] {
            play.seat.act(&Command::Button { code: LEFT, pressed });
        }
    });
    asked(&rows, "the switcher");
    let dash = shell.surface(Role::Dash, "", Some(0), (200, 60));
    shell.fill(&dash, 0xffff_ffff);
    let rows = play.rows(|| {
        for view in [1, 0] {
            play.seat.act(&Command::Overview { view });
            std::thread::sleep(Duration::from_millis(600));
        }
    });
    asked(&rows, "the overview");
    let mut lock = play.seat.connect_as(Client::Lock);
    play.seat.act(&Command::Lock(true));
    let rows = play.rows(|| {
        let screen = lock.surface(Role::Lock, "", Some(0), SIZE);
        lock.fill(&screen, 0xff00_0000);
    });
    assert_eq!(rows.last(), Some(&Scanout::Asked), "the lock: {rows:?}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn without_other_planes_the_pointer_and_an_overlay_are_drawn_over_the_game() {
    let play = Play::start(&[], Buffers::Whole);
    play.settles(Scanout::Shown);
    let mut shell = play.seat.connect_as(Client::Shell);
    let rows = opened(&play, &mut shell, Role::Osd);
    let overlay = drawn(&rows);
    assert!(!overlay.is_empty() && overlay.iter().all(|row| *row == Scanout::Overlay), "{rows:?}");
    assert_eq!(rows.last(), Some(&Scanout::Shown));
    let rows = play.rows(|| moves_pointer(&play));
    let pointer = drawn(&rows);
    assert!(!pointer.is_empty() && pointer.iter().all(|row| *row == Scanout::Cursor), "{rows:?}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_buffer_that_no_plane_takes_is_drawn() {
    // `vkms` scales on no plane.
    for (buffers, row) in [(Buffers::Small, Scanout::Size), (Buffers::Memory, Scanout::Buffer)] {
        Play::start(&[Plane::Overlay], buffers).settles(row);
    }
}

/// Each way a display can be turned, by the settings' name.
const TURNS: [&str; 8] = ["normal", "90", "180", "270", "flipped", "flipped-90", "flipped-180", "flipped-270"];

/// The checksums of a display that is turned in each way, with the row its frames have.
fn turned(card: Card, row: impl Fn(&str) -> Scanout) -> Vec<String> {
    let mut play = Play::on(card, Buffers::Corners);
    let sums = TURNS.map(|how| {
        play.game.take().unwrap().end();
        let connector = &play.card.connectors()[0];
        let toml = format!("[[display]]\nconnector = '{connector}'\ntransform = '{how}'");
        play.seat.act(&Command::Settings { toml });
        let size = if how.ends_with("90") || how.ends_with("270") { (SIZE.1, SIZE.0) } else { SIZE };
        play.game = Some(Game::start(&play.seat, &play.card, size, Buffers::Corners));
        play.settles(row(how));
        play.card.checksum()
    });
    // The pointer as well: on a plane where that can turn it, and else in the picture.
    assert_eq!(drawn(&play.rows(|| moves_pointer(&play))).is_empty(), row("flipped-270") == Scanout::Shown);
    sums.into()
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_plane_turns_a_game() {
    let shown = turned(Card::new(1, &[Plane::Cursor]), |_| Scanout::Shown);
    for one in 1..TURNS.len() {
        assert!(!shown[..one].contains(&shown[one]), "{}: {shown:?}", TURNS[one]);
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_game_that_no_plane_can_turn_is_drawn_as_a_plane_turns_it() {
    let planes = [Plane::Cursor];
    let shown = turned(Card::new(1, &planes), |_| Scanout::Shown);
    // The planes have no property for it, or one that has nothing but the way they are.
    for turns in [0, 1] {
        let row = |how: &str| if how == "normal" { Scanout::Shown } else { Scanout::Buffer };
        assert_eq!(turned(Card::that_turns(turns, &planes), row), shown);
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_window_that_closes_leaves_its_plane_and_fades_out_over_the_desktop() {
    let mut play = Play::start(&[], Buffers::Whole);
    play.settles(Scanout::Shown);
    let game = play.game.take().unwrap();
    let rows = play.rows(|| game.end());
    let left = rows.iter().position(|row| *row != Scanout::Shown).unwrap();
    // Its last picture fades out over the desktop.
    let fades = rows[left..].iter().take_while(|row| **row == Scanout::Asked).count();
    let after = &rows[left + fades..];
    assert!(!after.is_empty() && after.iter().all(|row| *row == Scanout::Desktop), "{rows:?}");
}
