//! Live accessory controls. The desktop owns the Bluetooth channel. A pending
//! change stays distinct from a mode the headphones have confirmed.
mod advanced;
pub(crate) use advanced::Drafts;

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use dwerg_services::{
    headphones::{Headset, Level, Noise},
    machine::{Ask, bluetooth::Device},
};
use nd::{components::media::ImageSource, prelude::*};

use crate::{Model, prefs, sound};

static PRODUCTS: OnceLock<PathBuf> = OnceLock::new();

/// The test desktop runs before the package is installed.
pub fn headphone_pictures(directory: PathBuf) {
    PRODUCTS.get_or_init(|| directory);
}

pub fn groups(model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let known = model.read(cx).machine().known();
    if known.headphones.is_empty() {
        let row = prefs::row("no-headphones-row".into(), "No Headphones Connected")
            .icon(Icon::symbolic("audio-headphones-symbolic", Icon::Volume))
            .build(cx);
        return vec![prefs::group(None).rows([row])];
    }
    let mut groups = Vec::new();
    for set in &known.headphones {
        let device = known.bluetooth.devices.iter().find(|it| it.path == set.path && it.connected);
        let mut rows = vec![connection(set, device, model, cx)];
        if !set.modes.is_empty() {
            rows.push(noise(set, model, cx));
        }
        rows.extend(advanced::rows(set, model, cx));
        groups.push(prefs::group(None).above(readings(set, cx)).rows(rows));
    }
    groups.extend(sound::devices(model, cx));
    groups
}

fn readings(set: &Headset, cx: &App) -> AnyElement {
    let part = |file: &str, name: &'static str, level: Option<Level>| {
        let mut column = v_flex().items_center().gap(px(4.)).flex_1().min_w_0();
        if !set.model.is_empty() && set.model.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            let root = PRODUCTS.get().map_or(Path::new("/usr/share/dwerg/earbuds"), |dir| dir.as_path());
            let path = root.join(format!("{}_{file}.webp", set.model));
            column = column.child(image(ImageSource::path(path)).still().contain().w_full().h(px(84.)));
        }
        column = column.child(text(name).text_size(px(13.)).text_color(cx.theme().text.secondary));
        let charge = match level {
            Some(level) if level.charging => format!("{}% · Charging", level.percent),
            Some(level) => format!("{}%", level.percent),
            None => "—".into(),
        };
        column.child(text(charge).font_weight(FontWeight::BOLD))
    };
    let parts = h_flex().w_full().items_end().gap(px(8.)).pb(px(6.));
    if set.single.is_some() || set.model.starts_with("airpods_max_") {
        parts.child(part("whole", "Battery", set.single)).into_any_element()
    } else {
        parts
            .child(part("left", "Left", set.left))
            .child(part("right", "Right", set.right))
            .child(part("case", "Case", set.case))
            .into_any_element()
    }
}

fn connection(set: &Headset, device: Option<&Device>, model: &Entity<Model>, cx: &App) -> AnyElement {
    let id = format!("headphones-{}", set.path);
    let name = device.map(Device::label).filter(|name| !name.is_empty()).unwrap_or("Headphones");
    let row = prefs::row(format!("{id}-row"), name.to_owned());
    let Some(to) = device.cloned() else { return row.build(cx) };
    let machine = model.read(cx).machine();
    let disconnect = |ask: &Ask| matches!(ask, Ask::Device(it, false) if it.path == set.path);
    let help = machine.refused(disconnect).map(|_| "Couldn’t disconnect. Try again.".to_owned());
    let model = model.clone();
    let disabled = machine.is_asked(disconnect);
    let button =
        button(id, "Disconnect").tooltip(format!("Disconnect {name}")).tab_stop(!disabled).disabled(disabled).on_click(
            move |_: &ClickEvent, _, cx| {
                model.update(cx, |model, cx| model.ask(Ask::Device(to.clone(), false), cx));
            },
        );
    row.help(help).control(button).build(cx)
}

fn name(mode: Noise) -> &'static str {
    match mode {
        Noise::Transparency => "Transparency",
        Noise::Adaptive => "Adaptive",
        Noise::Cancelling => "Noise Cancelling",
        Noise::Off => "Off",
    }
}

fn noise(set: &Headset, model: &Entity<Model>, cx: &App) -> AnyElement {
    let machine = model.read(cx).machine();
    let is_for = |ask: &Ask| matches!(ask, Ask::Noise(path, _) if path == &set.path);
    let id = format!("headphones-noise-{}", set.path);
    let row = prefs::row(format!("{id}-row"), "Noise Control");
    let selected = set.modes.iter().position(|&mode| Some(mode) == set.mode);
    if selected.is_none() || set.control_held {
        if !set.control_held {
            return row.help(["Connecting…".to_owned()]).build(cx);
        }
        let status = "Another app controls these headphones";
        let model = model.clone();
        let retry = button(format!("{id}-retry"), "Retry").focusable().on_click(move |_: &ClickEvent, _, cx| {
            model.update(cx, |model, cx| model.ask(Ask::RetryHeadphones, cx));
        });
        return row.help([status.into()]).control(retry).build(cx);
    }
    let pending = set.pending.is_some() || machine.is_asked(is_for);
    let help = if set.worn == Some(false) {
        Some("Put in an earbud to change noise control")
    } else if pending {
        Some("Changing…")
    } else if set.unanswered || machine.refused(is_for).is_some() {
        Some("The headphones did not answer. Try again.")
    } else {
        None
    };
    let (to, path, modes) = (model.clone(), set.path.clone(), set.modes.clone());
    let disabled = pending || set.worn == Some(false);
    let control = select(id, set.modes.iter().copied().map(name))
        .label("Noise Control")
        .selected(selected.unwrap_or_default())
        .tab_stop(!disabled)
        .disabled(disabled)
        .on_change(move |change: &SelectChanged, _, cx| {
            if let Some(&mode) = modes.get(change.index) {
                to.update(cx, |model, cx| model.ask(Ask::Noise(path.clone(), mode), cx));
            }
        });
    row.help(help.map(str::to_owned)).control(control).build(cx)
}
