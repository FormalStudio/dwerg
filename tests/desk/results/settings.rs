//! Exercise the real launcher with a Settings command that leaves its argument behind.
use std::os::unix::fs::PermissionsExt;

use super::*;

fn open() -> (tempfile::TempDir, Stage) {
    let bin = tempfile::tempdir().unwrap();
    let script = bin.path().join("dwerg-settings");
    fs::write(&script, "#!/bin/sh\nprintf '%s' \"$1\" > \"$XDG_DATA_HOME/argument\"\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("PATH={}:/usr/bin:/bin", bin.path().display());
    let stage = Scene {
        environment: &[&path, "XDG_DATA_DIRS=/nonexistent"],
        apps: &[("Sound Studio", "audio-x-generic")],
        windows: &[],
        ..Scene::default()
    }
    .open();
    (bin, stage)
}

fn argument(stage: &Stage, key: &str) {
    let file = stage.folder().join("argument");
    stage.desk.until("settings has its destination", |_| {
        fs::read_to_string(&file).as_deref().is_ok_and(|value| value == key)
    });
}

#[test]
fn right_clicking_the_workspace_dots_opens_the_names_editor() {
    let (_bin, stage) = open();
    stage.point(24., 15.);
    stage.click(RIGHT_BUTTON);
    argument(&stage, "workspace-names");
}

#[test]
fn settings_gets_the_page_or_the_key_of_the_row() {
    let (_bin, stage) = open();
    for (text, key) in [
        ("appearance", "appearance"),
        ("windows.raise", "windows.raise"),
        ("Custom Theme Colors", "appearance.colours"),
    ] {
        stage.overview(1);
        query(&stage, text);
        stage.key(ENTER);
        argument(&stage, key);
    }
}

#[test]
fn an_exact_page_beats_an_app_prefix_and_brings_its_window_forward() {
    let (_bin, stage) = open();
    let _settings = stage.app.borrow_mut().window("org.dwerg.Settings", (400, 300), 0xff808080);
    let _other = stage.app.borrow_mut().window("org.example.Other", (400, 300), 0xffababab);
    stage.rest(|r| r.windows.len() == 2);
    stage.overview(1);
    query(&stage, "sou");
    stage.key(ENTER);
    stage.starts("Sound Studio");
    stage.overview(1);
    query(&stage, "sound");
    stage.key(ENTER);
    argument(&stage, "sound");
    stage.desk.until("the open window of Settings is in front", |r| {
        r.windows.last().is_some_and(|(_, id, _)| id == "org.dwerg.Settings")
    });
}
#[test]
fn a_setting_that_opens_the_file_and_an_answer() {
    use dwerg_test::Image;
    let stage = Scene { windows: &[], ..Scene::default() }.open();
    stage.overview(1);
    let mut views = Vec::new();
    for query_text in ["Custom Theme Colors", "0.1+0.2"] {
        query(&stage, query_text);
        views.push(stage.desk.capture(1).part((600, 36, 720, 160)));
        stage.key(ESCAPE);
    }
    golden!("3C", "search-setting-and-calculation", Image::row(&views));
}

#[test]
fn a_page_and_apps_share_a_small_screen_at_large_text() {
    let names: Vec<_> = (0..12).map(|i| format!("Sound Collection {i:02}")).collect();
    let apps: Vec<_> = names.iter().map(|name| (name.as_str(), "audio-x-generic")).collect();
    let stage =
        Scene { outputs: &["960x640"], windows: &[], settings: "fonts.scale = 1.5", apps: &apps, ..Scene::default() }
            .open();
    stage.overview(1);
    query(&stage, "sound");
    golden!("3C", "search-apps-and-page", stage.desk.capture(1));
    stage.key(UP);
    stage.key(ENTER);
    stage.starts("Sound Collection 11");
}
