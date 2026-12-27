//! The page of Bluetooth: its switch, and the devices that are paired.

use dwerg_services::machine::{
    Ask,
    bluetooth::{Device, DeviceState},
};
use nd::{components::spinner, prelude::*};

use crate::{Model, machine::Machine, network::toggled, prefs};

/// The groups of the page.
pub fn groups(model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let machine = model.read(cx).machine();
    let bluetooth = &machine.known().bluetooth;
    if !bluetooth.exists {
        let row = prefs::row("no-bluetooth-row".into(), "No Bluetooth Adapter").build(cx);
        return vec![prefs::group(None).rows([row])];
    }
    let is_refused = machine.refused(|ask| matches!(ask, Ask::Bluetooth(_))).is_some();
    let help = is_refused.then(|| "Bluetooth couldn’t be changed. Try again.".to_owned());
    let row = prefs::row("bluetooth-row".into(), "Bluetooth").help(help);
    let row = toggled(row, "bluetooth", "Bluetooth", bluetooth.is_on, false, model, Ask::Bluetooth).build(cx);
    let first = prefs::group(None).rows([row]);
    if !bluetooth.is_on {
        return vec![first];
    }
    let mut rows: Vec<_> = bluetooth.devices.iter().map(|one| device(one, machine, model, cx)).collect();
    if rows.is_empty() {
        rows.push(prefs::row("no-devices-row".into(), "No Paired Devices").build(cx));
    }
    vec![first, prefs::group(Some("My Devices".into())).rows(rows)]
}

fn device(device: &Device, machine: &Machine, model: &Entity<Model>, cx: &App) -> AnyElement {
    let id = format!("device-{}", device.path);
    let is_it = |ask: &Ask| matches!(ask, Ask::Device(of, _) if of.path == device.path);
    let battery = device.battery.filter(|_| device.connected);
    let battery = battery.map(|battery| format!("Battery {}%", battery.as_percent().round()));
    let mut help = Vec::new();
    if device.connected {
        help.push(["Connected".to_owned()].into_iter().chain(battery).collect::<Vec<_>>().join(", "));
    }
    if machine.refused(is_it).is_some() {
        let what = if device.connected { "It couldn’t be disconnected." } else { "It couldn’t be connected." };
        help.push(format!("{what} Check that it is on and in reach."));
    }
    let row = prefs::row(format!("{id}-row"), device.label().to_owned())
        .icon(Icon::symbolic(symbol(&device.icon), Icon::Circle))
        .help(help);
    let on_its_way = match device.state {
        DeviceState::Disconnecting => Some("Disconnecting…"),
        DeviceState::Connecting => Some("Connecting…"),
        _ if machine.is_asked(is_it) => Some(if device.connected { "Disconnecting…" } else { "Connecting…" }),
        _ => None,
    };
    if let Some(said) = on_its_way {
        let wheel = spinner().id(format!("{id}-busy")).circular().label(said);
        return row.note(Some(said)).control(div().size(px(16.)).child(wheel)).build(cx);
    }
    let label = if device.connected { "Disconnect" } else { "Connect" };
    let (model, to, on) = (model.clone(), device.clone(), !device.connected);
    let act =
        button(id, label).tooltip(format!("{label}: {}", device.label())).on_click(move |_: &ClickEvent, _, cx| {
            model.update(cx, |model, cx| model.ask(Ask::Device(to.clone(), on), cx));
        });
    row.control(act).build(cx)
}

/// The icon theme's name for what BlueZ says a device is. A name of its own is nothing that every theme has.
fn symbol(name: &str) -> &'static str {
    match name {
        "audio-headphones" => "audio-headphones-symbolic",
        "audio-headset" => "audio-headset-symbolic",
        "audio-card" => "audio-speakers-symbolic",
        "camera-photo" => "camera-photo-symbolic",
        "camera-video" => "camera-video-symbolic",
        "computer" => "computer-symbolic",
        "input-gaming" => "input-gaming-symbolic",
        "input-keyboard" => "input-keyboard-symbolic",
        "input-mouse" => "input-mouse-symbolic",
        "input-tablet" => "input-tablet-symbolic",
        "phone" => "phone-symbolic",
        "printer" => "printer-symbolic",
        _ => "bluetooth-active-symbolic",
    }
}
