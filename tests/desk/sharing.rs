//! The question what an app may see, in the real shell, and what the portal gets for an answer.

use std::{
    os::unix::net::UnixStream,
    thread,
    time::{Duration, Instant},
};

use dwerg_comp::control::{Client, Command};
use dwerg_portal::picture::{Want, take};
use dwerg_protocol::share::client::{
    dwerg_share_manager_v1::DwergShareManagerV1,
    dwerg_share_v1::{Device, DwergShareV1, Kind, Purpose},
};
use dwerg_test::{Desk, Image, golden};
use wayland_client::{Connection, Proxy};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1, Options,
};

use crate::{
    stage::{ENTER, ESCAPE, LEFT, Scene, Stage, TAB},
    windows::client::App,
};

const SPACE: u32 = 57;

/// An app that asks through a portal, with the windows it can choose from.
struct Asked {
    stage: Stage,
    portal: App,
    share: DwergShareV1,
}

fn scene() -> Scene<'static> {
    Scene {
        outputs: &["1000x800"],
        apps: &[("Call", ""), ("Notes", ""), ("Files", "")],
        windows: &["Notes: Shopping list", "Files: Pictures"],
        ..Scene::default()
    }
}

/// Waits until the dialog is there, or is not.
fn wait(stage: &Stage, open: bool) {
    stage.rest(|report| report.surfaces.iter().any(|s| s.name == "sharing" && s.picture.is_some() && s.open) == open);
    stage.settle();
}

/// As long as nothing has to be pressed before the dialog takes anything.
fn read() {
    thread::sleep(Duration::from_millis(510));
}

fn keys(stage: &Stage, keys: &[u32]) {
    for key in keys {
        read();
        stage.key(*key);
    }
}

fn ask(stage: &Stage, kinds: Kind, several: bool, purpose: Purpose, lasts: bool) -> (App, DwergShareV1) {
    let mut portal = App::new(stage.desk.connect_as(Client::Portal).connection.clone());
    let share = portal.bind::<DwergShareManagerV1>().create_share(&portal.handle, ());
    share.set_app("org.example.Call".into());
    share.set_kinds(kinds, several.into());
    if lasts {
        share.offer_to_remember();
    }
    share.ask(purpose);
    portal.sync();
    wait(stage, true);
    (portal, share)
}

/// Share the display for the duration of a check in the running shell.
pub(super) fn during_cast<T>(stage: &Stage, check: impl FnOnce() -> T) -> T {
    let (mut portal, share) = ask(stage, Kind::Display, false, Purpose::Cast, false);
    keys(stage, &[TAB, SPACE, TAB, TAB, ENTER]);
    wait(stage, false);
    portal.sync();
    assert!(portal.last(&share, "Granted").is_some(), "{:?}", portal.told(&share));
    let result = check();
    share.destroy();
    portal.sync();
    stage.settle();
    result
}

impl Asked {
    fn new(scene: Scene, kinds: Kind, several: bool, purpose: Purpose) -> Self {
        Self::with(scene, kinds, several, purpose, false)
    }

    /// The same with one that can be remembered.
    fn with(scene: Scene, kinds: Kind, several: bool, purpose: Purpose, lasts: bool) -> Self {
        let stage = scene.open();
        let (portal, share) = ask(&stage, kinds, several, purpose, lasts);
        Self { stage, portal, share }
    }

    fn told(&mut self) -> Vec<&str> {
        self.portal.sync();
        self.portal.told(&self.share)
    }
}

#[test]
fn the_dialog_in_dark_and_light() {
    for style in ["dark", "light"] {
        let settings = format!("appearance.style = {style:?}");
        let both = Kind::Display | Kind::Window;
        let asked = Asked::new(Scene { settings: &settings, ..scene() }, both, false, Purpose::Cast);
        // The one that is used last comes first among the windows.
        keys(&asked.stage, &[TAB, TAB, SPACE]);
        golden!("sharing", &format!("dialog-{style}"), asked.stage.desk.capture(1));
    }
}

/// More than there is room for, in letters from the right, on a small display. A title turns nothing round.
#[test]
fn the_dialog_with_more_than_it_shows() {
    let windows = &["Notes: \u{202e}One", "Notes: Two", "Files: Three", "Files: Four", "Notes: Five", "Notes: Six"];
    let small = Scene { outputs: &["800x600@60*1"], windows, language: "ar_EG.UTF-8", ..scene() };
    let asked = Asked::new(small, Kind::Window, true, Purpose::Cast);
    keys(&asked.stage, &[TAB, SPACE, TAB, SPACE]);
    golden!("sharing", "dialog-many", asked.stage.desk.capture(1));
}

#[test]
fn the_app_gets_what_is_chosen_and_nothing_before_that() {
    let mut asked = Asked::new(scene(), Kind::Display | Kind::Window, true, Purpose::Cast);
    // The button does nothing while nothing is chosen. A display and two windows come before the two buttons.
    keys(&asked.stage, &[TAB, TAB, TAB, TAB, TAB, ENTER]);
    wait(&asked.stage, true);
    assert_eq!(asked.told(), [""; 0]);
    keys(&asked.stage, &[TAB, SPACE, TAB, SPACE, TAB, TAB, TAB, ENTER]);
    wait(&asked.stage, false);
    let told = asked.told();
    assert!(told[0].starts_with("Display { index: 0") && told[1].contains("title: \"Pictures\""), "{told:?}");
    assert_eq!(told[2..], ["Granted { yes: Value(Once) }"]);
}

/// The switch comes after the list, and before the buttons.
#[test]
fn the_app_is_remembered_with_the_switch_on() {
    for (style, language, switch, yes) in
        [("light", "en_US.UTF-8", &[TAB][..], "Once"), ("dark", "ar_EG.UTF-8", &[TAB, SPACE], "Remembered")]
    {
        let settings = format!("appearance.style = {style:?}");
        let scene = Scene { settings: &settings, language, ..scene() };
        let mut asked = Asked::with(scene, Kind::Display, false, Purpose::Cast, true);
        keys(&asked.stage, &[TAB, SPACE]);
        keys(&asked.stage, switch);
        asked.stage.settle();
        golden!("sharing", &format!("dialog-remember-{style}"), asked.stage.desk.capture(1));
        keys(&asked.stage, &[TAB, TAB, ENTER]);
        wait(&asked.stage, false);
        assert_eq!(asked.told().last().copied(), Some(&*format!("Granted {{ yes: Value({yes}) }}")));
    }
}

#[test]
fn escape_and_the_first_button_are_a_no() {
    for no in [&[ESCAPE][..], &[TAB, SPACE, TAB, ENTER]] {
        let mut asked = Asked::new(scene(), Kind::Display, false, Purpose::Cast);
        keys(&asked.stage, no);
        wait(&asked.stage, false);
        assert_eq!(asked.told(), ["Refused { why: Value(User) }"]);
    }
}

/// There is nothing to choose, so the two buttons are all there is.
#[test]
fn an_app_that_wants_the_hands_and_no_picture_gets_them_with_the_second_button() {
    for (style, answer, told) in [
        ("dark", &[TAB, TAB, ENTER][..], "Granted { yes: Value(Once) }"),
        ("light", &[TAB, ENTER], "Refused { why: Value(User) }"),
    ] {
        let settings = format!("appearance.style = {style:?}");
        let stage = Scene { settings: &settings, ..scene() }.open();
        let mut portal = App::new(stage.desk.connect_as(Client::Portal).connection.clone());
        let share = portal.bind::<DwergShareManagerV1>().create_share(&portal.handle, ());
        share.set_app("org.example.Call".into());
        share.set_kinds(Kind::empty(), 0);
        share.set_devices(Device::Keyboard | Device::Pointer);
        let _control = share.get_control(&portal.handle, ());
        share.ask(Purpose::Control);
        portal.sync();
        wait(&stage, true);
        assert_eq!(portal.told(&share), [""; 0]);
        golden!("sharing", &format!("dialog-control-{style}"), stage.desk.capture(1));
        keys(&stage, answer);
        wait(&stage, false);
        portal.sync();
        assert_eq!(portal.told(&share), [told]);
    }
}

/// One that hangs is in the way of nobody: its pictures end before it is told, and it gets no new ones.
#[test]
fn a_portal_that_goes_on_after_the_end_gets_no_picture() {
    let mut asked = Asked::new(scene(), Kind::Display, false, Purpose::Cast);
    let handle = asked.portal.handle.clone();
    let copies: ExtImageCopyCaptureManagerV1 = asked.portal.bind();
    let early = copies.create_session(&asked.share.get_source(0, &handle, ()), Options::empty(), &handle, ());
    asked.portal.sync();
    assert_eq!(asked.portal.told(&early), ["Stopped"], "before the answer");
    keys(&asked.stage, &[TAB, SPACE, TAB, TAB, ENTER]);
    wait(&asked.stage, false);

    let source = asked.share.get_source(0, &handle, ());
    let session = copies.create_session(&source, Options::empty(), &handle, ());
    asked.portal.sync();
    assert!(asked.portal.last(&session, "Done").is_some());
    let mut shell = App::new(asked.stage.desk.connect_as(Client::Shell).connection.clone());
    let desktop = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let share = shell.last(&desktop, "Share {").unwrap();
    let share = share.split("share: ").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    asked.portal.forget();
    desktop.end_share(share);
    shell.sync();
    asked.portal.sync();
    assert_eq!(asked.portal.order(&[session.id(), asked.share.id()]), ["Stopped", "Ended"]);
    let late = [source, asked.share.get_source(0, &handle, ())];
    let late = late.map(|source| copies.create_session(&source, Options::empty(), &handle, ()));
    asked.portal.sync();
    late.iter().for_each(|late| assert_eq!(asked.portal.told(late), ["Stopped"]));
}

/// Takes a picture as the portal does, with the user doing this.
pub(crate) fn picture(desk: &Desk, want: Want, user: impl FnOnce()) -> Result<Option<Image>, String> {
    let socket = UnixStream::connect(desk.listen(Client::Portal)).unwrap();
    let connection = Connection::from_socket(socket).unwrap();
    let takes = thread::spawn(move || take(&connection, "org.example.Call", want).map_err(|error| error.to_string()));
    user();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !takes.is_finished() {
        assert!(Instant::now() < deadline, "no picture comes");
        desk.frame();
        // The time by the desk's clock is limited, and goes slower than this one.
        thread::sleep(Duration::from_millis(20));
    }
    let picture = takes.join().unwrap()?;
    Ok(picture.map(|picture| Image { width: picture.width(), height: picture.height(), pixels: picture.into_raw() }))
}

/// One that was taken over asks for the picture of all displays, which is no question, and goes on asking.
#[test]
fn a_share_for_a_picture_gives_one_and_is_over_soon() {
    let desk = Desk::start(&["320x240@60"]);
    let mut portal = App::new(desk.connect_as(Client::Portal).connection.clone());
    let handle = portal.handle.clone();
    let share = portal.bind::<DwergShareManagerV1>().create_share(&handle, ());
    share.ask(Purpose::Picture);
    let copies: ExtImageCopyCaptureManagerV1 = portal.bind();
    let source = share.get_source(0, &handle, ());
    let session = || copies.create_session(&source, Options::empty(), &handle, ());
    let sessions = [session(), session()];
    portal.sync();
    // Both ask before either has it.
    let buffer = portal.buffer((320, 240), |_, _| 0);
    let other = portal.buffer((320, 240), |_, _| 0);
    let frames = [(&sessions[0], &buffer), (&sessions[1], &other)].map(|(session, buffer)| {
        let frame = session.create_frame(&handle, ());
        frame.attach_buffer(buffer);
        frame.capture();
        frame
    });
    portal.sync();
    let deadline = Instant::now() + Duration::from_secs(20);
    while sessions.iter().any(|session| portal.last(session, "Stopped").is_none()) {
        assert!(Instant::now() < deadline, "it goes on");
        desk.frame();
        portal.sync();
    }
    let ready = frames.iter().filter(|frame| portal.last(*frame, "Ready").is_some()).count();
    assert_eq!(ready, 1);
    let late = [session(), copies.create_session(&share.get_source(0, &handle, ()), Options::empty(), &handle, ())];
    portal.sync();
    late.iter().for_each(|late| assert_eq!(portal.told(late), ["Stopped"]));

    assert!(portal.last(&share, "Ended").is_none());
    desk.advance(Duration::from_secs(10));
    portal.sync();
    assert!(portal.last(&share, "Ended").is_some());
}

/// Of one that was not taken there is none either.
#[test]
fn a_share_for_a_picture_that_is_not_taken_ends_by_itself() {
    let desk = Desk::start(&["320x240@60"]);
    let mut portal = App::new(desk.connect_as(Client::Portal).connection.clone());
    let handle = portal.handle.clone();
    let share = portal.bind::<DwergShareManagerV1>().create_share(&handle, ());
    share.ask(Purpose::Picture);
    let copies: ExtImageCopyCaptureManagerV1 = portal.bind();
    let source = share.get_source(0, &handle, ());
    let session = copies.create_session(&source, Options::empty(), &handle, ());
    portal.sync();
    portal.forget();
    desk.advance(Duration::from_secs(11));
    portal.sync();
    assert_eq!(portal.order(&[session.id(), share.id()]), ["Stopped", "Ended"]);
}

/// Holds the button from here to there, with something done before it is let go.
fn drag(stage: &Stage, from: (f64, f64), to: (f64, f64), held: impl FnOnce()) {
    wait(stage, true);
    read();
    stage.point(from.0, from.1);
    stage.button(true);
    stage.point(to.0, to.1);
    held();
    stage.desk.control(&Command::Button { code: LEFT, pressed: false });
}

/// What the user marks is what the app gets, without the marks and the line that says what to do.
#[test]
fn a_piece_that_is_marked_is_what_the_app_gets() {
    let stage = scene().open();
    let before = stage.desk.capture(1);
    let marks = || {
        drag(&stage, (700., 640.), (300., 440.), || golden!("sharing", "area", stage.desk.capture(1)));
    };
    let piece = picture(&stage.desk, Want::Area, marks).unwrap().unwrap();
    assert!(piece == before.part((300, 440, 400, 200)), "it is another picture");

    let presses = || drag(&stage, (400., 500.), (420., 510.), || {});
    let pixel = picture(&stage.desk, Want::Pixel, presses).unwrap().unwrap();
    assert_eq!((pixel.width, pixel.height, pixel.at(0, 0)), (1, 1, before.at(420, 510)));

    wait(&stage, false);
    let refuses = || {
        wait(&stage, true);
        keys(&stage, &[ESCAPE]);
    };
    assert!(picture(&stage.desk, Want::Area, refuses).unwrap().is_none());
}

/// The same on a display that is turned, and on one whose pixels are not those that the pointer counts.
#[test]
fn a_piece_of_a_turned_and_of_a_scaled_display_is_the_one_that_was_marked() {
    let turned = "[[display]]\nmodel = 'Headless 1'\ntransform = '90'";
    for (output, settings, piece) in
        [("1000x800@60", turned, (201, 301, 300, 400)), ("1250x1000@60*1.25", "", (251, 376, 376, 501))]
    {
        let stage = Scene { outputs: &[output], ..scene() }.open();
        if !settings.is_empty() {
            stage.desk.control(&Command::Settings { toml: settings.into() });
            stage.settle();
        }
        let before = stage.desk.capture(1);
        if !settings.is_empty() {
            assert_eq!((before.width, before.height), (800, 1000));
        }
        let marks = || drag(&stage, (201., 301.), (501., 701.), || {});
        let taken = picture(&stage.desk, Want::Area, marks).unwrap().unwrap();
        let (x, y, width, height) = piece;
        assert_eq!((taken.width, taken.height), (width, height), "{output}");
        for (right, down) in [(0, 0), (width - 1, 0), (0, height - 1), (width - 1, height - 1)] {
            assert_eq!(taken.at(right, down), before.at(x + right, y + down), "{output} at {right},{down}");
        }
        assert!(taken == before.part(piece), "{output}: it is another picture");
        // It would not be the same one pixel beside it, or this said nothing.
        assert!(taken != before.part((x + 1, y, width, height)) && taken != before.part((x, y + 1, width, height)));
    }
}

#[test]
fn all_displays_are_one_picture_and_none_under_the_lock() {
    let desk = Desk::start(&["320x240@60", "200x100@60"]);
    let all = picture(&desk, Want::All, || {}).unwrap().unwrap();
    assert_eq!((all.width, all.height), (520, 240));
    assert!(all.part((0, 0, 320, 240)) == desk.capture(1), "the first is another picture");
    desk.control(&Command::Lock(true));
    assert!(picture(&desk, Want::All, || {}).is_err());
}

/// A press on the sign is all it takes, whatever else is in the bar.
#[test]
fn the_bar_says_that_the_screen_is_shared_and_ends_it() {
    golden!("sharing", "bar", ends_by_its_sign(scene()));
    // The sign is all that is there of a bar that hides.
    golden!(
        "sharing",
        "bar-hidden",
        ends_by_its_sign(Scene { settings: "appearance.style = \"dark\"\nbar.hide = \"always\"", ..scene() })
    );
}

/// The bar of a shared screen, which is shared no more after a press on the sign.
fn ends_by_its_sign(scene: Scene) -> Image {
    let toml = scene.settings.into();
    let mut asked = Asked::new(scene, Kind::Display, false, Purpose::Cast);
    asked.stage.desk.control(&Command::Settings { toml });
    keys(&asked.stage, &[TAB, SPACE, TAB, TAB, ENTER]);
    wait(&asked.stage, false);
    asked.stage.settle();
    let there = asked.stage.bar(1, 32);
    let orange = |bar: &Image| {
        let is_it = |x: &u32| (0..32).any(|y| matches!(bar.at(*x, y), [230..=255, 100..=150, 0..=60, _]));
        (0..bar.width).filter(is_it).collect::<Vec<_>>()
    };
    let sign = orange(&there);
    let middle = f64::from(sign[0] + sign[sign.len() - 1]) / 2.;
    asked.told();
    asked.portal.forget();
    asked.stage.point(middle, 16.);
    asked.stage.click(LEFT);
    assert_eq!(asked.told(), ["Ended"]);
    asked.stage.point(500., 600.);
    asked.stage.settle();
    assert_eq!(orange(&asked.stage.bar(1, 32)), [0; 0], "the sign stays");
    there
}
