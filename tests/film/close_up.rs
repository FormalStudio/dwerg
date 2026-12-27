//! The middle of the bar, and a still from the picker.

use std::{collections::HashMap, fs, os::unix::net::UnixDatagram};

use async_io::block_on;
use dwerg_test::{Role, golden, root};
use zbus::{Connection, zvariant::Value};

use super::{
    Do, REST, SUPER, Set, cover, photo, picture,
    players::{Bus, Kopuz, PLAYING, Track},
};

const CLOCK: &str = "Dec 25\u{2002}10:10";

impl Set {
    /// The shell can ask for the time in the middle of any frame.
    pub(super) fn tick(&mut self, milliseconds: u64) {
        self.time = Some(milliseconds);
        let folder = self.home.path();
        let next = folder.join("next");
        fs::write(&next, (90_000. + milliseconds as f64 / 1000.).to_string()).unwrap();
        fs::rename(next, folder.join("time")).unwrap();
        if let Some(beat) = &self.beat {
            let bytes = cover::bars(milliseconds).map(f32::to_le_bytes);
            beat.send(bytes.as_flattened()).unwrap();
        }
    }

    fn close_up(&mut self, name: &str, width: u32, height: u32) {
        self.tick(0);
        self.wait(300);
        self.record(name, "50", &format!("crop={width}:{height}:(iw-ow)/2:0"));
    }

    fn opened(&self, name: &str) -> Option<[f64; 4]> {
        self.desk
            .report()
            .surfaces
            .into_iter()
            .find(|s| s.open && s.name == name && [Role::Popup as u32, Role::Banner as u32].contains(&s.role))?
            .rect
    }
}

pub(super) fn music(style: &str) {
    let bus = Bus::start();
    let folder = bus.folder.path();
    cover::paint(folder);
    let song = Track {
        identity: "Kopuz",
        desktop_entry: "org.example.Kopuz",
        title: "Where the Buoys Sleep",
        artist: "Vela & the Swifts",
        album: "Apricot Straits",
        art: format!("file://{}", folder.join("sleeve.png").display()).leak(),
        ..PLAYING
    };
    let _kopuz = Kopuz::start(&folder.join("kopuz/kopuzd.sock"), song.title);
    let _player = block_on(bus.play("kopuz", song));
    let env = [
        format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address),
        format!("XDG_RUNTIME_DIR={}", folder.display()),
        format!("STAGE_COVER={}", folder.join("sleeve.mp4").display()),
    ];
    let mut set = Set::screen(style == "dark", "", CLOCK, "2560x1600@50*2+notch=368x63", &env, &["players=still"]);
    set.furnish();
    let beat = UnixDatagram::unbound().unwrap();
    beat.connect(set.home.path().join("time.beat")).unwrap();
    set.beat = Some(beat);
    set.close_up(&format!("music-{style}"), 1200, 736);
    set.hold(540);
    set.go((749., 17.), 820);
    set.hold(1140);
    set.click();
    set.hold(560);
    let [x, y, width, _] = set.opened("now-playing").unwrap();
    set.go((x + width - 43., y + 77.), 500);
    set.hold(300);
    set.click();
    set.hold(560);
    set.go((x + width + 60., y + 170.), 480);
    set.hold(540);
    set.click();
    set.hold(320);
    assert!(set.opened("now-playing").is_none());
    set.go(REST, 620);
    set.hold(cover::LENGTH - set.time.unwrap());
    set.cut();
}

fn send(from: &Connection, app: &str, title: &str, body: &str, actions: &[&str], picture: Option<&str>) {
    let mut hints = HashMap::<_, Value>::new();
    hints.insert("desktop-entry", format!("dev.formalsnake.{}", app.to_lowercase()).into());
    if let Some(path) = picture {
        hints.insert("image-path", path.into());
    }
    let said = (app, 0_u32, "", title, body, actions, hints, -1_i32);
    let name = "org.freedesktop.Notifications";
    block_on(from.call_method(Some(name), "/org/freedesktop/Notifications", Some(name), "Notify", &said)).unwrap();
}

pub(super) fn notifications(style: &str) {
    let bus = Bus::start();
    let app = block_on(bus.connect());
    let environment = [
        format!("STAGE_SESSION_BUS={}", bus.address),
        "STAGE_NOW=2026-12-25T10:10:00Z".into(),
        "STAGE_BANNER=600000".into(),
    ];
    let mut set = Set::screen(style == "dark", "", CLOCK, "1920x1200@50*1.5", &environment, &[]);
    set.furnish();
    let photo = bus.folder.path().join("lighthouse.png");
    picture(&photo, (180, 180), |u, v| photo::paint("Lighthouse", u, v));
    let toggle = Do::Toggle { name: "calendar".into() };
    set.desk.control(&toggle);
    set.wait(600);
    assert!(set.opened("calendar").is_some());
    send(&app, "Mail", "Nico Ramos", "I saved you a seat by the window.", &[], None);
    send(&app, "Trove", "Copied 8 photos", "To Harbour", &[], None);
    send(&app, "Trove", "Copied 24 photos", "To Lighthouse", &[], None);
    set.wait(600);
    set.desk.control(&toggle);
    set.wait(600);
    set.close_up(&format!("notifications-{style}"), 1296, 1044);
    set.hold(240);
    send(
        &app,
        "Mail",
        "Inés Navarro",
        "Meet me by the lighthouse at noon?",
        &["reply", "Reply", "read", "Mark as Read"],
        photo.to_str(),
    );
    set.hold(440);
    let [x, y, width, _] = set.opened("banner").unwrap();
    set.go((x + width * 0.63, y + 76.), 600);
    set.hold(500);
    set.go((x + width * 0.73, y + 120.), 260);
    set.hold(180);
    set.click();
    set.hold(380);
    assert!(set.opened("banner").is_none());
    send(&app, "Trove", "Copied 16 photos", "To Winter swim", &[], None);
    set.hold(720);
    assert!(set.opened("banner").is_some());
    set.go((638., 15.), 400);
    set.hold(180);
    set.click();
    set.hold(500);
    let [x, y, ..] = set.opened("calendar").unwrap();
    set.go((x + 166., y + 81.), 420);
    set.hold(240);
    set.click();
    set.hold(560);
    set.go((x + 400., y + 80.), 400);
    set.hold(240);
    set.click();
    set.hold(600);
    set.tap(1);
    set.hold(240);
    assert!(set.opened("calendar").is_none());
    set.go(REST, 580);
    set.cut();
}

pub(super) fn emoji(style: &str) {
    let mut set = Set::screen(style == "dark", "", CLOCK, "1800x1600@50*2", &[], &[]);
    let entry = root().join("tests/film/entry.py");
    set.open("python3", &[entry.to_str().unwrap(), style], [155., 183., 590., 70.]);
    set.key(SUPER, true);
    set.tap(52);
    set.key(SUPER, false);
    set.wait(700);
    let report = set.desk.report();
    let picker = report.surfaces.iter().find(|s| s.name == "emoji" && s.open).unwrap();
    let [x, y, w, h] = picker.rect.unwrap();
    assert_eq!((w, h), (386., 386.));
    let mut still = set.desk.capture(1).part(((2. * x) as u32 - 69, (2. * y) as u32 - 94, 910, 910));
    for (i, pixel) in still.pixels.chunks_exact_mut(4).enumerate() {
        let corner = |at: usize| (32. - (at.min(909 - at) as f32 + 0.5)).max(0.);
        let radius = corner(i % 910).hypot(corner(i / 910));
        pixel[3] = (255. * (32.5 - radius).clamp(0., 1.)) as u8;
    }
    golden::write(&root().join(format!("artifacts/film/emoji-{style}.png")), &still).unwrap();
}
