//! Settings on machines with different batteries, sleep support and available updates.
#![allow(clippy::unwrap_used, reason = "a missing picture fixture ends the example")]

use dwerg_services::{
    machine::Told,
    power_care::{ChargeLimit, Hibernation, Profile, ProfilesState},
    updates::{Firmware, Found},
};
use dwerg_settings::Page;
use dwerg_settings_app::{Model, News, SystemInfo, UpdateStatus, battery_data, open};
use nd::prelude::*;

fn power(model: &mut Model, scene: &str, cx: &mut Context<Model>) {
    let profiles = ProfilesState { active: Profile::Balanced, available: Profile::ALL.to_vec() };
    model.hear(News::Told(Told::Profiles(Some(profiles))), cx);
    if scene != "desktop" && scene != "sleep" {
        model.hear(News::Battery(Some(battery_data::example())), cx);
    }
    let limit = match scene {
        "adjustable" => ChargeLimit::Any { now: 80 },
        "fixed" => ChargeLimit::Fixed { at: 85, on: false },
        _ => ChargeLimit::Unsupported,
    };
    let allowed = matches!(scene, "sleep" | "adjustable");
    let sleep = Hibernation { hibernate: allowed, after_suspend: allowed, hybrid: false };
    model.offer_power(None, limit, sleep, cx);
}

fn about(model: &mut Model, scene: &str, cx: &mut Context<Model>) {
    let mut found = Found {
        software: Some(Vec::new()),
        checked: Some(1_798_394_400),
        restart: scene == "restart",
        ..Found::default()
    };
    if matches!(scene, "list" | "updating" | "failed" | "notes") {
        let store = dwerg_store::fake::store(Default::default());
        async_io::block_on(store.load());
        found.software = Some(store.updates());
        let mut firmware = Firmware::default();
        firmware.name = "Thunderbolt Dock".into();
        firmware.device = "dock".into();
        firmware.from = "1.2.0".into();
        firmware.to = "1.3.2".into();
        firmware.about = "<p>This release improves display stability when waking from sleep.</p><ul><li>Fixes occasional flicker on external displays.</li><li>Restores charging after reconnecting the dock.</li></ul>".into();
        found.firmware = Some(vec![firmware]);
    }
    let status = match scene {
        "updating" => UpdateStatus::Installing("Downloading Firefox".into(), Some(0.62)),
        "failed" => UpdateStatus::Failed("Couldn’t update Thunderbolt Dock: connect the power supply first.".into()),
        _ => UpdateStatus::Idle,
    };
    model.offer_updates(None, found, status, cx);
}

fn main() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        let arg = std::env::args().nth(1).unwrap();
        let (page, scene) = arg.split_once(':').unwrap();
        let file = dwerg_settings::user_file(|name| std::env::var_os(name)).unwrap();
        let (model, _news) = Model::open(&file, None);
        let model = cx.new(|_| model);
        if page == "power" {
            model.update(cx, |model, cx| power(model, scene, cx));
            open(cx, model, Page::Power);
        } else {
            model.update(cx, |model, cx| about(model, scene, cx));
            let window = open(cx, model, Page::About);
            let info = SystemInfo {
                model: "Notebook 14".into(),
                cpu: "8 cores".into(),
                memory: "16 GB".into(),
                distro: "Linux".into(),
                ..Default::default()
            };
            window.root().update(cx, |view, cx| view.offer_system(info, "Notebook".into(), None, cx));
        }
    })
}
