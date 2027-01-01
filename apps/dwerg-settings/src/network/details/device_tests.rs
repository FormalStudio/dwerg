#![allow(clippy::unwrap_used, reason = "a missing control or fake bus reply fails the test")]
use super::*;
use crate::{Model, bluetooth::Panel};
use async_io::block_on;
use dwerg_services::machine::{bluetooth::Device, network::NetworkManager};
use fake::Fake;
use nd::{
    components::services::Chrome,
    core::WindowId,
    test::{TestApp, by_test_id, click},
};
use std::time::{Duration, Instant};
use zbus::connection::Builder;

fn wait(cx: &mut TestApp, mut ready: impl FnMut(&mut TestApp) -> bool) {
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        nd::system::run_pending(cx);
        cx.run_until_idle();
        if ready(cx) {
            return;
        }
        assert!(Instant::now() < until, "the service did not answer");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn edit(cx: &mut TestApp, id: WindowId, field: &str, value: &str) {
    let node = cx.node_with_id(id, field).unwrap().0;
    cx.emit(node, TextChanged { text: value.into() });
    cx.run_until_idle();
}

fn choose_method(cx: &mut TestApp, id: WindowId, index: usize) {
    let node = cx.node_with_id(id, "ip-method").unwrap().0;
    cx.emit(node, SelectChanged { index });
    cx.run_until_idle();
}

fn bus(fake: &Fake) -> Connection {
    block_on(Builder::address(&*fake.address).unwrap().build()).unwrap()
}

struct Network(Entity<Details>);
impl Render for Network {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |details, cx| details.page(false, true, Rc::new(|_, _| {}), cx))
    }
}

#[nd::test]
fn saved_and_wired_profiles_read_back_every_control(cx: &mut TestApp) {
    cx.set_global(Chrome(Rc::new(yes::Yes)));
    let fake = Fake::start();
    fake.wifi();
    fake.wired(30);
    fake.wired_profile();
    fake.network("Guest", 73, 0x100, false);
    let secret = format!("fixture-{}", std::process::id());
    fake.saves_with("Guest", &secret);
    let bus = bus(&fake);
    let manager = block_on(NetworkManager::connect(&bus, None)).unwrap();
    let snapshot = block_on(manager.snapshot()).unwrap();
    let wifi = Target::Wifi(Box::new(snapshot.networks[0].clone()));
    let lan = Target::Wired(snapshot.devices.into_iter().find(|d| d.interface == "eth0").unwrap());
    for target in [wifi, lan] {
        let password = cx.new(|_| TextFieldState::default());
        let details = Details::new(Edit::Hidden, password, cx);
        details.update(cx, |page, cx| {
            page.target = Edit::Connection(target.clone());
            page.form = None;
            page.load_link(target.clone(), Some(bus.clone()), cx);
        });
        let view = details.clone();
        let window = cx.open_window_with(WindowOptions::main("network"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Network(view)
            })
        });
        let id = window.id();
        let ready = |cx: &mut TestApp| by_test_id(cx, id, "net-forget").is_some_and(|node| node.enabled);
        wait(cx, ready);
        for (control, on) in [("net-auto", false), ("net-private", true), ("net-metered", true)] {
            click(cx, id, control);
            wait(cx, ready);
            assert_eq!(by_test_id(cx, id, control).unwrap().checked, Some(on));
        }
        for (control, address, router, dns) in
            [("ip4", "192.0.2.3/24", "192.0.2.1", "192.0.2.2"), ("ip6", "2001:db8::3/64", "2001:db8::1", "2001:db8::2")]
        {
            click(cx, id, control);
            choose_method(cx, id, 1);
            edit(cx, id, "ip-address", "invalid");
            click(cx, id, "ip-save");
            assert!(nd::test::text(cx, id).contains("include a prefix"));
            edit(cx, id, "ip-address", address);
            edit(cx, id, "ip-router", "invalid");
            click(cx, id, "ip-save");
            assert!(by_test_id(cx, id, "ip-router-row").unwrap().subtree_text().contains("router’s"));
            edit(cx, id, "ip-router", router);
            edit(cx, id, "ip-dns", dns);
            click(cx, id, "ip-save");
            wait(cx, ready);
            click(cx, id, control);
            assert_eq!(by_test_id(cx, id, "ip-address").unwrap().value.as_deref(), Some(address));
            assert_eq!(cx.focused(id), Some(by_test_id(cx, id, "ip-address").unwrap().id));
            click(cx, id, "ip-cancel");
        }
        if matches!(target, Target::Wifi(_)) {
            assert!(!nd::test::text(cx, id).contains(&secret));
            click(cx, id, "net-share");
            wait(cx, ready);
            assert!(nd::test::text(cx, id).contains(&secret));
            click(cx, id, "net-share");
            assert!(!nd::test::text(cx, id).contains(&secret));
            click(cx, id, "net-forget");
            wait(cx, |cx| details.read(cx).done());
        } else {
            fake.refuse();
            click(cx, id, "net-auto");
            wait(cx, ready);
            assert_eq!(by_test_id(cx, id, "net-auto").unwrap().checked, Some(false));
            assert!(nd::test::text(cx, id).contains("Couldn’t save"));
            click(cx, id, "net-forget");
            wait(cx, ready);
            assert!(nd::test::text(cx, id).contains("Couldn’t forget"));
        }
    }
}

struct Paired(Entity<Panel>, Entity<Model>);
impl Render for Paired {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.0.update(cx, |panel, cx| panel.groups(&panel.device, &self.1, |_, _| {}, cx));
        prefs::page("paired".into(), false, groups.into_iter().map(|g| g.build(cx)).collect())
    }
}

#[nd::test]
fn bluetooth_controls_show_the_bluez_reply(cx: &mut TestApp) {
    cx.set_global(Chrome(Rc::new(yes::Yes)));
    let fake = Fake::start();
    fake.bluetooth(true);
    fake.device(1, "Keyboard", "input-keyboard", true, None);
    let device = Device {
        path: format!("{}/dev_AA_BB_CC_DD_EE_01", fake::ADAPTER),
        address: "AA:BB:CC:DD:EE:01".parse().unwrap(),
        alias: "Keyboard".into(),
        paired: true,
        ..Default::default()
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.toml");
    std::fs::write(&path, "").unwrap();
    let (mut model, _news) = Model::open(&path, None);
    let requests = model.requests();
    let model = cx.new(|_| model);
    let state = model.clone();
    let path = device.path.clone();
    let panel = Panel::new(device, Some(bus(&fake)), cx);
    let radio = panel.clone();
    let window = cx.open_window_with(WindowOptions::main("device"), move |_, cx| {
        cx.new(|cx| {
            cx.observe(&panel, |_, _, cx| cx.notify()).detach();
            cx.observe(&model, |_, _, cx| cx.notify()).detach();
            Paired(panel, model)
        })
    });
    let id = window.id();
    let ready = |cx: &mut TestApp| {
        by_test_id(cx, id, "bt-trusted").is_some() && by_test_id(cx, id, "bt-forget").is_some_and(|node| node.enabled)
    };
    wait(cx, ready);
    fake.device(1, "Office keyboard", "input-keyboard", true, None);
    wait(cx, |cx| nd::test::text(cx, id).contains("Office keyboard"));
    assert!(cx.focus_id(id, "bt-trusted"));
    click(cx, id, "bt-trusted");
    assert!(by_test_id(cx, id, "bt-trusted").unwrap().enabled);
    click(cx, id, "bt-trusted");
    assert_eq!(by_test_id(cx, id, "bt-trusted").unwrap().checked, Some(false));
    wait(cx, ready);
    assert_eq!(by_test_id(cx, id, "bt-trusted").unwrap().checked, Some(false));
    assert_eq!(cx.focused(id), Some(by_test_id(cx, id, "bt-trusted").unwrap().id));
    click(cx, id, "bt-rename");
    assert!(cx.focus_id(id, "bt-alias"));
    edit(cx, id, "bt-alias", "De");
    radio.update(cx, |panel, cx| {
        panel.request(None, cx);
        cx.notify();
    });
    cx.run_until_idle();
    let alias = by_test_id(cx, id, "bt-alias").unwrap();
    assert!(alias.enabled);
    assert_eq!(cx.focused(id), Some(alias.id));
    edit(cx, id, "bt-alias", "Desk");
    click(cx, id, "bt-save");
    wait(cx, ready);
    assert!(nd::test::text(cx, id).contains("Desk"));
    for control in ["bt-trusted", "bt-auto", "bt-block"] {
        click(cx, id, control);
        wait(cx, ready);
        assert_eq!(by_test_id(cx, id, control).unwrap().checked, Some(true));
    }
    state.update(cx, |model, cx| {
        model.hear(
            crate::News::Written {
                key: "bluetooth.auto-connect".into(),
                number: 1,
                result: Err("Read only".into()),
                read_only: false,
            },
            cx,
        )
    });
    cx.run_until_idle();
    assert_eq!(by_test_id(cx, id, "bt-auto").unwrap().checked, Some(false));
    assert!(nd::test::text(cx, id).contains("Read only"));
    state.update(cx, |model, cx| {
        model.hear(
            crate::News::Told(dwerg_services::machine::Told::Headphones(vec![dwerg_services::headphones::Headset {
                path,
                ..Default::default()
            }])),
            cx,
        )
    });
    cx.run_until_idle();
    assert_eq!(by_test_id(cx, id, "bt-auto").unwrap().checked, Some(true));
    assert!(!by_test_id(cx, id, "bt-auto").unwrap().enabled);
    assert!(nd::test::text(cx, id).contains("can’t detect nearby charging cases"));
    state.update(cx, |model, cx| {
        model.hear(crate::News::Told(dwerg_services::machine::Told::HeadphoneMonitor(true)), cx)
    });
    cx.run_until_idle();
    click(cx, id, "bt-auto");
    cx.run_until_idle();
    assert_eq!(state.read(cx).now("headphones.auto-connect").and_then(toml::Value::as_bool), Some(false));
    assert!(state.read(cx).entries("bluetooth.auto-connect").is_empty());
    fake.refuse();
    click(cx, id, "bt-trusted");
    wait(cx, ready);
    assert_eq!(by_test_id(cx, id, "bt-trusted").unwrap().checked, Some(true));
    assert!(nd::test::text(cx, id).contains("Couldn’t update"));
    click(cx, id, "bt-rename");
    edit(cx, id, "bt-alias", "Refused");
    click(cx, id, "bt-save");
    wait(cx, ready);
    assert!(nd::test::text(cx, id).contains("Desk"));
    click(cx, id, "bt-cancel");
    click(cx, id, "bt-forget");
    use dwerg_services::machine::{Ask, Told, bluetooth::Bluetooth, network::Failure};
    let crate::Request::Ask(number, Ask::Remove(device)) = requests.try_recv().unwrap() else { unreachable!() };
    let key = "bluetooth.auto-connect";
    let address = device.address.to_string();
    state.update(cx, |model, cx| {
        model.set_entries(key, vec![address.clone().into()], cx);
        model.hear(crate::News::Done(number, Err(Failure::Other)), cx);
    });
    cx.run_until_idle();
    assert!(nd::test::text(cx, id).contains("Couldn’t forget"));
    assert_eq!(state.read(cx).entries(key).len(), 1);
    click(cx, id, "bt-forget");
    let crate::Request::Ask(number, Ask::Remove(_)) = requests.try_recv().unwrap() else { unreachable!() };
    state.update(cx, |model, cx| {
        model.hear(crate::News::Done(number, Ok(None)), cx);
        assert!(model.entries(key).is_empty());
        model.set_entries(key, vec![address.into()], cx);
        let before = Bluetooth { devices: vec![device.clone()], ..Default::default() };
        model.hear(crate::News::Told(Told::Bluetooth(before)), cx);
        let after = Bluetooth { near: vec![Device { paired: false, ..device }], ..Default::default() };
        model.hear(crate::News::Told(Told::Bluetooth(after)), cx);
        assert!(model.entries(key).is_empty());
    });
}

mod changes {
    use super::*;
    use nd::components::{
        Alert, AlertResponse, ContextMenu, Menu, OpenDialog, SaveDialog,
        services::{AlertCallback, ChromeServices, OpenCallback, SaveCallback},
    };
    use std::cell::RefCell;

    #[derive(Default)]
    struct Asked(Rc<RefCell<Vec<String>>>);
    impl ChromeServices for Asked {
        fn set_menus(&self, _: &mut App, _: Vec<Menu>) {}
        fn show_context_menu(&self, _: &mut App, _: WindowId, _: nd::core::NodeId, _: f32, _: f32, _: ContextMenu) {}
        fn alert(&self, cx: &mut App, _: WindowId, alert: Alert, done: AlertCallback) {
            self.0.borrow_mut().push(format!("{} {}", alert.title, alert.message.unwrap_or_default()));
            done(AlertResponse::Button(1), cx);
        }
        fn open_dialog(&self, _: &mut App, _: WindowId, _: OpenDialog, _: OpenCallback) {}
        fn save_dialog(&self, _: &mut App, _: WindowId, _: SaveDialog, _: SaveCallback) {}
    }

    fn page(cx: &mut TestApp, bus: &Connection) -> (Entity<Details>, WindowId) {
        let manager = block_on(NetworkManager::connect(bus, None)).unwrap();
        let target = Target::Wifi(Box::new(block_on(manager.snapshot()).unwrap().networks[0].clone()));
        open(cx, bus, target)
    }

    fn open(cx: &mut TestApp, bus: &Connection, target: Target) -> (Entity<Details>, WindowId) {
        let password = cx.new(|_| TextFieldState::default());
        let details = Details::new(Edit::Hidden, password, cx);
        details.update(cx, |page, cx| {
            page.target = Edit::Connection(target.clone());
            page.form = None;
            page.load_link(target, Some(bus.clone()), cx);
        });
        let view = details.clone();
        let window = cx.open_window_with(WindowOptions::main("network"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Network(view)
            })
        });
        let id = window.id();
        wait(cx, |cx| by_test_id(cx, id, "net-forget").is_some_and(|node| node.enabled));
        (details, id)
    }

    fn connected() -> (Fake, String) {
        let fake = Fake::start();
        fake.wifi();
        fake.network("Guest", 73, 0x100, false);
        let at = fake.saves_with("Guest", &format!("fixture-{}", std::process::id()));
        fake.connected_profile(fake::WIFI);
        (fake, at)
    }

    fn save(cx: &mut TestApp, id: WindowId, address: &str, router: &str, dns: &str) {
        click(cx, id, "ip6");
        if address.is_empty() {
            assert!(by_test_id(cx, id, "ip-dns").is_none());
            choose_method(cx, id, 0);
        } else {
            choose_method(cx, id, 1);
            edit(cx, id, "ip-address", address);
            edit(cx, id, "ip-router", router);
        }
        edit(cx, id, "ip-dns", dns);
        let node = cx.node_with_id(id, "ip-dns").unwrap().0;
        cx.emit(node, TextSubmitted { text: dns.to_owned().into() });
        cx.run_until_idle();
        wait(cx, |cx| by_test_id(cx, id, "ip-save").is_none_or(|node| node.enabled));
    }

    #[nd::test]
    fn disconnect_keeps_the_draft_on_the_active_wired_profile(cx: &mut TestApp) {
        let fake = Fake::start();
        fake.wired(100);
        fake.wired_profile();
        fake.wired_profile();
        fake.connected_profile(fake::WIRED);
        let bus = bus(&fake);
        let manager = block_on(NetworkManager::connect(&bus, None)).unwrap();
        let device = block_on(manager.snapshot()).unwrap().devices.into_iter().find(|d| d.interface == "eth0").unwrap();
        let (page, id) = open(cx, &bus, Target::Wired(device));
        let profile = page.read(cx).link.as_ref().unwrap().data.profile.clone().unwrap();
        click(cx, id, "ip4");
        choose_method(cx, id, 1);
        edit(cx, id, "ip-address", "192.0.2.3/24");
        fake.wired(30);
        wait(cx, |cx| page.read(cx).link.as_ref().is_none_or(|l| !l.data.connected));
        assert_eq!(by_test_id(cx, id, "ip-address").unwrap().value.as_deref(), Some("192.0.2.3/24"));
        assert!(profile.same_profile(page.read(cx).link.as_ref().unwrap().data.profile.as_ref().unwrap()));
    }

    #[nd::test]
    fn a_missing_active_connection_keeps_the_draft(cx: &mut TestApp) {
        let (fake, _) = connected();
        let bus = bus(&fake);
        let (page, id) = page(cx, &bus);
        click(cx, id, "ip4");
        choose_method(cx, id, 1);
        edit(cx, id, "ip-address", "192.0.2.3/24");
        let gone = zbus::zvariant::ObjectPath::try_from("/gone").unwrap();
        fake.put(
            fake::WIFI,
            "org.freedesktop.NetworkManager.Device",
            fake::Props::from([("ActiveConnection".into(), gone.into())]),
        );
        wait(cx, |cx| page.read(cx).error.is_some());
        assert_eq!(by_test_id(cx, id, "ip-address").unwrap().value.as_deref(), Some("192.0.2.3/24"));
        fake.wifi();
        wait(cx, |cx| page.read(cx).error.is_none());
        assert_eq!(by_test_id(cx, id, "ip-address").unwrap().value.as_deref(), Some("192.0.2.3/24"));
    }

    #[nd::test]
    fn named_dns_servers_survive_an_address_edit(cx: &mut TestApp) {
        let (fake, _) = connected();
        let bus = bus(&fake);
        let (_, id) = page(cx, &bus);
        let dns = "2001:db8::2#resolver.example";
        save(cx, id, "2001:db8::3/64", "2001:db8::1", dns);
        assert!(by_test_id(cx, id, "ip-save").is_none());
        click(cx, id, "ip6");
        assert_eq!(by_test_id(cx, id, "ip-dns").unwrap().value.as_deref(), Some(dns));
    }

    #[nd::test]
    fn disconnect_and_metered_changes_follow_the_device(cx: &mut TestApp) {
        let (fake, _) = connected();
        let bus = bus(&fake);
        let (_, id) = page(cx, &bus);
        let device = "org.freedesktop.NetworkManager.Device";
        fake.put(fake::WIFI, device, fake::Props::from([("Metered".into(), 3_u32.into())]));
        wait(cx, |cx| by_test_id(cx, id, "net-metered").unwrap().checked == Some(true));
        click(cx, id, "net-metered");
        wait(cx, |cx| by_test_id(cx, id, "net-forget").unwrap().enabled);
        assert_eq!(by_test_id(cx, id, "net-metered").unwrap().checked, Some(false));
        fake.put(fake::WIFI, device, fake::Props::from([("State".into(), 30_u32.into())]));
        wait(cx, |cx| nd::test::text(cx, id).contains("Not Connected"));
        assert!(by_test_id(cx, id, "net-v4").is_none());
        assert!(by_test_id(cx, id, "net-v6").is_none());
    }

    #[nd::test]
    fn quick_switches_keep_focus_and_write_the_last_value(cx: &mut TestApp) {
        let (fake, _) = connected();
        let bus = bus(&fake);
        let (page, id) = page(cx, &bus);
        assert!(cx.focus_id(id, "net-auto"));
        click(cx, id, "net-auto");
        assert_eq!(by_test_id(cx, id, "net-auto").unwrap().checked, Some(false));
        assert!(by_test_id(cx, id, "net-auto").unwrap().enabled);
        click(cx, id, "net-auto");
        assert_eq!(by_test_id(cx, id, "net-auto").unwrap().checked, Some(true));
        click(cx, id, "net-metered");
        wait(cx, |cx| by_test_id(cx, id, "net-forget").is_some_and(|node| node.enabled));
        let Edit::Connection(target) = &page.read(cx).target else { unreachable!() };
        let profile = block_on(dwerg_services::network::connection::read(&bus, target)).unwrap().profile.unwrap();
        assert!(profile.auto && profile.metered);
        assert!(cx.focus_id(id, "net-auto"));
        click(cx, id, "net-auto");
        wait(cx, |cx| by_test_id(cx, id, "net-forget").is_some_and(|node| node.enabled));
        assert_eq!(cx.focused(id), Some(by_test_id(cx, id, "net-auto").unwrap().id));
    }

    #[nd::test]
    fn an_address_networkmanager_writes_its_own_way_is_saved_without_an_error(cx: &mut TestApp) {
        let (fake, at) = connected();
        let bus = bus(&fake);
        let (_, id) = page(cx, &bus);
        save(cx, id, "2001:DB8::3/064", "2001:DB8::1", "2001:DB8::2, 2001:db8::2");
        let kept = fake.profile(&at).unwrap()["ipv6"].contains_key("address-data");
        let text = nd::test::text(cx, id);
        assert!(kept && !text.contains("Couldn’t save"), "kept by NetworkManager: {kept}, the page: {text}");
    }

    #[nd::test]
    fn a_family_that_is_off_is_not_called_automatic(cx: &mut TestApp) {
        let (fake, at) = connected();
        fake.has_method(&at, "ipv6", "disabled");
        let bus = bus(&fake);
        let (_, id) = page(cx, &bus);
        let row = by_test_id(cx, id, "ip6-row").unwrap().subtree_text();
        assert!(row.contains("Off") && !row.contains("Automatic"), "{row}");
        for (index, expected) in [(2, "Link-Local Only"), (0, "Automatic"), (3, "Off")] {
            click(cx, id, "ip6");
            choose_method(cx, id, index);
            assert_eq!(by_test_id(cx, id, "ip-dns").is_some(), index == 0);
            click(cx, id, "ip-save");
            wait(cx, |cx| by_test_id(cx, id, "net-auto").is_some());
            assert!(by_test_id(cx, id, "ip6-row").unwrap().subtree_text().contains(expected));
        }
    }

    #[nd::test]
    fn dns_for_a_family_that_is_off_is_not_blamed_on_permissions(cx: &mut TestApp) {
        let (fake, at) = connected();
        fake.has_method(&at, "ipv6", "disabled");
        let bus = bus(&fake);
        let (_, id) = page(cx, &bus);
        save(cx, id, "", "", "2001:db8::2");
        let text = nd::test::text(cx, id);
        assert!(!text.contains("permissions"), "{text}");
        assert!(by_test_id(cx, id, "ip6-row").unwrap().subtree_text().contains("Automatic, manual DNS"));
    }

    #[nd::test]
    fn a_wrong_dns_server_is_what_the_message_is_about(cx: &mut TestApp) {
        let (fake, _) = connected();
        let bus = bus(&fake);
        let (_, id) = page(cx, &bus);
        click(cx, id, "ip4");
        edit(cx, id, "ip-dns", "1.1.1");
        click(cx, id, "ip-save");
        cx.run_until_idle();
        let text = nd::test::text(cx, id);
        assert!(by_test_id(cx, id, "ip-dns-row").unwrap().subtree_text().contains("each DNS server"), "{text}");
        assert!(!text.contains("prefix"));
    }

    #[nd::test]
    fn a_profile_that_is_deleted_elsewhere_leaves_no_live_controls(cx: &mut TestApp) {
        let (fake, at) = connected();
        let bus = bus(&fake);
        let (details, id) = page(cx, &bus);
        block_on(async {
            bus.call_method(
                Some("org.freedesktop.NetworkManager"),
                at.as_str(),
                Some("org.freedesktop.NetworkManager.Settings.Connection"),
                "Delete",
                &(),
            )
            .await
            .unwrap();
        });
        wait(cx, |cx| details.read(cx).done());
        let enabled = by_test_id(cx, id, "net-auto").is_some_and(|node| node.enabled);
        let text = nd::test::text(cx, id);
        assert!(!enabled, "still editable: {text}");
    }

    #[nd::test]
    fn forgetting_the_connected_network_says_that_it_disconnects(cx: &mut TestApp) {
        let asked = Asked::default();
        let said = asked.0.clone();
        cx.set_global(Chrome(Rc::new(asked)));
        let (fake, path) = connected();
        let bus = bus(&fake);
        let (page, id) = page(cx, &bus);
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        std::fs::write(&file, "").unwrap();
        let (mut model, _news) = Model::open(&file, None);
        let requested = model.requests();
        let model = cx.new(|_| model);
        page.update(cx, |page, cx| {
            page.model = Some(model);
            cx.notify();
        });
        cx.run_until_idle();
        click(cx, id, "net-connect");
        assert!(said.borrow().iter().any(|q| q.contains("Disconnect")));
        assert!(requested.try_recv().is_err());
        said.borrow_mut().clear();
        click(cx, id, "net-forget");
        assert!(fake.profile(&path).is_some());
        assert!(by_test_id(cx, id, "net-forget").unwrap().enabled);
        cx.run_until_idle();
        let said = said.borrow().join("\n").to_lowercase();
        assert!(said.contains("disconnect") || said.contains("connection ends"), "{said}");
    }

    #[nd::test]
    fn blocking_a_device_asks_first(cx: &mut TestApp) {
        let asked = Asked::default();
        let said = asked.0.clone();
        cx.set_global(Chrome(Rc::new(asked)));
        let fake = Fake::start();
        fake.bluetooth(true);
        fake.device(1, "Keyboard", "input-keyboard", true, None);
        let device = Device {
            path: format!("{}/dev_AA_BB_CC_DD_EE_01", fake::ADAPTER),
            address: "AA:BB:CC:DD:EE:01".parse().unwrap(),
            alias: "Keyboard".into(),
            paired: true,
            connected: true,
            ..Default::default()
        };
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        std::fs::write(&file, "").unwrap();
        let (model, _news) = Model::open(&file, None);
        let model = cx.new(|_| model);
        let panel = Panel::new(device, Some(bus(&fake)), cx);
        let window = cx.open_window_with(WindowOptions::main("device"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                Paired(panel, model)
            })
        });
        let id = window.id();
        let ready = |cx: &mut TestApp| by_test_id(cx, id, "bt-block").is_some_and(|node| node.enabled);
        wait(cx, ready);
        click(cx, id, "bt-connect");
        assert!(said.borrow().iter().any(|q| q.contains("Disconnect")));
        said.borrow_mut().clear();
        click(cx, id, "bt-block");
        wait(cx, ready);
        let on = by_test_id(cx, id, "bt-block").unwrap().checked;
        let question = said.borrow().join(" ");
        assert!(question.contains("disconnect") && question.contains("unblock"), "blocked without a question: {on:?}");
        assert_eq!(on, Some(false));
    }
}
