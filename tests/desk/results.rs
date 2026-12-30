//! Starting an app from the overview.
mod actions;
mod fit;
mod grid;
mod providers;
mod settings;

use std::{fs, time::Duration};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::{budget, golden, probe};

use crate::stage::*;

#[test]
fn type_and_enter_starts_an_unpinned_app() {
    let stage = Scene { windows: &[], apps: &[("Notes", "accessories-text-editor")], ..Scene::default() }.open();
    stage.overview(1);
    stage.press(49); // N
    stage.press(24); // O
    stage.key(ENTER);
    stage.starts("Notes");
}

fn query(stage: &Stage, text: &str) {
    stage.desk.control(&Command::Compose { done: Some(text.into()), open: None });
    stage.rest(|_| true);
}

#[test]
fn the_selection_moves_and_the_next_search_remembers_the_choice() {
    let stage = Scene { apps: &[("Café", "folder"), ("Camera", "camera-photo")], ..Scene::default() }.open();
    stage.overview(1);
    let picker = stage.desk.capture(1);
    query(&stage, "ca");
    let found = stage.desk.capture(1);
    assert!(crop(&picker, 960, 120) == crop(&found, 960, 120));
    stage.key(TAB);
    assert!(stage.desk.capture(1) != found);
    stage.key(UP);
    assert!(stage.desk.capture(1) == found);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.starts("Camera");
    stage.overview(1);
    query(&stage, "ca");
    assert!(stage.desk.capture(1) != found);
    stage.key(ESCAPE);
    assert!(stage.desk.capture(1) == picker);
    query(&stage, "cafe");
    stage.key(ENTER);
    stage.starts("Café");
}

#[test]
fn an_open_window_is_raised_unless_another_was_asked_for() {
    let stage = Scene { apps: &[("Notes", "text-plain")], windows: &["Notes", "Files"], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "note");
    stage.key(ENTER);
    assert!(stage.desk.report().windows.last().is_some_and(|(_, id, _)| id == "org.example.Notes"));
    assert!(!stage.started("Notes"));
    stage.overview(1);
    query(&stage, "note");
    stage.desk.control(&Command::Key { code: 29, pressed: true });
    stage.press(ENTER);
    stage.desk.control(&Command::Key { code: 29, pressed: false });
    stage.starts("Notes");
}

#[test]
fn the_dash_menu_stays_over_the_results_when_the_entry_changes_size() {
    let stage = Scene {
        outputs: &["1280x720"],
        settings: "dock.pinned = [\"org.example.Notes\"]",
        apps: &[("Notes", "text-editor")],
        ..Scene::default()
    }
    .open();
    stage.overview(1);
    query(&stage, "notes");
    let open = || {
        stage.point(600., 670.);
        stage.click(RIGHT_BUTTON);
        assert!(has_popup(&stage.desk.report()));
        stage.point(20., 400.);
        stage.desk.capture(1)
    };
    let small = open();
    stage.follow("dock.pinned = [\"org.example.Notes\"]\nfonts.scale = 1.5");
    let changed = stage.desk.capture(1);
    assert!(small != changed);
    stage.key(ESCAPE);
    assert!(stage.desk.capture(1) != changed, "the menu was covered");
    assert!(open() == changed, "resizing put the results over the menu");
}

#[test]
fn pointer_menu_and_another_window() {
    let stage = Scene { apps: &[("Paint", "image-x-generic")], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "pai");
    stage.point(960., 170.);
    stage.click(RIGHT_BUTTON);
    assert!(has_popup(&stage.desk.report()));
    stage.key(ESCAPE);
    stage.click(MIDDLE);
    stage.starts("Paint");
}

#[test]
fn a_finger_opens_the_result() {
    let stage = Scene { apps: &[("Paint", "image-x-generic")], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "pai");
    for touch in [Touch::Down { finger: 1, x: 960., y: 170. }, Touch::Up { finger: 1 }] {
        stage.desk.control(&Command::Touch(touch));
    }
    stage.starts("Paint");
}

#[test]
fn names_in_the_results() {
    let apps = [
        ("Camera", "camera-photo"),
        ("Calculator", "accessories-calculator"),
        ("Calendar", "x-office-calendar"),
        ("Scanner", "scanner"),
        ("Podcast Player for the Desktop", "audio-x-generic"),
        ("مكتبة", "missing-icon"),
    ];
    for (scheme, scale, name) in [
        ("dark", 1, "search-dark-1"),
        ("dark", 2, "search-dark-2"),
        ("light", 1, "search-light-1"),
        ("light", 2, "search-light-2"),
    ] {
        let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
        let stage = Scene {
            outputs: &[&output],
            settings: &format!("appearance.style = \"{scheme}\""),
            apps: &apps,
            ..Scene::default()
        }
        .open();
        stage.overview(1);
        query(&stage, "ca");
        golden!("3C", name, crop(&stage.desk.capture(1), 0, 344 * scale));
    }
}

#[test]
fn the_entry_keeps_its_size_through_an_overview_motion() {
    // The requested width of the results is wider than this output.
    let stage = Scene { outputs: &["960x600"], ..Scene::default() }.open();
    let requests = || {
        let report = stage.desk.report();
        report.surfaces.iter().find(|s| s.role == u32::from(dwerg_test::Role::Search)).unwrap().size_requests
    };
    let before = requests();
    for view in [1, 0] {
        stage.overview(view);
        assert_eq!(requests(), before);
    }
}

#[test]
fn a_result_on_the_first_frame_with_four_hundred_apps() {
    let names: Vec<_> = (0..400).map(|i| format!("Notebook {i:03}")).collect();
    let apps: Vec<_> = names.iter().map(|name| (name.as_str(), "x-office-document")).collect();
    let stage = Scene { apps: &apps, windows: &[], ..Scene::default() }.open();
    stage.overview(1);
    stage.after_a_refresh();
    let before = crop(&stage.desk.capture(1), 108, 145);
    let period = stage.desk.report().outputs[0].period;
    stage.press(49);
    for frames in 1..=2 {
        stage.desk.advance(Duration::from_nanos(period));
        if crop(&stage.desk.capture(1), 108, 145) != before {
            budget!("3C", "search-frames", frames);
            break;
        }
        assert!(frames < 2, "no results");
    }
    stage.rest(|_| true);
    let memory = probe::memory(stage.desk.report().shell.unwrap());
    println!("with 400 apps: {memory:.2} MB");
    budget!("3C", "search-memory", memory);
    stage.key(ENTER);
    stage.starts("Notebook 000");
}

// A burst of writes can take more than one quiet period in the desktop file watcher.
// Wait for the affected surface to draw before checking that it has settled.
fn change_apps<T>(stage: &Stage, role: dwerg_test::Role, change: impl FnOnce() -> T) -> T {
    let commits = |report: &dwerg_test::Report| {
        report.surfaces.iter().filter(|s| s.role == u32::from(role)).map(|s| s.commits).sum::<u64>()
    };
    let before = commits(&stage.desk.report());
    let result = change();
    stage.rest(|report| commits(report) > before);
    result
}

#[test]
fn words_from_files_and_removal_while_searching() {
    let stage = Scene { apps: &[], windows: &[], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "brush edit");
    let empty = stage.desk.capture(1);
    let folder = stage.folder().join("applications");
    let add = |id: &str, visible: bool| {
        let file = folder.join(format!("{id}.desktop"));
        let target = stage.folder().join(id);
        fs::write(&file,format!("[Desktop Entry]\nType=Application\nName=رسام\nGenericName=Éditeur\nKeywords=brush;draw;\nIcon=missing-image\nExec=touch {}\nNoDisplay={}\n",target.display(),!visible)).unwrap();
        file
    };
    let (one, two) = change_apps(&stage, dwerg_test::Role::Search, || {
        add("Hidden", false);
        (add("A", true), add("B", true))
    });
    let both = stage.desk.capture(1);
    assert!(both != empty);
    stage.key(TAB);
    change_apps(&stage, dwerg_test::Role::Search, || fs::remove_file(one).unwrap());
    let remaining = stage.desk.capture(1);
    assert!(remaining != both && remaining != empty);
    change_apps(&stage, dwerg_test::Role::Search, || fs::remove_file(two).unwrap());
    assert!(stage.desk.capture(1) == empty);
    stage.key(ENTER);
    assert!(!stage.started("Hidden") && !stage.started("A") && !stage.started("B"));
    change_apps(&stage, dwerg_test::Role::Search, || add("Only", true));
    stage.point(960., 170.);
    stage.click(LEFT);
    stage.starts("Only");
}

#[test]
fn the_empty_entry_leaves_the_previews_to_the_pointer_and_touch() {
    for gesture in ["click", "touch", "drag"] {
        let stage = Scene { outputs: &["960x640"], windows: &["Files", "Notes"], ..Scene::default() }.open();
        stage.overview(1);
        let [left, top, width, _] = stage.previews()[0];
        let (x, y) = ((left + width / 2) as f64, (top + 36) as f64);
        assert!((90. ..350.).contains(&y), "{x} {y}");
        match gesture {
            "click" => {
                stage.point(x, y);
                stage.click(LEFT);
            }
            "touch" => {
                for touch in [Touch::Down { finger: 1, x, y }, Touch::Up { finger: 1 }] {
                    stage.desk.control(&Command::Touch(touch));
                }
                stage.settle();
            }
            _ => {
                stage.point(x, y);
                stage.button(true);
                // Keep the frame log of the hand. Stage::settle would clear it.
                stage.desk.control(&Command::Pointer { x: x + 20., y });
                stage.desk.control(&Command::Pointer { x: 480., y: 410. });
                stage.desk.advance(Duration::from_millis(400));
                stage.desk.frame();
                let frames = stage.desk.report().frames;
                let (_, [left, top, w, h]) = frames
                    .iter()
                    .rev()
                    .flat_map(|frame| &frame.places)
                    .find(|(id, _)| *id == 1)
                    .expect("the preview in the hand");
                assert!(
                    (*left..left + w).contains(&480.) && (*top..top + h).contains(&410.) && *w < width as f64,
                    "{left} {top} {w} {h}"
                );
                stage.button(false);
                continue;
            }
        }
        assert_eq!(stage.desk.report().windows.last().unwrap().1, "org.example.Files", "{gesture}");
    }
}

#[test]
fn the_menu_opens_another_window_of_a_running_app() {
    let stage = Scene { apps: &[("Paint", "image-x-generic")], windows: &["Paint"], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "pai");
    stage.point(960., 170.);
    stage.click(RIGHT_BUTTON);
    assert!(has_popup(&stage.desk.report()));
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.starts("Paint");
}

fn paste_answer(stage: &Stage, text: &str) {
    stage.overview(1);
    query(stage, text);
    stage.key(ENTER);
    stage.overview(1);
    stage.desk.control(&Command::Key { code: 29, pressed: true });
    stage.press(47); // V
    stage.desk.control(&Command::Key { code: 29, pressed: false });
    stage.rest(|_| true);
}

#[test]
fn the_answer_is_on_the_clipboard() {
    let stage = Scene { apps: &[("14", "x-office-document")], windows: &[], ..Scene::default() }.open();
    paste_answer(&stage, "(5 + 2) × 2");
    stage.key(ENTER);
    stage.starts("14");
}

#[test]
fn the_pasted_answer_has_the_regions_decimal_comma() {
    let stage = Scene { environment: &["LC_ALL=", "LC_NUMERIC=es_ES.UTF-8"], windows: &[], ..Scene::default() }.open();
    paste_answer(&stage, "1,5+0.25");
    let entry = || crop(&stage.desk.capture(1), 44, 37);
    let pasted = entry();
    stage.key(ESCAPE);
    query(&stage, "1,75");
    assert!(pasted == entry());
}
