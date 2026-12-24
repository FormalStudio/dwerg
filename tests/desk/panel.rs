//! The top bar.

use dwerg_test::golden;

use crate::stage::{ENTER, ESCAPE, LEFT, RIGHT, Scene, TAB, around, changed, gnome, near};

#[test]
fn the_bar_is_where_gnomes_is() {
    let stage = Scene::default().open();
    let rest = stage.bar(1, 32);
    let lit = |from: u32, to: u32| {
        around((0..32).flat_map(|y| (from..to).map(move |x| (x, y))).filter(|(x, y)| rest.at(*x, *y)[0] > 40))
    };
    for (dot, span) in gnome("notification", ".workspace-dot").into_iter().zip([(0, 46), (46, 72)]) {
        near("a dot", lit(span.0, span.1), dot);
    }
    for (id, places) in [("#panelActivities.panel-button", 1), (".panel-button.clock-display", 1), (".panel-button", 2)]
    {
        // GNOME's machine had two keyboard layouts, so its first plain button is the input source.
        let button = gnome("notification", id)[places - 1];
        let [x, y, width, height] = button;
        stage.point((x + width / 2) as f64, 1.);
        near(id, changed(&rest, &stage.bar(1, 32)), [x + 3, y + 3, width - 6, height - 6]);
    }
}

#[test]
fn the_bar_in_dark_and_light() {
    let outputs = ["1280x720", "1600x900@60*1.25", "1920x1080@60*1.5", "2560x1440@60*2"];
    for (name, dark) in [("dark", true), ("light", false)] {
        let settings = format!("appearance.dark = {dark}");
        let stage = Scene { outputs: &outputs, settings: &settings, ..Scene::default() }.open();
        for (i, (scale, height)) in [("1", 32), ("1.25", 40), ("1.5", 48), ("2", 64)].into_iter().enumerate() {
            golden!("shell", &format!("bar-{name}-{scale}x"), stage.bar(i as u32 + 1, height));
        }
    }
}

#[test]
fn a_theme_a_large_text_and_a_line_from_the_right() {
    let theme = "[appearance]\ndark = true\ncolours = { bar = \"#100f0f\", on-bar = \"#fffcf0\" }";
    golden!("shell", "bar-theme", Scene { settings: theme, ..Scene::default() }.open().bar(1, 32));
    let large = "appearance.dark = true\nfonts.scale = 2.0";
    golden!("shell", "bar-large", Scene { settings: large, ..Scene::default() }.open().bar(1, 64));
    let arabic = Scene { language: "ar_EG.UTF-8", clock: "10:10\u{2002}24/12", ..Scene::default() };
    golden!("shell", "bar-rtl", arabic.open().bar(1, 32));
    // Lists of its own, a clock that is long and at the edge, and more workspaces than two.
    let settings =
        "appearance.dark = true\nbar = { left = [\"status\"], center = [], right = [\"workspaces\", \"clock\"] }";
    let clock = "miércoles, 24 de septiembre\u{2002}10:10:10";
    let other = Scene { outputs: &["640x480"], settings, clock, ..Scene::default() }.open();
    golden!("shell", "bar-lists", other.bar(1, 32));
}

#[test]
fn a_click_opens_the_overview_and_a_pointer_that_leaves_leaves_no_trace() {
    let stage = Scene { outputs: &["1280x720"], ..Scene::default() }.open();
    let rest = stage.bar(1, 32);
    stage.point(36., 0.);
    let hovered = stage.bar(1, 32);
    stage.click(LEFT);
    let open = stage.bar(1, 32);
    golden!("shell", "bar-open", open);
    assert!(rest != hovered && hovered != open);
    stage.click(LEFT);
    stage.point(640., 400.);
    assert!(stage.bar(1, 32) == rest);
}

#[test]
fn keys_go_through_the_bar_and_open_what_they_are_on() {
    let stage = Scene { outputs: &["1280x720"], focus: Some("focus-bar"), ..Scene::default() }.open();
    let first = stage.bar(1, 32);
    stage.key(TAB);
    golden!("shell", "bar-focus", stage.bar(1, 32));
    stage.key(RIGHT);
    assert!(stage.bar(1, 32) != first);
    stage.key(RIGHT);
    assert!(stage.bar(1, 32) == first, "it goes round the end");
    stage.key(ENTER);
    assert!(stage.bar(1, 32) != first);
    // The keyboard is the search entry's then, whose Escape closes the overview.
    stage.key(ESCAPE);
    let rest = stage.bar(1, 32);
    stage.key(RIGHT);
    assert!(first != rest && rest == stage.bar(1, 32), "the bar has let go of the keyboard");
}
