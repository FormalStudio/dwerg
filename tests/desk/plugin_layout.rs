//! A local layout is chosen in Settings, installed and changed while the shell is running.

use std::{fs, process::Command};

use dwerg_comp::control;
use dwerg_test::program;

use crate::stage::Scene;

#[test]
fn the_selected_layout_uses_anonymous_slots_and_follows_script_changes() {
    let settings = "tiling.layout = 'dwindle'\ntiling.plugin = 'local.split'";
    let stage = Scene {
        outputs: &["1280x800"],
        windows: &["Notes", "Files"],
        environment: &["STAGE_PLUGINS=1"],
        settings,
        ..Scene::default()
    }
    .open();
    stage.desk.control(&control::Command::Settings { toml: settings.into() });
    let split = |width: f64| {
        stage.rest(|report| {
            let places = &report.places;
            places.len() == 2
                && places.iter().any(|(_, rect)| rect[0] == 0. && rect[2] == width)
                && places.iter().any(|(_, rect)| rect[0] == width && rect[2] == 1280. - width)
        });
    };
    let folder = stage.folder();
    let cli = |action: &str, value: &str| {
        assert!(
            Command::new(program("dwerg-plugin"))
                .env("XDG_DATA_HOME", folder)
                .args([action, value])
                .status()
                .unwrap()
                .success()
        );
    };
    let source = folder.join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("manifest.toml"), "id='local.split'\nname='Split'\nversion='1'\nlayout=true").unwrap();
    let script = "function layout(count) { return count === 2 ? [0,0.7,1,2] : 1; }";
    fs::write(source.join("main.js"), script).unwrap();
    cli("install", source.to_str().unwrap());
    split(640.);
    cli("enable", "local.split");
    split(896.);
    fs::write(source.join("main.js"), script.replace("0.7", "0.625")).unwrap();
    assert!(
        Command::new(program("dwerg-plugin"))
            .env("XDG_DATA_HOME", folder)
            .args(["update", "local.split"])
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    split(800.);
    let installed = folder.join("dwerg/plugins/local.split/main.js");
    fs::write(&installed, script.replace("0.7", "0.6")).unwrap();
    split(768.);
    // Dwindle takes over in place. Editing an inactive plugin must leave the split alone.
    cli("disable", "local.split");
    fs::write(&installed, script.replace("0.7", "0.75")).unwrap();
    split(768.);
    cli("enable", "local.split");
    split(960.);
    cli("remove", "local.split");
    split(960.);
}
