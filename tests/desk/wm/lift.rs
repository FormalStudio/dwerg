//! Previews that a hand takes to another workspace or display.

use dwerg_comp::control::{Command, Touch};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;

use super::{
    BLUE, ESCAPE, GREEN, app, button,
    dialogs::{dialog_of, drawn},
    ms, pointer, shell,
};
use crate::windows::{
    client::{App, Window},
    window_at,
};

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
        Self::of(outputs, |desk, app| {
            let blue = window_at(desk, app, "blue", (100., 100.), (600, 400), BLUE);
            vec![blue, window_at(desk, app, "green", (800., 400.), (300, 200), GREEN)]
        })
    }

    fn of(outputs: &[&str], windows: impl Fn(&Desk, &mut App) -> Vec<Window>) -> Self {
        let desk = Desk::start(outputs);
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
    let mut overview = Overview::of(&["1280x800"], |desk, app| dialog_of(desk, app, (600, 400), (200, 100)).into());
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
