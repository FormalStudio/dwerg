//! What the page of sound has above its settings: the devices in use, and how loud they and the apps are.

use dwerg_services::audio::{Level, Way, Wish};
use nd::prelude::*;
use toml::Value;

use crate::{Model, machine::Voice, prefs};

/// The groups above the settings.
pub fn devices(model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let machine = model.read(cx).machine();
    let mut groups = Vec::new();
    for (way, title, id) in [(Way::Out, "Output", "output"), (Way::In, "Input", "input")] {
        let devices = machine.sound().devices(way);
        if devices.is_empty() {
            continue;
        }
        let names = devices.iter().map(|device| device.name.clone());
        let used = devices.iter().position(|device| device.is_used).unwrap_or_default();
        let (to, ids) = (model.clone(), devices.iter().map(|device| device.id).collect::<Vec<_>>());
        let name = format!("{title} Device");
        let list = select(id, names).selected(used).label(name.clone()).focusable().on_change(
            move |new: &SelectChanged, _, cx| {
                if let Some(id) = ids.get(new.index) {
                    to.update(cx, |model, cx| model.use_device(way, *id, cx));
                }
            },
        );
        let mut rows = vec![prefs::row(format!("{id}-row"), name).control(list).build(cx)];
        if let Some(device) = machine.device(way) {
            rows.push(volume(&format!("{id}-volume"), "Volume", title, Voice::Device(way), device.level, model, cx));
        }
        groups.push(prefs::group(Some(title.into())).rows(rows));
    }
    groups
}

/// Output, input and per-app volume.
pub fn groups(model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let machine = model.read(cx).machine();
    let mut groups = devices(model, cx);
    let apps = machine.playing().into_iter().map(|app| {
        volume(&format!("app-volume-{}", app.id), &app.name, &app.name, Voice::App(app.id), app.level, model, cx)
    });
    groups.push(prefs::group(Some("Apps".into())).rows(apps.collect::<Vec<_>>()));
    groups
}

/// A row with a volume. `of` is whose it is, for who does not see the heading over it.
fn volume(id: &str, label: &str, of: &str, voice: Voice, level: Level, model: &Entity<Model>, cx: &App) -> AnyElement {
    let most = match voice {
        Voice::Device(_) => {
            model.read(cx).now("sound.maximum").and_then(Value::as_integer).unwrap_or(100) as f64 / 100.
        }
        Voice::App(_) => 1.,
    };
    let change = |wish: fn(f32) -> Wish| {
        let model = model.clone();
        move |to: f32, cx: &mut App| model.update(cx, |model, cx| model.change_volume(voice, wish(to), most, cx))
    };
    let (slide, mute) = (change(|to| Wish::To(f64::from(to))), change(|_| Wish::Mute));
    let symbol = match level.volume {
        _ if level.muted => Icon::VolumeX,
        volume if volume < 0.34 => Icon::Volume,
        volume if volume < 0.67 => Icon::Volume1,
        _ => Icon::Volume2,
    };
    let symbol = match voice {
        Voice::Device(Way::In) if level.muted => Icon::symbolic("microphone-disabled-symbolic", Icon::MicVocal),
        Voice::Device(Way::In) => Icon::MicVocal,
        _ => symbol,
    };
    let button = icon_button(format!("{id}-mute"), symbol)
        .tooltip(format!("{} {of}", if level.muted { "Unmute" } else { "Mute" }))
        .focusable()
        .on_click(move |_: &ClickEvent, _, cx| mute(0., cx));
    // One can be louder than what is the loudest here, and is not made quieter by being looked at.
    let slider = slider(id.to_owned(), level.volume as f32)
        .range(0. ..=most.max(level.volume) as f32)
        .label(format!("{of} Volume"))
        .w(px(180.))
        .focusable()
        .on_change(move |to: &SliderChanged, _, cx| slide(to.value, cx));
    let said = if level.muted { "Muted".to_owned() } else { format!("{}%", (level.volume * 100.).round()) };
    let said = text(said).text_color(cx.theme().text.secondary);
    let control = h_flex().gap(px(8.)).items_center().child(said).child(button).child(slider);
    prefs::row(format!("{id}-row"), label.to_owned()).control(control).build(cx)
}
