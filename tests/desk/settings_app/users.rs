//! Settings, using the same account fixtures as the power menu.

use super::*;
use crate::stage::TAB;

#[path = "../../../apps/dwerg-settings/tests/accounts/mod.rs"]
pub(crate) mod accounts;

const GROUP: &str = "settings/users";

fn key(app: &Settings, code: u32) {
    for pressed in [true, false] {
        app.desk.control(&control::Command::Key { code, pressed });
    }
    app.desk.settle();
}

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
