//! Previews that a hand takes to another workspace or display.

use dwerg_comp::control::{Command, Touch};
use dwerg_protocol::client::{
    dwerg_desktop_v1::DwergDesktopV1,
    dwerg_surface_v1::{Attach, Driver, Kind},
};
use dwerg_test::{Desk, Role};

use super::{
    BLUE, ESCAPE, GREEN, app, button,
    dialogs::{dialog_of, drawn},
    effects::open,
    ms, pointer,
    rules::settings,
    shell,
};
use crate::{
    protocols::cursor::{WHITE, once, with_pointer},
    windows::{
        RED,
        client::{App, Window},
        rgba, window_at,
    },
};

const LABEL: u32 = 0xffff_00ff;

/// A desktop in the overview, and the shell that is told where windows are.
struct Overview {
    desk: Desk,
    app: App,
    windows: Vec<Window>,
    shell: App,
    model: DwergDesktopV1,
}

impl Overview {
    /// With a blue window of 600 by 400 and a green one of 300 by 200.
    fn new(outputs: &[&str]) -> Self {
        Self::of(Desk::start(outputs), |desk, app| {
            let blue = window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE);
            vec![blue, window_at(desk, app, "green", (800., 400.), (300, 200), GREEN)]
        })
    }

    fn of(desk: Desk, windows: impl Fn(&Desk, &mut App) -> Vec<Window>) -> Self {
        let shell = shell(&desk);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        let mut app = app(&desk);
        let windows = windows(&desk, &mut app);
        desk.control(&Command::Overview { view: 1 });
        desk.advance(ms(1000));
        desk.frame();
        Self { desk, app, windows, shell, model }
    }

    /// The last number that an event had for something.
    fn last(&mut self, event: &str, of: u32, name: &str) -> u32 {
        self.shell.sync();
        let start = format!("{event} {{ {}: {of},", event.to_lowercase());
        let told = self.shell.told(&self.model).into_iter().rev().find(|told| told.starts_with(&start)).unwrap();
        let rest = told.split_once(&format!("{name}: ")).unwrap().1;
        rest.split([',', ' ']).next().unwrap().parse().unwrap()
    }

    fn workspace(&mut self, window: u32) -> u32 {
        self.last("Window", window, "workspace")
    }

    /// Of a workspace among those of its output, and the output.
    fn place(&mut self, workspace: u32) -> (u32, u32) {
        (self.last("Workspace", workspace, "index"), self.last("Workspace", workspace, "output"))
    }

    fn middle(&self, window: u32) -> (f64, f64) {
        let [x, y, width, height] = drawn(&self.desk, window);
        (x + width / 2., y + height / 2.)
    }

    /// Takes a preview by its middle to a place, and waits until it is small.
    fn carry(&self, window: u32, to: (f64, f64)) {
        let (x, y) = self.middle(window);
        pointer(&self.desk, x, y);
        button(&self.desk, true);
        pointer(&self.desk, x + 20., y);
        pointer(&self.desk, to.0, to.1);
        self.desk.advance(ms(300));
        self.desk.frame();
    }

    fn lets_go(&mut self) {
        button(&self.desk, false);
        self.desk.advance(ms(1000));
        self.desk.frame();
        self.app.sync();
    }

    /// From and to where nothing but the backdrop is between the workspace in front and the next one.
    fn gap(&self) -> (f64, f64) {
        let picture = self.desk.capture(1);
        let bare = picture.at(3, 400);
        let is_bare = |x: &u32| picture.at(*x, 400) == bare;
        let from = (700..1280).find(is_bare).unwrap();
        let to = (from..1280).find(|x| !is_bare(x)).unwrap();
        (from.into(), to.into())
    }
}

fn near(a: [f64; 4], b: [f64; 4]) {
    assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1.), "{a:?} {b:?}");
}

#[test]
fn a_preview_shrinks_in_the_hand_and_goes_back_when_it_is_let_go_nowhere() {
    let mut overview = Overview::new(&["1280x800"]);
    let was = drawn(&overview.desk, 1);
    let own = overview.workspace(1);
    let (x, y) = overview.middle(1);
    pointer(&overview.desk, x, y);
    button(&overview.desk, true);
    pointer(&overview.desk, x + 5., y);
    overview.desk.advance(ms(400));
    overview.desk.frame();
    let [_, _, width, _] = drawn(&overview.desk, 1);
    assert!((width - was[2] - 10.).abs() <= 1., "it is only pointed at: {width}, {was:?}");

    overview.carry(1, (300., 60.));
    let [left, top, width, height] = drawn(&overview.desk, 1);
    near([left, top, width, height], [300. - 128., 60. - 128. * 2. / 3., 256., 256. * 2. / 3.]);
    // It is seen through.
    let [_, _, blue, _] = overview.desk.capture(1).at(300, 60);
    assert!((60..200).contains(&blue), "{blue}");
    overview.lets_go();
    near(drawn(&overview.desk, 1), was);
    assert_eq!(overview.workspace(1), own);
    let (x, y) = overview.middle(1);
    assert_eq!(overview.desk.capture(1).at(x as u32, y as u32)[2], 0xe4);
    assert_eq!(overview.desk.report().windows.last().unwrap().0, 2, "it was not used");
}

#[test]
fn on_the_way_back_it_goes_on_from_the_hand() {
    let overview = Overview::new(&["1280x800"]);
    let was = drawn(&overview.desk, 1);
    overview.carry(1, (300., 60.));
    let hand = drawn(&overview.desk, 1);
    button(&overview.desk, false);
    overview.desk.advance(ms(16));
    overview.desk.frame();
    let [left, top, width, _] = drawn(&overview.desk, 1);
    let (x, y) = overview.middle(1);
    let blue = overview.desk.capture(1).at(x as u32, y as u32)[2];
    assert!(blue < 200, "it is seen through as in the hand: {blue}");
    let (x, y) = overview.middle(2);
    assert_eq!(overview.desk.capture(1).at(x as u32, y as u32), rgba(GREEN), "the other one stays as it is");
    let between = |at: f64, a: f64, b: f64| (at - a) / (b - a);
    for share in [between(top, hand[1], was[1]), between(width, hand[2], was[2])] {
        assert!((0.0..0.6).contains(&share), "{share}: {left} {top} {width}, {hand:?} {was:?}");
    }
}

#[test]
fn a_preview_lands_on_the_workspace_beside() {
    let mut overview = Overview::new(&["1280x800"]);
    let own = overview.workspace(1);
    overview.carry(1, (1277., 400.));
    overview.lets_go();
    let there = overview.workspace(1);
    assert_ne!(there, own);
    assert_eq!((overview.place(there), overview.workspace(2)), ((1, 1), own));
    assert_eq!(overview.last("Workspace", own, "active"), 1, "the user stays");
    // There it is a preview like the others.
    overview.desk.control(&Command::Overview { view: 0 });
    overview.desk.advance(ms(1000));
    assert_eq!(super::place(&overview.desk, 1), [100., 100., 600., 400.]);
}

#[test]
fn between_two_workspaces_it_gets_a_new_one() {
    let mut overview = Overview::new(&["1280x800"]);
    // With something on the next one it is between two in use.
    overview.carry(2, (1277., 400.));
    overview.lets_go();
    let (own, next) = (overview.workspace(1), overview.workspace(2));
    let (from, to) = overview.gap();
    assert!(to - from >= 10., "{from} {to}");
    let middle = ((from + to) / 2.) as u32;
    let bare = overview.desk.capture(1).at(middle, 300);
    overview.carry(1, ((from + to) / 2., 400.));
    assert_ne!(overview.desk.capture(1).at(middle, 300), bare, "a line says so");
    overview.lets_go();
    let new = overview.workspace(1);
    assert!(new != own && new != next);
    assert_eq!((overview.place(own).0, overview.place(new).0, overview.place(next).0), (0, 1, 2));
}

#[test]
fn held_over_the_next_workspace_it_brings_that_to_the_front() {
    let mut overview = Overview::new(&["1280x800"]);
    let own = overview.workspace(1);
    overview.carry(1, (1277., 400.));
    overview.desk.advance(ms(400));
    assert_eq!(overview.last("Workspace", own, "active"), 1);
    overview.desk.advance(ms(100));
    assert_eq!(overview.last("Workspace", own, "active"), 0);
    overview.desk.advance(ms(500));
    // Over the one in front now.
    pointer(&overview.desk, 640., 400.);
    overview.lets_go();
    let there = overview.workspace(1);
    assert_ne!(there, own);
    assert_eq!(overview.last("Workspace", there, "active"), 1);
    let (x, _) = overview.middle(1);
    assert!((x - 640.).abs() < 2., "alone in the middle: {x}");
}

#[test]
fn it_goes_to_another_display() {
    let mut overview = Overview::new(&["1280x800", "1280x800"]);
    overview.carry(1, (1290., 20.));
    overview.lets_go();
    let there = overview.workspace(1);
    assert_eq!(overview.place(there), (0, 2));
    let [left, ..] = super::place(&overview.desk, 1);
    assert!((1280. ..2560.).contains(&left));
}

#[test]
fn escape_and_the_end_of_the_overview_leave_it_where_it_was() {
    for escape in [true, false] {
        let mut overview = Overview::new(&["1280x800"]);
        let own = overview.workspace(1);
        overview.carry(1, (1277., 400.));
        if escape {
            for pressed in [true, false] {
                overview.desk.control(&Command::Key { code: ESCAPE, pressed });
            }
        } else {
            overview.desk.control(&Command::Overview { view: 0 });
        }
        overview.lets_go();
        assert_eq!(overview.workspace(1), own);
        overview.desk.control(&Command::Overview { view: 0 });
        overview.desk.advance(ms(1000));
        overview.desk.frame();
        near(drawn(&overview.desk, 1), [100., 100., 600., 400.]);
        assert_eq!(overview.desk.capture(1).at(200, 200)[2], 0xe4);
    }
}

#[test]
fn a_window_goes_with_its_dialog_and_by_a_finger_too() {
    let mut overview =
        Overview::of(Desk::start(&["1280x800"]), |desk, app| dialog_of(desk, app, (600, 400), (200, 100)).into());
    let (x, y) = overview.middle(1);
    let touch = |touch| overview.desk.control(&Command::Touch(touch));
    touch(Touch::Down { finger: 0, x, y });
    touch(Touch::Move { finger: 0, x: x + 20., y });
    touch(Touch::Move { finger: 0, x: 1277., y: 400. });
    overview.desk.advance(ms(300));
    overview.desk.frame();
    let [window, dialog] = [1, 2].map(|number| drawn(&overview.desk, number));
    near(
        [dialog[2], dialog[3], dialog[0] + dialog[2] / 2., 0.],
        [window[2] / 3., window[3] / 4., window[0] + window[2] / 2., 0.],
    );
    touch(Touch::Up { finger: 0 });
    overview.desk.advance(ms(1000));
    let there = overview.workspace(1);
    assert_eq!((overview.place(there).0, overview.workspace(2)), (1, there));
}

#[test]
fn a_preview_whose_window_closes_in_the_hand_leaves_nothing_behind() {
    let mut overview = Overview::new(&["1280x800"]);
    let own = overview.workspace(1);
    overview.carry(1, (1277., 400.));
    let window = overview.windows.remove(0);
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    overview.app.sync();
    overview.desk.advance(ms(1000));
    assert_eq!(overview.last("Workspace", own, "active"), 1, "an empty hand brings nothing to the front");
    overview.lets_go();
    let picture = overview.desk.capture(1);
    assert!(picture.pixels.chunks(4).all(|pixel| pixel[2] != 0xe4), "none of it is left");
    let (x, _) = overview.middle(2);
    assert!((x - 640.).abs() < 2., "{x}");
}

#[test]
fn a_line_is_there_only_while_the_hand_is_between_two_workspaces() {
    let mut overview = Overview::new(&["1280x800"]);
    overview.carry(2, (1277., 400.));
    overview.lets_go();
    let (from, to) = overview.gap();
    let middle = (from + to) / 2.;
    let line = |overview: &Overview| {
        overview.desk.frame();
        overview.desk.capture(1).at(middle as u32, 300)
    };
    let bare = line(&overview);
    overview.carry(1, (middle, 15.));
    assert_eq!(line(&overview), bare, "it is above them");
    pointer(&overview.desk, middle, 400.);
    assert_ne!(line(&overview), bare);
    pointer(&overview.desk, 300., 60.);
    assert_eq!(line(&overview), bare, "the hand went on");
    pointer(&overview.desk, middle, 400.);
    assert_ne!(line(&overview), bare);
    overview.desk.control(&Command::Key { code: ESCAPE, pressed: true });
    overview.desk.advance(ms(1000));
    assert_eq!(line(&overview), bare, "nothing is in the hand");
}

#[test]
fn a_hand_that_only_crosses_the_next_workspace_brings_nothing_to_the_front() {
    let mut overview = Overview::new(&["1280x800"]);
    let own = overview.workspace(1);
    overview.carry(1, (1277., 400.));
    pointer(&overview.desk, 300., 60.);
    overview.desk.advance(ms(1000));
    assert_eq!(overview.last("Workspace", own, "active"), 1);
}

#[test]
fn from_one_workspace_that_came_to_the_front_it_goes_on_to_the_next() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "workspaces.count = 3");
    let mut overview =
        Overview::of(desk, |desk, app| vec![window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE)]);
    overview.carry(1, (1277., 400.));
    for _ in 0..2 {
        overview.desk.advance(ms(1500));
        pointer(&overview.desk, 1276., 400.);
        pointer(&overview.desk, 1277., 400.);
    }
    pointer(&overview.desk, 640., 400.);
    overview.lets_go();
    let there = overview.workspace(1);
    assert_eq!((overview.place(there).0, overview.last("Workspace", there, "active")), (2, 1));
}

#[test]
fn it_is_seen_on_the_display_where_the_hand_is() {
    let overview = Overview::new(&["1280x800", "1280x800"]);
    let bare = [1, 2].map(|output| overview.desk.capture(output).at(320, 60));
    overview.carry(1, (1600., 60.));
    let seen = |output| overview.desk.capture(output).at(320, 60);
    assert!(seen(2)[2] > bare[1][2] + 20, "{:?} {bare:?}", seen(2));
    pointer(&overview.desk, 320., 60.);
    overview.desk.frame();
    assert!(seen(1)[2] > bare[0][2] + 20, "{:?} {bare:?}", seen(1));
    assert_eq!(seen(2), bare[1]);
}

#[test]
fn a_display_that_goes_leaves_it_where_it_was() {
    let mut overview = Overview::new(&["1280x800", "1280x800"]);
    let (was, own) = (drawn(&overview.desk, 1), overview.workspace(1));
    overview.carry(1, (1600., 60.));
    overview.desk.control(&Command::Disconnect { output: 2 });
    overview.desk.advance(ms(1000));
    overview.desk.frame();
    near(drawn(&overview.desk, 1), was);
    overview.lets_go();
    assert_eq!(overview.workspace(1), own);
    let (x, y) = overview.middle(1);
    assert_eq!(overview.desk.capture(1).at(x as u32, y as u32)[2], 0xe4);
}

#[test]
fn with_reduced_motion_it_is_small_at_once() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "motion.reduced = true");
    let overview = Overview::of(desk, |desk, app| vec![window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE)]);
    let (x, y) = overview.middle(1);
    pointer(&overview.desk, x, y);
    button(&overview.desk, true);
    pointer(&overview.desk, x + 20., y);
    overview.desk.frame();
    assert!((drawn(&overview.desk, 1)[2] - 256.).abs() <= 1., "{:?}", drawn(&overview.desk, 1));
}

#[test]
fn what_opens_meanwhile_does_not_take_it_out_of_the_hand() {
    let mut overview = Overview::new(&["1280x800"]);
    overview.carry(1, (300., 60.));
    let was = drawn(&overview.desk, 1);
    let red = window_at(&overview.desk, &mut overview.app, "red", (500., 100.), (300, 200), RED);
    overview.windows.push(red);
    overview.desk.advance(ms(500));
    pointer(&overview.desk, 301., 60.);
    overview.desk.frame();
    let now = drawn(&overview.desk, 1);
    near(now, [was[0] + 1., was[1], was[2], was[3]]);
}

#[test]
fn it_is_held_by_the_point_where_it_was_taken_also_when_its_dialog_is_larger() {
    let overview =
        Overview::of(Desk::start(&["1280x800"]), |desk, app| dialog_of(desk, app, (300, 200), (500, 300)).into());
    overview.carry(1, (640., 80.));
    let (x, y) = overview.middle(1);
    assert!((x - 640.).abs() <= 1. && (y - 80.).abs() <= 1., "{x} {y}");
}

#[test]
fn one_on_every_workspace_goes_to_none() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "[[windows.rule]]\napp = \"blue\"\nevery-workspace = true");
    let mut overview = Overview::of(desk, |desk, app| {
        let blue = window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE);
        vec![blue, window_at(desk, app, "green", (800., 400.), (300, 200), GREEN)]
    });
    overview.carry(2, (1277., 400.));
    overview.lets_go();
    let (own, next) = (overview.workspace(1), overview.workspace(2));
    let (from, to) = overview.gap();
    let middle = (from + to) / 2.;
    let bare = overview.desk.capture(1).at(middle as u32, 300);
    overview.carry(1, (middle, 400.));
    assert_eq!(overview.desk.capture(1).at(middle as u32, 300), bare, "no line says that there would be a new one");
    overview.lets_go();
    assert_eq!((overview.workspace(1), overview.place(next).0), (own, 1));
}

#[test]
fn the_pointer_is_a_closed_hand_with_it() {
    let overview = Overview::of(with_pointer(&["1280x800"]), |desk, app| {
        vec![window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE)]
    });
    let shape =
        |color| once(&overview.desk, 1, |image| image.bounds(rgba(color)).is_some_and(|at| at[2..] == [8., 8.]));
    overview.carry(1, (300., 60.));
    shape(WHITE);
    button(&overview.desk, false);
    shape(RED);
}

#[test]
fn it_goes_where_it_is_let_go_also_when_that_is_another_workspace_by_then() {
    let mut overview = Overview::new(&["1280x800"]);
    overview.carry(2, (1277., 400.));
    overview.lets_go();
    let next = overview.workspace(2);
    overview.carry(1, (640., 400.));
    overview.model.activate_workspace(next);
    overview.shell.sync();
    overview.desk.advance(ms(1000));
    overview.lets_go();
    assert_eq!(overview.workspace(1), next);
}

#[test]
fn nothing_of_the_shell_hears_of_the_pointer_or_is_beside_it_meanwhile() {
    let mut overview = Overview::new(&["1280x800"]);
    let panel = overview.shell.part(Role::Panel, "", Some(0), (0, 32));
    overview.shell.fill(&panel, (1280, 32), RED);
    let labels = overview.shell.part(Role::Labels, "", Some(0), (1280, 800));
    overview.shell.paint(&labels.surface, (1280, 800), LABEL);
    labels.role.add_part(Kind::Picture, Attach::WindowBottom, 1, Driver::Hover, 0, 20., 10.);
    (0..2).for_each(|at| labels.role.add_stop(at, 0., 0., -10., 0., 20., 10., 0., 0., 0., 1., 0));
    labels.surface.commit();
    overview.shell.sync();
    overview.desk.advance(ms(500));
    let label = |overview: &Overview| overview.desk.capture(1).bounds(rgba(LABEL));
    assert!(label(&overview).is_some());
    overview.shell.forget();
    overview.carry(1, (640., 10.));
    assert_eq!(label(&overview), None);
    overview.shell.sync();
    assert_eq!(overview.shell.last(&overview.shell.pointer, "Enter"), None);
    overview.lets_go();
    assert!(label(&overview).is_some());
}

#[test]
fn on_another_display_than_the_first_it_goes_back_from_the_hand_too() {
    let overview = Overview::of(Desk::start(&["1280x800", "1280x800"]), |desk, app| {
        pointer(desk, 1900., 400.);
        vec![window_at(desk, app, "blue", (1380., 100.), (600, 400), BLUE)]
    });
    // Where it is drawn is told in the pixels of its display.
    let (x, y) = overview.middle(1);
    pointer(&overview.desk, 1280. + x, y);
    button(&overview.desk, true);
    pointer(&overview.desk, 1300. + x, y);
    pointer(&overview.desk, 1580., 60.);
    overview.desk.advance(ms(300));
    overview.desk.frame();
    let hand = drawn(&overview.desk, 1);
    button(&overview.desk, false);
    overview.desk.advance(ms(16));
    overview.desk.frame();
    let back = drawn(&overview.desk, 1);
    assert!((back[0] - hand[0]).abs() < 100. && (back[1] - hand[1]).abs() < 200., "{hand:?} {back:?}");
}

#[test]
fn one_that_has_not_answered_its_size_is_stretched_in_the_hand_too() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(300));
    window.toplevel.set_maximized();
    app.sync();
    desk.advance(ms(300));
    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(350));
    pointer(&desk, 640., 400.);
    button(&desk, true);
    pointer(&desk, 660., 400.);
    pointer(&desk, 640., 100.);
    desk.advance(ms(280));
    let picture = desk.capture(1);
    let blue = |x: u32, y: u32| picture.at(x, y)[2];
    // It is 256 by 160 there.
    let [middle, corner, beside] = [blue(640, 100), blue(755, 150), blue(780, 150)];
    assert!(middle.abs_diff(corner) < 40 && corner > beside + 20, "{middle} {corner} {beside}");
}

#[test]
fn a_monitor_that_is_lost_waits_until_the_hand_has_let_go_of_a_preview() {
    let mut overview = Overview::of(Desk::start(&["1280x800", "1280x800"]), |desk, app| {
        let blue = window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE);
        pointer(desk, 1900., 400.);
        vec![blue, window_at(desk, app, "green", (1380., 100.), (300, 200), GREEN)]
    });
    let (own, other) = (overview.workspace(1), overview.workspace(2));
    assert_eq!(overview.place(other).1, 2);
    let outputs = |overview: &Overview| overview.desk.report().outputs.len();
    overview.carry(1, (640., 700.));
    overview.desk.control(&Command::Lose { output: 2 });
    overview.desk.advance(ms(5000));
    assert_eq!((outputs(&overview), overview.workspace(2)), (2, other));
    pointer(&overview.desk, 1277., 400.);
    overview.lets_go();
    assert_eq!(outputs(&overview), 1);
    let there = overview.workspace(1);
    assert!(there != own && overview.place(there).1 == 1, "{own} {there}");
    let green = overview.workspace(2);
    assert_eq!(overview.place(green).1, 1);
}

#[test]
fn the_pointer_is_on_nothing_while_a_finger_has_a_preview() {
    let mut overview = Overview::new(&["1280x800"]);
    let panel = overview.shell.part(Role::Panel, "", Some(0), (0, 32));
    overview.shell.fill(&panel, (1280, 32), RED);
    overview.desk.advance(ms(500));
    let (x, y) = overview.middle(1);
    let touch = |overview: &Overview, touch| overview.desk.control(&Command::Touch(touch));
    let enters = |overview: &mut Overview| {
        overview.shell.forget();
        pointer(&overview.desk, 640., 300.);
        pointer(&overview.desk, 640., 10.);
        overview.shell.sync();
        overview.shell.last(&overview.shell.pointer, "Enter").is_some()
    };
    assert!(enters(&mut overview));
    touch(&overview, Touch::Down { finger: 0, x, y });
    touch(&overview, Touch::Move { finger: 0, x: x + 20., y });
    touch(&overview, Touch::Move { finger: 0, x: 300., y: 600. });
    assert!(!enters(&mut overview));
    touch(&overview, Touch::Up { finger: 0 });
    assert!(enters(&mut overview));
}

#[test]
fn it_goes_back_when_a_display_comes_in_another_size() {
    let overview = Overview::of(Desk::start(&["1280x800", "1280x800"]), |desk, app| {
        pointer(desk, 1900., 400.);
        vec![window_at(desk, app, "blue", (1380., 100.), (600, 400), BLUE)]
    });
    let ([.., was, _], (x, y)) = (drawn(&overview.desk, 1), overview.middle(1));
    pointer(&overview.desk, 1280. + x, y);
    button(&overview.desk, true);
    pointer(&overview.desk, 1300. + x, y);
    pointer(&overview.desk, 1580., 60.);
    let width = |ms: u64| {
        overview.desk.advance(std::time::Duration::from_millis(ms));
        overview.desk.frame();
        drawn(&overview.desk, 1)[2]
    };
    assert!((width(300) - 256.).abs() <= 1.);
    overview.desk.control(&Command::Lose { output: 1 });
    overview.desk.control(&Command::ComeBack { output: 1 });
    overview.desk.control(&Command::Refuse { output: 1, size: (640, 480) });
    // Its first picture waits for a panel.
    assert!((width(600) - 256.).abs() <= 1., "it is not lit yet");
    overview.desk.control(&Command::Lit { output: 1 });
    // It is not pointed at any more, for which it was ten pixels larger.
    assert!((width(1000) + 10. - was).abs() <= 1.);
}
