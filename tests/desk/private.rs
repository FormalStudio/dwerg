//! Pictures leaving the desktop and the same scene on the user's display.

use dwerg_comp::control::Command;
use dwerg_portal::picture::Want;
use dwerg_test::{Desk, Image};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options;

use crate::{
    protocols::capture::{Stream, screencopy},
    sharing::picture,
    windows::{BLUE, GREEN, app, ms, rgba, window_at},
};

pub(crate) const VAULT: &str = "org.keepassxc.KeePassXC";
pub(crate) const INK: u32 = 0xfff3_09d7;
const MENU: u32 = 0xff19_fce7;
const PAINT: &str = "appearance.style = 'dark'\nwindows.round-corners = false\n";
const COVER: u32 = 0xff22_2226;
const SIZE: (u32, u32) = (320, 240);

fn settings(desk: &Desk, more: &str) {
    desk.control(&Command::Settings { toml: format!("{PAINT}{more}") });
}

fn portal(desk: &Desk) -> Image {
    picture(desk, Want::All, || {}).unwrap().unwrap()
}

fn absent(image: &Image, color: u32) {
    let rgb = &rgba(color)[..3];
    assert!(!image.pixels.as_chunks::<4>().0.iter().any(|pixel| &pixel[..3] == rgb), "{color:x} got through");
}

#[test]
fn the_portal_and_screencopy_cover_a_window_and_its_menu_but_not_what_is_over_it() {
    let desk = Desk::start(&["320x240"]);
    settings(&desk, "");
    let mut client = app(&desk);
    let vault = window_at(&desk, &mut client, VAULT, (30., 30.), (160, 90), INK);
    let menu = client.bare_popup(Some(&vault.xdg), &client.below((60, 40), (10, 70, 10, 20)));
    client.show_popup(&menu, (60, 40), MENU);
    let _front = window_at(&desk, &mut client, "org.example.Public", (120., 60.), (120, 80), BLUE);
    desk.frame();
    let local = desk.capture(1);
    assert_eq!(local.at(50, 50), rgba(INK));
    assert!(local.bounds(rgba(MENU)).is_some());
    for image in [portal(&desk), screencopy(&desk, SIZE)] {
        absent(&image, INK);
        absent(&image, MENU);
        assert_eq!(image.at(50, 50), rgba(COVER));
        assert_eq!(image.bounds(rgba(BLUE)), Some([120., 60., 120., 80.]));
    }
    assert!(desk.capture(1) == local);
    let print = Stream::output(&desk, Options::empty()).next(&desk);
    assert_eq!(print.at(50, 50), rgba(INK));
    assert!(print.bounds(rgba(MENU)).is_some());
    let before = portal(&desk);
    client.paint(&vault.surface, (160, 90), GREEN);
    vault.surface.commit();
    client.paint(&menu.surface, (60, 40), BLUE);
    menu.surface.commit();
    client.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(50, 50), rgba(GREEN));
    assert!(before == portal(&desk));
}

#[test]
fn an_unidentified_window_is_covered_until_its_public_id_arrives() {
    let desk = Desk::start(&["320x240"]);
    settings(&desk, "");
    let mut client = app(&desk);
    let mut stream = Stream::output(&desk, Options::empty());
    let window = window_at(&desk, &mut client, "", (30., 30.), (120, 90), INK);
    // The local capture tool still sees it.
    assert_eq!(stream.next(&desk).at(50, 50), rgba(INK));
    for wait in [0, 5, 500] {
        desk.advance(ms(wait));
        let image = portal(&desk);
        absent(&image, INK);
        assert_eq!(image.at(50, 50), rgba(COVER));
    }
    window.toplevel.set_app_id("org.example.Note".into());
    window.surface.commit();
    client.sync();
    assert_eq!(portal(&desk).at(50, 50), rgba(INK));
    for hide in [true, false, true] {
        settings(&desk, &format!("apps.'org.example.Note'.private = {hide}"));
        let image = screencopy(&desk, SIZE);
        assert_eq!(image.at(50, 50), rgba(if hide { COVER } else { INK }));
        assert_eq!(desk.capture(1).at(50, 50), rgba(INK));
    }
}

#[test]
fn a_package_can_request_privacy_with_its_desktop_file() {
    let folder = tempfile::tempdir().unwrap();
    let apps = folder.path().join("applications");
    std::fs::create_dir(&apps).unwrap();
    let id = "org.example.Vault";
    let entry = "[Desktop Entry]\nType=Application\nName=Vault\nExec=vault %U\nIcon=org.example.Vault\nTerminal=false\nCategories=Utility;\nStartupWMClass=org.example.Vault\nX-Dwerg-Private=true\n";
    std::fs::write(apps.join(format!("{id}.desktop")), entry).unwrap();
    let desk = Desk::with_data(&["320x240"], folder.path());
    settings(&desk, "");
    let mut client = app(&desk);
    let window = window_at(&desk, &mut client, id, (30., 30.), (120, 90), INK);
    let _other = window_at(&desk, &mut client, "org.example.Public", (180., 30.), (90, 90), GREEN);
    let rapid = window_at(&desk, &mut client, id, (30., 140.), (120, 60), MENU);
    rapid.toplevel.set_app_id("org.example.Other".into());
    rapid.surface.commit();
    client.sync();
    let image = portal(&desk);
    absent(&image, MENU);
    assert_eq!(desk.capture(1).at(50, 160), rgba(MENU));
    assert_eq!(image.at(200, 50), rgba(GREEN));
    assert_eq!(image.at(50, 50), rgba(COVER));
    assert_eq!(desk.capture(1).at(50, 50), rgba(INK));
    window.toplevel.set_app_id("org.example.Public".into());
    window.surface.commit();
    client.sync();
    absent(&portal(&desk), INK);
    settings(&desk, &format!("apps.'{id}'.private = false"));
    assert_eq!(portal(&desk).at(50, 50), rgba(INK));
}

#[test]
fn a_dialog_inherits_its_parents_cover_even_with_a_public_id() {
    let desk = Desk::start(&["320x240"]);
    settings(&desk, "");
    let mut client = app(&desk);
    let vault = window_at(&desk, &mut client, VAULT, (30., 30.), (180, 120), INK);
    let dialog = client.bare_window();
    dialog.toplevel.set_app_id("org.example.Note".into());
    dialog.toplevel.set_parent(Some(&vault.toplevel));
    client.paint(&dialog.surface, (80, 60), MENU);
    dialog.surface.commit();
    client.sync();
    desk.frame();
    let local = desk.capture(1);
    let shared = portal(&desk);
    for marker in [INK, MENU] {
        assert!(local.bounds(rgba(marker)).is_some());
        absent(&shared, marker);
    }

    let other = window_at(&desk, &mut client, "org.example.Public", (200., 30.), (110, 110), GREEN);
    dialog.toplevel.set_parent(Some(&other.toplevel));
    dialog.surface.commit();
    client.sync();
    desk.advance(ms(300));
    let local = desk.capture(1);
    assert!(local.bounds(rgba(MENU)).is_some());
    let shared = portal(&desk);
    assert!(shared.bounds(rgba(GREEN)).is_some());
    absent(&shared, MENU);
    absent(&shared, INK);
}

#[test]
fn the_primary_display_keeps_the_window_a_mirror_covers() {
    let desk = Desk::start(&["320x240", "320x240"]);
    settings(&desk, "[[display]]\nmodel = 'Headless 2'\nuse = 'mirror'");
    let mut client = app(&desk);
    let _vault = window_at(&desk, &mut client, VAULT, (30., 30.), (120, 90), INK);
    desk.advance(ms(1000));
    let mirror = desk.capture(2);
    absent(&mirror, INK);
    assert_eq!(mirror.at(50, 50), rgba(COVER));
    let print = Stream::output(&desk, Options::empty()).next(&desk);
    assert_eq!(print.at(50, 50), rgba(COVER));
    assert_eq!(desk.capture(1).at(50, 50), rgba(INK));
}

#[test]
fn the_icon_dragged_out_of_a_private_window_stays_local() {
    use crate::{
        drag::Side,
        windows::{LEFT, RED},
    };
    let desk = Desk::start(&["640x480"]);
    let mut from = Side::new(&desk, VAULT, 0., INK);
    desk.control(&Command::Pointer { x: 100., y: 200. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    let _held = from.lifts(&from.app.pointer.clone());
    desk.control(&Command::Pointer { x: 400., y: 200. });
    desk.advance(ms(500));
    assert!(desk.capture(1).bounds(rgba(RED)).is_some());
    let image = portal(&desk);
    absent(&image, RED);
    absent(&image, INK);
}

#[test]
fn the_overview_shows_a_window_only_on_the_local_display() {
    use crate::stage::Scene;
    let settings = "appearance.style = 'dark'\napps.'org.example.Notes'.private = true";
    let stage = Scene { outputs: &["1000x800"], settings, ..Scene::default() }.open();
    stage.desk.control(&Command::Settings { toml: settings.into() });
    stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), INK);
    stage.overview(1);
    let at = stage.desk.capture(1).bounds(rgba(INK)).unwrap();
    let other = portal(&stage.desk);
    absent(&other, INK);
    let [x, y, w, h] = at;
    assert_eq!(other.at((x + w / 2.) as u32, (y + h / 2.) as u32), rgba(COVER));
}

#[test]
fn the_cursor_a_private_app_paints_is_not_shared() {
    use crate::protocols::cursor::{point, with_pointer};
    let desk = with_pointer(&["320x240"]);
    let mut client = app(&desk);
    let _vault = window_at(&desk, &mut client, VAULT, (30., 30.), (120, 90), INK);
    point(&desk, 80., 60.);
    client.sync();
    let pointer = client.surface();
    client.pointer.set_cursor(client.serial(&client.pointer), Some(&pointer), 5, 5);
    client.paint(&pointer, (10, 10), MENU);
    pointer.commit();
    client.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(80, 60), rgba(MENU));
    let image = screencopy(&desk, SIZE);
    absent(&image, MENU);
    absent(&image, INK);
}

#[test]
fn a_banner_with_a_local_screenshot_stays_out_of_the_shared_picture() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = crate::windows::shell(&desk);
    let before = portal(&desk);
    let banner = shell.part(dwerg_test::Role::Banner, "banner", None, (200, 60));
    shell.fill(&banner, (200, 60), INK);
    banner.role.open();
    banner.surface.commit();
    shell.sync();
    desk.advance(ms(500));
    assert!(desk.capture(1).bounds(rgba(INK)).is_some());
    assert!(portal(&desk) == before);
}

#[test]
fn clipboard_history_stays_out_of_the_shared_picture() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = crate::windows::shell(&desk);
    let before = portal(&desk);
    let history = shell.part(dwerg_test::Role::Popup, "clipboard", None, (320, 200));
    shell.fill(&history, (320, 200), INK);
    desk.control(&Command::Toggle { name: "clipboard".into() });
    shell.sync();
    desk.advance(ms(500));
    assert!(desk.capture(1).bounds(rgba(INK)).is_some());
    assert!(portal(&desk) == before);
}

#[test]
fn an_x11_window_is_covered_by_its_class() {
    let desk = Desk::start(&["640x480"]);
    let x11 = crate::x11::client::x11_app(&desk);
    x11.show(x11.titled(VAULT, (0, 0, 240, 160), INK));
    desk.until("the X11 window maps", |report| !report.windows.is_empty());
    desk.advance(ms(1000));
    let local = desk.capture(1);
    assert!(local.bounds(rgba(INK)).is_some());
    absent(&portal(&desk), INK);
    settings(&desk, &format!("apps.'{VAULT}'.private = false"));
    assert!(portal(&desk).bounds(rgba(INK)).is_some());
}

#[test]
fn even_the_pixels_blended_during_close_are_independent_of_the_private_picture() {
    fn closing(color: u32, late: bool) -> (Image, Image) {
        let desk = Desk::start(&["320x240"]);
        settings(&desk, &format!("apps.'{VAULT}'.private = {}", !late));
        let mut client = app(&desk);
        let vault = client.bare_window();
        vault.toplevel.set_app_id(VAULT.into());
        client.paint(&vault.surface, (160, 90), color);
        vault.surface.commit();
        client.sync();
        desk.advance(ms(200));
        assert_eq!(desk.capture(1).at(160, 120), rgba(color));
        if late {
            assert_eq!(portal(&desk).at(160, 120), rgba(color));
        }
        vault.toplevel.destroy();
        vault.xdg.destroy();
        vault.surface.destroy();
        client.sync();
        if late {
            settings(&desk, &format!("apps.'{VAULT}'.private = true"));
        }
        desk.advance(ms(60));
        (desk.capture(1), portal(&desk))
    }
    for late in [false, true] {
        let (a, first) = closing(INK, late);
        let (b, second) = closing(GREEN, late);
        assert!(a != b);
        assert!(first == second, "privacy enabled after unmap: {late}");
    }
}

#[test]
fn a_pen_keeps_the_private_cursor_local_even_when_the_window_closes_under_its_tip() {
    use crate::{
        input::pen::{tablets, tool},
        protocols::cursor::{once, with_pointer},
    };
    use dwerg_comp::control::Pen;
    let desk = with_pointer(&["320x240"]);
    let mut client = app(&desk);
    let seat = tablets(&mut client);
    let vault = window_at(&desk, &mut client, VAULT, (30., 30.), (120, 90), INK);
    desk.control(&Command::Pen(Pen::Near { x: 80., y: 60. }));
    let pen = tool(&mut client, &seat);
    let icon = client.surface();
    pen.set_cursor(client.serial(&pen), Some(&icon), 5, 5);
    client.paint(&icon, (10, 10), MENU);
    icon.commit();
    client.sync();
    let local = once(&desk, 1, |image| image.bounds(rgba(MENU)).is_some());
    assert_eq!(local.at(80, 60), rgba(MENU));
    let shared = screencopy(&desk, SIZE);
    absent(&shared, MENU);
    absent(&shared, INK);

    // The tool keeps the original surface until tip-up. Its separate cursor is still alive and can repaint.
    desk.control(&Command::Pen(Pen::Tip { down: true }));
    client.sync();
    assert!(client.last(&pen, "Down").is_some());
    vault.toplevel.destroy();
    vault.xdg.destroy();
    vault.surface.destroy();
    client.sync();
    desk.advance(ms(300));
    assert!(desk.report().windows.is_empty());
    client.paint(&icon, (10, 10), BLUE);
    icon.commit();
    client.sync();
    let local = once(&desk, 1, |image| image.bounds(rgba(BLUE)).is_some());
    assert_eq!(local.at(80, 60), rgba(BLUE));
    absent(&screencopy(&desk, SIZE), BLUE);
    let _next = window_at(&desk, &mut client, "org.example.Public", (180., 30.), (90, 90), GREEN);
    desk.control(&Command::Pen(Pen::Tip { down: false }));
    desk.control(&Command::Pen(Pen::Move { x: 200., y: 60., pressure: 0. }));
    client.sync();
    pen.set_cursor(client.serial(&pen), Some(&icon), 5, 5);
    client.sync();
    let shared = screencopy(&desk, SIZE);
    assert_eq!(shared.at(200, 60), rgba(BLUE));
    desk.control(&Command::Pen(Pen::Gone));
}

#[test]
fn a_nested_desktop_file_covers_the_app_by_its_launcher_id() {
    let folder = tempfile::tempdir().unwrap();
    let nested = folder.path().join("applications/kde");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(
        nested.join("c.desktop"),
        "[Desktop Entry]\nName=Vault\nType=Application\nExec=c\nX-Dwerg-Private=true\n",
    )
    .unwrap();
    let desk = Desk::with_data(&["320x240"], folder.path());
    let mut client = app(&desk);
    let _vault = window_at(&desk, &mut client, "kde-c", (30., 30.), (120, 90), INK);
    let _other = window_at(&desk, &mut client, "org.example.Public", (180., 30.), (90, 90), GREEN);
    let image = portal(&desk);
    assert_eq!(image.at(200, 50), rgba(GREEN));
    assert_eq!(desk.capture(1).at(50, 50), rgba(INK));
    absent(&image, INK);
}
