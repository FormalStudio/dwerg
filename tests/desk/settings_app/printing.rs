//! Settings with fixed desktop entries and a print server of its own.
use super::*;

#[test]
fn printing_and_application_pictures() {
    for (scene, size, style) in [
        ("empty", "420x640", "light"),
        ("missing", "420x640", "dark"),
        ("refused", "420x640", "light"),
        ("two", "1040x760", "light"),
        ("add", "1040x760", "dark"),
        ("defaults", "1040x760", "light"),
        ("startup", "460x1060", "dark"),
        ("choose", "420x700", "light"),
        ("types", "1040x840", "dark"),
        ("plugins", "1040x920", "light"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let desk = Desk::start(&[size]);
        let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
        desk.control(&control::Command::Settings { toml: toml.into() });
        let page = format!("printing:{scene}");
        let app = Settings::with(desk, folder, Fprintd::start("", 0, &[]), 0, &page, style, "motion.reduced = true");
        std::thread::sleep(Duration::from_millis(650));
        let group = match scene {
            "empty" | "missing" | "refused" | "two" | "add" => "settings/printers",
            _ => "settings/apps",
        };
        if scene == "defaults" {
            golden!(group, "installed", app.picture());
            app.press([500., 103.]);
        } else if scene == "startup" {
            let installed = app.picture();
            app.press([120., 146.]);
            app.desk.until("Start at Login opens", |_| app.desk.capture(1).pixels != installed.pixels);
        }
        let picture = app.picture();
        if scene != "add" {
            golden!(group, scene, picture);
        }
        if scene == "two" || scene == "add" {
            let (at, label) = if scene == "two" { ([558., 151.], "queue") } else { ([488., 94.], "add") };
            app.press(at);
            app.desk.control(&control::Command::Pointer { x: 1., y: 1. });
            app.desk.until("printer page changes", |_| app.desk.capture(1).pixels != picture.pixels);
            if scene == "add" {
                app.picture();
                key(&app, crate::stage::TAB);
            }
            golden!(group, label, app.picture());
        }
    }
}

#[test]
fn review_the_page_of_an_app_that_opens_many_types() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    let desk = Desk::start(&["1040x760"]);
    let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
    desk.control(&control::Command::Settings { toml: toml.into() });
    let app =
        Settings::with(desk, folder, Fprintd::start("", 0, &[]), 0, "printing:app", "light", "motion.reduced = true");
    std::thread::sleep(Duration::from_millis(650));
    let before = app.picture();
    app.press([500., 338.]);
    app.desk.until("the page of the app opens", |_| app.desk.capture(1).pixels != before.pixels);
    std::thread::sleep(Duration::from_millis(650));
    golden!("settings/apps", "app", app.picture());
}
