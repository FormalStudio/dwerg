//! The list of windows, for programs that may see it.

use dwerg_test::Desk;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1;

use crate::windows::{
    BLUE, app,
    client::{App, Made},
    ms, shell, window_at,
};

fn names(app: &App, list: &ExtForeignToplevelListV1) -> Vec<String> {
    let window = |made: Made| {
        let Made::Window(window) = made else { panic!() };
        let last = |event: &str| app.last(&window, event).unwrap().split('"').nth(1).unwrap().to_owned();
        let open = app.last(&window, "Closed").is_none();
        open.then(|| format!("{}: {}", last("AppId"), last("Title")))
    };
    app.made(list).into_iter().filter_map(window).collect()
}

#[test]
fn the_list_has_the_windows_that_were_there_and_those_that_come() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let first = window_at(&desk, &mut app, "first", (0., 100.), (100, 100), BLUE);
    first.toplevel.set_title("One".into());
    app.sync();
    desk.advance(ms(100));
    let mut follower = shell(&desk);
    let list: ExtForeignToplevelListV1 = follower.bind();
    follower.sync();
    assert_eq!(names(&follower, &list), ["first: One"]);
    let second = window_at(&desk, &mut app, "second", (300., 100.), (100, 100), BLUE);
    second.toplevel.set_title("Two".into());
    first.toplevel.set_title("Three".into());
    app.sync();
    desk.advance(ms(100));
    follower.sync();
    assert_eq!(names(&follower, &list), ["first: Three", "second: Two"]);
    second.surface.attach(None, 0, 0);
    second.surface.commit();
    app.sync();
    follower.sync();
    assert_eq!(names(&follower, &list), ["first: Three"]);

    let handles = follower.made(&list);
    let identifier = |i: usize| {
        let Made::Window(window) = &handles[i] else { panic!() };
        follower.last(window, "Identifier").unwrap().to_owned()
    };
    assert_ne!(identifier(0), identifier(1));
}

#[test]
fn an_app_that_changes_its_title_without_an_end_ends_nobody_who_follows() {
    let desk = Desk::start(&["640x480"]);
    let mut follower = shell(&desk);
    let list: ExtForeignToplevelListV1 = follower.bind();
    let model = follower.shell.as_ref().unwrap().get_desktop(&follower.handle, ());
    follower.sync();
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "first", (0., 100.), (100, 100), BLUE);
    for i in 0..20_000 {
        window.toplevel.set_title(format!("{i:0>200}"));
        app.push();
    }
    app.sync();
    desk.advance(ms(100));
    follower.sync();
    assert_eq!(names(&follower, &list), [format!("first: {:0>200}", 19_999)]);
    assert!(follower.last(&model, "Window").unwrap().contains("19999"));
}
