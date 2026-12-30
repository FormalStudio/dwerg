//! Settings, using the same account fixtures as the power menu.

use super::*;
use crate::stage::TAB;

#[path = "../../../apps/dwerg-settings/tests/accounts/mod.rs"]
pub(crate) mod accounts;

const GROUP: &str = "settings/users";

fn write(app: &Settings, keys: &[u32]) {
    for &code in keys {
        key(app, code);
    }
    app.desk.frame();
}

#[test]
fn users_pictures() {
    for (count, name) in [(1, "one"), (3, "three")] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let system = Fprintd::start("", 0, &[]);
        let (_accounts, calls) = block_on(accounts::start(&system.address, count));
        let desk = Desk::start(&["1040x1040"]);
        let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
        desk.control(&control::Command::Settings { toml: toml.into() });
        let app = Settings::with(desk, folder, system, 0, "users", "light", "motion.reduced = true");
        let called =
            |expected| app.desk.until("account service was called", |_| calls.try_iter().any(|call| call == expected));
        called(accounts::Call::Read);
        app.desk.until("the account rows are drawn", |_| app.desk.capture(1).at(540, 130)[0] == 255);
        golden!(GROUP, name, app.without_its_scroll_bar());
        app.press(APPLY);
        called(accounts::Call::Unlock);
        app.picture();
        if count == 3 {
            golden!(GROUP, "unlocked", app.without_its_scroll_bar());
            app.press([510., 601.]);
            golden!(GROUP, "remove", app.without_its_scroll_bar());
            continue;
        }
        app.press([510., 481.]);
        app.picture();
        // A button has no blinking caret.
        write(&app, &[TAB, TAB, TAB]);
        golden!(GROUP, "empty", app.without_its_scroll_bar());
        app.press([500., 263.]);
        // Mira Ruiz. Replacing the suggested user name with the one that is taken shows both errors at once.
        let shift = |code| {
            app.desk.control(&control::Command::Key { code: 42, pressed: true });
            key(&app, code);
            app.desk.control(&control::Command::Key { code: 42, pressed: false });
        };
        shift(50);
        write(&app, &[23, 19, 30, 57]);
        shift(19);
        write(&app, &[22, 23, 44, TAB]);
        let replace = || {
            app.desk.control(&control::Command::Key { code: 29, pressed: true });
            key(&app, 30);
            app.desk.control(&control::Command::Key { code: 29, pressed: false });
        };
        replace();
        write(&app, &[38, 23, 49, 30, TAB]);
        let password = [47, 23, 24, 38, 18, 20, 57, 38, 18, 50, 24, 49, 57, 4, 2, 10];
        write(&app, &password);
        write(&app, &[TAB, TAB, 47, 23, 24, 38, 18, 20, TAB]);
        golden!(GROUP, "errors", app.without_its_scroll_bar());
        app.press([500., 336.]);
        replace();
        write(&app, &[50, 23, 19, 30, TAB, TAB, TAB]);
        replace();
        write(&app, &password);
        key(&app, TAB);
        golden!(GROUP, "filled", app.without_its_scroll_bar());
    }
}

fn pictures(folder: &Path) {
    let dir = folder.join("share/pixmaps/faces");
    fs::create_dir_all(&dir).unwrap();
    let names = [
        "amber", "bay", "blossom", "breeze", "coast", "dawn", "dune", "forest", "harbour", "lake", "mist", "mountain",
        "ocean", "summer", "valley",
    ];
    for (i, name) in names.into_iter().enumerate() {
        let sky = [[192, 114, 78], [69, 142, 175], [172, 92, 139], [95, 155, 136], [116, 113, 182]][i % 5];
        let mut pixels = Vec::new();
        for y in 0..48_i32 {
            for x in 0..48_i32 {
                let colour = if (x - 14 - 9 * (i as i32 / 5)).pow(2) + (y - 12).pow(2) <= 25 {
                    [255, 224, 146]
                } else if y > 29 + (x - 12 - i as i32).abs() / 3 {
                    [38, 71, 87]
                } else {
                    sky
                };
                pixels.extend(colour);
                pixels.push(255);
            }
        }
        golden::write(&dir.join(format!("{name}.png")), &Image { width: 48, height: 48, pixels }).unwrap();
    }
}

#[test]
fn the_picture_picker_shows_the_pictures_without_their_file_names() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    pictures(folder.path());
    let system = Fprintd::start("", 0, &[]);
    let (_accounts, calls) = block_on(accounts::start(&system.address, 1));
    let desk = Desk::start(&["1040x1040"]);
    let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
    desk.control(&control::Command::Settings { toml: toml.into() });
    let app = Settings::with(desk, folder, system, 0, "users", "dark", "motion.reduced = true");
    let called =
        |expected| app.desk.until("account service was called", |_| calls.try_iter().any(|call| call == expected));
    called(accounts::Call::Read);
    app.picture();
    app.press(APPLY);
    called(accounts::Call::Unlock);
    app.picture();
    app.press([510., 481.]);
    app.desk.until("Show Icons is visible", |_| {
        let frame = app.desk.capture(1);
        frame.at(738, 175) != frame.at(810, 175)
    });
    app.press([738., 184.]);
    app.desk.until("all pictures loaded", |_| {
        let frame = app.desk.capture(1);
        (0..15).all(|i| {
            let [r, g, b, _] = frame.at(526 + 58 * (i % 5), 250 + 58 * (i / 5));
            r.max(g).max(b) - r.min(g).min(b) > 40
        })
    });
    let grid = app.picture();
    for i in 0..15 {
        let (x, y) = (526 + 58 * (i % 5), 237 + 58 * (i / 5));
        let sky = grid.at(x, y);
        for row in y - 3..=y + 3 {
            for column in x - 15..=x + 15 {
                assert_eq!(grid.at(column, row), sky, "caption across picture {i}");
            }
        }
    }
    golden!(GROUP, "icons", grid);
    app.press([642., 295.]);
    app.desk.until("the selected picture is in the preview", |_| app.desk.capture(1).at(642, 117) == grid.at(642, 295));
    let selected = app.picture();
    assert_eq!(selected.at(642, 295), grid.at(642, 295));
    golden!(GROUP, "selected", selected);
    app.desk.control(&control::Command::Key { code: 42, pressed: true });
    key(&app, TAB);
    app.desk.control(&control::Command::Key { code: 42, pressed: false });
    golden!(GROUP, "focused", app.picture());
}

#[test]
fn the_setup_account_form_offers_the_same_picture_grid() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    pictures(folder.path());
    let desk = Desk::start(&["720x960"]);
    let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
    desk.control(&control::Command::Settings { toml: toml.into() });
    let app = Settings::with(
        desk,
        folder,
        Fprintd::start("", 0, &[]),
        0,
        "maintenance:setup:account",
        "light",
        "motion.reduced = true",
    );
    app.desk.until("Show Icons is visible", |_| {
        let frame = app.desk.capture(1);
        frame.at(454, 173) != frame.at(525, 173)
    });
    let closed = app.picture();
    golden!("setup", "account", closed);
    app.press([454., 181.]);
    app.desk.until("the middle picture loads", |_| {
        let frame = app.desk.capture(1);
        (260..320).any(|y| frame.at(360, y) == [172, 92, 139, 255])
    });
    golden!("setup", "icons", app.picture());
}
