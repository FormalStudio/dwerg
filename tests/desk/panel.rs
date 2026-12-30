//! The top bar.

mod displays;
mod drives;
mod edge;
mod privacy;
pub mod reader;
pub mod tray;

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Image, Role, budget, golden};

use crate::stage::{ENTER, ESCAPE, LEFT, LEFT_KEY, RIGHT, Scene, Stage, TAB, around, changed, gnome, near};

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
        let style = if dark { "dark" } else { "light" };
        let settings = format!("appearance.style = {style:?}\nbar.displays = \"all\"");
        let stage = Scene { outputs: &outputs, settings: &settings, ..Scene::default() }.open();
        stage.desk.control(&Command::Settings { toml: settings });
        stage.settle();
        for (i, (scale, height)) in [("1", 32), ("1.25", 40), ("1.5", 48), ("2", 64)].into_iter().enumerate() {
            golden!("shell", &format!("bar-{name}-{scale}x"), stage.bar(i as u32 + 1, height));
        }
    }
}

#[test]
fn a_theme_a_large_text_and_a_line_from_the_right() {
    let theme = "[appearance]\nstyle = \"dark\"\ncolours = { bar = \"#100f0f\", on-bar = \"#fffcf0\" }";
    golden!("shell", "bar-theme", Scene { settings: theme, ..Scene::default() }.open().bar(1, 32));
    let large = "appearance.style = \"dark\"\nfonts.scale = 2.0";
    golden!("shell", "bar-large", Scene { settings: large, ..Scene::default() }.open().bar(1, 64));
    let arabic = Scene { language: "ar_EG.UTF-8", clock: "10:10\u{2002}24/12", ..Scene::default() };
    golden!("shell", "bar-rtl", arabic.open().bar(1, 32));
    // Lists of its own, a clock that is long and at the edge, and more workspaces than two.
    let settings =
        "appearance.style = \"dark\"\nbar = { left = [\"status\"], center = [], right = [\"workspaces\", \"clock\"] }";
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
    stage.button(true);
    let pressed = stage.bar(1, 32);
    golden!("shell", "bar-pressed", pressed);
    stage.point(640., 400.);
    assert!(rest == stage.bar(1, 32), "let go here it would do nothing");
    stage.button(false);
    stage.point(36., 0.);
    assert!(hovered == stage.bar(1, 32) && hovered != pressed);
    stage.click(LEFT);
    let open = stage.bar(1, 32);
    golden!("shell", "bar-open", open);
    assert!(rest != hovered && hovered != open);
    stage.click(LEFT);
    stage.point(640., 400.);
    assert!(stage.bar(1, 32) == rest);
}

#[test]
fn the_highlight_slides_between_buttons_and_can_turn_back() {
    let clock = crate::stage::Held::new();
    let settings = r#"bar.left = ["workspaces", "clock"]
bar.center = []
bar.right = ["status"]"#;
    let stage = Scene { outputs: &["800x600"], settings, environment: &[&clock.variable()], ..Scene::default() }.open();
    let rest = stage.bar(1, 32);
    stage.point(20., 12.);
    let first = stage.bar(1, 32);
    let at = |millis| {
        clock.hold(millis);
        stage.desk.advance(Duration::from_millis(100));
        stage.bar(1, 32)
    };
    let point = |x| {
        stage.desk.control(&Command::Pointer { x, y: 12. });
        stage.desk.advance(Duration::from_millis(100));
    };
    clock.hold(0);
    point(100.);
    let moving = at(35);
    point(20.);
    let back = at(75);
    assert!(at(500) == first);
    point(100.);
    let second = at(1000);
    let [start, _, ..] = changed(&rest, &first);
    let [end, _, ..] = changed(&rest, &second);
    let [middle, _, width, _] = changed(&rest, &moving);
    assert!(start < middle && middle < end, "the fill travels from {start} through {middle} to {end}");
    assert!(width <= changed(&rest, &second)[2].max(changed(&rest, &first)[2]));
    let returning = changed(&rest, &back)[0];
    assert!(start < returning && returning < middle);
    stage.rest(|_| true);
    assert_eq!(stage.desk.cost(|| stage.desk.advance(Duration::from_secs(2))).commits(), 0);

    stage.follow(&format!("{settings}\nmotion.reduced = true"));
    point(20.);
    assert!(stage.bar(1, 32) == first);
    point(100.);
    assert!(stage.bar(1, 32) == second);
    point(350.);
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

#[test]
fn the_keyboard_goes_on_from_an_item_that_goes() {
    let stage = Scene { outputs: &["1280x720"], focus: Some("focus-bar"), ..Scene::default() }.open();
    let layouts = |list: &str| Command::Settings { toml: format!("keyboard.layouts = {list}") };
    stage.desk.control(&layouts(r#"["us", "es"]"#));
    stage.rest(|_| true);
    stage.key(TAB);
    let clock = stage.bar(1, 32);
    stage.key(TAB);
    let two = stage.bar(1, 32);
    stage.desk.control(&layouts(r#"["us"]"#));
    stage.rest(|_| true);
    let one = stage.bar(1, 32);
    assert!(changed(&two, &one)[0] > 1100, "the layout is gone");
    stage.key(LEFT_KEY);
    let before = stage.bar(1, 32);
    stage.key(RIGHT);
    assert!(before != one && stage.bar(1, 32) == one, "the item after it had the keyboard");
    assert!(changed(&clock, &before)[0] > 1100, "and the one before that is the clock");
}

/// The bar's beginning, or its whole width, while something is held at five places of its way.
fn on_the_way(stage: &Stage, part: (u32, u32, u32, u32), hold: impl Fn(f64) -> Command) -> Image {
    // It says that it begins to move, which the shell may answer once.
    stage.desk.control(&hold(0.));
    stage.rest(|_| true);
    let mut pictures = Vec::new();
    let cost = stage.desk.cost(|| {
        for at in [0., 0.25, 0.5, 0.75, 1.] {
            stage.desk.control(&hold(at));
            stage.desk.frame();
            pictures.push(stage.desk.capture(1).part(part));
        }
    });
    budget!("shell", "motion-commits", cost.commits());
    assert_eq!(cost.commits(), 0, "the shell draws nothing for it, not {:?}", cost.commits);
    Image::row(&pictures)
}

#[test]
fn the_dots_go_along_with_a_swipe() {
    let between = |at| Command::Hold { overview: None, workspace: Some((1, at)) };
    let dark = Scene { outputs: &["1280x720@60*2"], ..Scene::default() }.open();
    golden!("shell", "bar-swipe", on_the_way(&dark, (0, 0, 176, 64), between));
    let settings = "appearance.style = \"light\"\nfonts.scale = 2.0";
    let arabic = Scene { outputs: &["1280x720"], language: "ar_EG.UTF-8", settings, ..Scene::default() }.open();
    golden!("shell", "bar-swipe-rtl-large", on_the_way(&arabic, (1104, 0, 176, 64), between));
}

#[test]
fn the_bar_goes_along_with_the_overview() {
    let way = |at| Command::Hold { overview: Some(at), workspace: None };
    for (name, dark) in [("dark", true), ("light", false)] {
        let settings = format!("appearance.style = {:?}", if dark { "dark" } else { "light" });
        let stage = Scene { outputs: &["1280x960@60*2"], settings: &settings, ..Scene::default() }.open();
        golden!("shell", &format!("bar-overview-{name}"), on_the_way(&stage, (0, 0, 1280, 64), way));
    }
}

#[test]
fn a_switch_of_the_workspace_and_an_overview_cost_one_commit_each() {
    // The light look has a second one for the overview that has come to rest.
    for (dark, times) in [(true, 1), (false, 2)] {
        let settings = format!("appearance.style = {:?}", if dark { "dark" } else { "light" });
        let stage = Scene { outputs: &["1280x720"], settings: &settings, ..Scene::default() }.open();
        for command in [Command::Overview { view: 1 }, Command::Overview { view: 0 }] {
            let cost = stage.desk.cost(|| {
                stage.desk.control(&command);
                stage.desk.advance(Duration::from_millis(500));
            });
            let bar = cost.commits.iter().filter(|((role, ..), _)| *role == u32::from(Role::Panel));
            let bar = bar.map(|(_, commits)| commits).sum::<u64>();
            assert!((1..=times).contains(&bar), "{bar} for {command:?}, dark {dark}");
        }
    }
}

#[test]
fn nothing_is_drawn_again_when_the_overview_has_come_to_rest() {
    // In the light look the dots are cut in other pieces for the way, as they change their ink, and once more after it.
    for (dark, times) in [(true, 1), (false, 2)] {
        let settings = format!("appearance.style = {:?}", if dark { "dark" } else { "light" });
        let stage = Scene { outputs: &["1280x720"], settings: &settings, ..Scene::default() }.open();
        stage.overview(1);
        stage.overview(0);
        for view in [1, 0] {
            let cost = stage.desk.cost(|| {
                stage.desk.control(&Command::Overview { view });
                for _ in 0..25 {
                    std::thread::sleep(Duration::from_millis(30));
                    stage.desk.advance(Duration::from_millis(100));
                }
            });
            let of = |wanted: Role| -> u64 {
                let these = cost.commits.iter().filter(|((role, ..), _)| *role == u32::from(wanted));
                these.map(|(_, commits)| commits).sum()
            };
            let (bar, dash) = (of(Role::Panel), of(Role::Dash));
            assert!((1..=times).contains(&bar) && dash == 1, "{bar} and {dash}, dark {dark}, to {view}");
        }
    }
}

/// GPUI would draw a window that is not in use 30 times a second, and no surface of the shell is ever in use to it.
#[test]
fn the_bar_answers_in_the_next_frame_also_right_after_another_answer() {
    let stage = Scene { outputs: &["640x480"], ..Scene::default() }.open();
    for view in [1, 0].repeat(5) {
        let cost = stage.desk.cost(|| {
            stage.desk.control(&Command::Overview { view });
            stage.desk.frame();
        });
        let bar = cost.commits.iter().filter(|((role, ..), _)| *role == u32::from(Role::Panel));
        assert_eq!(bar.map(|(_, commits)| commits).sum::<u64>(), 1, "to {view}");
    }
}

#[test]
fn the_bar_stays_as_it_was_when_the_shell_is_killed() {
    let stage = Scene { outputs: &["1280x720"], settings: "appearance.style = \"light\"", ..Scene::default() }.open();
    let before = stage.bar(1, 32);
    let shell = stage.desk.report().shell.unwrap();
    std::process::Command::new("kill").args(["-9", &shell.to_string()]).status().unwrap();
    stage.desk.until("the shell is gone", |report| report.shell != Some(shell));
    stage.desk.frame();
    assert!(stage.bar(1, 32) == before);
}

/// The owner's panel, with his clock on the right and with the one that the notch divides.
#[test]
fn the_bar_goes_around_the_notch() {
    let output = "3024x1964@120*2+notch=368x63";
    let right = "bar = { center = [], right = [\"input\", \"status\", \"clock\"] }";
    for (name, bar, style) in [("notch-right", right, "dark"), ("notch-split", "", "light")] {
        let settings = format!("appearance.style = {style:?}\n{bar}");
        let stage = Scene { outputs: &[output], settings: &settings, ..Scene::default() }.open();
        golden!("shell", name, stage.bar(1, 74));
    }
}

/// The notch is from 270 to 370 here, and 5 beside it stay free. All that the bar can show is more than has room.
#[test]
fn nothing_of_the_bar_is_under_the_notch_however_much_there_is() {
    let long = "miércoles, 24 de septiembre de 2026\u{2002}10:10:10";
    let lists = [
        r#"left = ["workspaces", "clock"], right = ["input", "status"]"#,
        r#"left = ["status"], center = ["clock"], right = ["workspaces"]"#,
        r#"left = ["status"], center = [], right = ["workspaces", "clock"]"#,
    ];
    for language in ["en_US.UTF-8", "ar_EG.UTF-8"] {
        for lists in lists {
            let settings = format!("appearance.style = \"dark\"\nfonts.scale = 1.5\nbar = {{ {lists} }}");
            let outputs = &["640x480+notch=100x32"];
            let stage = Scene { outputs, settings: &settings, clock: long, language, ..Scene::default() }.open();
            let bar = stage.bar(1, 48);
            let is_empty = |from: u32, to: u32| (0..48).all(|y| (from..to).all(|x| bar.at(x, y) == [0, 0, 0, 255]));
            assert!(is_empty(265, 375), "{language} {lists}");
            assert!(!is_empty(0, 265) && !is_empty(375, 640), "{language} {lists}: both sides have something");
        }
    }
}

#[test]
fn only_the_notched_bar_stays_black_with_a_theme() {
    let settings = "appearance.matugen-style = 'expressive'\nbar.displays = 'all'";
    let outputs = &["1512x982+notch=184x32", "1280x720"];
    let stage = Scene { outputs, settings, ..Scene::default() }.open();
    assert_ne!(stage.bar(2, 32).at(350, 1), [0, 0, 0, 255]);
    for at in [0., 0.5, 1.] {
        stage.desk.control(&Command::Hold { overview: Some(at), workspace: None });
        stage.desk.frame();
        assert_eq!(stage.bar(1, 37).at(350, 1), [0, 0, 0, 255]);
    }
}

/// A bar that is lower first moves every window when it grows.
#[test]
fn the_bar_is_as_high_as_the_notch_in_its_first_picture() {
    let outputs = &["1512x982+notch=184x32"];
    let stage = Scene { outputs, environment: &["WAYLAND_DEBUG=1"], ..Scene::default() }.open();
    let log = stage.desk.log();
    // The panel is the only surface with the role 0.
    let made = log.lines().find(|line| line.contains(", 0, \"\", wl_output")).unwrap();
    let id = made.split("dwerg_surface_v1#").nth(1).unwrap().split(',').next().unwrap();
    let of = |name: &str| {
        let start = format!("dwerg_surface_v1#{id}.{name}(");
        log.lines()
            .filter_map(|line| line.split(&start).nth(1)?.strip_suffix(')'))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let first = format!("{}, 1512, 37", of("ack_configure")[0]);
    assert!(of("configure").contains(&first), "{first} of {:?}", of("configure"));
}

#[test]
fn caps_lock_and_num_lock_are_in_the_bar_while_they_are_on() {
    const CAPS_LOCK: u32 = 58;
    const NUM_LOCK: u32 = 69;
    let settings = "appearance.style = \"dark\"\nbar.lock-keys = \"both\"";
    let stage = Scene { outputs: &["1280x720*2"], settings, ..Scene::default() }.open();
    let none = stage.bar(1, 64);
    stage.key(CAPS_LOCK);
    let caps = stage.bar(1, 64);
    stage.key(NUM_LOCK);
    let both = stage.bar(1, 64);
    let end = |bar: &Image| bar.part((bar.width - 320, 0, 320, 64));
    golden!("shell", "bar-lock-keys", Image::row(&[end(&caps), end(&both)]));
    let with = |settings: &str| {
        stage.follow(&format!("appearance.style = \"dark\"\n{settings}"));
        stage.settle();
        stage.bar(1, 64)
    };
    assert!(with("bar.lock-keys = \"off\"") == none);
    assert!(with("") == caps, "Num Lock is not in it by default");
    assert!(with("bar.lock-keys = \"both\"") == both);
    stage.key(CAPS_LOCK);
    stage.key(NUM_LOCK);
    assert!(stage.bar(1, 64) == none);
}

#[test]
fn a_workspace_with_a_name_has_it_after_the_dots() {
    const SUPER: u32 = 125;
    const TWO: u32 = 3;
    let settings = "appearance.style = \"dark\"\nworkspaces.names = [\"Mail\", \"\"]";
    let stage = Scene { outputs: &["1280x720*2"], settings, ..Scene::default() }.open();
    let begin = || stage.bar(1, 64).part((0, 0, 320, 64));
    let named = begin();
    for (code, pressed) in [(SUPER, true), (TWO, true), (TWO, false), (SUPER, false)] {
        stage.desk.control(&Command::Key { code, pressed });
    }
    stage.settle();
    let plain = begin();
    golden!("shell", "bar-workspace-names", Image::row(&[named, plain.clone()]));
    stage.follow("appearance.style = \"dark\"\nworkspaces.names = [\"Mail\", \"Work\"]");
    assert!(begin() != plain);
    stage.follow("appearance.style = \"dark\"");
    assert!(begin() == plain);
}

#[test]
fn a_local_plugin_can_be_installed_edited_and_removed_while_the_bar_is_open() {
    let stage = Scene { environment: &["STAGE_PLUGINS=1"], ..Scene::default() }.open();
    let cli = |action: &str, value: &str| {
        assert!(
            std::process::Command::new(dwerg_test::program("dwerg-plugin"))
                .env("XDG_DATA_HOME", stage.folder())
                .args([action, value])
                .status()
                .unwrap()
                .success()
        );
    };
    let bar = || stage.bar(1, 32);
    let empty = bar();
    cli("install", dwerg_test::root().join("plugins/greeting").canonicalize().unwrap().to_str().unwrap());
    assert!(bar() == empty);
    cli("enable", "greeting");
    stage.rest(|_| bar() != empty);
    let first = bar();
    std::fs::write(stage.folder().join("dwerg/plugins/greeting/main.js"), "function panel() { return 'Edited'; }")
        .unwrap();
    stage.rest(|_| {
        let now = bar();
        now != first && now != empty
    });
    let second = bar();
    cli("disable", "greeting");
    stage.rest(|_| bar() == empty);
    cli("enable", "greeting");
    stage.rest(|_| bar() == second);
    cli("remove", "greeting");
    stage.rest(|_| bar() == empty);
}

#[test]
fn the_open_menu_follows_the_pointer_only_between_panel_buttons() {
    let settings = r#"bar.left = ["workspaces"]
bar.center = ["clock"]
bar.right = ["status"]
bar.displays = "all""#;
    let stage = Scene { outputs: &["960x640", "960x640"], windows: &[], settings, ..Scene::default() }.open();
    stage.desk.control(&Command::Settings { toml: settings.into() });
    let open = |name| stage.desk.report().surfaces.iter().any(|s| s.open && s.name == name);
    stage.point(480., 12.);
    assert!(!open("calendar"));
    stage.click(LEFT);
    assert!(open("calendar"));
    stage.point(20., 12.);
    assert!(open("calendar"), "crossing Workspaces must not open the overview");
    stage.point(1900., 12.);
    assert!(open("calendar"), "the second display has no open menu");
    stage.point(940., 12.);
    assert!(open("quick-settings") && !open("calendar"));
    stage.point(925., 12.);
    assert!(open("quick-settings"), "motion within one button never toggles its menu");
    stage.point(480., 12.);
    assert!(open("calendar") && !open("quick-settings"));
    // Send both moves before waiting for a shell refresh.
    for x in [940., 480.] {
        stage.desk.control(&Command::Pointer { x, y: 12. });
    }
    stage.settle();
    assert!(open("calendar") && !open("quick-settings"));
    stage.key(ESCAPE);
    stage.point(1440., 12.);
    stage.desk.control(&Command::Key { code: 125, pressed: true });
    stage.press(47); // Super+V
    stage.desk.control(&Command::Key { code: 125, pressed: false });
    stage.desk.until("calendar on the second display", |report| {
        report.surfaces.iter().any(|s| s.name == "calendar" && s.open && s.output == 2)
    });
    stage.point(940., 12.);
    assert!(open("calendar"));
    stage.point(1900., 12.);
    assert!(open("quick-settings") && !open("calendar"));
    stage.key(ESCAPE);
    stage.point(940., 12.);
    assert!(!open("quick-settings") && !open("calendar"));
}
