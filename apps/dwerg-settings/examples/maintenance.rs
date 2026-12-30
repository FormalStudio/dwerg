//! Settings on machines with different batteries, sleep support and available updates.
#![allow(clippy::unwrap_used, reason = "a missing picture fixture ends the example")]

use dwerg_services::{
    machine::Told,
    power_care::{ChargeLimit, Hibernation, Profile, ProfilesState},
    updates::{Firmware, Found},
};
use dwerg_settings::Page;
use dwerg_settings_app::{Model, News, SystemInfo, UpdateStatus, battery_data, open};
use dwerg_setup_ui::user_form::UserForm;
use nd::prelude::*;

struct Installer(Entity<UserForm>);

impl Render for Installer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.0.update(cx, |form, cx| form.view(false, cx));
        let content = v_flex()
            .size_full()
            .items_center()
            .p(px(24.))
            .bg(cx.theme().surface.base)
            .child(div().w_full().max_w(px(560.)).child(form));
        dwerg_setup_ui::navigation::follow_tab(scaffold()).toolbar(toolbar().title("Create Account")).content(content)
    }
}

fn headphones(model: &mut Model, cx: &mut Context<Model>) {
    use dwerg_services::{
        headphones::{Headset, Level, Noise},
        machine::bluetooth::{Bluetooth, Device, DeviceState},
    };
    let device = Device {
        path: "/buds".into(),
        alias: "AirPods Pro".into(),
        connected: true,
        state: DeviceState::Connected,
        ..Default::default()
    };
    let adapter = Bluetooth { exists: true, is_on: true, devices: vec![device], ..Default::default() };
    model.hear(News::Told(Told::Bluetooth(adapter)), cx);
    let set = Headset {
        path: "/buds".into(),
        model: "airpods_pro_3".into(),
        left: Some(Level { percent: 73, charging: false }),
        right: Some(Level { percent: 79, charging: false }),
        case: Some(Level { percent: 29, charging: true }),
        modes: vec![Noise::Transparency, Noise::Adaptive, Noise::Cancelling],
        mode: Some(Noise::Adaptive),
        ..Default::default()
    };
    model.hear(News::Told(Told::Headphones(vec![set])), cx);
}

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
        restart: matches!(scene, "restart" | "partial"),
        ..Found::default()
    };
    if matches!(scene, "list" | "updating" | "failed" | "notes" | "partial" | "offline") {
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
    if scene == "offline" {
        found.offline = true;
        found.failed.push(("Flathub".into(), dwerg_store::Error::Offline("no route".into())));
    }
    if scene == "refused" {
        let store = dwerg_store::fake::store(Default::default());
        async_io::block_on(store.load());
        let mut app = store.updates().pop().unwrap();
        app.from = Some("8.39.3".into());
        app.to.clone_from(&app.from);
        app.name = "Signal Desktop".into();
        app.together = false;
        found.refused.push((app.offer.clone(), dwerg_store::Error::OldFormalSpec));
        found.software = Some(vec![app]);
    }
    let status = match scene {
        "updating" => UpdateStatus::Installing("Downloading Firefox".into(), Some(0.62)),
        "failed" | "partial" => {
            UpdateStatus::Failed("Couldn’t update Thunderbolt Dock: connect the power supply first.".into())
        }
        _ => UpdateStatus::Idle,
    };
    model.offer_updates(None, found, status, cx);
}

fn main() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        let arg = std::env::args().nth(1).unwrap();
        let (page, scene) = arg.split_once(':').unwrap();
        if page == "setup" {
            dwerg_setup_ui::bind_keys(cx);
            let options = WindowOptions::main("main").title("Create Account").size(size(px(720.), px(960.)));
            cx.open_window(options, |_, cx| {
                let form = UserForm::add(&[], cx);
                cx.new(|cx| {
                    cx.observe(&form, |_, _, cx| cx.notify()).detach();
                    Installer(form)
                })
            });
            return;
        }
        let file = dwerg_settings::user_file(|name| std::env::var_os(name)).unwrap();
        let (model, _news) = Model::open(&file, None);
        let model = cx.new(|_| model);
        if page == "headphones" {
            let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            dwerg_settings_app::headphone_pictures(root.join("../../packaging/earbuds"));
            model.update(cx, headphones);
            open(cx, model, Page::Headphones);
        } else if page == "power" {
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
