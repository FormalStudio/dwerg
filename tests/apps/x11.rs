//! Apps that only know X11. `artifacts/apps` has a picture of each with its menu open.

use super::*;

const ENTER: u32 = 28;

struct Opened {
    desk: Desk,
    app: Running,
    window: u32,
}

/// Starts an app and waits for its window.
fn opened(command: &[&str]) -> Opened {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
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
        assert!(app.ended().is_none(), "it ended");
        desk.report().windows.into_iter().find(|(_, _, title)| title.contains("ready")).map(|(id, ..)| id)
    });
    still(&desk);
    Opened { desk, app, window }
}

impl Opened {
    fn place(&self) -> [f64; 4] {
        self.desk.report().places.iter().find(|(id, _)| *id == self.window).unwrap().1
    }

    /// Goes to a place in the window.
    fn point(&self, (x, y): (f64, f64)) {
        let [left, top, ..] = self.place();
        point(&self.desk, (left + x, top + y));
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

#[test]
fn gtk2() {
    let build = "cc -o HOME/gtk2 APPS/gtk2.c $(pkg-config --cflags --libs gtk+-2.0) && exec HOME/gtk2";
    let it = opened(&["sh", "-c", build]);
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
