//! Large pictures in ordinary memory, which a thread of the compositor reads: each commit is seen whole, or not yet.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image, ScriptedClient, Window};

const SIZE: (i32, i32) = (800, 600);
/// The window is divided into columns of this width, one for each commit.
const COLUMN: i32 = 80;

/// The column that a commit changes, and its colour from then on.
fn color(x: i32, commits: i32) -> u32 {
    if x / COLUMN < commits { 0xff20_c040 } else { 0xff80_2010 }
}

fn commit(client: &mut ScriptedClient, window: &Window, commits: i32) {
    let buffer = client.pixels(SIZE, |x, _| color(x, commits));
    window.surface.attach(Some(&buffer), 0, 0);
    match commits {
        0 => window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX),
        _ => window.surface.damage_buffer((commits - 1) * COLUMN, 0, COLUMN, SIZE.1),
    }
    window.surface.commit();
}

/// How many of the commits a picture shows, which has to be the same everywhere.
fn shown(image: &Image) -> Option<i32> {
    let rgba = |x: i32, commits: i32| {
        let [_, r, g, b] = color(x, commits).to_be_bytes();
        [r, g, b, 255]
    };
    let left = (1280 - SIZE.0) / 2;
    let all = |commits: &i32| {
        (0..SIZE.0 / COLUMN).all(|column| {
            let x = column * COLUMN + COLUMN / 2;
            [250, 400, 600].iter().all(|y| image.at((left + x) as u32, *y) == rgba(x, *commits))
        })
    };
    (0..=SIZE.0 / COLUMN).find(all)
}

/// A picture that is new everywhere, of which only one column is said to be. The rest is as new to a surface that showed
/// something else in between.
fn all_new(client: &mut ScriptedClient, window: &Window) {
    let buffer = client.pixels(SIZE, |x, _| color(x, SIZE.0 / COLUMN));
    window.surface.attach(Some(&buffer), 0, 0);
    window.surface.damage_buffer(0, 0, COLUMN, SIZE.1);
    window.surface.commit();
    client.sync();
}

fn until_shown(desk: &Desk, commits: i32) {
    let mut last = None;
    for _ in 0..150 {
        desk.advance(Duration::from_millis(20));
        last = shown(&desk.capture(1));
        if last == Some(commits) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{commits} commits were made, and {last:?} are seen");
}

#[test]
fn a_large_picture_is_whole_after_every_commit() {
    let desk = Desk::start(&["1280x800@60"]);
    desk.control(&Command::Apart);
    let mut client = desk.connect();
    let window = client.window("large", SIZE, color(0, 0));
    until_shown(&desk, 0);
    let threads = std::fs::read_dir(format!("/proc/{}/task", desk.pid())).unwrap();
    let names: Vec<_> = threads.map(|it| std::fs::read_to_string(it.unwrap().path().join("comm")).unwrap()).collect();
    assert!(names.iter().any(|name| name == "upload\n"), "{names:?}");
    for commits in 1..=5 {
        commit(&mut client, &window, commits);
        client.sync();
        until_shown(&desk, commits);
    }
    // Faster than anybody reads them.
    for commits in 6..=10 {
        commit(&mut client, &window, commits);
    }
    client.sync();
    until_shown(&desk, 10);
}

#[test]
fn nothing_old_is_seen_after_a_small_picture() {
    let desk = Desk::start(&["1280x800@60"]);
    desk.control(&Command::Apart);
    let mut client = desk.connect();
    let window = client.window("large", SIZE, color(0, 0));
    until_shown(&desk, 0);
    client.commit(&window.surface, (100, 100), 0xff00_00ff);
    client.sync();
    desk.advance(Duration::from_millis(100));
    // The second one could be written into a texture from before.
    for _ in 0..2 {
        all_new(&mut client, &window);
        until_shown(&desk, SIZE.0 / COLUMN);
    }
}

#[test]
fn nothing_old_is_seen_after_no_picture() {
    let desk = Desk::start(&["1280x800@60"]);
    desk.control(&Command::Apart);
    let mut client = desk.connect();
    let window = client.window("large", SIZE, color(0, 0));
    until_shown(&desk, 0);
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    client.sync();
    desk.advance(Duration::from_millis(500));
    window.surface.commit();
    client.sync();
    client.acknowledge(&window);
    // The second one could be written into a texture from before.
    for _ in 0..2 {
        all_new(&mut client, &window);
        until_shown(&desk, SIZE.0 / COLUMN);
    }
}

#[test]
fn a_thread_that_breaks_leaves_no_window_standing_still() {
    let desk = Desk::start(&["1280x800@60"]);
    desk.control(&Command::Apart);
    let mut client = desk.connect();
    let window = client.window("large", SIZE, color(0, 0));
    until_shown(&desk, 0);
    desk.control(&Command::BreakUploads);
    for commits in 1..=3 {
        commit(&mut client, &window, commits);
    }
    client.sync();
    until_shown(&desk, 3);
    commit(&mut client, &window, 4);
    client.sync();
    until_shown(&desk, 4);
}
