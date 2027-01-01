//! The pages of the networks, of Bluetooth and of sound, with services that say what the test does.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

#[path = "machine/wifi.rs"]
mod wifi;
mod yes;

use std::{fs, rc::Rc};

use async_channel::Receiver;
use dwerg_services::{
    audio::{AudioState, Command, Defaults, Event, Node, Visual},
    machine::{
        Ask, Told,
        bluetooth::{self, Answer, Pairing, Wants},
        network::{
            ConnectionState, Device, DeviceKind, Failure, Link, Security, SignalStrength, Snapshot, WifiNetwork,
        },
    },
};
use dwerg_settings::Page;
use dwerg_settings_app::{CODE, Model, News, PASSWORD, Request, View, place};
use nd::{
    components::services::Chrome,
    prelude::*,
    test::{SemanticNode, TestApp, by_test_id, click},
};
use rustix::process::DumpableBehavior;
use yes::Yes;

struct Settings<'a> {
    cx: &'a mut TestApp,
    window: WindowHandle<View>,
    model: Entity<Model>,
    requests: Receiver<Request>,
    _folder: tempfile::TempDir,
}

impl<'a> Settings<'a> {
    fn open(cx: &'a mut TestApp) -> Self {
        cx.set_global(Chrome(Rc::new(Yes)));
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(&file, "").unwrap();
        let (mut model, _news) = Model::open(&file, None);
        let requests = model.requests();
        let model = cx.new(|_| model);
        let window = dwerg_settings_app::open(cx, model.clone(), Page::Appearance);
        cx.run_until_idle();
        Self { cx, window, model, requests, _folder: folder }
    }

    fn hear(&mut self, news: News) {
        self.model.update(self.cx, |model, cx| model.hear(news, cx));
        self.cx.run_until_idle();
    }

    fn page(&mut self, page: Page) {
        let list = self.node("pages").unwrap();
        self.cx.emit(list.id, SourceSelected { id: place(page).id.into() });
        self.cx.run_until_idle();
    }

    fn node(&mut self, id: &str) -> Option<SemanticNode> {
        by_test_id(self.cx, self.window.id(), id)
    }

    fn press(&mut self, id: &str) {
        click(self.cx, self.window.id(), id);
        self.cx.run_until_idle();
    }

    fn type_in(&mut self, id: &str, text: &str) {
        if id == "search" && self.node(id).is_none() {
            self.press("find");
        }
        let node = self.node(id).unwrap();
        self.cx.emit(node.id, TextChanged { text: text.into() });
        self.cx.run_until_idle();
    }

    fn said(&mut self, id: &str) -> String {
        self.node(&format!("{id}-row")).unwrap_or_else(|| panic!("there is no row {id}")).subtree_text()
    }

    fn text(&mut self) -> String {
        nd::test::text(self.cx, self.window.id())
    }

    /// The next thing that is asked of the machine beside a scan.
    fn asked(&self) -> (u64, Ask) {
        loop {
            match self.requests.try_recv().unwrap() {
                Request::Ask(_, Ask::Scan) => {}
                Request::Ask(number, ask) => return (number, ask),
                Request::Sound(command) => panic!("only sound is asked: {command:?}"),
            }
        }
    }

    /// How much is asked of the machine beside scans.
    fn count(&self) -> usize {
        let all = std::iter::from_fn(|| self.requests.try_recv().ok());
        all.filter(|request| !matches!(request, Request::Ask(_, Ask::Scan))).count()
    }

    fn commands(&self) -> Vec<Command> {
        let all = std::iter::from_fn(|| self.requests.try_recv().ok());
        all.filter_map(|request| if let Request::Sound(command) = request { Some(command) } else { None }).collect()
    }
}

fn device(kind: DeviceKind, interface: &str, state: ConnectionState) -> Device {
    Device {
        path: Default::default(),
        interface: interface.into(),
        hw_address: String::new(),
        kind,
        state,
        nm_state: 30,
        connection: None,
    }
}

fn network(name: &str, signal: u8, security: Security, known: bool) -> WifiNetwork {
    WifiNetwork {
        device: Default::default(),
        ssid: name.into(),
        signal: SignalStrength::from_percent(signal),
        security,
        known,
        hidden: false,
        visible: true,
        state: ConnectionState::Disconnected,
        bssid: String::new(),
        frequency: None,
        max_bitrate: None,
        link: Link::default(),
    }
}

fn networks(all: Vec<WifiNetwork>) -> News {
    let devices = vec![
        device(DeviceKind::Wifi, "wlan0", ConnectionState::Disconnected),
        device(DeviceKind::Wired, "eth0", ConnectionState::Unknown),
    ];
    News::Told(Told::Network(Some(Snapshot { wifi_enabled: true, devices, networks: all })))
}

#[nd::test]
fn escape_returns_to_the_network_that_asked_for_a_password(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![network("Home", 90, Security::Wpa2Psk, false)]));
    app.page(Page::Network);
    let id = app.window.id();
    for from in ["network-Home", "network-hidden-join", "network-proxy"] {
        assert!(app.cx.focus_id(id, from), "{from}");
        app.press(from);
        if from == "network-Home" {
            assert!(app.node(PASSWORD).is_some());
        } else {
            assert!(app.node("back").is_some(), "{from}");
        }
        app.cx.dispatch_keystroke(id, &gpui::Keystroke::parse("escape").unwrap());
        app.cx.run_until_idle();
        assert!(app.node(PASSWORD).is_none());
        assert_eq!(app.cx.focused(id), Some(app.node(from).unwrap().id), "{from}");
    }
}

#[nd::test]
fn a_page_is_there_once_the_machine_has_what_it_is_for(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    assert!(!app.text().contains("Network") && !app.text().contains("Bluetooth"));
    app.hear(networks(Vec::new()));
    app.hear(News::Told(Told::Bluetooth(bluetooth::Bluetooth { exists: true, ..Default::default() })));
    assert!(app.text().contains("Wi-Fi and Network") && app.text().contains("Bluetooth"));
    app.page(Page::Network);
    assert!(app.text().contains("No Networks in Reach") && app.node("reset").is_none());
    app.type_in("search", "wifi");
    app.press("open-network");
    assert!(app.node("wifi-row").is_some());
    // Without a device for it nothing is called after Wi-Fi.
    let wired = vec![device(DeviceKind::Wired, "eth0", ConnectionState::Connected)];
    app.hear(News::Told(Told::Network(Some(Snapshot { wifi_enabled: true, devices: wired, networks: Vec::new() }))));
    assert!(!app.text().contains("Wi-Fi") && app.said("wired-eth0").contains("Connected"));
    app.press("wired-eth0");
    assert!(matches!(app.asked().1, Ask::Wired(port, false) if port == "eth0"));
}

#[nd::test]
fn a_network_that_is_not_known_asks_for_its_password(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let (home, cafe, office) = (
        network("Home", 90, Security::Wpa2Psk, false),
        network("Cafe", 50, Security::Open, false),
        network("Office", 70, Security::Wpa2Psk, true),
    );
    app.hear(networks(vec![home.clone(), cafe, office]));
    app.page(Page::Network);
    let is_private = || rustix::process::dumpable_behavior().unwrap() == DumpableBehavior::NotDumpable;
    assert!(!is_private());
    app.press("network-Home");
    assert!(app.node(PASSWORD).is_some() && app.count() == 0);
    assert!(is_private(), "nobody reads what is typed");
    app.type_in(PASSWORD, "short");
    assert!(!app.node("network-Home").unwrap().enabled, "a password that can be none is not sent");
    app.type_in(PASSWORD, "correct horse");
    app.press("network-Home");
    let (number, ask) = app.asked();
    assert!(matches!(&ask, Ask::Join(to, Some(typed)) if to.ssid == "Home" && **typed == "correct horse"));
    assert!(app.said("network-Home").contains("Connecting…") && app.node(PASSWORD).is_none());

    app.hear(News::Done(number, Err(Failure::WrongPassword)));
    assert!(app.said("network-Home").contains("didn’t work"));
    let field = app.node(PASSWORD).unwrap();
    assert!(!field.value.unwrap_or_default().contains("horse"), "it is typed anew");
    app.press("network-Home-stop");
    assert!(app.node(PASSWORD).is_none() && !app.said("network-Home").contains("didn’t work"));
    assert!(is_private(), "the field can retain an undo history");

    app.press("network-Cafe");
    assert!(matches!(app.asked().1, Ask::Join(to, None) if to.ssid == "Cafe"));
    app.press("network-Office");
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Join(to, None) if to.ssid == "Office"));
    app.hear(News::Done(number, Ok(None)));
    let joined = WifiNetwork { state: ConnectionState::Connected, known: true, ..home };
    app.hear(networks(vec![joined]));
    assert!(app.said("network-Home").contains("Connected"));
    app.press("network-Home");
    assert!(matches!(app.asked().1, Ask::Leave(from) if from.ssid == "Home"));
}

#[nd::test]
fn a_password_that_is_typed_is_gone_with_its_page(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![network("Home", 90, Security::Wpa2Psk, false)]));
    app.page(Page::Network);
    app.press("network-Home");
    app.type_in(PASSWORD, "correct horse");
    app.page(Page::Appearance);
    app.page(Page::Network);
    assert!(app.node(PASSWORD).is_none());
    app.press("network-Home");
    assert!(!app.node("network-Home").unwrap().enabled, "nothing is typed any more");
    app.type_in(PASSWORD, "correct horse");
    app.type_in("search", "blur");
    app.type_in("search", "");
    assert!(app.node(PASSWORD).is_none() && app.node("network-Home").is_some());
}

#[nd::test]
fn a_switch_goes_back_when_nothing_came_of_it(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(Vec::new()));
    app.page(Page::Network);
    app.press("wifi");
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Wifi(false)));
    assert_eq!(app.node("wifi").unwrap().checked, Some(false));
    app.hear(networks(Vec::new()));
    assert_eq!(app.node("wifi").unwrap().checked, Some(false), "what is told may be older");
    app.hear(News::Done(number, Err(Failure::Other)));
    assert_eq!(app.node("wifi").unwrap().checked, Some(true));
    assert!(app.said("wifi").contains("couldn’t be changed"));
}

#[nd::test]
fn a_password_is_for_the_one_network_it_was_asked_for(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let (home, cafe) = (network("Home", 90, Security::Wpa2Psk, false), network("Cafe", 50, Security::Wpa2Psk, false));
    app.hear(networks(vec![home.clone(), cafe.clone()]));
    app.page(Page::Network);
    app.press("network-Home");
    app.type_in(PASSWORD, "correct horse");
    app.press("network-Home");
    let (number, _) = app.asked();
    app.press("network-Cafe");
    app.type_in(PASSWORD, "battery staple");
    app.hear(News::Done(number, Err(Failure::WrongPassword)));
    assert!(app.node("network-Cafe-stop").is_some() && app.node("network-Home-stop").is_none());
    // Another one takes its name.
    app.hear(networks(vec![home, WifiNetwork { security: Security::Open, ..cafe }]));
    assert!(app.node(PASSWORD).is_none());
    app.press("network-Cafe");
    assert!(matches!(app.asked().1, Ask::Join(to, None) if to.ssid == "Cafe"));
}

#[nd::test]
fn a_cable_shows_what_is_wanted_of_it(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let wired = vec![device(DeviceKind::Wired, "eth0", ConnectionState::Connected)];
    app.hear(News::Told(Told::Network(Some(Snapshot { wifi_enabled: true, devices: wired, networks: Vec::new() }))));
    app.page(Page::Network);
    app.press("wired-eth0");
    let (number, _) = app.asked();
    assert_eq!(app.node("wired-eth0").unwrap().checked, Some(false));
    assert!(app.said("wired-eth0").contains("Disconnecting…"));
    app.hear(News::Done(number, Err(Failure::Other)));
    assert_eq!(app.node("wired-eth0").unwrap().checked, Some(true));
    assert!(app.said("wired-eth0").contains("couldn’t be disconnected"));
    app.press("wired-eth0");
    let (number, _) = app.asked();
    app.hear(News::Done(number, Ok(None)));
    assert_eq!(app.node("wired-eth0").unwrap().checked, Some(false), "it is told of a moment later");
}

#[nd::test]
fn devices_are_connected_and_say_how_full_they_are(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let headset = bluetooth::Device { path: "/headset".into(), alias: "Headset".into(), ..Default::default() };
    let told = |devices: Vec<bluetooth::Device>| {
        News::Told(Told::Bluetooth(bluetooth::Bluetooth { exists: true, is_on: true, devices, ..Default::default() }))
    };
    app.hear(told(vec![headset.clone()]));
    app.page(Page::Bluetooth);
    assert!(matches!(app.asked().1, Ask::Discover(true)));
    app.press("device-/headset");
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Device(to, true) if to.path == "/headset"));
    assert!(app.said("device-/headset").contains("Connecting…"));
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(app.said("device-/headset").contains("couldn’t be connected"));
    let connected = bluetooth::Device { connected: true, state: bluetooth::DeviceState::Connected, ..headset };
    app.press("device-/headset");
    let (number, _) = app.asked();
    app.hear(News::Done(number, Ok(None)));
    app.hear(told(vec![connected]));
    assert!(app.said("device-/headset").contains("Connected"));
    app.press("bluetooth");
    assert!(matches!(app.asked().1, Ask::Bluetooth(false)));
    assert!(app.node("device-/headset-row").is_none());
}

fn node(id: u32, class: &str, props: &[(&str, &str)]) -> News {
    let props = props.iter().copied().chain([("media.class", class)]);
    let mut node = Node::from_props(id, props.map(|(key, value)| (key.into(), value.into())).collect());
    node.audio = Some(AudioState { channels: vec![0], volumes: vec![Visual::from_f64(0.5)], muted: false });
    News::Sound(Event::Node(node))
}

#[nd::test]
fn devices_and_apps_have_a_volume(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.page(Page::Sound);
    assert!(app.node("output-row").is_none() && app.node("sound.maximum-row").is_some());
    app.hear(node(7, "Audio/Sink", &[("node.name", "speakers"), ("node.description", "Speakers")]));
    app.hear(node(8, "Audio/Sink", &[("node.name", "bt"), ("node.description", "Headset")]));
    app.hear(node(21, "Stream/Output/Audio", &[("application.name", "Music")]));
    app.hear(News::Sound(Event::Defaults(Defaults { sink: "speakers".into(), ..Defaults::default() })));
    assert!(app.said("output-volume").contains("50%") && app.said("app-volume-21").contains("Music"));
    let slider = app.node("output-volume").unwrap();
    app.cx.emit(slider.id, SliderChanged { value: 0.2 });
    app.cx.run_until_idle();
    assert_eq!(app.commands(), [Command::SetVolumes { node: 7, volumes: vec![Visual::from_f64(0.2)] }]);
    assert!(app.said("output-volume").contains("20%"));
    app.press("app-volume-21-mute");
    assert!(!app.commands().is_empty() && app.said("app-volume-21").contains("Muted"));
    let list = app.node("output").unwrap();
    app.cx.emit(list.id, SelectChanged { index: 0 });
    app.cx.run_until_idle();
    assert_eq!(app.commands(), [Command::SetDefaultSink(Some("bt".into()))]);
}

fn near(all: &[&bluetooth::Device], pairing: Option<(&bluetooth::Device, Wants)>) -> News {
    let near = all.iter().copied().cloned().collect();
    let pairing = pairing.map(|(device, wants)| Pairing { device: device.clone(), wants });
    let bluetooth =
        bluetooth::Bluetooth { exists: true, is_on: true, looks: true, near, pairing, ..Default::default() };
    News::Told(Told::Bluetooth(bluetooth))
}

#[nd::test]
fn devices_are_looked_for_while_their_page_is_seen(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let speaker = bluetooth::Device { path: "/speaker".into(), alias: "Speaker".into(), ..Default::default() };
    app.hear(near(&[], None));
    assert_eq!(app.count(), 0, "another page is open");
    app.page(Page::Bluetooth);
    assert!(matches!(app.asked().1, Ask::Discover(true)));
    assert!(app.text().contains("Looking for Devices…"));
    app.hear(near(&[&speaker], None));
    assert!(app.said("pair-/speaker").contains("Speaker") && !app.text().contains("Looking for Devices…"));
    assert_eq!(app.count(), 0, "it is asked for once");
    app.type_in("search", "blur");
    assert!(matches!(app.asked().1, Ask::Discover(false)));
    app.type_in("search", "");
    assert!(matches!(app.asked().1, Ask::Discover(true)));
    app.press("pair-/speaker");
    assert!(matches!(app.asked().1, Ask::Pair(it) if it.path == "/speaker"));
    app.page(Page::Sound);
    assert!(matches!(app.asked().1, Ask::Discover(false)));
    assert!(matches!(app.asked().1, Ask::Answer(Answer::No)), "nobody can answer it any more");
}

#[nd::test]
fn a_device_is_paired_with_what_it_asks_for(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let of = |path: &str| bluetooth::Device { path: path.into(), alias: path[1..].into(), ..Default::default() };
    let (phone, keyboard) = (of("/phone"), of("/keyboard"));
    let all = [&phone, &keyboard];
    app.hear(near(&all, None));
    app.page(Page::Bluetooth);
    app.asked();
    app.press("pair-/phone");
    let (number, _) = app.asked();
    assert!(app.said("pair-/phone").contains("Pairing…"));
    app.hear(near(&all, Some((&phone, Wants::Confirm("012345".into())))));
    assert!(app.said("pair-/phone").contains("012345") && !app.node("pair-/keyboard").unwrap().enabled);
    app.press("pair-/phone-yes");
    assert!(matches!(app.asked().1, Ask::Answer(Answer::Yes)));
    app.hear(near(&all, None));
    app.hear(News::Done(number, Err(Failure::Ended)));
    assert!(!app.said("pair-/phone").contains("Try again"), "the user has ended it");

    app.press("pair-/keyboard");
    let (number, _) = app.asked();
    app.hear(near(&all, Some((&keyboard, Wants::Pin))));
    assert!(!app.node("pair-/keyboard-send").unwrap().enabled);
    app.type_in(CODE, "0000");
    app.press("pair-/keyboard-send");
    assert!(matches!(app.asked().1, Ask::Answer(Answer::Code(code)) if *code == "0000"));
    app.hear(near(&all, Some((&keyboard, Wants::Type { code: "4711".into(), typed: 2 }))));
    let said = app.said("pair-/keyboard");
    assert!(said.contains("Type 4711 on the device") && said.contains("2 of 4 typed"), "{said}");
    app.press("pair-/keyboard-no");
    assert!(matches!(app.asked().1, Ask::Answer(Answer::No)));
    app.hear(near(&all, None));
    app.hear(News::Done(number, Err(Failure::WrongCode)));
    assert!(app.said("pair-/keyboard").contains("The code wasn’t right"));
}

#[nd::test]
fn answering_retires_the_pairing_editor_even_after_erasing_the_code(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let keyboard = bluetooth::Device { path: "/keyboard".into(), alias: "Keyboard".into(), ..Default::default() };
    app.page(Page::Bluetooth);
    app.hear(near(&[&keyboard], Some((&keyboard, Wants::Number))));
    let editor = app.node(CODE).unwrap().id;
    app.type_in(CODE, "123456");
    app.type_in(CODE, "");
    app.press("pair-/keyboard-no");
    assert_ne!(app.node(CODE).unwrap().id, editor);
}

#[nd::test]
fn a_code_that_was_typed_is_not_there_for_the_next_device(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let keyboard = bluetooth::Device { path: "/keyboard".into(), alias: "Keyboard".into(), ..Default::default() };
    app.page(Page::Bluetooth);
    for _ in 0..2 {
        app.hear(near(&[&keyboard], Some((&keyboard, Wants::Number))));
        assert!(!app.node("pair-/keyboard-send").unwrap().enabled);
        app.type_in(CODE, "123456");
        assert!(app.node("pair-/keyboard-send").unwrap().enabled);
        app.hear(near(&[&keyboard], None));
        assert!(app.node(CODE).is_none());
    }
}

#[nd::test]
fn what_is_known_is_forgotten(cx: &mut TestApp) {
    cx.set_global(Chrome(Rc::new(Yes)));
    let mut app = Settings::open(cx);
    let away = WifiNetwork { visible: false, ..network("Hotel", 0, Security::Wpa2Psk, true) };
    app.hear(networks(vec![
        network("Home", 90, Security::Wpa2Psk, true),
        network("Cafe", 50, Security::Open, false),
        away,
    ]));
    app.page(Page::Network);
    assert!(app.node("forget-Cafe").is_none(), "nothing is known of it");
    assert!(app.text().contains("Not in Reach") && app.node("network-Hotel").is_none());
    app.press("forget-Hotel");
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Forget(of) if of.ssid == "Hotel"));
    assert!(!app.node("forget-Hotel").unwrap().enabled);
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(app.said("network-Hotel").contains("couldn’t be forgotten"));
    app.press("forget-Home");
    assert!(matches!(app.asked().1, Ask::Forget(of) if of.ssid == "Home"));

    let mouse = bluetooth::Device { path: "/mouse".into(), alias: "Mouse".into(), ..Default::default() };
    let devices = vec![mouse];
    app.hear(News::Told(Told::Bluetooth(bluetooth::Bluetooth {
        exists: true,
        is_on: true,
        devices,
        ..Default::default()
    })));
    app.page(Page::Bluetooth);
    app.asked();
    app.press("remove-/mouse");
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Remove(of) if of.path == "/mouse"));
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(app.said("device-/mouse").contains("couldn’t be removed"));
}

#[nd::test]
fn devices_are_looked_for_once_the_adapter_is_on(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let told = |is_on, turns| {
        News::Told(Told::Bluetooth(bluetooth::Bluetooth { exists: true, is_on, turns, ..Default::default() }))
    };
    app.hear(told(false, false));
    app.page(Page::Bluetooth);
    app.press("bluetooth");
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Bluetooth(true)));
    app.hear(told(false, true));
    assert_eq!(app.count(), 0, "it is not on yet");
    app.hear(told(true, false));
    app.hear(News::Done(number, Ok(None)));
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Discover(true)));
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(app.said("looks").contains("couldn’t be looked for"));
    app.press("looks-again");
    assert!(matches!(app.asked().1, Ask::Discover(true)));
    assert!(app.node("looks-row").is_none());
}

#[nd::test]
fn devices_are_looked_for_where_a_wide_window_shows_them_again(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(near(&[], None));
    app.page(Page::Bluetooth);
    app.asked();
    let window = app.window.id();
    app.cx.resize_window(window, nd::test::Size { width: 480., height: 760. });
    app.cx.run_until_idle();
    app.press("back");
    assert!(matches!(app.asked().1, Ask::Discover(false)));
    app.cx.resize_window(window, nd::test::Size { width: 1040., height: 760. });
    app.cx.run_until_idle();
    assert!(matches!(app.asked().1, Ask::Discover(true)));
}

#[nd::test]
fn headphones_can_connect_automatically_before_the_case_opens(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let buds = bluetooth::Device {
        path: "/buds".into(),
        icon: "audio-headset".into(),
        paired: true,
        trusted: true,
        ..Default::default()
    };
    app.hear(News::Told(Told::Bluetooth(bluetooth::Bluetooth {
        exists: true,
        is_on: true,
        devices: vec![buds],
        ..Default::default()
    })));
    app.page(Page::Headphones);
    let key = "headphones.auto-connect";
    assert!(!app.node(key).unwrap().enabled);
    assert!(app.said(key).contains("Bluetooth can’t detect nearby charging cases."));
    app.hear(News::Told(Told::HeadphoneMonitor(true)));
    assert!(app.node(key).unwrap().enabled);
    assert_eq!(app.node(key).unwrap().checked, Some(true));
    app.hear(News::Told(Told::HeadphoneMonitor(false)));
    assert!(!app.node(key).unwrap().enabled);
}

#[nd::test]
fn headphones_appear_with_their_own_readings_and_actions(cx: &mut TestApp) {
    use dwerg_services::headphones::{Headset, Level, Noise};
    let mut app = Settings::open(cx);
    assert!(!app.text().contains("Headphones"));
    let device = bluetooth::Device {
        path: "/buds".into(),
        alias: "My AirPods".into(),
        connected: true,
        state: bluetooth::DeviceState::Connected,
        ..Default::default()
    };
    app.hear(News::Told(Told::Bluetooth(bluetooth::Bluetooth {
        exists: true,
        is_on: true,
        devices: vec![device],
        ..Default::default()
    })));
    assert!(!app.text().contains("Headphones"), "generic Bluetooth alone does not imply support");
    let mut set = Headset {
        path: "/buds".into(),
        model: "airpods_pro_3".into(),
        left: Some(Level { percent: 73, charging: false }),
        right: Some(Level { percent: 79, charging: false }),
        case: Some(Level { percent: 29, charging: true }),
        modes: vec![Noise::Transparency, Noise::Adaptive, Noise::Cancelling],
        mode: Some(Noise::Adaptive),
        ..Default::default()
    };
    let report = |set: &Headset| News::Told(Told::Headphones(vec![set.clone()]));
    app.hear(report(&set));
    assert!(app.text().contains("Headphones"));
    app.type_in("search", "AirPods");
    app.press("open-headphones");
    assert!(matches!(app.asked().1, Ask::RetryHeadphones));
    let text = app.text();
    for label in ["My AirPods", "73%", "79%", "29%", "Charging"] {
        assert!(text.contains(label), "missing {label} in {text}");
    }
    let noise = "headphones-noise-/buds";
    let list = app.node(noise).unwrap();
    assert_eq!(list.value.as_deref(), Some("Adaptive"));
    app.cx.emit(list.id, SelectChanged { index: 2 });
    app.cx.run_until_idle();
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Noise(path, Noise::Cancelling) if path == "/buds"));
    assert!(!app.node(noise).unwrap().enabled);
    set.pending = Some(Noise::Cancelling);
    app.hear(report(&set));
    app.hear(News::Done(number, Ok(None)));
    assert!(app.said(noise).contains("Changing") && !app.node(noise).unwrap().enabled);
    set.pending = None;
    set.unanswered = true;
    app.hear(report(&set));
    assert!(app.said(noise).contains("did not answer") && app.node(noise).unwrap().enabled);
    set.worn = Some(false);
    app.hear(report(&set));
    assert!(!app.node(noise).unwrap().enabled && app.said(noise).contains("Put in an earbud"));
    set.mode = None;
    set.worn = None;
    app.hear(report(&set));
    assert!(app.node(noise).is_none());
    assert!(app.node("headphones-noise-/buds-retry").is_none());
    set.control_held = true;
    app.hear(report(&set));
    app.press("headphones-noise-/buds-retry");
    assert!(matches!(app.asked().1, Ask::RetryHeadphones));
    app.press("headphones-/buds");
    assert!(matches!(app.asked().1, Ask::Device(to, false) if to.path == "/buds"));
    app.hear(News::Told(Told::Headphones(Vec::new())));
    assert!(app.node("headphones-/buds").is_none() && app.node("no-headphones-row").is_some());
    app.page(Page::Sound);
    assert!(!app.text().contains("Headphones"));
}

#[nd::test]
fn headphones_only_offer_supported_modes_and_audio_routes(cx: &mut TestApp) {
    use dwerg_services::headphones::{Headset, Level};
    let mut app = Settings::open(cx);
    let set =
        Headset { path: "/basic".into(), single: Some(Level { percent: 57, charging: false }), ..Default::default() };
    app.hear(News::Told(Told::Headphones(vec![set])));
    app.page(Page::Headphones);
    assert!(matches!(app.asked().1, Ask::RetryHeadphones));
    assert!(app.text().contains("57%") && !app.text().contains("Noise Control"));
    app.hear(node(7, "Audio/Sink", &[("node.name", "speakers"), ("node.description", "Speakers")]));
    app.hear(node(8, "Audio/Sink", &[("node.name", "bt"), ("node.description", "Headset")]));
    let list = app.node("output").unwrap();
    app.cx.emit(list.id, SelectChanged { index: 0 });
    app.cx.run_until_idle();
    assert_eq!(app.commands(), [Command::SetDefaultSink(Some("bt".into()))]);
}

#[nd::test]
fn advanced_headphone_changes_wait_for_echo_and_forget_old_connections(cx: &mut TestApp) {
    use dwerg_services::headphones::{Advanced, Headset, Noise, Setting};
    let mut app = Settings::open(cx);
    let mut set = Headset {
        path: "/buds".into(),
        mode: Some(Noise::Adaptive),
        modes: vec![Noise::Adaptive, Noise::Cancelling],
        advanced: Advanced { one_bud: Some(false), personalised: Some(true), ..Default::default() },
        ..Default::default()
    };
    let report = |set: &Headset| News::Told(Told::Headphones(vec![set.clone()]));
    app.hear(report(&set));
    app.page(Page::Headphones);
    assert!(matches!(app.asked().1, Ask::RetryHeadphones));
    let one = "headphones-one-bud-/buds";
    let personal = "headphones-personalised-/buds";
    assert!(app.node("headphones-adaptive-/buds").is_none());
    assert_eq!(app.node(one).unwrap().checked, Some(false));
    assert_eq!(app.node(personal).unwrap().checked, Some(true));
    app.press(one);
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::HeadphoneSetting(path, Setting::OneBud(true)) if path == "/buds"));
    assert!(!app.node(personal).unwrap().enabled);
    set.advanced.pending = Some(Setting::OneBud(true));
    app.hear(report(&set));
    app.hear(News::Done(number, Ok(None)));
    assert_eq!(app.node(one).unwrap().checked, Some(false), "pending is not a reading");
    assert!(!app.node(one).unwrap().enabled && app.said(one).contains("Changing"));
    set.advanced.pending = None;
    set.advanced.one_bud = Some(true);
    app.hear(report(&set));
    assert_eq!(app.node(one).unwrap().checked, Some(true));
    app.press(personal);
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::HeadphoneSetting(path, Setting::Personalised(false)) if path == "/buds"));
    app.hear(News::Done(number, Ok(None)));
    app.hear(report(&set));
    assert!(!app.node(one).unwrap().enabled && app.said(personal).contains("Changing"));
    set.advanced.pending = Some(Setting::Personalised(false));
    app.hear(report(&set));
    assert!(!app.node(one).unwrap().enabled && app.said(personal).contains("Changing"));
    set.advanced.unanswered = set.advanced.pending.take();
    app.hear(report(&set));
    assert!(app.node(one).unwrap().enabled);
    set.advanced.unanswered = None;
    app.hear(report(&set));
    app.press(personal);
    let (number, _) = app.asked();
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(app.said(personal).contains("did not answer"));
    let readings = set.advanced;
    set.advanced = Advanced::default();
    app.hear(report(&set));
    set.advanced = readings;
    app.hear(report(&set));
    assert!(!app.said(personal).contains("did not answer"));
    app.press(personal);
    let (number, _) = app.asked();
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(app.said(personal).contains("did not answer"));
    set.advanced.personalised = Some(false);
    app.hear(report(&set));
    assert!(!app.said(personal).contains("did not answer"));
    let noise = "headphones-noise-/buds";
    for mode in [None, Some(Noise::Cancelling)] {
        let list = app.node(noise).unwrap();
        app.cx.emit(list.id, SelectChanged { index: 1 });
        app.cx.run_until_idle();
        let (number, _) = app.asked();
        app.hear(News::Done(number, Err(Failure::Other)));
        assert!(app.said(noise).contains("did not answer"));
        set.mode = mode;
        app.hear(report(&set));
        set.mode = Some(Noise::Adaptive);
        app.hear(report(&set));
        assert!(!app.said(noise).contains("did not answer"));
    }
    let list = app.node(noise).unwrap();
    app.cx.emit(list.id, SelectChanged { index: 1 });
    app.cx.run_until_idle();
    let (number, _) = app.asked();
    app.hear(News::Told(Told::Headphones(Vec::new())));
    app.hear(report(&set));
    app.hear(News::Done(number, Err(Failure::Other)));
    assert!(!app.said(personal).contains("did not answer") && !app.said(noise).contains("did not answer"));
}

#[nd::test]
fn adaptive_level_sends_the_last_value_and_cancels_on_disconnect(cx: &mut TestApp) {
    use dwerg_services::headphones::{Advanced, Headset, Noise, Setting};
    let mut app = Settings::open(cx);
    let mut set = Headset {
        path: "/buds".into(),
        mode: Some(Noise::Adaptive),
        modes: vec![Noise::Adaptive, Noise::Cancelling],
        advanced: Advanced { adaptive: Some(40), ..Default::default() },
        ..Default::default()
    };
    let report = |set: &Headset| News::Told(Told::Headphones(vec![set.clone()]));
    app.hear(report(&set));
    app.page(Page::Headphones);
    assert!(matches!(app.asked().1, Ask::RetryHeadphones));
    let id = "headphones-adaptive-/buds";
    let slide = |app: &mut Settings<'_>, value| {
        let slider = app.node(id).unwrap();
        app.cx.emit(slider.id, SliderChanged { value });
        app.cx.run_until_idle();
    };
    slide(&mut app, 58.);
    slide(&mut app, 65.);
    app.hear(News::Told(Told::Headphones(Vec::new())));
    app.hear(report(&set));
    slide(&mut app, 42.);
    slide(&mut app, 83.);
    for _ in 0..300 {
        nd::system::run_pending(app.cx);
        app.cx.run_until_idle();
        if !app.requests.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (_, ask) = app.asked();
    assert!(matches!(ask, Ask::HeadphoneSetting(path, Setting::Adaptive(83)) if path == "/buds"));
    assert!(app.requests.is_empty());
    assert!(!app.node(id).unwrap().enabled);
    set.mode = Some(Noise::Cancelling);
    app.hear(report(&set));
    assert!(app.node(id).is_none());
}

#[nd::test]
fn device_details_follow_the_paired_device_and_the_list_has_keyboard_controls(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let device = bluetooth::Device { path: "/mouse".into(), alias: "Mouse".into(), paired: true, ..Default::default() };
    let devices = |devices| {
        News::Told(Told::Bluetooth(bluetooth::Bluetooth { exists: true, is_on: true, devices, ..Default::default() }))
    };
    app.hear(devices(vec![device]));
    app.page(Page::Bluetooth);
    let window = app.window.id();
    let open = "device-details-/mouse";
    assert!(app.cx.focus_id(window, open));
    app.press(open);
    assert!(app.node("bt-name-row").is_some());
    app.hear(devices(Vec::new()));
    assert!(app.node("bt-name-row").is_none() && app.node("no-devices-row").is_some());

    let buds = bluetooth::Device { path: "/buds".into(), paired: true, trusted: true, ..Default::default() };
    app.hear(devices(vec![buds]));
    app.hear(News::Told(Told::Headphones(vec![dwerg_services::headphones::Headset {
        path: "/buds".into(),
        ..Default::default()
    }])));
    app.press("device-details-/buds");
    app.press("bt-headphones");
    assert!(app.node("headphones.auto-connect").is_some());

    let saved = network("Guest", 81, Security::Wpa2Psk, true);
    let away = WifiNetwork { visible: false, ..network("Hotel", 0, Security::Wpa2Psk, true) };
    let active = WifiNetwork { state: ConnectionState::Connected, ..network("Cafe", 66, Security::Open, false) };
    app.hear(networks(vec![saved, away, active]));
    app.page(Page::Network);
    for id in ["Guest", "Hotel", "Cafe", "eth0"] {
        let control = format!("network-details-{id}");
        assert!(app.cx.focus_id(window, &control));
        app.press(&control);
        assert!(app.node("back").is_some() && app.node(&control).is_none(), "{id}");
        app.press("back");
        assert!(app.node(&control).is_some(), "{id}");
    }
}

#[nd::test]
fn network_details_close_when_the_network_goes(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![network("Guest", 81, Security::Wpa2Psk, true)]));
    app.page(Page::Network);
    app.press("network-details-Guest");
    assert!(app.node("network-details-eth0").is_none());
    app.hear(networks(Vec::new()));
    assert!(app.node("network-details-eth0").is_some(), "the page of a network that is gone stays");
}
