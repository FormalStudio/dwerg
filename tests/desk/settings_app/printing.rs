//! Settings with fixed desktop entries and a print server of its own.
use super::*;

#[test]
fn printing_and_application_pictures() {
    for (scene, size, style) in [
        ("empty", "420x640", "light"),
        ("missing", "420x640", "dark"),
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
            "empty" | "missing" | "two" | "add" => "settings/printers",
            _ => "settings/apps",
        };
        let picture = app.picture();
        if scene != "add" {
            golden!(group, scene, picture);
        }
        if scene == "two" || scene == "add" {
            let (at, label) = if scene == "two" { ([558., 151.], "queue") } else { ([488., 94.], "add") };
            app.press(at);
            app.desk.control(&control::Command::Pointer { x: 1., y: 1. });
            app.desk.until("printer page changes", |_| app.desk.capture(1).pixels != picture.pixels);
            golden!(group, label, app.picture());
        }
    }
}
