//! Apps that only know X11. `artifacts/apps` has a picture of each with its menu open.

use super::*;

const ENTER: u32 = 28;
const A: u32 = 30;
const S: u32 = 31;
const F: u32 = 33;
const SLASH: u32 = 53;
const UP: u32 = 103;
const INSERT: u32 = 110;
/// How high the desktop's title bar is.
const BAR: f64 = 46.;

struct Opened {
    desk: Desk,
    app: Running,
    window: u32,
}

/// Starts an app and waits for its window.
fn opened(command: &[&str]) -> Opened {
    opened_on(&["1280x800"], command)
}

fn opened_on(outputs: &[&str], command: &[&str]) -> Opened {
    let outputs = outputs.iter().map(|output| (*output).to_owned()).collect();
    let desk = Desk::with(DeskOptions { outputs, clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let apps = root().join("tests/apps");
    let word =
        |word: &&str| word.replace("HOME", home.path().to_str().unwrap()).replace("APPS", apps.to_str().unwrap());
    let words = command.iter().map(word).collect::<Vec<_>>();
    let output = File::create(home.path().join("log")).unwrap();
    let mut command = of(&desk, &words[0]);
    command.args(&words[1..]).env("DISPLAY", desk.report().x11.unwrap()).env("HOME", home.path());
    command.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
    let mut app = Running { child: command.spawn().unwrap(), home };
    let window = until("its window is ready", || {
        assert_eq!(app.ended(), None, "it ended");
        desk.report().windows.into_iter().find(|(_, _, title)| title.contains("ready")).map(|(id, ..)| id)
    });
    still(&desk);
    Opened { desk, app, window }
}

impl Opened {
    fn place(&self) -> [f64; 4] {
        self.desk.report().places.iter().find(|(id, _)| *id == self.window).unwrap().1
    }

    /// Goes to a place in the window, below its title bar.
    fn point(&self, (x, y): (f64, f64)) {
        let [left, top, ..] = self.place();
        point(&self.desk, (left + x, top + BAR + y));
        pause(100);
    }

    fn click(&self, at: (f64, f64)) {
        self.point(at);
        button(&self.desk, LEFT, true);
        button(&self.desk, LEFT, false);
        pause(200);
    }

    fn says(&self, file: &str, what: &str) {
        let path = self.app.home.path().join(file);
        let said = || std::fs::read_to_string(&path).unwrap_or_default();
        until(what, || said().lines().any(|line| line == what).then_some(()));
    }

    /// It follows its border and the hand with Super, and closes.
    fn is_moved_and_closed(mut self) {
        let [left, top, width, height] = self.place();
        let middle = (left + width / 2., top + height / 2.);
        key_down(&self.desk, SUPER, true);
        drag(&self.desk, middle, (middle.0 + 70., middle.1 + 40.));
        assert_eq!(self.place(), [left + 70., top + 40., width, height]);
        let corner = (left + 70. + width - 5., top + 40. + height - 5.);
        point(&self.desk, corner);
        button(&self.desk, MIDDLE, true);
        for step in 1..=20 {
            point(&self.desk, (corner.0 + f64::from(step) * 5., corner.1 + f64::from(step) * 3.));
        }
        button(&self.desk, MIDDLE, false);
        key_down(&self.desk, SUPER, false);
        // A terminal has whole letters.
        let is_wider =
            |[.., now, tall]: [f64; 4]| (now - width - 100.).abs() < 12. && (tall - height - 60.).abs() < 20.;
        until("it has another size", || is_wider(self.place()).then_some(()));
        still(&self.desk);
        let mut shell = self.desk.connect_as(Client::Shell);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        shell.sync();
        model.close_window(self.window);
        shell.sync();
        until("it ends when its window is closed", || self.app.ended());
        until("its window is gone", || self.desk.report().windows.is_empty().then_some(()));
    }
}

fn key_down(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&control::Command::Key { code, pressed });
}

#[test]
fn xterm() {
    let it = opened(&["xterm", "-title", "ready", "-xrm", "*allowTitleOps: false", "-e", "sh -c 'cat > HOME/typed'"]);
    it.click((100., 100.));
    write(&it.desk, TYPED);
    key(&it.desk, &[ENTER]);
    it.says("typed", TYPED);
    let before = still(&it.desk);
    it.point((100., 100.));
    key_down(&it.desk, CONTROL, true);
    button(&it.desk, LEFT, true);
    keep(&changed(&it.desk, &before, "it has a menu"), "xterm-menu");
    button(&it.desk, LEFT, false);
    key_down(&it.desk, CONTROL, false);
    pause(300);
    it.is_moved_and_closed();
}

const GTK2: [&str; 3] =
    ["sh", "-c", "cc -o HOME/gtk2 APPS/gtk2.c $(pkg-config --cflags --libs gtk+-2.0) && exec HOME/gtk2"];
const QT5: [&str; 2] = ["python3", "APPS/qt5.py"];

#[test]
fn gtk2() {
    let it = opened(&GTK2);
    it.click((200., 40.));
    write(&it.desk, TYPED);
    key(&it.desk, &[ENTER]);
    it.says("log", &format!("entered {TYPED}"));
    let before = still(&it.desk);
    it.click((15., 10.));
    let menu = changed(&it.desk, &before, "it has a menu");
    it.point((30., 85.));
    keep(&changed(&it.desk, &menu, "it has a menu beside that"), "gtk2-menu");
    it.click((30., 60.));
    it.says("log", "chosen second");
    pause(300);
    it.is_moved_and_closed();
}

#[test]
fn qt5() {
    let it = opened(&QT5);
    it.click((200., 100.));
    write(&it.desk, TYPED);
    key(&it.desk, &[ENTER]);
    it.says("log", &format!("entered {TYPED}"));
    let before = still(&it.desk);
    it.click((15., 10.));
    keep(&changed(&it.desk, &before, "it has a menu"), "qt5-menu");
    it.is_moved_and_closed();
}

/// An editor of an old toolkit: it takes text, copies all of it by these keys, opens its menu and does what is chosen there,
/// and closes.
fn is_an_editor(it: Opened, name: &str, copies: [&[u32]; 2], second: Option<(f64, f64)>) {
    it.click((200., 120.));
    write(&it.desk, TYPED);
    for keys in copies {
        key(&it.desk, keys);
    }
    until("what it copied is there for others", || (pasted(&it.desk) == TYPED).then_some(()));
    let before = still(&it.desk);
    it.click((15., 10.));
    keep(&changed(&it.desk, &before, "it has a menu"), &format!("{name}-menu"));
    if let Some(at) = second {
        it.click(at);
        it.says("log", "chosen second");
    } else {
        key(&it.desk, &[ESCAPE]);
        key(&it.desk, &[ESCAPE]);
        // It would ask about that when it is closed.
        key(&it.desk, &[CONTROL, S]);
    }
    pause(300);
    it.is_moved_and_closed();
}

#[test]
fn motif() {
    let it = opened(&["sh", "-c", "cc -o HOME/motif APPS/motif.c -lXm -lXt -lX11 && exec HOME/motif"]);
    is_an_editor(it, "motif", [&[CONTROL, SLASH], &[CONTROL, INSERT]], Some((30., 60.)));
}

#[test]
fn tk() {
    is_an_editor(opened(&["python3", "APPS/tk.py"]), "tk", [&[CONTROL, A], &[CONTROL, C]], Some((30., 55.)));
}

#[test]
fn swing() {
    let it = opened(&["sh", "-c", "exec java APPS/Swing.java"]);
    is_an_editor(it, "swing", [&[CONTROL, A], &[CONTROL, C]], Some((30., 55.)));
}

#[test]
fn notepad_of_wine() {
    let made = tempfile::tempdir().unwrap();
    let of_wine = of_wine(made.path());
    assert!(
        Command::new("sh")
            .args(["-c", &format!("{of_wine}; wineboot --init; wineserver -w")])
            .status()
            .unwrap()
            .success()
    );
    let it = opened(&[
        "sh",
        "-c",
        &format!("{of_wine}; wineserver -k; touch HOME/ready.txt; exec wine notepad HOME/ready.txt"),
    ]);
    is_an_editor(it, "notepad", [&[CONTROL, A], &[CONTROL, C]], None);
}

/// The settings by which Wine has its folder there and asks for nothing.
fn of_wine(folder: &Path) -> String {
    format!("export WINEPREFIX={}/wine WINEDEBUG=-all WINEDLLOVERRIDES='mscoree,mshtml='", folder.display())
}

impl Opened {
    /// Takes it with Super so that its corner is there.
    fn carry(&self, (x, y): (f64, f64)) {
        let [left, top, ..] = self.place();
        // By a point that ends up away from the edges, which would tile it.
        let [across, down] = [x, y].map(|to| if to < 50. { 60. } else { 15. });
        key_down(&self.desk, SUPER, true);
        drag(&self.desk, (left + across, top + down), (x + across, y + down));
        key_down(&self.desk, SUPER, false);
        until("it is there", || {
            let [left, top, ..] = self.place();
            ((left - x).abs() <= 1. && (top - y).abs() <= 1.).then_some(())
        });
    }

    /// Opens its menu and says where that is on the desktop.
    fn menu(&self) -> [f64; 4] {
        let known: Vec<_> = self.desk.report().places.into_iter().map(|(id, _)| id).collect();
        self.click((15., 10.));
        let place = until("it has a menu", || {
            let report = self.desk.report();
            report.places.iter().find(|(id, _)| !known.contains(id)).map(|(_, place)| *place)
        });
        key(&self.desk, &[ESCAPE]);
        until("its menu is gone", || self.desk.report().places.iter().all(|(id, _)| known.contains(id)).then_some(()));
        place
    }
}

/// A menu is where it is on a desktop with one scale, the larger one, which X11 has for its text. In windows at the four edges.
fn has_its_menus(name: &str, command: &[&str]) {
    for (outputs, alone) in [
        (["1280x800", "1600x1000*2"], "2560x1600*2"),
        (["1280x800", "1600x1000*1.25"], "1600x1000*1.25"),
        (["1920x1200*2", "1280x800"], "1920x1200*2"),
        (["1920x1200*1.25", "1280x800"], "1920x1200*1.25"),
    ] {
        let two = opened_on(&outputs, command);
        let one = opened_on(&[alone], command);
        let [.., width, height] = one.place();
        let scale = outputs[0].split_once('*').map_or(1., |(_, scale)| scale.parse::<f64>().unwrap());
        let pixels = if outputs[0].starts_with("1280") { (1280., 800.) } else { (1920., 1200.) };
        let (right, below) = (pixels.0 / scale - 80., pixels.1 / scale - 80.);
        let corners = [(0., 0.), (right, 100.), (100., below), (0., (below - height).max(0.)), (right - width, 0.)];
        for corner in corners.map(Some).into_iter().chain([None]) {
            let menus = [&one, &two].map(|it| {
                match corner {
                    Some(corner) => it.carry(corner),
                    None => {
                        key(&it.desk, &[SUPER, UP]);
                        until("it is maximised", || (it.place()[2] == pixels.0 / scale).then_some(()));
                        still(&it.desk);
                    }
                }
                it.menu()
            });
            eprintln!("{name} {outputs:?} {corner:?}: {menus:?}");
            let [is, wanted] = menus.map(|[left, top, ..]| (left, top));
            assert!((is.0 - wanted.0).abs() <= 1. && (is.1 - wanted.1).abs() <= 1., "{name} {outputs:?} {corner:?}");
        }
    }
}

#[test]
fn menus_of_gtk2_on_two_scales() {
    has_its_menus("gtk2", &GTK2);
}

#[test]
fn menus_of_qt5_on_two_scales() {
    has_its_menus("qt5", &QT5);
}

/// A game has the pixels of its display and draws no more, and comes back.
fn plays(name: &str, command: &str) {
    // Begun on the primary one, which has the smaller scale.
    let it = opened_on(&["1280x800", "1920x1200*2"], &["sh", "-c", &format!("{command} full")]);
    it.says("log", "draws 1280x800");
    let drawn = || std::fs::read_to_string(it.app.home.path().join("log")).unwrap_or_default();
    is_sharp(&it.desk, 1, name);
    assert!(!drawn().contains("draws 2560x1600"), "{}", drawn());
    drop(it);
    // And in a window on the larger scale, which goes to the other one.
    let it = opened_on(&["1920x1200*2", "1280x800"], &["sh", "-c", command]);
    it.carry((1100., 200.));
    pause(300);
    let before = it.place();
    key(&it.desk, &[F]);
    it.says("log", "draws 1280x800");
    is_sharp(&it.desk, 2, name);
    key(&it.desk, &[F]);
    until("it is back", || (it.place() == before).then_some(()));
}

/// Waits until an output is black and white with nothing between them.
fn is_sharp(desk: &Desk, output: u32, name: &str) {
    until("it is sharp", || {
        let image = desk.capture(output);
        keep(&image, name);
        let count = |color: [u8; 3]| image.pixels.chunks(4).filter(|pixel| pixel[..3] == color).count();
        let half = (image.width * image.height / 2) as usize;
        ([count([0; 3]), count([255; 3])] == [half; 2]).then_some(())
    });
}

#[test]
fn sdl() {
    plays("sdl", "cc -o HOME/game APPS/game.c -lSDL2 && exec HOME/game");
}

#[test]
fn wine() {
    // Its folder takes longer to make than a window may take to open.
    let made = tempfile::tempdir().unwrap();
    let (of_wine, made) = (of_wine(made.path()), made.path().display());
    let source = root().join("tests/apps/wine.c");
    let build = format!(
        "{of_wine} && winegcc -mwindows -o {made}/game {} && wineboot --init && wineserver -w",
        source.display()
    );
    assert!(Command::new("sh").args(["-c", &build]).status().unwrap().success());
    // Its server outlives a desktop, and would have the displays of that one for the next.
    plays("wine", &format!("{of_wine}; wineserver -k; exec wine {made}/game.exe.so"));
}

#[test]
fn gtk4_with_x11() {
    let it = opened(&["env", "-u", "WAYLAND_DISPLAY", "GDK_BACKEND=x11", "python3", "APPS/gtk.py", "4.0"]);
    keep(&still(&it.desk), "gtk4-x11");
    assert_ne!(it.place()[..2], [0., 0.], "it has said nothing of a place");
}

#[test]
fn gtk3_with_x11() {
    let it = opened(&["env", "-u", "WAYLAND_DISPLAY", "GDK_BACKEND=x11", "python3", "APPS/gtk.py", "3.0"]);
    keep(&still(&it.desk), "gtk3-x11");
}
