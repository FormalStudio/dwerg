//! An installer can build the views without any desktop session or shell.

#![allow(clippy::unwrap_used, reason = "a missing test fixture ends the test")]

use std::time::SystemTime;

use dwerg_setup::{
    LocaleName, Zones,
    wifi::{ConnectionState, Security, SignalStrength, WifiNetwork},
};
use dwerg_setup_ui::{language, layout_picker, wifi_join, zone_map};
use nd::{prelude::*, test::TestApp};

struct Installer {
    query: Entity<TextFieldState>,
    zones: Zones,
}

impl Render for Installer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locales = [LocaleName::of("es_ES.UTF-8"), LocaleName::of("en_GB.UTF-8")];
        let now = SystemTime::UNIX_EPOCH;
        let layouts = layout_picker::choices(&dwerg_setup::layouts(), &[], "Spanish");
        dwerg_setup_ui::navigation::follow_tab(v_flex())
            .child(language::list(&locales, &self.query, &locales[0].name, |_, _, _| {}, cx))
            .child(language::examples(&locales[0].name, now, cx))
            .child(layout_picker::list(layouts, None, |_, _, _| {}))
            .child(zone_map::search(&self.query))
            .child(zone_map::results(&self.zones, "Spain", &[], "", |_, _, _, _| {}, cx))
            .child(zone_map::detail(&self.zones, "Europe/Madrid", now, true, cx))
    }
}

#[nd::test]
fn installer_sees_names_and_examples(cx: &mut TestApp) {
    dwerg_setup_ui::bind_keys(cx);
    let window = cx.open_window_with(WindowOptions::main("installer"), |window, cx| {
        let query = cx.new(|cx| TextFieldState::new(window, cx));
        cx.new(|_| Installer { query, zones: Zones::read().unwrap() })
    });
    cx.run_until_idle();
    for id in ["locale-search", "locales", "formats-preview", "layouts", "city-search", "cities"] {
        assert!(cx.node_with_id(window.id(), id).is_some(), "{id}");
    }
    let id = window.id();
    let tree = cx.semantic_window(id).unwrap();
    let order = cx.focus_order(id);
    for list in ["locales", "layouts", "cities"] {
        let key = format!("{list}-choice-");
        let choices: Vec<_> =
            tree.root.iter().filter(|n| n.test_id.as_ref().is_some_and(|s| s.starts_with(&key))).collect();
        assert!(!choices.is_empty(), "{list}");
        if list == "cities" {
            assert!(choices.iter().all(|n| !order.contains(&n.id)));
            assert!(order.contains(&cx.node_with_id(id, "cities-results").unwrap().0));
        } else {
            assert!(choices.iter().all(|n| order.contains(&n.id)), "{list}");
        }
    }
    for (key, backwards) in [("tab", false), ("shift-tab", true)] {
        cx.blur(id);
        let mut expected = order.clone();
        if backwards {
            expected.reverse();
        }
        for node in expected {
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
            assert_eq!(cx.focused(id), Some(node));
        }
    }
    let spanish = LocaleName::of("es_ES.UTF-8");
    assert!(spanish.matches("espanol"));
    let samples = spanish.examples(SystemTime::UNIX_EPOCH);
    assert_eq!(samples[2], "12.345,67");
    assert!(samples[3].ends_with('€'));
    assert!(LocaleName::of("en_US.UTF-8").examples(SystemTime::UNIX_EPOCH)[3].starts_with('$'));
}

struct Networks(Vec<WifiNetwork>);

impl Render for Networks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        wifi_join::list(&self.0, |_, _, _| {}, cx)
    }
}

#[nd::test]
fn a_network_with_security_of_before_wpa2_says_so(cx: &mut TestApp) {
    for (security, says) in [
        (Security::WpaPsk, Some("WPA")),
        (Security::Wep, Some("WEP")),
        (Security::Wpa2Psk, None),
        (Security::Sae, None),
        (Security::Open, None),
    ] {
        let network = WifiNetwork {
            device: Default::default(),
            ssid: "Attic".into(),
            signal: SignalStrength::from_percent(80),
            security,
            known: false,
            hidden: false,
            visible: true,
            state: ConnectionState::Disconnected,
            bssid: String::new(),
            frequency: None,
            max_bitrate: None,
            link: Default::default(),
        };
        let window = cx.open_window_with(WindowOptions::main("networks"), |_, cx| cx.new(|_| Networks(vec![network])));
        cx.run_until_idle();
        let tree = cx.semantic_window(window.id()).unwrap();
        let said: Vec<_> = tree.root.iter().filter(|n| ["WPA", "WEP"].contains(&&*n.name)).collect();
        assert_eq!(said.first().map(|n| &*n.name), says, "{security:?}");
    }
}
