//! Power and About with the machine and the update transaction held still.
use super::*;

#[test]
fn maintenance_pictures() {
    for (page, scene, size, style) in [
        ("power", "desktop", "1040x760", "light"),
        ("power", "battery", "480x840", "dark"),
        ("power", "fixed", "420x840", "light"),
        ("power", "adjustable", "1040x900", "dark"),
        ("power", "sleep", "1040x980", "light"),
        ("headphones", "connected", "1040x760", "light"),
        ("about", "partial", "1040x820", "dark"),
        ("about", "offline", "420x920", "light"),
        ("about", "current", "1040x760", "light"),
        ("about", "refused", "1040x760", "dark"),
        ("about", "list", "1040x820", "light"),
        ("about", "updating", "420x820", "dark"),
        ("about", "restart", "1040x760", "dark"),
        ("about", "failed", "360x820", "light"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let desk = Desk::start(&[size]);
        let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
        desk.control(&control::Command::Settings { toml: toml.into() });
        let file = if scene == "sleep" {
            "motion.reduced = true\npower.button = 'hibernate'\npower.lid = 'hibernate'\npower.hibernate-after = 7200"
        } else {
            "motion.reduced = true"
        };
        let wanted = format!("maintenance:{page}:{scene}");
        let app = Settings::with(desk, folder, Fprintd::start("", 0, &[]), 0, &wanted, style, file);
        let group = match page {
            "power" => "settings/power",
            "headphones" => "settings/headphones",
            _ => "settings/about",
        };
        let picture = if size.starts_with("1040x") { app.without_its_scroll_bar() } else { app.picture() };
        golden!(group, scene, picture);
        if scene == "refused" {
            app.press([514., 272.]);
            app.desk.until("refusal opens", |_| app.desk.capture(1).pixels != picture.pixels);
            golden!(group, "reason", app.without_its_scroll_bar());
        }
        if scene == "list" {
            app.press([514., 272.]);
            app.desk.until("the update details open", |_| app.desk.capture(1).pixels != picture.pixels);
            let details = app.without_its_scroll_bar();
            golden!(group, "details", details);
            app.press([893., 503.]);
            app.desk.until("the release notes open", |_| app.desk.capture(1).pixels != details.pixels);
            golden!(group, "notes", app.without_its_scroll_bar());
        }
    }
}

#[path = "../../../apps/dwerg-settings/tests/settings/dock.rs"]
mod dock;

#[test]
fn maintenance_reopens_the_same_process_during_a_firmware_install() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("dwerg")).unwrap();
    let file = folder.path().join("dock.cab");
    fs::write(&file, "dock").unwrap();
    let fprintd = Fprintd::start("", 0, &[]);
    let (installed, called) = mpsc::channel();
    let ready = Arc::new(AtomicBool::new(false));
    let dock =
        dock::Dock { uri: format!("file://{}", file.display()), installed, ready: ready.clone(), restart: false };
    let server = connection::Builder::address(&*fprintd.address).unwrap().name("org.freedesktop.fwupd").unwrap();
    let _server = block_on(server.serve_at("/", dock).unwrap().build()).unwrap();
    let mut app =
        Settings::with(Desk::start(&[DESKTOP]), folder, fprintd, 0, "about", "light", "motion.reduced = true");
    let action = |image: &Image| {
        let blue = |[red, _, blue, _]: [u8; 4]| red < 85 && blue > 170;
        let rows: Vec<_> = (260..390).filter(|&y| (760..960).filter(|&x| blue(image.at(x, y))).count() > 60).collect();
        Some([880., (*rows.first()? + *rows.last()?) as f64 * 0.5])
    };
    app.desk.until("Update All", |_| action(&app.desk.capture(1)).is_some());
    let button = action(&app.picture()).unwrap();
    app.press(button);
    app.desk.until("the dock starts updating", |_| called.try_recv().as_deref() == Ok("dock"));
    app.press(CLOSE);
    app.desk.until("Settings has no window", |report| report.windows.is_empty());
    assert!(app.app.try_wait().unwrap().is_none());
    let mut second = app.start("about");
    app.desk.until("the original Settings opens another window", |report| {
        second.try_wait().unwrap().is_some() && report.windows.len() == 1
    });
    assert!(second.wait().unwrap().success());
    assert!(app.app.try_wait().unwrap().is_none());
    assert!(action(&app.picture()).is_none(), "cannot start a second install");
    ready.store(true, Ordering::Release);
    app.desk.until("Restart to Finish", |_| action(&app.desk.capture(1)).is_some());
    assert!(called.try_recv().is_err());
}

#[test]
fn maintenance_power_mode_follows_the_quick_settings_tile_both_ways() {
    use crate::{quick, stage::Scene};

    let shell = quick::Desk::open(Scene::default(), laptop());
    shell.show();
    let (app, _pipewire) = Settings::open_on_machine(DESKTOP, &shell.machine, "power", "light");
    // The height of the history card depends on which readings the battery has.
    let checked = |picture: Image| {
        (390..670).find(|&y| {
            (864..920).any(|x| {
                let [r, _, b, _] = picture.at(x, y);
                b.saturating_sub(r) > 90
            })
        })
    };
    let [x, y, ..] = quick::rect(&shell.stage);
    let tile = || shell.stage.desk.capture(1).part(((x + 207) as u32, (y + 209) as u32, 180, 48)).pixels;
    let balanced = tile();
    app.desk.until("Balanced below the battery history", |_| checked(app.desk.capture(1)).is_some());
    let before = checked(app.picture()).unwrap();
    app.press([490., f64::from(before - 54)]);
    assert_eq!(shell.machine.next(), "ActiveProfile performance");
    shell.stage.desk.until("Performance on the tile", |_| tile() != balanced);
    app.desk.until("Performance on the Power page", |_| checked(app.desk.capture(1)).is_some_and(|y| y < before));
    shell.stage.point(x as f64 + 267., y as f64 + 233.);
    shell.stage.click(LEFT);
    assert_eq!(shell.machine.next(), "ActiveProfile balanced");
    app.desk.until("Balanced on the Power page", |_| checked(app.desk.capture(1)) == Some(before));
}
