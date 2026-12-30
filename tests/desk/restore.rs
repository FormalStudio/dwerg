//! A logout and the next login, which has the windows of the session before back in their places.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

use dwerg_comp::control::Command;
use dwerg_protocol::{
    client::dwerg_desktop_v1::{DwergDesktopV1, End},
    saved::client::{dwerg_forgetting_v1::DwergForgettingV1, dwerg_saved_session_v1::DwergSavedSessionV1},
    session::client::{
        xdg_session_manager_v1::{Reason, XdgSessionManagerV1},
        xdg_session_v1::XdgSessionV1,
        xdg_toplevel_session_v1::XdgToplevelSessionV1,
    },
};
use dwerg_test::Desk;
use rustix::fs::{CWD, FileType, Mode, mknodat};
use serde_json::{Value, json};
use tempfile::TempDir;
use x11rb::protocol::xproto::AtomEnum;

use crate::{
    tiling::sizes,
    windows::{
        BLUE, app,
        client::{App, Window},
        ms, shell,
    },
    x11::client::x11_app,
};

const TWO: [&str; 2] = ["1280x800", "1024x768"];
/// Each output has workspaces of its own.
const FREE: &str = "workspaces.displays = 'separate'\ntiling.layout = 'free'";
/// Longer than a window of the last session is waited for.
const LATE: u64 = 61_000;
/// Longer than it takes until a change is written.
const SAVED: u64 = 3_500;

/// Where the session is kept, for one login after the other.
struct Kept {
    folder: TempDir,
}

impl Kept {
    fn new() -> Self {
        Self { folder: tempfile::tempdir().unwrap() }
    }

    fn file(&self) -> PathBuf {
        self.folder.path().join("state/session.json")
    }

    fn login(&self, outputs: &[&str], settings: &str) -> Login {
        let desk = Desk::with_session(outputs, settings, &self.file());
        let mut shell = shell(&desk);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        shell.sync();
        let app = app(&desk);
        Login { desk, app, shell, model, windows: Vec::new() }
    }

    /// Has the disk stand still from the next thing on that is to be done with the file.
    fn stop_disk(&self) -> PathBuf {
        let gate = self.file().with_extension("gate");
        mknodat(CWD, &gate, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        gate
    }

    fn is_written(&self, of: &str) -> bool {
        fs::read_to_string(self.file()).is_ok_and(|all| all.contains(of))
    }
}

/// Has it go on, after it had come to something to do.
fn start_disk(gate: PathBuf) {
    let open = fs::File::options().write(true).open(&gate).unwrap();
    fs::remove_file(gate).unwrap();
    drop(open);
}

struct Login {
    desk: Desk,
    app: App,
    shell: App,
    model: DwergDesktopV1,
    /// The windows, each with how many sizes it had been sent when it was drawn last.
    windows: Vec<(Window, usize)>,
}

/// Where a window is: its workspace, its output, and its left, top, width and height.
type Place = (u32, u32, [i64; 4]);

fn session(app: &mut App, id: Option<&str>) -> XdgSessionV1 {
    let manager: XdgSessionManagerV1 = app.bind();
    let session = manager.get_session(Reason::Launch, id.map(Into::into), &app.handle, ());
    app.sync();
    session
}

/// The id of a session that is new.
fn id_of(app: &App, session: &XdgSessionV1) -> String {
    let created = app.last(session, "Created").expect("the session is not new");
    created.split('"').nth(1).unwrap().to_owned()
}

impl Login {
    /// Opens a window that takes the size it is given, or this one if it may choose.
    fn open(&mut self, id: &str, title: &str, own: (i32, i32)) -> Window {
        self.open_that(id, title, own, |_, _| ()).0
    }

    /// The same with something said before the first commit.
    fn open_that<T>(
        &mut self,
        id: &str,
        title: &str,
        own: (i32, i32),
        says: impl FnOnce(&App, &Window) -> T,
    ) -> (Window, T) {
        let (window, said) = self.begin(id, title, says);
        let sent = sizes(&self.app, &window).len();
        self.draw(&window, own);
        self.windows.push((window.clone(), sent));
        (window, said)
    }

    /// Has a window ask for its first size, without a picture.
    fn begin<T>(&mut self, id: &str, title: &str, says: impl FnOnce(&App, &Window) -> T) -> (Window, T) {
        let surface = self.app.surface();
        let xdg = self.app.wm.get_xdg_surface(&surface, &self.app.handle, ());
        let toplevel = xdg.get_toplevel(&self.app.handle, ());
        toplevel.set_app_id(id.into());
        toplevel.set_title(title.into());
        let window = Window { surface, xdg, toplevel };
        let said = says(&self.app, &window);
        window.surface.commit();
        self.app.sync();
        (window, said)
    }

    /// Opens a window of an app that names it, and wants it back.
    fn open_named(&mut self, of: &XdgSessionV1, name: &str, own: (i32, i32)) -> (Window, XdgToplevelSessionV1) {
        let named = |app: &App, window: &Window| of.restore_toplevel(&window.toplevel, name.into(), &app.handle, ());
        self.open_that("org.example.App", "window", own, named)
    }

    /// Has such a window ask for its first size, without a picture.
    fn begin_named(&mut self, of: &XdgSessionV1, name: &str) -> (Window, XdgToplevelSessionV1) {
        let named = |app: &App, window: &Window| of.restore_toplevel(&window.toplevel, name.into(), &app.handle, ());
        self.begin("org.example.App", "window", named)
    }

    fn close(&mut self, window: &Window, named: &XdgToplevelSessionV1) {
        named.destroy();
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        self.windows.retain(|(other, _)| other.surface != window.surface);
        self.app.sync();
    }

    /// Has the session forgotten, as the Settings app does.
    fn forget(&mut self) -> DwergForgettingV1 {
        let saved: DwergSavedSessionV1 = self.app.bind();
        let asked = saved.forget(&self.app.handle, ());
        self.app.sync();
        asked
    }

    /// What has come of that.
    fn forgotten(&mut self, asked: &DwergForgettingV1) -> String {
        let Self { desk, app, .. } = self;
        desk.until("it is forgotten", |_| {
            app.sync();
            !app.told(asked).is_empty()
        });
        app.told(asked).join(" ")
    }

    /// Whether a window is where a new one of this size opens, on the first output.
    fn is_new(&self, title: &str, size: [i64; 2]) -> bool {
        let (_, output, [_, _, width, height]) = self.places()[title];
        (output, [width, height]) == (1, size)
    }

    fn draw(&mut self, window: &Window, own: (i32, i32)) {
        let size = *sizes(&self.app, window).last().unwrap();
        self.app.ack(&window.xdg);
        self.app.paint(&window.surface, if size == (0, 0) { own } else { size }, BLUE);
        window.surface.commit();
        self.app.sync();
    }

    /// Has all motions end, with each window drawn in its last size.
    fn rest(&mut self) {
        self.desk.advance(ms(1000));
        self.app.sync();
        for at in 0..self.windows.len() {
            let (window, drawn) = self.windows[at].clone();
            let sizes = sizes(&self.app, &window);
            // Each configure is acknowledged once, and nothing is asked of one that may choose.
            if sizes.len() > drawn && sizes.last() != Some(&(0, 0)) {
                self.draw(&window, (0, 0));
                self.windows[at].1 = sizes.len();
            }
        }
        self.desk.advance(ms(1000));
    }

    /// The workspaces of an output, in their order.
    fn workspaces(&mut self, output: u32) -> Vec<u32> {
        self.shell.sync();
        let mut there = BTreeMap::new();
        for told in self.shell.told(&self.model) {
            let numbers: Vec<u32> =
                told.split(|c: char| !c.is_ascii_digit()).filter_map(|number| number.parse().ok()).collect();
            if told.starts_with("Workspace {") {
                there.insert(numbers[0], (numbers[1], numbers[2]));
            } else if told.starts_with("WorkspaceRemoved") {
                there.remove(&numbers[0]);
            }
        }
        let mut of: Vec<_> = there.into_iter().filter(|(_, (on, _))| *on == output).collect();
        of.sort_by_key(|(_, (_, index))| *index);
        of.into_iter().map(|(id, _)| id).collect()
    }

    /// Goes to the workspace at this place of an output, where the next window opens.
    fn go(&mut self, output: u32, index: usize) {
        let workspace = self.workspaces(output)[index];
        self.model.activate_workspace(workspace);
        self.shell.sync();
        // A window opens on the output that the pointer is on.
        self.desk.control(&Command::Pointer { x: if output == 1 { 100. } else { 1380. }, y: 700. });
    }

    fn number(&self, title: &str) -> u32 {
        let windows = self.desk.report().windows;
        windows.iter().find(|(.., of)| of == title).unwrap_or_else(|| panic!("there is no {title}")).0
    }

    /// Where each window is, by its title.
    fn places(&self) -> BTreeMap<String, Place> {
        let report = self.desk.report();
        let place = |(id, _, title): &(u32, String, String)| {
            let (_, workspace, output) = *report.on.iter().find(|(of, ..)| of == id).unwrap();
            let (_, rect) = report.places.iter().find(|(of, _)| of == id).unwrap();
            (title.clone(), (workspace, output, rect.map(|side| side.round() as i64)))
        };
        let places: BTreeMap<_, _> = report.windows.iter().map(place).collect();
        assert_eq!(places.len(), report.windows.len(), "one is there twice");
        places
    }

    /// The titles of the windows, the one used last at the end.
    fn order(&self) -> Vec<String> {
        self.desk.report().windows.into_iter().map(|(.., title)| title).collect()
    }

    /// The user logs out. The apps are gone before the compositor is, as systemd has it.
    fn log_out(mut self) {
        self.model.end_session(End::LogOut);
        self.shell.sync();
        self.desk.until("the session is on its way out", |_| {
            self.desk.advance(ms(100));
            self.desk.report().holding_session
        });
        drop(self.app);
        self.desk.control(&Command::Terminate);
        assert!(self.desk.ends_within(ms(20_000)));
    }

    /// Something else ends the session: systemd stops the apps, and nobody has told the compositor why.
    fn end_from_outside(self) {
        let Self { mut desk, app, .. } = self;
        drop(app);
        desk.until("the apps are gone", |report| report.windows.is_empty());
        desk.advance(ms(2000));
        desk.control(&Command::Terminate);
        assert!(desk.ends_within(ms(20_000)));
    }
}

/// The app and title of each of ten windows, and the output and the workspace there that it opens on.
fn ten(app: impl Fn(usize) -> String) -> Vec<(String, String, u32, usize)> {
    let on = [(1, 0), (1, 0), (2, 0), (1, 1), (2, 0), (2, 1), (1, 1), (1, 0), (2, 1), (2, 0)];
    on.into_iter().enumerate().map(|(i, (output, index))| (app(i), format!("window {i}"), output, index)).collect()
}

/// Opens them, each with a size of its own, and leaves the user in the middle of it.
fn with_ten(login: &mut Login, windows: &[(String, String, u32, usize)]) {
    for (i, (id, title, output, index)) in windows.iter().enumerate() {
        login.go(*output, *index);
        login.open(id, title, (300 + 20 * i as i32, 200 + 10 * i as i32));
    }
    login.rest();
    let third = login.number("window 3");
    login.model.activate_window(third);
    login.shell.sync();
    login.rest();
}

#[test]
fn ten_windows_on_two_outputs_are_back_and_none_twice() {
    for layout in ["free", "dwindle", "scrolling"] {
        let (kept, settings) = (Kept::new(), FREE.replace("free", layout));
        let windows = ten(|i| format!("org.example.App{i}"));
        let mut first = kept.login(&TWO, &settings);
        with_ten(&mut first, &windows);
        let (places, order) = (first.places(), first.order());
        let on: Vec<_> = places.values().map(|(workspace, ..)| workspace).collect();
        assert_eq!((places.len(), on.into_iter().collect::<BTreeSet<_>>().len()), (10, 4));
        first.log_out();

        let mut second = kept.login(&TWO, &settings);
        assert!(second.desk.report().windows.is_empty(), "nothing is there before an app is");
        // In an order of their own, and with a size that is not the one they had.
        for at in [7, 2, 9, 0, 4, 1, 8, 3, 6, 5] {
            let (id, title, ..) = &windows[at];
            second.open(id, title, (150, 150));
        }
        second.rest();
        assert_eq!((second.places(), second.order()), (places, order), "{layout}");
        second.open("org.example.App3", "another", (200, 200));
        assert_eq!(second.places().len(), 11);
        second.log_out();
    }
}

#[test]
fn windows_of_one_app_are_back_in_the_order_they_open_in() {
    let kept = Kept::new();
    let windows = ten(|_| "org.example.One".into());
    let mut first = kept.login(&TWO, FREE);
    with_ten(&mut first, &windows);
    let mut places: Vec<_> = first.places().into_values().collect();
    first.log_out();
    let mut second = kept.login(&TWO, FREE);
    for (id, title, ..) in &windows {
        second.open(id, title, (150, 150));
    }
    second.rest();
    let mut now: Vec<_> = second.places().into_values().collect();
    places.sort_unstable();
    now.sort_unstable();
    assert_eq!(now, places);
}

/// The names of ten windows of one app, and the session they are in.
fn named(login: &mut Login, session: &XdgSessionV1, order: &[usize]) -> Vec<XdgToplevelSessionV1> {
    let windows = ten(|_| "org.example.One".into());
    let mut objects = Vec::new();
    for at in order {
        let (id, title, output, index) = &windows[*at];
        login.go(*output, *index);
        let size = (300 + 20 * *at as i32, 200 + 10 * *at as i32);
        let named = |app: &App, window: &Window| {
            session.restore_toplevel(&window.toplevel, format!("name {at}"), &app.handle, ())
        };
        objects.push(login.open_that(id, title, size, named).1);
    }
    login.rest();
    objects
}

#[test]
fn ten_windows_of_one_app_that_names_them_are_each_in_its_own_place() {
    for layout in ["free", "dwindle", "scrolling"] {
        let (kept, settings) = (Kept::new(), FREE.replace("free", layout));
        let mut first = kept.login(&TWO, &settings);
        let of = session(&mut first.app, None);
        let id = id_of(&first.app, &of);
        let objects = named(&mut first, &of, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert!(objects.iter().all(|object| first.app.told(object).is_empty()), "nothing was restored");
        let places = first.places();
        first.log_out();

        let mut second = kept.login(&TWO, &settings);
        let of = session(&mut second.app, Some(&id));
        assert_eq!(second.app.told(&of), ["Restored"]);
        // One that says nothing of a name takes the place of none that has one.
        second.open("org.example.One", "without a name", (222, 222));
        let objects = named(&mut second, &of, &[5, 3, 8, 0, 9, 1, 7, 2, 6, 4]);
        assert!(objects.iter().all(|object| second.app.told(object) == ["Restored"]));
        let number = second.number("without a name");
        second.model.close_window(number);
        let (other, _) = second.windows.remove(0);
        other.toplevel.destroy();
        other.xdg.destroy();
        other.surface.destroy();
        second.app.sync();
        second.rest();
        assert_eq!(second.places(), places, "{layout}");
    }
}

#[test]
fn a_window_whose_output_is_gone_has_a_home_and_returns_with_it() {
    let kept = Kept::new();
    let windows = ten(|i| format!("org.example.App{i}"));
    let mut first = kept.login(&TWO, FREE);
    with_ten(&mut first, &windows);
    let places = first.places();
    first.log_out();

    let mut second = kept.login(&TWO[..1], FREE);
    for (id, title, ..) in &windows {
        second.open(id, title, (150, 150));
    }
    second.rest();
    assert!(second.places().values().all(|(_, output, _)| *output == 1));
    assert_eq!(second.places().len(), 10);
    // It is away at this logout as well.
    second.log_out();

    let mut third = kept.login(&TWO[..1], FREE);
    for (id, title, ..) in windows.iter().rev() {
        third.open(id, title, (150, 150));
    }
    third.rest();
    third.desk.control(&Command::Connect { output: TWO[1].into() });
    third.desk.advance(ms(3000));
    third.rest();
    assert_eq!(third.places(), places);
}

#[test]
fn a_file_that_is_no_session_is_put_aside() {
    for text in ["", "{", "{\"version\":1}", "[1, 2, 3]", "{\"version\":99}", "\u{0}\u{0}\u{0}"] {
        let kept = Kept::new();
        fs::create_dir_all(kept.file().parent().unwrap()).unwrap();
        fs::write(kept.file(), text).unwrap();
        let mut login = kept.login(&TWO, FREE);
        assert!(!kept.file().exists(), "{text:?}");
        assert_eq!(fs::read_to_string(kept.file().with_extension("json.corrupt")).unwrap(), text);
        login.open("org.example.App", "window", (300, 200));
        login.rest();
        let places = login.places();
        login.log_out();
        let mut next = kept.login(&TWO, FREE);
        next.open("org.example.App", "window", (150, 150));
        next.rest();
        assert_eq!(next.places(), places, "the next session is kept as ever");
    }
}

/// The windows that are named are not those that the desktop has room for, or one is named twice.
#[test]
fn a_session_that_contradicts_itself_is_put_aside_and_takes_no_window() {
    type Wrong = fn(&mut Vec<Value>);
    let wrong: [(&str, Wrong); 5] = [
        ("one more", |windows| {
            let next = windows.iter().filter_map(|known| known["window"].as_u64()).max().unwrap() + 1;
            windows.push(json!({ "window": next, "app": "org.example.Gone", "tag": null }));
        }),
        ("one less", |windows| drop(windows.pop())),
        ("none", Vec::clear),
        ("one twice", |windows| windows[1]["window"] = windows[0]["window"].clone()),
        ("a name twice", |windows| {
            windows.iter_mut().for_each(|known| known["tag"] = json!({ "session": "a", "name": "b" }));
        }),
    ];
    for (what, makes) in wrong {
        let kept = Kept::new();
        with_one(&kept);
        let mut saved: Value = serde_json::from_slice(&fs::read(kept.file()).unwrap()).unwrap();
        makes(saved["windows"].as_array_mut().unwrap());
        let text = saved.to_string();
        fs::write(kept.file(), &text).unwrap();
        let mut login = kept.login(&TWO, FREE);
        let aside = fs::read_to_string(kept.file().with_extension("json.corrupt")).ok();
        assert_eq!(aside.as_deref(), Some(&*text), "{what}");
        login.go(1, 0);
        for title in ["a", "b", "c"] {
            login.open("org.example.New", title, (150, 150));
        }
        login.rest();
        let places = login.places();
        login.desk.advance(ms(LATE));
        assert_eq!((login.places(), places.len()), (places, 3), "{what}");
    }
}

/// One window on the second workspace of the second output, which no new one would open on.
fn with_one(kept: &Kept) -> BTreeMap<String, Place> {
    let mut login = kept.login(&TWO, FREE);
    login.go(2, 0);
    login.open("org.example.Other", "other", (300, 200));
    login.go(2, 1);
    login.open("org.example.App", "window", (420, 310));
    login.rest();
    login.go(1, 0);
    let places = login.places();
    assert_eq!((places["window"].1, places["other"].1), (2, 2));
    login.log_out();
    places
}

#[test]
fn a_window_that_comes_too_late_is_a_new_one() {
    let kept = Kept::new();
    let places = with_one(&kept);
    let mut login = kept.login(&TWO, FREE);
    login.go(1, 0);
    login.desk.advance(ms(LATE));
    login.open("org.example.App", "window", (150, 150));
    login.rest();
    let place = login.places()["window"];
    assert_ne!(place, places["window"]);
    assert_eq!((place.1, place.2[2], place.2[3]), (1, 150, 150));
}

/// Whether it was open at the logout, had been closed before that, or was asked for in time and draws its first picture too late.
#[test]
fn a_named_window_that_comes_too_late_is_a_new_one() {
    for (was_open, begins_early) in [(true, false), (false, false), (true, true), (false, true)] {
        let kept = Kept::new();
        let mut first = kept.login(&TWO, FREE);
        let of = session(&mut first.app, None);
        let id = id_of(&first.app, &of);
        first.go(2, 1);
        let (window, object) = first.open_named(&of, "main", (420, 310));
        first.rest();
        assert_eq!(first.places()["window"].1, 2);
        if !was_open {
            first.close(&window, &object);
            first.desk.advance(ms(20_000));
        }
        first.log_out();

        let mut second = kept.login(&TWO, FREE);
        let of = session(&mut second.app, Some(&id));
        second.go(1, 0);
        if begins_early {
            let (window, object) = second.begin_named(&of, "main");
            assert_eq!(second.app.told(&object), ["Restored"], "it is in time so far");
            second.desk.advance(ms(LATE));
            second.app.sync();
            second.draw(&window, (150, 150));
            let sent = sizes(&second.app, &window).len();
            second.windows.push((window, sent));
        } else {
            second.desk.advance(ms(LATE));
            let (_, object) = second.open_named(&of, "main", (150, 150));
            assert!(second.app.told(&object).is_empty(), "nothing is restored");
        }
        second.rest();
        assert!(second.is_new("window", [150, 150]), "{was_open} {begins_early}: {:?}", second.places());
    }
}

/// A login in which a window has asked for the place of one of the last session by its name, was told the size of that, and
/// has no picture yet. That one was open at the logout, or closed before.
fn begun(kept: &Kept, was_open: bool) -> (Login, XdgSessionV1, Window, XdgToplevelSessionV1) {
    let mut first = kept.login(&TWO, FREE);
    let of = session(&mut first.app, None);
    let id = id_of(&first.app, &of);
    first.go(2, 1);
    let (window, object) = first.open_named(&of, "main", (420, 310));
    first.rest();
    assert_eq!(first.places()["window"].1, 2);
    if !was_open {
        first.close(&window, &object);
        first.desk.advance(ms(20_000));
    }
    first.log_out();

    let mut login = kept.login(&TWO, FREE);
    let of = session(&mut login.app, Some(&id));
    login.go(1, 0);
    let (window, object) = login.begin_named(&of, "main");
    assert_eq!(login.app.told(&object), ["Restored"]);
    assert_eq!(sizes(&login.app, &window), [(420, 310)]);
    (login, of, window, object)
}

/// The app session in the file.
fn known_session(kept: &Kept) -> String {
    let saved: Value = serde_json::from_slice(&fs::read(kept.file()).unwrap()).unwrap();
    saved["sessions"][0]["id"].as_str().unwrap().to_owned()
}

/// The next login, in which the app asks for that window from the first output, and what it is told.
fn with_main(kept: &Kept) -> (Login, Vec<String>) {
    let id = known_session(kept);
    let mut login = kept.login(&TWO, FREE);
    let of = session(&mut login.app, Some(&id));
    login.go(1, 0);
    let (_, object) = login.open_named(&of, "main", (150, 150));
    login.rest();
    let told = login.app.told(&object).iter().map(ToString::to_string).collect();
    (login, told)
}

/// Has the place go in this way before the first picture. The window is told that it may choose, and is a new one.
fn begun_is_new_after(goes: impl Fn(&mut Login, &XdgSessionV1)) {
    for was_open in [true, false] {
        let kept = Kept::new();
        let (mut login, of, window, _object) = begun(&kept, was_open);
        goes(&mut login, &of);
        login.app.sync();
        assert_eq!(sizes(&login.app, &window), [(420, 310), (0, 0)], "open at the logout: {was_open}");
        login.draw(&window, (150, 150));
        login.windows.push((window, 2));
        login.rest();
        assert!(login.is_new("window", [150, 150]), "open at the logout: {was_open}, {:?}", login.places());
    }
}

#[test]
fn a_window_that_was_told_its_old_size_is_new_when_the_wait_ends_first() {
    begun_is_new_after(|login, _| login.desk.advance(ms(LATE)));
}

#[test]
fn a_window_that_was_told_its_old_size_is_new_when_the_session_is_forgotten_first() {
    begun_is_new_after(|login, _| {
        let asked = login.forget();
        assert_eq!(login.forgotten(&asked), "Done");
    });
}

#[test]
fn a_window_that_was_told_its_old_size_is_new_when_the_setting_goes_off_first() {
    begun_is_new_after(|login, _| {
        for on in [false, true] {
            login.desk.control(&Command::Settings { toml: format!("{FREE}\nsession.restore = {on}") });
            login.desk.advance(ms(100));
        }
    });
}

#[test]
fn a_window_that_was_told_its_old_size_is_new_when_its_app_removes_the_name_first() {
    begun_is_new_after(|_, of| of.remove_toplevel("main".into()));
}

#[test]
fn a_window_that_was_told_its_old_size_is_new_when_its_app_removes_the_session_first() {
    begun_is_new_after(|_, of| of.remove());
}

/// The object says nothing about the window, so it can go before the first picture. The place is still one to forget.
#[test]
fn a_window_whose_app_gives_up_the_object_keeps_its_place_until_that_is_forgotten() {
    for (was_open, forgets) in [(true, false), (false, false), (true, true), (false, true)] {
        let kept = Kept::new();
        let (mut login, _of, window, object) = begun(&kept, was_open);
        object.destroy();
        login.app.sync();
        if forgets {
            let asked = login.forget();
            assert_eq!(login.forgotten(&asked), "Done");
            login.app.sync();
        }
        login.draw(&window, (150, 150));
        let sent = sizes(&login.app, &window).len();
        login.windows.push((window, sent));
        login.rest();
        let (_, output, [_, _, width, height]) = login.places()["window"];
        let expected = if forgets { (1, [150, 150]) } else { (2, [420, 310]) };
        assert_eq!((output, [width, height]), expected, "open at the logout: {was_open}, forgotten: {forgets}");
        // It is open at this logout, and is what the app gets by the name after the next login.
        let places = login.places();
        login.log_out();
        let (next, told) = with_main(&kept);
        assert_eq!(told, ["Restored"], "open at the logout: {was_open}, forgotten: {forgets}");
        assert_eq!(next.places(), places, "open at the logout: {was_open}, forgotten: {forgets}");
    }
}

/// The same when it is closed, and in the same login.
#[test]
fn a_window_whose_app_gave_up_the_object_first_is_back_where_it_was_closed() {
    for was_open in [true, false] {
        let kept = Kept::new();
        let (mut login, of, window, object) = begun(&kept, was_open);
        object.destroy();
        login.draw(&window, (150, 150));
        login.windows.push((window, 1));
        login.rest();
        let places = login.places();
        let (window, _) = login.windows.remove(0);
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        login.app.sync();
        login.go(1, 0);
        let (_, object) = login.open_named(&of, "main", (150, 150));
        login.rest();
        assert_eq!(login.app.told(&object), ["Restored"], "open at the logout: {was_open}");
        assert_eq!(login.places(), places, "open at the logout: {was_open}");
    }
}

/// Removing the name is what takes it from the window, also when the object is gone.
#[test]
fn a_name_that_is_removed_is_not_that_of_the_window_that_gave_it_up() {
    for is_drawn in [true, false] {
        let kept = Kept::new();
        let (mut login, of, window, object) = begun(&kept, true);
        object.destroy();
        if !is_drawn {
            of.remove_toplevel("main".into());
            login.app.sync();
        }
        login.draw(&window, (150, 150));
        let sent = sizes(&login.app, &window).len();
        login.windows.push((window, sent));
        login.rest();
        of.remove_toplevel("main".into());
        login.app.sync();
        login.log_out();
        let (next, told) = with_main(&kept);
        assert!(told.is_empty() && next.is_new("window", [150, 150]), "drawn: {is_drawn}, {:?}", next.places());
    }
}

/// The picture was under way in the old size when the place went.
#[test]
fn a_picture_in_the_old_size_after_the_place_is_forgotten_opens_where_a_new_window_does() {
    for was_open in [true, false] {
        let kept = Kept::new();
        let (mut login, _of, window, _object) = begun(&kept, was_open);
        login.app.ack(&window.xdg);
        let asked = login.forget();
        assert_eq!(login.forgotten(&asked), "Done");
        login.app.paint(&window.surface, (420, 310), BLUE);
        window.surface.commit();
        login.app.sync();
        login.desk.advance(ms(1000));
        assert!(login.is_new("window", [420, 310]), "open at the logout: {was_open}, {:?}", login.places());
    }
}

/// Two windows with one name, of which the first gave it up before its picture. Neither of them keeps what is forgotten.
#[test]
fn two_windows_that_asked_for_one_name_are_both_new_when_it_is_forgotten() {
    for was_open in [true, false] {
        let kept = Kept::new();
        let (mut login, of, first, object) = begun(&kept, was_open);
        object.destroy();
        let (second, _object) = login.begin_named(&of, "main");
        let asked = login.forget();
        assert_eq!(login.forgotten(&asked), "Done");
        login.app.sync();
        second.toplevel.set_title("second".into());
        for window in [first, second] {
            assert_eq!(sizes(&login.app, &window).last(), Some(&(0, 0)), "open at the logout: {was_open}");
            login.draw(&window, (150, 150));
            let sent = sizes(&login.app, &window).len();
            login.windows.push((window, sent));
        }
        login.rest();
        assert!(login.is_new("window", [150, 150]) && login.is_new("second", [150, 150]), "{:?}", login.places());
    }
}

/// A login after one in which a window gave up its name and was open at the logout, and where that window was.
fn given_up(kept: &Kept) -> (Login, XdgSessionV1, Place) {
    let mut first = kept.login(&TWO, FREE);
    let of = session(&mut first.app, None);
    let id = id_of(&first.app, &of);
    first.go(2, 1);
    let (_, object) = first.open_named(&of, "main", (420, 310));
    first.rest();
    object.destroy();
    first.app.sync();
    let place = first.places()["window"];
    assert_eq!(place.1, 2);
    first.log_out();

    let mut login = kept.login(&TWO, FREE);
    let of = session(&mut login.app, Some(&id));
    login.go(1, 0);
    (login, of, place)
}

#[test]
fn a_window_that_gave_up_its_name_is_back_by_that_name() {
    let kept = Kept::new();
    let (mut login, of, place) = given_up(&kept);
    let (_, object) = login.open_named(&of, "main", (150, 150));
    login.rest();
    assert_eq!(login.app.told(&object), ["Restored"]);
    assert_eq!(login.places(), BTreeMap::from([("window".to_owned(), place)]));
}

/// The app opens another window beside it, which says nothing of a name.
#[test]
fn a_window_that_gave_up_its_name_is_in_the_session_once() {
    for is_named_first in [true, false] {
        let kept = Kept::new();
        let (mut login, of, place) = given_up(&kept);
        if !is_named_first {
            login.open("org.example.App", "other", (150, 150));
        }
        login.open_named(&of, "main", (150, 150));
        if is_named_first {
            login.open("org.example.App", "other", (150, 150));
        }
        login.rest();
        let places = login.places();
        assert_ne!(places["window"], places["other"], "one is over the other, named first: {is_named_first}");
        assert_eq!(places["window"], place, "named first: {is_named_first}");
        assert!(login.is_new("other", [150, 150]), "named first: {is_named_first}, {places:?}");
    }
}

/// Another window has the name at the logout. The one that gave it up has its picture by then, or was only promised its place.
#[test]
fn a_name_that_went_to_another_window_is_in_the_session_once() {
    for is_drawn in [true, false] {
        let kept = Kept::new();
        let (mut login, of, first, object) = begun(&kept, true);
        if is_drawn {
            login.draw(&first, (150, 150));
            login.windows.push((first, 1));
            login.rest();
        }
        object.destroy();
        login.go(1, 0);
        let (second, _object) = login.open_named(&of, "main", (160, 160));
        second.toplevel.set_title("second".into());
        login.rest();
        let place = login.places()["second"];
        assert!(login.is_new("second", [160, 160]), "drawn: {is_drawn}");
        login.log_out();
        let known = known_session(&kept);

        let mut next = kept.login(&TWO, FREE);
        assert!(!kept.file().with_extension("json.corrupt").exists(), "drawn: {is_drawn}");
        let of = session(&mut next.app, Some(&known));
        next.go(1, 0);
        next.open("org.example.App", "first", (150, 150));
        let (_, object) = next.open_named(&of, "main", (150, 150));
        next.rest();
        assert_eq!(next.app.told(&object), ["Restored"], "drawn: {is_drawn}");
        let places = next.places();
        assert_eq!(places["window"], place, "drawn: {is_drawn}");
        assert_eq!((places["first"].1, &places["first"].2[2..]), (2, &[420, 310][..]), "drawn: {is_drawn}");
    }
}

/// The window with that name was closed before the logout. The first of the two that ask for it gives the name up.
#[test]
fn two_windows_that_asked_for_one_name_are_not_in_one_place() {
    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, false);
    object.destroy();
    let (second, _object) = login.begin_named(&of, "main");
    second.toplevel.set_title("second".into());
    for window in [first, second] {
        login.draw(&window, (150, 150));
        login.windows.push((window, 1));
    }
    login.rest();
    let places = login.places();
    assert_ne!(places["window"], places["second"], "one is over the other");
    assert_eq!((places["window"].1, places["second"].1), (2, 1));
}

/// Two windows with one name, of which the first gave it up before or after its picture. The place is that of the first.
#[test]
fn a_window_that_takes_over_a_name_opens_beside_the_one_that_has_the_place() {
    for (was_open, is_drawn, gives_up_late) in
        [true, false].into_iter().flat_map(|open| [(open, false, false), (open, true, false), (open, true, true)])
    {
        let what =
            format!("open at the logout: {was_open}, drawn first: {is_drawn}, given up after that: {gives_up_late}");
        let kept = Kept::new();
        let (mut login, of, first, object) = begun(&kept, was_open);
        if !gives_up_late {
            object.destroy();
        }
        if is_drawn {
            login.draw(&first, (150, 150));
            login.windows.push((first.clone(), 1));
            login.rest();
        }
        if gives_up_late {
            object.destroy();
        }
        login.go(1, 0);
        let (second, taken) = login.begin_named(&of, "main");
        second.toplevel.set_title("second".into());
        assert!(login.app.told(&taken).is_empty(), "{what}: the second is told that it is back");
        assert_eq!(sizes(&login.app, &second), [(0, 0)], "{what}");
        if !is_drawn {
            login.draw(&first, (150, 150));
            login.windows.push((first.clone(), 1));
        }
        login.draw(&second, (150, 150));
        login.windows.push((second.clone(), 1));
        login.rest();
        let (_, output, [_, _, width, height]) = login.places()["window"];
        assert_eq!((output, [width, height]), (2, [420, 310]), "{what}: the first keeps its place");
        assert!(login.is_new("second", [150, 150]), "{what}: {:?}", login.places());

        // The name is that of the second now, so where that closes is where the next one opens.
        let place = login.places()["second"];
        login.close(&second, &taken);
        let (_, object) = login.open_named(&of, "main", (300, 200));
        assert_eq!(login.app.told(&object), ["Restored"], "{what}");
        first.toplevel.set_title("first".into());
        login.rest();
        assert_eq!(login.places()["window"], place, "{what}");
    }
}

/// The second window was told that it is a new one, and stays that when the first goes. The place is free for the next.
#[test]
fn a_place_is_free_again_when_the_window_that_was_to_have_it_goes() {
    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, false);
    object.destroy();
    let (second, taken) = login.begin_named(&of, "main");
    first.toplevel.destroy();
    first.xdg.destroy();
    first.surface.destroy();
    login.app.sync();
    login.draw(&second, (150, 150));
    login.windows.push((second.clone(), 1));
    login.rest();
    assert!(login.app.told(&taken).is_empty() && login.is_new("window", [150, 150]), "{:?}", login.places());

    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, false);
    login.close(&first, &object);
    let (_, object) = login.open_named(&of, "main", (150, 150));
    login.rest();
    assert_eq!(login.app.told(&object), ["Restored"]);
    let (_, output, [_, _, width, height]) = login.places()["window"];
    assert_eq!((output, [width, height]), (2, [420, 310]));
}

/// The name has another place by the time that the first window draws.
#[test]
fn a_window_that_was_told_its_old_size_is_new_when_another_one_closes_with_its_name_first() {
    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, false);
    object.destroy();
    let (second, taken) = login.open_named(&of, "main", (150, 150));
    login.rest();
    login.close(&second, &taken);
    login.app.sync();
    assert_eq!(sizes(&login.app, &first), [(420, 310), (0, 0)]);
    login.draw(&first, (160, 160));
    login.windows.push((first, 2));
    login.rest();
    assert!(login.is_new("window", [160, 160]), "{:?}", login.places());
}

#[test]
fn a_session_that_only_stops_is_there_as_of_its_last_save() {
    let kept = Kept::new();
    let mut login = kept.login(&TWO, FREE);
    login.go(2, 0);
    login.open("org.example.App", "window", (420, 310));
    login.rest();
    login.desk.advance(ms(SAVED));
    let places = login.places();
    let file = kept.file();
    login.desk.until("it is written", |_| file.exists());
    // Without a word, as in a crash.
    drop(login);
    let left: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
    assert_eq!(left.len(), 1, "{left:?}");
    let mut next = kept.login(&TWO, FREE);
    next.open("org.example.App", "window", (150, 150));
    next.rest();
    assert_eq!(next.places(), places);
}

#[test]
fn apps_that_are_stopped_first_are_in_the_session_still() {
    let kept = Kept::new();
    let windows = ten(|i| format!("org.example.App{i}"));
    let mut first = kept.login(&TWO, FREE);
    with_ten(&mut first, &windows);
    let places = first.places();
    first.end_from_outside();
    let mut second = kept.login(&TWO, FREE);
    for (id, title, ..) in &windows {
        second.open(id, title, (150, 150));
    }
    second.rest();
    assert_eq!(second.places(), places);
}

#[test]
fn nothing_is_kept_or_restored_when_the_setting_is_off() {
    let kept = Kept::new();
    let places = with_one(&kept);
    assert!(kept.file().exists());
    let off = format!("{FREE}\nsession.restore = false");
    let mut login = kept.login(&TWO, &off);
    login.open("org.example.App", "window", (150, 150));
    login.rest();
    assert_ne!(login.places()["window"], places["window"]);
    login.desk.advance(ms(SAVED));
    login.log_out();
    assert!(!kept.file().exists());

    with_one(&kept);
    let login = kept.login(&TWO, FREE);
    login.desk.control(&Command::Settings { toml: off });
    login.desk.until("it goes with the setting", |_| !kept.file().exists());
    login.log_out();
    assert!(!kept.file().exists());
}

#[test]
fn a_session_that_was_written_again_can_be_forgotten() {
    let kept = Kept::new();
    with_one(&kept);
    let mut login = kept.login(&TWO, FREE);
    let of = session(&mut login.app, None);
    login.go(2, 1);
    let (window, object) = login.open_named(&of, "main", (420, 310));
    login.rest();
    login.close(&window, &object);
    login.go(1, 0);
    login.open("org.example.New", "new", (300, 200));
    login.rest();
    // Longer than after a window that has closed.
    login.desk.advance(ms(3 * SAVED));
    login.desk.until("it is written", |_| kept.is_written("org.example.New"));
    assert!(kept.is_written("org.example.App"), "it is still waited for");
    let asked = login.forget();
    assert_eq!(login.forgotten(&asked), "Done");
    assert!(!kept.file().exists());

    login.desk.advance(ms(SAVED));
    login.open("org.example.App", "first", (150, 150));
    let (_, object) = login.open_named(&of, "main", (160, 160));
    login.rest();
    assert!(login.app.told(&object).is_empty(), "nothing is restored");
    assert!(login.is_new("first", [150, 150]) && login.is_new("window", [160, 160]), "{:?}", login.places());
    // What is open at the logout is in the next session.
    let places = login.places();
    login.log_out();
    let mut next = kept.login(&TWO, FREE);
    next.open("org.example.App", "first", (170, 170));
    next.rest();
    assert_eq!(next.places()["first"], places["first"]);
}

#[test]
fn a_session_is_forgotten_after_what_is_being_written() {
    let kept = Kept::new();
    with_one(&kept);
    let mut login = kept.login(&TWO, FREE);
    login.go(1, 0);
    let gate = kept.stop_disk();
    login.open("org.example.New", "new", (300, 200));
    login.rest();
    login.desk.advance(ms(SAVED));
    let asked = login.forget();
    login.desk.advance(ms(1000));
    login.app.sync();
    assert!(login.app.told(&asked).is_empty() && kept.file().exists(), "the disk has done nothing yet");
    start_disk(gate);
    assert_eq!(login.forgotten(&asked), "Done");
    assert!(!kept.file().exists());
}

/// The compositor answers, opens windows and gives an app a session while the disk does nothing.
#[test]
fn nothing_waits_for_the_disk_when_the_setting_goes_off() {
    let kept = Kept::new();
    with_one(&kept);
    let mut login = kept.login(&TWO, FREE);
    login.go(1, 0);
    let gate = kept.stop_disk();
    login.open("org.example.New", "new", (300, 200));
    login.rest();
    login.desk.advance(ms(SAVED));
    login.desk.control(&Command::Settings { toml: format!("{FREE}\nsession.restore = false") });
    let of = session(&mut login.app, None);
    assert_eq!(id_of(&login.app, &of).len(), 32);
    login.open("org.example.App", "window", (150, 150));
    login.rest();
    assert!(login.is_new("window", [150, 150]), "{:?}", login.places());
    assert!(kept.file().exists(), "the disk has done nothing yet");
    start_disk(gate);
    login.desk.until("it is gone", |_| !kept.file().exists());
    login.desk.advance(ms(SAVED));
    login.log_out();
    assert!(!kept.file().exists());
}

#[test]
fn a_compositor_that_keeps_no_session_says_so() {
    let desk = Desk::start(&TWO);
    let mut app = app(&desk);
    let saved: DwergSavedSessionV1 = app.bind();
    let asked = saved.forget(&app.handle, ());
    app.sync();
    assert_eq!(app.told(&asked), ["Failed"]);
}

/// A window that is closed and opened again in the same session, by an app that names it. The wait for those of the last
/// session is over in between.
#[test]
fn a_named_window_is_back_where_it_was_closed() {
    let kept = Kept::new();
    let mut login = kept.login(&TWO, FREE);
    let of = session(&mut login.app, None);
    login.go(2, 0);
    let (window, object) = login.open_named(&of, "main", (420, 310));
    login.rest();
    let places = login.places();
    login.close(&window, &object);
    login.go(1, 0);
    login.desk.advance(ms(LATE));
    let (_, object) = login.open_named(&of, "main", (150, 150));
    login.rest();
    assert_eq!(login.app.told(&object), ["Restored"]);
    assert_eq!(login.places(), places);
}

/// The wait ends while such a window has its size and no picture yet.
#[test]
fn a_named_window_that_was_closed_since_the_login_keeps_its_place_when_the_wait_ends() {
    let kept = Kept::new();
    let (mut login, of, window, object) = begun(&kept, false);
    login.draw(&window, (150, 150));
    login.windows.push((window.clone(), 1));
    login.rest();
    let places = login.places();
    login.close(&window, &object);
    login.go(1, 0);
    let (window, object) = login.begin_named(&of, "main");
    login.desk.advance(ms(LATE));
    login.app.sync();
    assert_eq!(login.app.told(&object), ["Restored"]);
    assert_eq!(sizes(&login.app, &window), [(420, 310)]);
    login.draw(&window, (150, 150));
    login.windows.push((window, 1));
    login.rest();
    assert_eq!(login.places(), places);
}

#[test]
fn what_the_protocol_forbids_ends_the_app() {
    type Wrong = fn(&mut Login, &XdgSessionV1);
    let wrong: [(&str, u32, Wrong); 5] = [
        ("xdg_session_v1", 1, |login, of| {
            for title in ["a", "b"] {
                let named =
                    |app: &App, window: &Window| of.add_toplevel(&window.toplevel, "same".into(), &app.handle, ());
                let surface = login.app.surface();
                let xdg = login.app.wm.get_xdg_surface(&surface, &login.app.handle, ());
                let toplevel = xdg.get_toplevel(&login.app.handle, ());
                toplevel.set_title(title.into());
                named(&login.app, &Window { surface, xdg, toplevel });
            }
        }),
        ("xdg_session_v1", 2, |login, of| {
            let window = login.open("org.example.App", "window", (300, 200));
            of.restore_toplevel(&window.toplevel, "late".into(), &login.app.handle, ());
        }),
        ("xdg_session_v1", 4, |login, of| {
            let window = login.open("org.example.App", "window", (300, 200));
            of.add_toplevel(&window.toplevel, "one".into(), &login.app.handle, ());
            of.add_toplevel(&window.toplevel, "two".into(), &login.app.handle, ());
        }),
        ("xdg_session_manager_v1", 1, |login, of| {
            let id = id_of(&login.app, of);
            let manager: XdgSessionManagerV1 = login.app.bind();
            manager.get_session(Reason::Launch, Some(id), &login.app.handle, ());
        }),
        ("xdg_toplevel_session_v1", 1, |login, of| {
            let [a, b] = ["a", "b"].map(|name| {
                let window = login.open("org.example.App", name, (300, 200));
                of.add_toplevel(&window.toplevel, name.into(), &login.app.handle, ())
            });
            a.rename("c".into());
            b.rename("c".into());
        }),
    ];
    for (interface, code, does) in wrong {
        let kept = Kept::new();
        let mut login = kept.login(&TWO, FREE);
        let of = session(&mut login.app, None);
        does(&mut login, &of);
        assert_eq!(login.app.error(), (interface.to_owned(), code));
        login.app = app(&login.desk);
        login.windows.clear();
        login.open("org.example.Other", "other", (300, 200));
    }
}

#[test]
fn a_session_goes_to_the_app_that_asks_for_it_last() {
    let kept = Kept::new();
    let mut login = kept.login(&TWO, FREE);
    let first = session(&mut login.app, None);
    let id = id_of(&login.app, &first);
    let mut other = app(&login.desk);
    let second = session(&mut other, Some(&id));
    login.app.sync();
    assert_eq!(login.app.last(&first, "Replaced"), Some("Replaced"));
    assert_eq!(other.told(&second), ["Restored"]);
    // Nobody can ask for one that was removed.
    second.remove();
    let third = session(&mut other, Some(&id));
    assert_ne!(id_of(&other, &third), id);
}

/// The windows of the first app are still open, or have closed by then. The second is an app with another id.
#[test]
fn an_app_that_takes_over_a_session_gets_the_places_that_are_free() {
    for is_closed in [false, true] {
        let kept = Kept::new();
        let (mut login, _of, first, _object) = begun(&kept, true);
        login.draw(&first, (150, 150));
        login.windows.push((first, 1));
        login.rest();
        let place = login.places()["window"];
        let next = app(&login.desk);
        let before = std::mem::replace(&mut login.app, next);
        login.windows.clear();
        let of = session(&mut login.app, Some(&known_session(&kept)));
        assert_eq!(login.app.told(&of), ["Restored"]);
        let mut before = Some(before);
        if is_closed {
            before = None;
            login.desk.until("its window is closed", |report| report.windows.is_empty());
        }
        login.go(1, 0);
        let named = |app: &App, window: &Window| of.restore_toplevel(&window.toplevel, "main".into(), &app.handle, ());
        let (_, object) = login.open_that("org.example.Next", "next", (160, 160), named);
        login.rest();
        assert_eq!(login.app.told(&object), if is_closed { vec!["Restored"] } else { vec![] }, "closed: {is_closed}");
        let now = login.places()["next"];
        if is_closed {
            assert_eq!(now, place);
        } else {
            assert!(login.is_new("next", [160, 160]), "{:?}", login.places());
        }
        login.log_out();
        drop(before);
        let (after, told) = with_main(&kept);
        assert_eq!((told, after.places()["window"]), (vec!["Restored".to_owned()], now), "closed: {is_closed}");
    }
}

/// The app ends its session before the window has a picture. What was to be restored is what is kept, once, also when the
/// wait for the last session ends and the window has another size by the logout.
#[test]
fn what_a_session_knew_at_its_end_is_kept_while_its_window_is_open() {
    for (was_open, is_late) in [(true, false), (true, true), (false, false), (false, true)] {
        let what = format!("open at the logout: {was_open}, late: {is_late}");
        let kept = Kept::new();
        let (mut login, of, window, _object) = begun(&kept, was_open);
        of.destroy();
        login.draw(&window, (150, 150));
        login.windows.push((window.clone(), 1));
        login.rest();
        let place = login.places()["window"];
        assert_eq!((place.1, &place.2[2..]), (2, &[420, 310][..]), "{what}");
        login.app.paint(&window.surface, (350, 240), BLUE);
        window.surface.commit();
        login.app.sync();
        login.rest();
        if is_late {
            login.desk.advance(ms(LATE));
        }
        login.log_out();
        let (mut next, told) = with_main(&kept);
        next.open("org.example.App", "other", (150, 150));
        next.rest();
        assert_eq!((told, next.places()["window"]), (vec!["Restored".to_owned()], place), "{what}");
        assert!(next.is_new("other", [150, 150]), "{what}: {:?}", next.places());
    }
}

/// More sessions than are kept are in use at once, until the logout or until the app gives them up.
#[test]
fn the_sessions_used_last_are_the_ones_that_are_kept() {
    for gives_up in [false, true] {
        let kept = Kept::new();
        let mut login = kept.login(&TWO, FREE);
        let all: Vec<_> = (0..257).map(|_| session(&mut login.app, None)).collect();
        let id = id_of(&login.app, &all[256]);
        login.go(2, 1);
        login.open_named(&all[256], "main", (420, 310));
        login.rest();
        let place = login.places()["window"];
        if gives_up {
            all.iter().for_each(XdgSessionV1::destroy);
            login.app.sync();
        }
        login.log_out();
        let mut next = kept.login(&TWO, FREE);
        let of = session(&mut next.app, Some(&id));
        assert_eq!(next.app.told(&of), ["Restored"], "given up: {gives_up}");
        next.go(1, 0);
        next.open_named(&of, "main", (150, 150));
        next.rest();
        assert_eq!(next.places()["window"], place, "given up: {gives_up}");
    }
}

#[test]
fn a_window_of_x11_is_back_in_its_place() {
    // What the scripted app sets for itself.
    let settings = "windows.round-corners = false";
    let kept = Kept::new();
    let show = |desk: &Desk, place: Option<i16>| {
        let app = x11_app(desk);
        let window = app.window("window", (place.unwrap_or(0), 100, 300, 200), BLUE);
        if place.is_some() {
            // The user chose where it is.
            let hints = [&[1][..], &[0; 17]].concat();
            app.numbers(window, AtomEnum::WM_NORMAL_HINTS.into(), AtomEnum::WM_SIZE_HINTS, &hints);
        }
        app.show(window);
        desk.until("it is there", |report| !report.windows.is_empty());
        desk.advance(ms(2000));
        app
    };
    let first = kept.login(&TWO, settings);
    let _app = show(&first.desk, Some(1400));
    let places = first.places();
    assert_eq!(places["window"].1, 2);
    first.log_out();
    let second = kept.login(&TWO, settings);
    let _app = show(&second.desk, None);
    assert_eq!(second.places(), places);
}

fn relook_saved(open: bool) -> Kept {
    let kept = Kept::new();
    let mut first = kept.login(&TWO, FREE);
    let of = session(&mut first.app, None);
    first.go(2, 1);
    let (window, object) = first.open_named(&of, "main", (420, 310));
    first.rest();
    if !open {
        first.close(&window, &object);
        first.desk.advance(ms(20_000));
    }
    first.log_out();
    kept
}

fn relook_before_commit(open: bool) {
    let kept = relook_saved(open);
    let mut next = kept.login(&TWO, FREE);
    let of = session(&mut next.app, Some(&known_session(&kept)));
    next.go(1, 0);
    let (window, ()) = next.open_that("org.example.App", "window", (150, 150), |app, window| {
        of.restore_toplevel(&window.toplevel, "main".into(), &app.handle, ()).destroy();
    });
    next.rest();
    let (_, output, [_, _, width, height]) = next.places()["window"];
    assert_eq!((output, width, height), (2, 420, 310), "{:?}", sizes(&next.app, &window));
}

#[test]
fn relook_before_commit_open() {
    relook_before_commit(true);
}

#[test]
fn relook_before_commit_closed() {
    relook_before_commit(false);
}

#[test]
fn relook_two_owners_then_rename() {
    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, true);
    object.destroy();
    login.draw(&first, (150, 150));
    login.windows.push((first.clone(), 1));
    first.toplevel.set_title("first".into());
    login.rest();
    login.go(1, 0);
    let (_, second) = login.open_named(&of, "main", (160, 160));
    login.rest();
    second.rename("new".into());
    login.app.sync();
    login.log_out();
    let (next, told) = with_main(&kept);
    assert!(told.is_empty() && next.is_new("window", [150, 150]), "{told:?} {:?}", next.places());
}

#[test]
fn relook_remove_then_add() {
    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, true);
    object.destroy();
    login.draw(&first, (150, 150));
    login.windows.push((first.clone(), 1));
    first.toplevel.set_title("first".into());
    login.rest();
    of.remove_toplevel("main".into());
    login.go(1, 0);
    login.open_that("org.example.App", "second", (160, 160), |app, window| {
        of.add_toplevel(&window.toplevel, "main".into(), &app.handle, ())
    });
    login.rest();
    login.log_out();
    let (next, told) = with_main(&kept);
    assert_eq!(told, ["Restored"]);
    assert!(next.is_new("window", [160, 160]), "{:?}", next.places());
}

fn relook_resize(end_session: bool, disconnect: bool) {
    let kept = Kept::new();
    let (mut login, of, first, object) = begun(&kept, true);
    login.draw(&first, (150, 150));
    login.windows.push((first.clone(), 1));
    login.rest();
    if end_session {
        of.destroy();
    } else {
        object.destroy();
    }
    login.app.sync();
    login.app.paint(&first.surface, (350, 240), BLUE);
    first.surface.commit();
    login.app.sync();
    login.rest();
    assert_eq!(&login.places()["window"].2[2..], &[350, 240]);
    if disconnect {
        login.app = app(&login.desk);
        login.desk.until("window closed", |report| report.windows.is_empty());
        login.desk.advance(ms(20_000));
    }
    login.log_out();
    let (next, told) = with_main(&kept);
    assert_eq!(told, ["Restored"]);
    let expected = if end_session { [420, 310] } else { [350, 240] };
    assert_eq!(&next.places()["window"].2[2..], &expected);
}

#[test]
fn relook_resize_after_handle_destroy_and_disconnect() {
    relook_resize(false, true);
}

#[test]
fn relook_resize_after_session_destroy() {
    relook_resize(true, false);
}

fn relook_huge(open: bool) {
    let kept = relook_saved(open);
    let id = known_session(&kept);
    let mut data: Value = serde_json::from_slice(&fs::read(kept.file()).unwrap()).unwrap();
    let rect = if open {
        &mut data["desktop"]["windows"][0]["rect"]
    } else {
        &mut data["sessions"][0]["names"]["main"]["rect"]
    };
    assert_eq!(rect["width"].as_f64(), Some(420.));
    rect["width"] = json!(i32::MAX);
    rect["height"] = json!(i32::MAX);
    rect["x"] = json!(i32::MIN);
    rect["y"] = json!(i32::MIN);
    fs::write(kept.file(), data.to_string()).unwrap();
    let mut next = kept.login(&TWO, FREE);
    let of = session(&mut next.app, Some(&id));
    next.go(1, 0);
    let (window, _) = next.begin_named(&of, "main");
    let (w, h) = *sizes(&next.app, &window).last().unwrap();
    assert!((0..=1280).contains(&w) && (0..=800).contains(&h), "configured {w} by {h}");
}

#[test]
fn relook_huge_open() {
    relook_huge(true);
}

#[test]
fn relook_huge_closed() {
    relook_huge(false);
}

#[test]
fn relook_missing_output_and_zero_size() {
    for open in [true, false] {
        let kept = relook_saved(open);
        let id = known_session(&kept);
        let mut data: Value = serde_json::from_slice(&fs::read(kept.file()).unwrap()).unwrap();
        let rect = if open {
            &mut data["desktop"]["windows"][0]["rect"]
        } else {
            &mut data["sessions"][0]["names"]["main"]["rect"]
        };
        rect["width"] = json!(0);
        rect["height"] = json!(0);
        rect["x"] = json!(i32::MIN);
        rect["y"] = json!(i32::MAX);
        fs::write(kept.file(), data.to_string()).unwrap();
        let mut next = kept.login(&TWO[..1], FREE);
        let of = session(&mut next.app, Some(&id));
        next.go(1, 0);
        next.open_named(&of, "main", (150, 150));
        next.rest();
        let (_, output, [x, y, w, h]) = next.places()["window"];
        assert_eq!(output, 1);
        assert!(w > 0 && h > 0 && x < 1280 && y < 800 && x + w > 0 && y + h > 0, "{open} {:?}", next.places());
    }
}
