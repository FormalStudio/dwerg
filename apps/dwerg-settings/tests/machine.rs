//! The pages of the networks, of Bluetooth and of sound, with services that say what the test does.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

use std::fs;

use async_channel::Receiver;
use dwerg_services::{
    audio::{AudioState, Command, Defaults, Event, Node, Visual},
    machine::{
        Ask, Told, bluetooth,
        network::{
            ConnectionState, Device, DeviceKind, Failure, Link, Security, SignalStrength, Snapshot, WifiNetwork,
        },
    },
};
use dwerg_settings::Page;
use dwerg_settings_app::{Model, News, PASSWORD, Request, View, place};
use nd::{
    prelude::*,
    test::{SemanticNode, TestApp, by_test_id, click},
};

struct Settings<'a> {
    cx: &'a mut TestApp,
    window: WindowHandle<View>,
    model: Entity<Model>,
    requests: Receiver<Request>,
    _folder: tempfile::TempDir,
}

impl<'a> Settings<'a> {
    fn open(cx: &'a mut TestApp) -> Self {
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
    app.press("network-Home");
    assert!(app.node(PASSWORD).is_some() && app.count() == 0);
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
        let known = bluetooth::Bluetooth { exists: true, is_on: true, devices, ..Default::default() };
        News::Told(Told::Bluetooth(known))
    };
    app.hear(told(vec![headset.clone()]));
    app.page(Page::Bluetooth);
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
