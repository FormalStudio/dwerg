//! A 1512 by 982 desktop at twice the scale, with only the apps of the test.

use dwerg_test::Image;

use super::*;

fn laptop(apps: &[(&str, &str)]) -> Stage {
    Scene {
        outputs: &["3024x1964*2"],
        environment: &["XDG_DATA_DIRS=/nonexistent"],
        windows: &[],
        apps,
        ..Scene::default()
    }
    .open()
}

// Look for the light text against the dark overview, in logical coordinates.
fn ink(picture: &Image, left: u32, top: u32, width: u32, height: u32) -> bool {
    (2 * top..2 * (top + height))
        .any(|y| (2 * left..2 * (left + width)).any(|x| picture.at(x, y)[..3].iter().all(|&channel| channel > 190)))
}

#[test]
fn settings_follow_the_single_app_in_search() {
    let stage = laptop(&[("Settings", "preferences-system")]);
    stage.overview(1);
    query(&stage, "sett");
    let picture = stage.desk.capture(1);
    golden!("3C", "search-single-app", picture.part((792, 60, 1440, 1024)));
    // The app ends at 253. The first row should start within 24 of it.
    assert!(ink(&picture, 500, 265, 160, 46), "the first setting is too far below the app");
}

#[test]
fn the_last_row_leaves_the_page_dots_clear() {
    let names: Vec<_> = (0..18).map(|i| format!("Album {i:02}")).collect();
    let mut apps: Vec<_> = names.iter().map(|name| (name.as_str(), "x-office-document")).collect();
    let long = "Pocket Weather Signal Monitor";
    apps.extend([
        (long, "weather-clear"),
        ("Radio", "audio-x-generic"),
        ("Recorder", "audio-input-microphone"),
        ("Studio", "applications-graphics"),
        ("Timer", "alarm"),
        ("Videos", "video-x-generic"),
        ("Writer", "accessories-text-editor"),
    ]);
    let stage = laptop(&apps);
    stage.overview(2);
    let picture = stage.desk.capture(1);
    golden!("3C", "grid-last-row", picture.part((640, 1320, 1744, 644)));
    // Six columns by four rows. The long name is in the first column of the last row.
    assert!(ink(&picture, 710, 820, 92, 40), "no page dots");
    assert!(ink(&picture, 350, 770, 125, 53), "the label disappeared");
    assert!(!ink(&picture, 350, 825, 125, 44), "the label reaches the dots or dock");
    stage.point(414., 740.);
    stage.click(LEFT);
    stage.starts(long);
}
