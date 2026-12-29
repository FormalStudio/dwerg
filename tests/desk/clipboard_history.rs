//! The real picker borrowing the keys from the same app that owns the selection.

use std::{
    io::{Read, pipe},
    os::fd::AsFd,
};

use dwerg_comp::control::Command;
use wayland_client::protocol::wl_data_device::WlDataDevice;

use crate::{
    protocols::clipboard::{TEXT, source, with_clipboard},
    stage::{ENTER, Scene, Stage},
    windows::client::{App, Made},
};

fn chord(stage: &Stage, modifier: u32, key: u32) {
    for pressed in [true, false] {
        stage.desk.control(&Command::Key { code: modifier, pressed });
        if pressed {
            stage.press(key);
        }
    }
}

fn read(app: &mut App, device: &WlDataDevice, mime: &str) -> Vec<u8> {
    app.sync();
    let Some(Made::Offer(offer)) = app.made(device).pop() else { panic!("no restored selection") };
    let (mut reader, writer) = pipe().unwrap();
    offer.receive(mime.to_owned(), writer.as_fd());
    drop(writer);
    app.sync();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    bytes
}

#[test]
fn super_enye_searches_then_pastes_the_earlier_copy_into_its_owner() {
    let stage = Scene { outputs: &["1120x760"], windows: &[], ..Scene::default() }.open();
    let desk = &stage.desk;
    desk.control(&Command::Settings { toml: "keyboard.layouts = [\"es\"]".into() });
    let (mut app, manager, device) = with_clipboard(desk, "first", 0.);
    let target = format!("  {}\nPiña\n", "older copy ".repeat(9_000));
    let open = |report: &dwerg_test::Report| report.surfaces.iter().any(|s| s.name == "clipboard" && s.open);
    for text in [target.as_str(), "another copy"] {
        let copy = source(&mut app, &manager, &[TEXT], text.as_bytes());
        device.set_selection(Some(&copy), 0);
        desk.until("the shell reads the copy", |_| {
            app.sync();
            app.last(&copy, "Send").is_some()
        });
        stage.rest(|_| true);
    }
    let secret = source(&mut app, &manager, &[TEXT, "x-kde-passwordManagerHint"], b"private");
    device.set_selection(Some(&secret), 0);
    app.sync();
    stage.rest(|_| true);
    app.sync();
    assert!(app.last(&secret, "Send").is_none());
    app.forget();
    chord(&stage, 125, 39);
    stage.rest(open);
    // 'p', 'i', 'ñ', all beyond the end of the shortened row.
    for key in [25, 23, 39] {
        stage.press(key);
    }
    stage.key(ENTER);
    stage.rest(|r| !open(r));
    assert_eq!(read(&mut app, &device, TEXT), target.as_bytes());
    let keys: Vec<_> =
        app.told(&app.keyboard).into_iter().filter(|e| e.starts_with("Key ") && e.contains("Pressed")).collect();
    assert!(keys.iter().any(|key| key.contains("key: 47,")), "no paste: {keys:?}");
    assert!(!keys.iter().any(|key| key.contains("key: 25,") || key.contains("key: 23,")), "{keys:?}");
}

#[test]
fn an_image_can_be_pinned_and_copied_without_pasting() {
    let stage = Scene { outputs: &["1000x720"], windows: &[], ..Scene::default() }.open();
    let desk = &stage.desk;
    let (mut app, manager, device) = with_clipboard(desk, "first", 0.);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(100, 50, image::Rgb([20, 140, 180]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let copy = source(&mut app, &manager, &["image/png"], &png);
    device.set_selection(Some(&copy), 0);
    desk.until("the image was requested", |_| {
        app.sync();
        app.last(&copy, "Send").is_some()
    });
    let open = |report: &dwerg_test::Report| report.surfaces.iter().any(|s| s.name == "clipboard" && s.open);
    desk.control(&Command::Toggle { name: "clipboard".into() });
    stage.rest(open);
    chord(&stage, 29, 25);
    let path = stage.folder().join("state/dwerg/clipboard-pins");
    desk.until("only pins are persisted", |_| std::fs::read(&path).is_ok_and(|bytes| bytes.ends_with(&png)));
    app.forget();
    chord(&stage, 42, ENTER);
    stage.rest(|r| !open(r));
    assert_eq!(read(&mut app, &device, "image/png"), png);
    assert!(!app.told(&app.keyboard).iter().any(|key| key.contains("key: 47,")));
    desk.control(&Command::Toggle { name: "clipboard".into() });
    stage.rest(open);
    stage.key(111);
    desk.until("delete removes the saved pin", |_| std::fs::read(&path).is_ok_and(|bytes| bytes.is_empty()));
}

#[test]
fn crossing_other_rows_on_the_way_to_pin_keeps_the_clicked_file_selected() {
    let stage = Scene { outputs: &["1120x760"], windows: &[], ..Scene::default() }.open();
    let desk = &stage.desk;
    let (mut app, manager, device) = with_clipboard(desk, "first", 0.);
    let files = b"file:///tmp/one.txt\r\n";
    for (types, bytes) in
        [(&[TEXT][..], &b"older"[..]), (&[TEXT, "text/uri-list"][..], &files[..]), (&[TEXT][..], &b"newer"[..])]
    {
        let copy = source(&mut app, &manager, types, bytes);
        device.set_selection(Some(&copy), 0);
        desk.until("the shell reads the copy", |_| {
            app.sync();
            app.last(&copy, "Send").is_some()
        });
        stage.rest(|_| true);
    }
    app.forget();
    let open = |report: &dwerg_test::Report| report.surfaces.iter().any(|s| s.name == "clipboard" && s.open);
    desk.control(&Command::Toggle { name: "clipboard".into() });
    stage.rest(open);
    stage.point(100., 156.);
    stage.click(crate::stage::LEFT);
    stage.rest(open);
    stage.point(100., 199.);
    stage.point(50., 504.);
    stage.click(crate::stage::LEFT);
    let path = stage.folder().join("state/dwerg/clipboard-pins");
    desk.until("the clicked file was pinned", |_| std::fs::read(&path).is_ok_and(|bytes| bytes.ends_with(files)));
    stage.point(100., 113.);
    // Stage::click waits for the scene to settle, longer than the double-click interval.
    for pressed in [true, false, true, false] {
        desk.control(&Command::Button { code: crate::stage::LEFT, pressed });
    }
    stage.rest(|r| !open(r));
    assert_eq!(read(&mut app, &device, TEXT), files);
    assert_eq!(read(&mut app, &device, "text/uri-list"), files);
}
